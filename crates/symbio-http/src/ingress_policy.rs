//! 共享入站策略：外部 Model 调用面、只读白名单与请求重放防护。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use symbio_platform::kernel::vdfs::{
    vdfs_has_alternate_data_stream, vdfs_has_parent_segment, vdfs_normalize_path, vdfs_path_within,
};
use symbio_platform::sdk::keys::{SOURCE_PRINCIPAL, TRACE_ID};
use symbio_platform::sdk::vdfs::{declared_addr_root, join_addr};
use symbio_plugin_api::routes::ROUTE_EVENT_BUS_SUBSCRIBE;
use symbio_plugin_api::{
    ActionRequest, PluginFrame, PluginMessageWire, SymbioKey, PLUGIN_ACTION_KEY, PLUGIN_FILE,
    PLUGIN_ID_AGENT, PLUGIN_PATH_KEY,
};
// 线上只有**会话地址**（`metadata.agent_adr`，来自 `sdk::agent` 的信封词汇）：本
// crate 不解析地址——域收窄与归属判断是纯地址前缀语义（声明值原样作为域根，域外
// 地址一律拒绝；声明值不是合法地址时它匹配不到任何真实地址，效果等同全拒）。
// 「什么算合法会话」由地址的主人（agent 插件）与装配侧定义。
use symbio_platform::sdk::agent::AGENT_ADR_FIELD;
use symbio_plugin_api::{EVENT_BUS_KIND_SYSTEM, EVENT_BUS_KIND_VDFS};

use crate::{HttpRequest, HttpResponse};
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_root;
use symbio_plugin_api::vdfs_search;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_tree;
use symbio_plugin_api::vdfs_unwatch;
use symbio_plugin_api::vdfs_watch;
use symbio_plugin_api::vdfs_write;

const IDEMPOTENCY_TTL: Duration = Duration::from_secs(600);
const IDEMPOTENCY_CAPACITY: usize = 4096;
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 200;
const MAX_TRACE_ID_BYTES: usize = 200;

/// 这条 route 会不会分发到 VDFS：首段 == VDFS 插件的挂载名。
///
/// 只剩 `is_readonly_allowed` 一个读者——那条白名单是纯函数（拿不到装配表），且它的
/// 语义是「放行」，必须 fail-closed 地确认 route 通向 VDFS，不能只看 action。这是
/// 全仓最后一处「架构读插件名」，成因见 DE-061 的欠账记录。
fn is_resource_route(path: &str) -> bool {
    path.split('/').next() == Some(symbio_plugin_api::PLUGIN_ID_VDFS)
}

/// `<入口段>/<地址>` 里的**地址**（只剥首段与一个分隔符，前导 `/` 与 `..` 留给校验拒绝）。
///
/// 剥的是「首段这个位置」，不是某个名字：入口段叫什么由调用方的 route 决定。
fn resource_route_addr(path: &str) -> &str {
    path.split_once('/').map_or("", |(_, rest)| rest)
}

/// 外部 Model 允许点名执行的 **vdfs 读动作**（stat / read / list / tree / search / root）。
const MODEL_VDFS_READS: &[&str] = &[
    vdfs_stat::ACTION_KEY,
    vdfs_read::ACTION_KEY,
    vdfs_root::ACTION_KEY,
    vdfs_list::Request::ACTION_KEY,
    vdfs_tree::Request::ACTION_KEY,
    vdfs_search::Request::ACTION_KEY,
    // 会话读数动作（原 `agent/stats` / `agent/changes` path 路由）：纯读，与 vdfs
    // 读动作同口径；标识与 agent 插件 actions.rs 逐字同构（本 crate 不依赖该插件）。
    "agent.stats",
    "agent.changes",
];

/// 会话子树的变更订阅动作（与读动作同一授权口径）。
fn is_vdfs_watch_action(action: &str) -> bool {
    action == vdfs_watch::ACTION_KEY || action == vdfs_unwatch::ACTION_KEY
}

