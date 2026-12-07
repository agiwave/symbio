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
    PLUGIN_PATH_KEY,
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

/// 实时订阅的**订阅地址**字段（`metadata.scope`）：「这条连接关心哪些地址」。
///
/// 与 `agent_adr`（可见范围）是两件事：范围是「你能看哪儿」，订阅是「你想看哪儿」。
/// 订阅地址必须落在范围内；缺省时取范围本身（单地址订阅不必写两遍）。
const REALTIME_SCOPE_KEY: &str = "scope";

/// 外部 Model 实时通道的投递口径：**订阅地址集合**。
///
/// 没有「会话域」这种中间概念——帧投不投递，只看帧路径落在不在订阅地址之下。
/// 地址是通用语法（`<根>/agent` 是智能体列表，`<根>/model` 是模型列表），
/// 服务端不解释段名。
#[derive(Debug, Clone)]
pub struct ModelRealtimeScope {
    scopes: Vec<String>,
}

impl ModelRealtimeScope {
    /// 只放行系统握手、resync 与订阅地址内的 VDFS 变更。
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
                self.scopes
                    .iter()
                    .any(|scope| valid_scoped_addr(path, scope))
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
    // 地址根未装配时无法判断任何地址，直接拒。
    root.ok_or_else(|| "VDFS 地址根未声明".to_string())?;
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
    // 线上只有**会话地址**（`metadata.agent_adr`）。读 / 写两类动作的域**必须**来自
    // 它：没有「回落到会话挂载点全域」的默认值，那等于拿部署拓扑当授权依据。
    let declared = message
        .metadata
        .get(AGENT_ADR_FIELD)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|declared| !declared.is_empty());
    let declared_domain = declared.map(vdfs_normalize_path);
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
    // 读 / 写动作：地址域就是声明值（读一处、写一处，都在它之下）。
    let require_domain = || {
        declared_domain
            .clone()
            .ok_or_else(|| "缺少地址声明（agent_adr）".to_string())
    };
    // 实时订阅的订阅地址：调用方给（`scope`，字符串或数组），缺省取声明值。
    // 地址是通用语法——`<根>/agent` 就是「智能体列表」，服务端不解释段名。
    let mut scopes: Vec<String> = Vec::new();
    if is_vdfs_call {
        match action.as_str() {
            vdfs_root::ACTION_KEY => {}
            a if MODEL_VDFS_READS.contains(&a) || is_vdfs_watch_action(a) => {
                let normalized = authorize_scoped_addr(
                    resource_route_addr(&path),
                    &require_domain()?,
                    &message.payload,
                )?;
                path = format!("{route_entry}/{normalized}");
            }
            vdfs_write::Request::ACTION_KEY => {
                let normalized = authorize_inbox_addr(
                    resource_route_addr(&path),
                    &require_domain()?,
                    &message.payload,
                )?;
                path = format!("{route_entry}/{normalized}");
            }
            _ => return Err(format!("外部 Model 不允许调用: {path} ({action})")),
        }
    } else if path == ROUTE_EVENT_BUS_SUBSCRIBE {
        // 实时面：订阅地址必须落在声明范围内，没有范围就没有订阅（fail-closed）。
        scopes = realtime_scopes(&message.metadata);
        let domain = require_domain()?;
        if scopes.is_empty() {
            scopes.push(domain.clone());
        }
        for scope in &scopes {
            if !valid_scoped_addr(scope, &domain) {
                return Err("订阅地址越出声明的地址范围".to_string());
            }
        }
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
    if !scopes.is_empty() {
        metadata.insert(
            REALTIME_SCOPE_KEY.to_string(),
            Value::Array(scopes.iter().cloned().map(Value::String).collect()),
        );
    }
    message.metadata = Value::Object(metadata);
    // 投递口径 = 订阅地址集合。没有「默认域」：读 / 写动作的 scope 为空（不走实时面），
    // 订阅动作的 scope 在上面按声明范围校验过。
    Ok(ModelRealtimeScope {
        scopes: scopes
            .iter()
            .map(|scope| vdfs_normalize_path(scope))
            .collect(),
    })
}

/// 读订阅地址（`metadata.scope`）：字符串或字符串数组。
///
/// 地址就是订阅目标本身——`<根>/agent` 是智能体列表，`<根>/model` 是模型列表。
/// 空数组 / 非法形状一律视为未声明，由调用方决定缺省。
fn realtime_scopes(metadata: &Value) -> Vec<String> {
    match metadata.get(REALTIME_SCOPE_KEY) {
        Some(Value::String(scope)) if !scope.trim().is_empty() => vec![scope.trim().to_string()],
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|scope| !scope.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// 读类 / 订阅动作的地址授权。地址在信封 route 上；载荷只剩动作自己的字段
/// （list 的分页游标 `before`）。返回规范化后的地址（回填进 route）。
///
/// `domain` 就是调用方声明的会话地址——地址域与声明值同一份，不再有第二个来源。
fn authorize_scoped_addr(addr: &str, domain: &str, payload: &Value) -> Result<String, String> {
    let normalized = vdfs_normalize_path(addr);
    if !valid_scoped_addr(addr, domain) {
        return Err("外部 Model 只能访问会话地址域".to_string());
    }
    if let Some(before) = payload.get("before") {
        if !before.is_null() {
            let Some(before) = before.as_str() else {
                return Err("分页游标必须是地址".to_string());
            };
            if !valid_scoped_addr(before, domain) {
                return Err("分页游标越出会话地址域".to_string());
            }
        }
    }
    // 域根上的插件清单不许读（可能含凭据）。会话级域下这份文档落在域的父级，已被
    // `valid_scoped_addr` 拒掉；这条只在调用方把挂载点本身声明为域时才命中。
    let config = join_addr(domain, PLUGIN_FILE);
    let is_config = {
        #[cfg(windows)]
        {
            normalized.eq_ignore_ascii_case(&config)
        }
        #[cfg(not(windows))]
        {
            normalized == config
        }
    };
    if is_config {
        return Err("外部 Model 不能读取会话配置正文".to_string());
    }
    Ok(normalized)
}

/// 收件箱写入授权（`vdfs.write`）：地址在信封 route 上，内容体是写契约的嵌套字段
/// （`{"content": {"text": …, "b64": …}}`）。返回规范化后的地址。
fn authorize_inbox_addr(addr: &str, domain: &str, payload: &Value) -> Result<String, String> {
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
    if !valid_scoped_addr(addr, domain) {
        return Err("外部 Model 只能访问会话地址域".to_string());
    }
    let normalized = vdfs_normalize_path(addr);
    // 收件箱地址 = `{声明域}/inbox`：只能写自己那一家的收件箱。
    if normalized != format!("{domain}/inbox") {
        return Err("外部 Model 只能写入会话收件箱".to_string());
    }
    Ok(normalized)
}

/// 地址域归属：`addr` 等于 `scope` 或在其之下（段边界对齐——`scope` 的前缀必须是
/// 完整段，`s1` 不匹配 `s1-evil`）。
fn valid_scoped_addr(addr: &str, domain: &str) -> bool {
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
    true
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
