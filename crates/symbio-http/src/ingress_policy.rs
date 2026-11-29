//! 共享入站策略：外部 Model 调用面、只读白名单与请求重放防护。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use symbio_platform::kernel::vdfs::{
    vdfs_has_alternate_data_stream, vdfs_has_parent_segment, vdfs_normalize_path, vdfs_path_within,
};
use symbio_platform::sdk::keys::{SESSION_ID, SOURCE_PRINCIPAL, TRACE_ID};
use symbio_platform::sdk::vdfs::declared_addr_root;
use symbio_plugin_api::routes::{
    ROUTE_EVENT_BUS_SUBSCRIBE, ROUTE_VDFS_LIST, ROUTE_VDFS_READ, ROUTE_VDFS_ROOT,
    ROUTE_VDFS_SEARCH, ROUTE_VDFS_STAT, ROUTE_VDFS_TREE, ROUTE_VDFS_UNWATCH, ROUTE_VDFS_WATCH,
    ROUTE_VDFS_WRITE,
};
use symbio_plugin_api::{PluginFrame, PluginMessageWire, SymbioKey, PATH, PLUGIN_FILE};
use symbio_plugin_api::{EVENT_BUS_KIND_SYSTEM, EVENT_BUS_KIND_VDFS};

use crate::{HttpRequest, HttpResponse};

const IDEMPOTENCY_TTL: Duration = Duration::from_secs(600);
const IDEMPOTENCY_CAPACITY: usize = 4096;
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 200;
const MAX_TRACE_ID_BYTES: usize = 200;
const MAX_SESSION_ID_BYTES: usize = 128;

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
    let path = message
        .metadata
        .get(PATH.name())
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_start_matches('/');
    let session_id = message
        .metadata
        .get(SESSION_ID.name())
        .and_then(Value::as_str);
    if let Some(session_id) = session_id {
        validate_session_id(session_id)?;
    }
    let domain = match session_id {
        Some(session_id) => format!("{root}/session/{session_id}"),
        None => format!("{root}/session"),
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

    match path {
        ROUTE_VDFS_ROOT => {}
        ROUTE_EVENT_BUS_SUBSCRIBE => {}
        ROUTE_VDFS_LIST | ROUTE_VDFS_TREE | ROUTE_VDFS_STAT | ROUTE_VDFS_READ
        | ROUTE_VDFS_SEARCH | ROUTE_VDFS_WATCH | ROUTE_VDFS_UNWATCH => {
            authorize_scoped_path(&mut message.payload, root, session_id)?;
        }
        ROUTE_VDFS_WRITE => authorize_inbox_write(&mut message.payload, root, session_id)?,
        _ => return Err(format!("外部 Model 不允许调用: {path}")),
    }

    let mut metadata = Map::new();
    metadata.insert(PATH.name().to_string(), Value::String(path.to_string()));
    metadata.insert(
        TRACE_ID.name().to_string(),
        Value::String(trace_id.to_string()),
    );
    metadata.insert(
        SOURCE_PRINCIPAL.name().to_string(),
        Value::String("person/gateway".to_string()),
    );
    if let Some(session_id) = session_id {
        metadata.insert(
            SESSION_ID.name().to_string(),
            Value::String(session_id.to_string()),
        );
    }
    message.metadata = Value::Object(metadata);
    Ok(scope)
}