/// 外部 Model 实时通道允许接收的会话地址域。
#[derive(Debug, Clone)]
pub struct ModelRealtimeScope {
    root: String,
    domain: String,
}

impl ModelRealtimeScope {
    /// 只放行系统握手、resync 与作用域内的 VDFS 变更。
    pub fn allows_frame(&self, frame: &PluginFrame) -> bool {
        let Some(value) = frame.value() else {
            return false;
        };
        let Some(bus) = value.get("data").filter(|data| data.is_object()) else {
            return false;
        };
        match bus.get("kind").and_then(Value::as_str) {
            Some(EVENT_BUS_KIND_SYSTEM) => {
                bus.get("data")
                    .and_then(|data| data.get("event"))
                    .and_then(Value::as_str)
                    == Some("connected")
            }
            Some(EVENT_BUS_KIND_VDFS) => {
                let Some(change) = bus.get("data") else {
                    return bus.get("type").and_then(Value::as_str) == Some("resync");
                };
                let Some(path) = change.get("path").and_then(Value::as_str) else {
                    return false;
                };
                valid_scoped_addr(path, &self.root, &self.domain)
            }
            _ => false,
        }
    }
}

/// 校验并清洗外部 Model 请求；根名由已装配的 VDFS 插件声明。
pub fn authorize_model_message(
    message: &mut PluginMessageWire,
) -> Result<ModelRealtimeScope, String> {
    authorize_model_message_at(message, declared_addr_root())
}

/// 显式给定地址根的策略入口，供未链接 VDFS 的 ingress 单测使用。
pub fn authorize_model_message_at(
    message: &mut PluginMessageWire,
    root: Option<&str>,
) -> Result<ModelRealtimeScope, String> {
    let root = root.ok_or_else(|| "VDFS 地址根未声明".to_string())?;
    let mut path = message
        .metadata
        .get(PLUGIN_PATH_KEY)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_start_matches('/')
        .to_string();
    // 动作标识是调用信封的一部分（`vdfs/<地址>` + `action` + 契约字段）。
    let action = message
        .metadata
        .get(PLUGIN_ACTION_KEY)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    // 线上只有**会话地址**（`metadata.agent_adr`）：声明了就原样作为地址域，没声明
    // 则域是会话挂载点（部署拓扑）。
    let declared = message
        .metadata
        .get(AGENT_ADR_FIELD)
        .and_then(Value::as_str);
    // 地址代数只走一份规则（`join_addr` / `vdfs_normalize_path`）：根可以是路径段
    // 或方案前缀（`<scheme>://`）。
    let domain = match declared {
        Some(declared) => vdfs_normalize_path(declared),
        None => join_addr(root, PLUGIN_ID_AGENT),
    };
    let scope = ModelRealtimeScope {
        root: root.to_string(),
        domain,
    };
    let trace_id = message
        .metadata
        .get(TRACE_ID.name())
        .and_then(Value::as_str)
        .unwrap_or("-");
    if trace_id.len() > MAX_TRACE_ID_BYTES
        || trace_id.bytes().any(|byte| !(0x20..=0x7e).contains(&byte))
    {
        return Err("trace_id 形状不合法".to_string());
    }

    // 动作标识决定这条调用走哪条校验：VDFS 动作族（成员是 VDFS 插件自己导出的
    // `ACTION_KEY`）走地址域校验，其余只放行系统握手。route 首段原样保留，回填时
    // 拼回同一个首段——归一化只折叠地址，不改路线的宿主角。
    let is_vdfs_call = MODEL_VDFS_READS.contains(&action.as_str())
        || is_vdfs_watch_action(&action)
        || action == vdfs_write::Request::ACTION_KEY
        || action == vdfs_root::ACTION_KEY;
    let route_entry = path.split('/').next().unwrap_or_default().to_string();
    if is_vdfs_call {
        match action.as_str() {
            vdfs_root::ACTION_KEY => {}
            a if MODEL_VDFS_READS.contains(&a) || is_vdfs_watch_action(a) => {
                let normalized = authorize_scoped_addr(
                    resource_route_addr(&path),
                    root,
                    declared,
                    &message.payload,
                )?;
                path = format!("{route_entry}/{normalized}");
            }
            vdfs_write::Request::ACTION_KEY => {
                let normalized = authorize_inbox_addr(
                    resource_route_addr(&path),
                    root,
                    declared,
                    &message.payload,
                )?;
                path = format!("{route_entry}/{normalized}");
            }
            _ => return Err(format!("外部 Model 不允许调用: {path} ({action})")),
        }
    } else if path == ROUTE_EVENT_BUS_SUBSCRIBE {
        // 系统握手 / 实时面长连接，无地址域可言
    } else {
        return Err(format!("外部 Model 不允许调用: {path}"));
    }

    let mut metadata = Map::new();
    metadata.insert(PLUGIN_PATH_KEY.to_string(), Value::String(path));
    metadata.insert(PLUGIN_ACTION_KEY.to_string(), Value::String(action));
    metadata.insert(
        TRACE_ID.name().to_string(),
        Value::String(trace_id.to_string()),
    );
    metadata.insert(
        SOURCE_PRINCIPAL.name().to_string(),
        Value::String("person/gateway".to_string()),
    );
    if let Some(declared) = declared {
        metadata.insert(
            AGENT_ADR_FIELD.to_string(),
            Value::String(declared.to_string()),
        );
    }
    message.metadata = Value::Object(metadata);
    Ok(scope)
}

