use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use symbio_plugin_api::chat_node::{ChatNode, NodeRole, NodeStatus};
use symbio_plugin_api::routes::{
    ROUTE_EVENT_BUS_SUBSCRIBE, ROUTE_VDFS_LIST, ROUTE_VDFS_READ, ROUTE_VDFS_ROOT, ROUTE_VDFS_STAT,
    ROUTE_VDFS_UNWATCH, ROUTE_VDFS_WATCH, ROUTE_VDFS_WRITE,
};
use symbio_plugin_api::vocab::SEG_INBOX;
use symbio_plugin_api::{
    event_bus_resync_of, event_bus_vdfs_change_of, message_of_node, Plugin, PluginFrame,
    PluginInvokeRequest, PluginInvokeRequestExt, PluginPayload, VdfsChange, VdfsNode,
    EVENT_BUS_KIND_VDFS, PATH, PLUGIN_ID_SESSION, SEG_MESSAGES, SESSION_ID, VDFS_STATUS_FAILED,
    VDFS_STATUS_WORKING, WORKDIR,
};
use tokio::sync::mpsc;

const ROUND_TIMEOUT: Duration = Duration::from_secs(900);

#[derive(Debug, Clone)]
pub struct ProgressUpdate {
    pub status: String,
    pub text: String,
}

pub async fn run_round(
    router: Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    session_id: &str,
    title: &str,
    text: &str,
    progress: mpsc::UnboundedSender<ProgressUpdate>,
) -> Result<String, String> {
    let root = route_json(&router, ctx, ROUTE_VDFS_ROOT, session_id, json!({})).await?;
    let root = root
        .get("path")
        .and_then(Value::as_str)
        .map(|value| value.trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "vdfs/root 未返回根地址".to_string())?;
    let session_addr = format!("{root}/{PLUGIN_ID_SESSION}/{session_id}");
    let metadata = json!({
        "metadata": {
            "mode": "auto",
            "workdir": ".",
            "risk_level": "medium",
            "title": title
        }
    });
    route_json(
        &router,
        ctx,
        ROUTE_VDFS_WRITE,
        session_id,
        json!({ "path": session_addr, "create": true, "text": metadata.to_string() }),
    )
    .await?;

    let mut bus_rx = subscribe(&router, ctx).await?;
    route_json(
        &router,
        ctx,
        ROUTE_VDFS_WATCH,
        session_id,
        json!({ "path": session_addr }),
    )
    .await?;
    let queued = route_json(
        &router,
        ctx,
        ROUTE_VDFS_WRITE,
        session_id,
        json!({ "path": format!("{session_addr}/{SEG_INBOX}"), "text": text }),
    )
    .await;
    if let Err(error) = queued {
        unwatch(&router, ctx, session_id, &session_addr).await;
        return Err(error);
    }

    let mut accumulator = Accumulator::default();
    let deadline = Instant::now() + ROUND_TIMEOUT;
    let mut last_progress = Instant::now() - Duration::from_secs(1);
    let outcome = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break Err("等待会话响应超时".to_string());
        }
        let frame = match tokio::time::timeout(left, bus_rx.recv()).await {
            Err(_) => break Err("等待会话响应超时".to_string()),
            Ok(None) => break Err("实时面已关闭".to_string()),
            Ok(Some(frame)) => frame,
        };
        let Some(change) = event_bus_vdfs_change_of(&frame) else {
            if event_bus_resync_of(&frame, EVENT_BUS_KIND_VDFS) {
                if let Some(node) = stat_node(&router, ctx, session_id, &session_addr).await {
                    if node.status != VDFS_STATUS_WORKING {
                        if let Err(error) = resync_transcript(
                            &router,
                            ctx,
                            session_id,
                            &session_addr,
                            &mut accumulator,
                        )
                        .await
                        {
                            break Err(error);
                        }
                        break finish(&node, accumulator);
                    }
                }
            }
            continue;
        };
        if change.path == session_addr {
            if let Some(node) = change
                .data
                .as_ref()
                .and_then(|value| serde_json::from_value::<VdfsNode>(value.clone()).ok())
            {
                if node.status != VDFS_STATUS_WORKING {
                    if let Err(error) =
                        resync_transcript(&router, ctx, session_id, &session_addr, &mut accumulator)
                            .await
                    {
                        break Err(error);
                    }
                    break finish(&node, accumulator);
                }
                if last_progress.elapsed() >= Duration::from_millis(500) {
                    let _ = progress.send(ProgressUpdate {
                        status: "working".into(),
                        text: node
                            .description
                            .clone()
                            .unwrap_or_else(|| "正在工作".into()),
                    });
                    last_progress = Instant::now();
                }
            }
            continue;
        }
        if let Some(message) = message_at(&session_addr, &change) {
            if last_progress.elapsed() >= Duration::from_millis(500) {
                if let Some(description) = message.description() {
                    let _ = progress.send(ProgressUpdate {
                        status: message
                            .status
                            .clone()
                            .map(|status| status.as_str().to_string())
                            .unwrap_or_else(|| "working".into()),
                        text: description,
                    });
                    last_progress = Instant::now();
                }
            }
            accumulator.apply(message);
        }
    };
    unwatch(&router, ctx, session_id, &session_addr).await;
    outcome
}