fn authorize_scoped_path(
    payload: &mut Value,
    root: &str,
    session_id: Option<&str>,
) -> Result<(), String> {
    let Some(raw) = payload.get("path").and_then(Value::as_str) else {
        return Err("VDFS 调用缺少 path".to_string());
    };
    let normalized = vdfs_normalize_path(raw);
    if !valid_scoped_addr(raw, root, &format!("{root}/session")) {
        return Err("外部 Model 只能访问会话地址域".to_string());
    }
    if let Some(wanted) = session_id {
        if session_of(&normalized, root).as_deref() != Some(wanted) {
            return Err("session_id 与地址所属会话不一致".to_string());
        }
    }
    if let Some(before) = payload.get("before") {
        if !before.is_null() {
            let Some(before) = before.as_str() else {
                return Err("分页游标必须是地址".to_string());
            };
            if !valid_scoped_addr(before, root, &format!("{root}/session"))
                || session_id.is_some_and(|wanted| {
                    session_of(&vdfs_normalize_path(before), root).as_deref() != Some(wanted)
                })
            {
                return Err("分页游标越出会话地址域".to_string());
            }
        }
    }
    let is_session_config = {
        #[cfg(windows)]
        {
            normalized.eq_ignore_ascii_case(&format!("{root}/session/PLUGIN.yml"))
        }
        #[cfg(not(windows))]
        {
            normalized == format!("{root}/session/PLUGIN.yml")
        }
    };
    if is_session_config {
        return Err("外部 Model 不能读取会话配置正文".to_string());
    }
    payload["path"] = Value::String(normalized);
    Ok(())
}

fn authorize_inbox_write(
    payload: &mut Value,
    root: &str,
    session_id: Option<&str>,
) -> Result<(), String> {
    let Some(raw) = payload.get("path").and_then(Value::as_str) else {
        return Err("VDFS 调用缺少 path".to_string());
    };
    if !payload.get("text").is_some_and(Value::is_string)
        || payload.get("b64").is_some_and(|value| !value.is_null())
    {
        return Err("外部 Model 只能向收件箱写入文本".to_string());
    }
    if !valid_scoped_addr(raw, root, &format!("{root}/session")) {
        return Err("外部 Model 只能访问会话地址域".to_string());
    }
    let normalized = vdfs_normalize_path(raw);
    let Some(owner) = session_of(&normalized, root) else {
        return Err("收件箱缺少所属会话".to_string());
    };
    if normalized != format!("{root}/session/{owner}/inbox")
        || session_id.is_some_and(|wanted| wanted != owner)
    {
        return Err("外部 Model 只能写入会话收件箱".to_string());
    }
    payload["path"] = Value::String(normalized);
    Ok(())
}

fn validate_session_id(session_id: &str) -> Result<(), String> {
    if session_id.is_empty()
        || session_id.len() > MAX_SESSION_ID_BYTES
        || session_id.contains(['/', '\\'])
        || session_id.chars().any(char::is_control)
        || matches!(session_id, "." | "..")
    {
        return Err("session_id 形状不合法".to_string());
    }
    #[cfg(windows)]
    if session_id.ends_with(['.', ' ']) {
        return Err("session_id 形状不合法".to_string());
    }
    Ok(())
}

fn session_of(addr: &str, root: &str) -> Option<String> {
    let rest = addr.strip_prefix(&format!("{root}/session/"))?;
    if rest.is_empty() {
        return None;
    }
    let id = rest.split('/').next()?;
    validate_session_id(id).ok()?;
    Some(id.to_string())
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
    normalized == domain || session_of(&normalized, root).is_some()
}

#[cfg(windows)]
fn has_windows_path_alias(path: &str) -> bool {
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
/// 只读是令牌泄露后的兜底，不是完整安全边界：只放行 VDFS 读操作，写操作与节点动作一律拒绝。
/// `vdfs/read` 落到任一插件配置文档时也要拒绝——配置可能含访问令牌等凭据。
/// `event_bus/subscribe` 不在白名单内：它是覆盖全部在途内容的长连接广播，与「点名读一份」不同形。
pub fn is_readonly_allowed(path: &str, payload: &Value) -> bool {
    let p = path.trim_start_matches('/');
    if p == ROUTE_VDFS_READ && reads_config_document(payload) {
        return false;
    }
    matches!(
        p,
        ROUTE_VDFS_ROOT
            | ROUTE_VDFS_LIST
            | ROUTE_VDFS_TREE
            | ROUTE_VDFS_STAT
            | ROUTE_VDFS_READ
            | ROUTE_VDFS_SEARCH
    )
}

fn reads_config_document(payload: &Value) -> bool {
    let Some(addr) = payload.get("path").and_then(Value::as_str) else {
        return false;
    };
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