/// 读类 / 订阅动作的地址授权。地址在信封 route 上；载荷只剩动作自己的字段
/// （list 的分页游标 `before`）。返回规范化后的地址（回填进 route）。
fn authorize_scoped_addr(
    addr: &str,
    root: &str,
    declared: Option<&str>,
    payload: &Value,
) -> Result<String, String> {
    let normalized = vdfs_normalize_path(addr);
    if !valid_scoped_addr(addr, root, &join_addr(root, PLUGIN_ID_AGENT)) {
        return Err("外部 Model 只能访问会话地址域".to_string());
    }
    if let Some(declared) = declared {
        if !addr_within(&normalized, &vdfs_normalize_path(declared)) {
            return Err("地址与声明的会话不一致".to_string());
        }
    }
    if let Some(before) = payload.get("before") {
        if !before.is_null() {
            let Some(before) = before.as_str() else {
                return Err("分页游标必须是地址".to_string());
            };
            let normalized_before = vdfs_normalize_path(before);
            let within_declared = declared
                .map(vdfs_normalize_path)
                .is_none_or(|scope| addr_within(&normalized_before, &scope));
            if !valid_scoped_addr(before, root, &join_addr(root, PLUGIN_ID_AGENT))
                || !within_declared
            {
                return Err("分页游标越出会话地址域".to_string());
            }
        }
    }
    let is_agent_config = {
        #[cfg(windows)]
        {
            normalized.eq_ignore_ascii_case(&join_addr(
                root,
                &format!("{PLUGIN_ID_AGENT}/{PLUGIN_FILE}"),
            ))
        }
        #[cfg(not(windows))]
        {
            normalized == join_addr(root, &format!("{PLUGIN_ID_AGENT}/{PLUGIN_FILE}"))
        }
    };
    if is_agent_config {
        return Err("外部 Model 不能读取会话配置正文".to_string());
    }
    Ok(normalized)
}