async fn resync_transcript(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    session_id: &str,
    session_addr: &str,
    accumulator: &mut Accumulator,
) -> Result<(), String> {
    let messages_addr = format!("{session_addr}/{SEG_MESSAGES}");
    let list = route_json(
        router,
        ctx,
        ROUTE_VDFS_LIST,
        session_id,
        json!({ "path": messages_addr }),
    )
    .await?;
    let items = list
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| "会话消息清单形状错误".to_string())?;
    for item in items {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| "会话消息缺少文件名".to_string())?;
        let node: VdfsNode = serde_json::from_value(item.clone())
            .map_err(|e| format!("解析会话消息节点失败：{e}"))?;
        let path = item
            .get("path")
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{messages_addr}/{name}"));
        let content = route_json(
            router,
            ctx,
            ROUTE_VDFS_READ,
            session_id,
            json!({ "path": path }),
        )
        .await?;
        let text = content
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| "会话消息缺少 text 字段".to_string())?;
        if text.trim().is_empty() {
            continue;
        }
        let message = message_of_node(&node, text.to_string())
            .ok_or_else(|| "会话消息状态或身份形状错误".to_string())?;
        accumulator.apply(message);
    }
    Ok(())
}

fn finish(node: &VdfsNode, accumulator: Accumulator) -> Result<String, String> {
    if let Some(error) = node
        .attributes
        .get("error")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    {
        return Err(error.to_string());
    }
    if node.status == VDFS_STATUS_FAILED {
        return Err("本轮以错误结束".into());
    }
    Ok(accumulator.final_text())
}

#[derive(Default)]
struct Accumulator {
    text_by_id: HashMap<String, String>,
    order: Vec<String>,
    completed: HashSet<String>,
}

impl Accumulator {
    fn apply(&mut self, message: ChatNode) {
        let id = message.id.clone();
        if message.status == Some(NodeStatus::Removed) {
            self.text_by_id.remove(&id);
            self.order.retain(|item| item != &id);
            self.completed.remove(&id);
            return;
        }
        if message.node_role() == Some(NodeRole::Assistant)
            && (message.is_text() || message.msg_type.is_none())
        {
            if let Some(delta) = message.delta.as_deref() {
                self.text_by_id
                    .entry(id.clone())
                    .or_default()
                    .push_str(delta);
                if !self.order.contains(&id) {
                    self.order.push(id.clone());
                }
            } else if let Some(content) = message.content.as_ref() {
                if !self.text_by_id.contains_key(&id) {
                    self.order.push(id.clone());
                }
                self.text_by_id.insert(id.clone(), content.to_text());
            }
        }
        if matches!(
            message.status,
            Some(NodeStatus::Completed) | Some(NodeStatus::Failed) | Some(NodeStatus::Aborted)
        ) {
            self.completed.insert(id);
        }
    }

    fn final_text(&self) -> String {
        self.order
            .iter()
            .rev()
            .find(|id| self.completed.contains(*id))
            .or(self.order.last())
            .and_then(|id| self.text_by_id.get(id).cloned())
            .unwrap_or_default()
    }
}

fn message_at(session_addr: &str, change: &VdfsChange) -> Option<ChatNode> {
    let prefix = format!("{session_addr}/{SEG_MESSAGES}/");
    let id = change.path.strip_prefix(&prefix)?;
    if id.is_empty() || id.contains('/') {
        return None;
    }
    let mut message = serde_json::from_value::<ChatNode>(change.data.clone()?).ok()?;
    message.id = id.to_string();
    Some(message)
}

async fn subscribe(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> Result<mpsc::Receiver<PluginFrame>, String> {
    let call = ctx.fork();
    call.set(PATH, ROUTE_EVENT_BUS_SUBSCRIBE.to_string());
    call.set_payload(json!({})).map_err(|e| e.to_string())?;
    match router
        .clone()
        .route(call)
        .await
        .map_err(|e| e.to_string())?
    {
        PluginPayload::Session(channel) => Ok(channel.rx),
        other => Err(format!("event_bus/subscribe 返回了非会话载荷：{other:?}")),
    }
}

async fn unwatch(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    session_id: &str,
    path: &str,
) {
    let _ = route_json(
        router,
        ctx,
        ROUTE_VDFS_UNWATCH,
        session_id,
        json!({ "path": path }),
    )
    .await;
}

async fn stat_node(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    session_id: &str,
    path: &str,
) -> Option<VdfsNode> {
    serde_json::from_value(
        route_json(
            router,
            ctx,
            ROUTE_VDFS_STAT,
            session_id,
            json!({ "path": path }),
        )
        .await
        .ok()?,
    )
    .ok()
}

async fn route_json(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    path: &str,
    session_id: &str,
    payload: Value,
) -> Result<Value, String> {
    let call = ctx.fork();
    call.set(PATH, path.to_string());
    call.set(WORKDIR, ".".to_string());
    call.set(SESSION_ID, session_id.to_string());
    call.set_payload(payload).map_err(|e| e.to_string())?;
    let response = router
        .clone()
        .route(call)
        .await
        .map_err(|e| format!("{path} 调用失败：{e}"))?;
    let value = response
        .get::<Value>()
        .map_err(|e| format!("{path} 响应解析失败：{e}"))?;
    if let Some(error) = value
        .get("error")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    {
        return Err(format!("{path} 未成功：{error}"));
    }
    Ok(value)
}

trait MessageDescription {
    fn description(&self) -> Option<String>;
}

impl MessageDescription for ChatNode {
    fn description(&self) -> Option<String> {
        self.meta
            .as_ref()
            .and_then(|meta| meta.get("description"))
            .and_then(Value::as_str)
            .map(str::to_string)
    }
}

#[cfg(test)]
#[path = "round.test.rs"]
mod tests;