/// 收件箱写入授权（`vdfs.write`）：地址在信封 route 上，内容体是写契约的嵌套字段
/// （`{"content": {"text": …, "b64": …}}`）。返回规范化后的地址。
fn authorize_inbox_addr(
    addr: &str,
    root: &str,
    declared: Option<&str>,
    payload: &Value,
) -> Result<String, String> {
    let content = payload.get("content");
    if !content
        .and_then(|content| content.get("text"))
        .is_some_and(Value::is_string)
        || content
            .and_then(|content| content.get("b64"))
            .is_some_and(|value| !value.is_null())
    {
        return Err("外部 Model 只能向收件箱写入文本".to_string());
    }
    if !valid_scoped_addr(addr, root, &join_addr(root, PLUGIN_ID_AGENT)) {
        return Err("外部 Model 只能访问会话地址域".to_string());
    }
    let normalized = vdfs_normalize_path(addr);
    // 收件箱地址 = `{会话}/inbox`。声明了会话就精确到那一家的收件箱；没声明则放行
    // 挂载点下任意会话的收件箱——形状是通用地址语法（挂载点下两段且末段 inbox），
    // 不解释段名。
    let inbox_ok = match declared {
        Some(declared) => normalized == format!("{}/inbox", vdfs_normalize_path(declared)),
        None => normalized
            .strip_prefix(&format!("{}/", join_addr(root, PLUGIN_ID_AGENT)))
            .is_some_and(|rest| {
                let mut segments = rest.split('/');
                segments.next().is_some_and(|seg| !seg.is_empty())
                    && segments.next() == Some("inbox")
                    && segments.next().is_none()
            }),
    };
    if !inbox_ok {
        return Err("外部 Model 只能写入会话收件箱".to_string());
    }
    Ok(normalized)
}

/// 地址域归属：`addr` 等于 `scope` 或在其之下（段边界对齐——`scope` 的前缀必须是
/// 完整段，`s1` 不匹配 `s1-evil`）。
fn addr_within(addr: &str, scope: &str) -> bool {
    addr == scope || addr.starts_with(&format!("{scope}/"))
}

fn valid_scoped_addr(addr: &str, root: &str, domain: &str) -> bool {
    if addr
        .split(['/', '\\'])
        .any(|segment| segment != segment.trim_end())
    {
        return false;
    }
    let normalized = vdfs_normalize_path(addr);
    if vdfs_has_parent_segment(&normalized)
        || normalized.starts_with('/')
        || (normalized.as_bytes().get(1) == Some(&b':'))
        || !vdfs_path_within(&normalized, domain)
    {
        return false;
    }
    #[cfg(windows)]
    if has_windows_path_alias(&normalized)
        || normalized
            .split('/')
            .any(|segment| segment.ends_with('.') || segment.ends_with(' '))
    {
        return false;
    }
    normalized == domain
        || normalized
            .strip_prefix(&format!("{}/", join_addr(root, PLUGIN_ID_AGENT)))
            .is_some_and(|rest| !rest.is_empty())
}

#[cfg(windows)]
fn has_windows_path_alias(path: &str) -> bool {
    // 方案前缀（`<scheme>://`）里的冒号是方案分隔，不是盘符 / 流名。
    let path = match path.find("://").filter(|end| *end >= 2) {
        Some(end) => path[end + 3..].trim_start_matches('/'),
        None => path,
    };
    let mut segments = path.split('/').peekable();
    let mut previous = "";
    while let Some(segment) = segments.next() {
        // 会话消息是虚拟节点，其 ID 可含冒号（round:/opening:/report:）；
        // 只有这个末段不是物理文件名，不能按 NTFS 备用数据流拒绝。
        let virtual_message_id = segments.peek().is_none() && previous == "message";
        if segment.contains(':') && !virtual_message_id {
            return true;
        }
        previous = segment;
    }
    false
}

/// 只读模式放行的调用白名单。
///
/// 只读是令牌泄露后的兜底，不是完整安全边界：只放行 VDFS 读操作（route 首段 `vdfs`，
/// 动作见 [`MODEL_VDFS_READS`]），写操作与节点动作一律拒绝。
/// `vdfs.read` 落到任一插件配置文档时也要拒绝——配置可能含访问令牌等凭据。
/// `event_bus/subscribe` 不在白名单内：它是覆盖全部在途内容的长连接广播，与「点名读一份」不同形。
///
/// `metadata` 是调用信封的 metadata（动作标识在 `action` 键上，由本函数读取）。
pub fn is_readonly_allowed(path: &str, metadata: &Value) -> bool {
    if !is_resource_route(path) {
        return false;
    }
    let Some(action) = metadata.get(PLUGIN_ACTION_KEY).and_then(Value::as_str) else {
        return false;
    };
    if !MODEL_VDFS_READS.contains(&action) {
        return false;
    }
    if action == vdfs_read::ACTION_KEY && reads_config_document(resource_route_addr(path)) {
        return false;
    }
    true
}

fn reads_config_document(addr: &str) -> bool {
    let addr = vdfs_normalize_path(addr);
    if vdfs_has_parent_segment(&addr) {
        return true;
    }
    #[cfg(windows)]
    if vdfs_has_alternate_data_stream(&addr) {
        return true;
    }
    let segments: Vec<_> = addr
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    #[cfg(windows)]
    if segments.iter().any(|segment| segment.ends_with('.')) {
        return true;
    }
    let is_plugin_file = segments.last().is_some_and(|segment| {
        #[cfg(windows)]
        {
            segment.eq_ignore_ascii_case(PLUGIN_FILE)
        }
        #[cfg(not(windows))]
        {
            *segment == PLUGIN_FILE
        }
    });
    // 配置别名整棵子树 fail-closed，避免在 HTTP 层复制插件管理器的别名表。
    let is_config_alias = segments
        .iter()
        .any(|segment| segment.eq_ignore_ascii_case("plugin_manager"));
    is_plugin_file || is_config_alias
}

/// 按请求头登记幂等键；`Err` 是应直接返回给调用方的响应。
pub fn reserve_idempotency(
    request: &HttpRequest,
    table: &Arc<Idempotency>,
) -> Result<Option<IdempotencyTicket>, HttpResponse> {
    match request.headers.get("idempotency-key").map(|key| key.trim()) {
        Some(key) if !valid_idempotency_key(key) => Err(HttpResponse::json(
            400,
            json!({ "error": "invalid Idempotency-Key" }),
        )),
        Some(key) => table.reserve(key).map(Some).ok_or_else(|| {
            HttpResponse::json(409, json!({ "error": "duplicate Idempotency-Key" }))
        }),
        None => Ok(None),
    }
}

/// 入站调用的进程内幂等键表。
#[derive(Debug)]
pub struct Idempotency {
    seen: Mutex<HashMap<String, Instant>>,
}

/// 一条已登记的键；分派失败时释放，让失败请求可以合法重试。
#[derive(Debug)]
pub struct IdempotencyTicket {
    table: Arc<Idempotency>,
    key: String,
}

impl Idempotency {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            seen: Mutex::new(HashMap::new()),
        })
    }

    fn reserve(self: &Arc<Self>, key: &str) -> Option<IdempotencyTicket> {
        self.reserve_at(key, Instant::now())
    }

    fn reserve_at(self: &Arc<Self>, key: &str, now: Instant) -> Option<IdempotencyTicket> {
        let mut seen = self.seen.lock().unwrap_or_else(|error| error.into_inner());
        seen.retain(|_, stored| now.duration_since(*stored) < IDEMPOTENCY_TTL);
        if seen.contains_key(key) {
            return None;
        }
        if seen.len() >= IDEMPOTENCY_CAPACITY {
            if let Some(oldest) = seen
                .iter()
                .min_by_key(|(_, stored)| **stored)
                .map(|(key, _)| key.clone())
            {
                seen.remove(&oldest);
            }
        }
        seen.insert(key.to_string(), now);
        Some(IdempotencyTicket {
            table: self.clone(),
            key: key.to_string(),
        })
    }
}

impl IdempotencyTicket {
    pub fn release(&self) {
        let mut seen = self
            .table
            .seen
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        seen.remove(&self.key);
    }
}

fn valid_idempotency_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_IDEMPOTENCY_KEY_BYTES
        && key.bytes().all(|byte| (0x21..=0x7E).contains(&byte))
}

#[cfg(test)]
#[path = "ingress_policy.test.rs"]
mod tests;
