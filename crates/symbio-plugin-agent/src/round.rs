use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{json, Value};
use symbio_plugin_api::chat_node::{ChatNode, MessageContent, NodeKind, NodeStatus};
use symbio_plugin_api::events::{EVENT_ARTIFACT_ADDED, EVENT_SESSION_CONFIG, EVENT_USER_MESSAGE};
use symbio_plugin_api::port::PortFactEmit;
use symbio_plugin_api::port::{PortFact, PortFactReader};
use symbio_plugin_api::routes::{ROUTE_VDFS_LIST, ROUTE_VDFS_MKDIR, ROUTE_VDFS_WRITE};
use symbio_plugin_api::vocab::PORT_MODEL;
use symbio_plugin_api::EVENT_RESPONSE;
use symbio_plugin_api::{
    ExecAbortSignal, ExecEventSink, ExecTranscriptWriter, Plugin, PluginInvokeRequest,
    PluginInvokeRequestExt, PortExecContext, PortInput, AGENT_ID, CAPABILITY_VISITOR, PATH,
    PORT_BINDINGS, SESSION_ID, WORKDIR,
};
use tokio::sync::mpsc;

const STAMP_KEY: &str = "stamp";
const STAMP_ROLE: &str = "role";

const ROUND_TIMEOUT: Duration = Duration::from_secs(900);
const MAX_MODEL_ROUNDS: u32 = 32;
const WRITE_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone)]
pub struct ProgressUpdate {
    pub status: String,
    pub text: String,
}

#[derive(Default)]
struct Facts(Mutex<Vec<PortFact>>);

impl Facts {
    fn push(&self, fact: PortFact) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push(fact);
    }
}

impl PortFactReader for Facts {
    fn facts(&self) -> Vec<PortFact> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

struct WorkWriter {
    router: Arc<dyn Plugin>,
    ctx: Arc<dyn PluginInvokeRequest>,
    path: String,
    principal: String,
    progress: mpsc::UnboundedSender<ProgressUpdate>,
    nodes: Mutex<HashMap<String, ChatNode>>,
    indices: Mutex<HashMap<String, usize>>,
    written: Mutex<HashMap<String, Instant>>,
    counter: Mutex<usize>,
}

impl WorkWriter {
    fn new(
        router: Arc<dyn Plugin>,
        ctx: Arc<dyn PluginInvokeRequest>,
        path: String,
        principal: String,
        progress: mpsc::UnboundedSender<ProgressUpdate>,
        next_index: usize,
    ) -> Self {
        Self {
            router,
            ctx,
            path,
            principal,
            progress,
            nodes: Mutex::new(HashMap::new()),
            indices: Mutex::new(HashMap::new()),
            written: Mutex::new(HashMap::new()),
            counter: Mutex::new(next_index),
        }
    }

    fn call_id(node: &ChatNode) -> Option<&str> {
        node.tool_call_id.as_deref().or_else(|| {
            node.meta
                .as_ref()
                .and_then(|meta| meta.get("tool_call_id"))
                .and_then(Value::as_str)
        })
    }

    fn has_request(&self, call_id: &str) -> bool {
        self.nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .any(|node| node.is_tool_call() && Self::call_id(node) == Some(call_id))
    }

    fn has_result(&self, call_id: &str) -> bool {
        self.nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .any(|node| {
                node.node_role() == Some(symbio_plugin_api::chat_node::NodeRole::Tool)
                    && Self::call_id(node) == Some(call_id)
            })
    }

    fn has_answer(&self, answer_id: Option<&str>, text: &str) -> bool {
        let nodes = self.nodes.lock().unwrap_or_else(|e| e.into_inner());
        nodes.values().any(|node| {
            node.node_role() == Some(symbio_plugin_api::chat_node::NodeRole::Assistant)
                && (answer_id.is_some_and(|id| node.id == id)
                    || node
                        .content
                        .as_ref()
                        .map(MessageContent::to_text)
                        .as_deref()
                        == Some(text))
        })
    }

    async fn write_node(&self, key: &str, node: &ChatNode) -> Result<(), String> {
        let index = {
            let mut indices = self.indices.lock().unwrap_or_else(|e| e.into_inner());
            *indices.entry(key.to_string()).or_insert_with(|| {
                let mut counter = self.counter.lock().unwrap_or_else(|e| e.into_inner());
                *counter += 1;
                *counter
            })
        };
        let path = format!("{}/{index:08}.message", self.path);
        route_json(
            &self.router,
            &self.ctx,
            ROUTE_VDFS_WRITE,
            "agent-work",
            json!({ "path": path, "text": serde_json::to_string(node).map_err(|e| e.to_string())? }),
        )
        .await?;
        self.written
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.to_string(), Instant::now());
        Ok(())
    }

    async fn flush(&self) -> Result<(), String> {
        let nodes = self.nodes.lock().unwrap_or_else(|e| e.into_inner()).clone();
        for (key, node) in nodes {
            self.write_node(&key, &node).await?;
        }
        Ok(())
    }
}

#[async_trait]
impl ExecTranscriptWriter for WorkWriter {
    async fn apply(&self, mut message: ChatNode) {
        if message.principal.is_none() {
            message.principal = Some(symbio_plugin_api::principal::Principal::from_legacy(
                &self.principal,
            ));
        }
        let key = message.id.clone();
        {
            let mut nodes = self.nodes.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(previous) = nodes.get_mut(&key) {
                if let Some(delta) = &message.delta {
                    let mut content = previous.content.clone().unwrap_or_default();
                    match &mut content {
                        MessageContent::Text(text) => text.push_str(delta),
                        MessageContent::Parts(parts) => {
                            parts.push(symbio_plugin_api::chat_node::ContentPart::Text {
                                text: delta.clone(),
                            })
                        }
                    }
                    message.content = Some(content);
                }
                if message.content.is_none() {
                    message.content = previous.content.clone();
                }
            }
        }
        if let Some(call_id) = message.tool_call_id.clone() {
            let meta = message.meta.get_or_insert_with(|| json!({}));
            meta["tool_call_id"] = json!(call_id);
        }
        message.delta = None;
        let terminal = matches!(
            message.status,
            Some(NodeStatus::Completed) | Some(NodeStatus::Failed) | Some(NodeStatus::Aborted)
        );
        let due = self
            .written
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .is_none_or(|at| at.elapsed() >= WRITE_INTERVAL);
        self.nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.clone(), message.clone());
        if terminal || due {
            if let Err(error) = self.write_node(&key, &message).await {
                symbio_plugin_api::plugin_warn!("agent", "写入工作消息失败：{error}");
            }
        }
        if let Some(text) = message_description(&message) {
            let status = message
                .status
                .map(|status| status.as_str().to_string())
                .unwrap_or_else(|| "working".into());
            let _ = self.progress.send(ProgressUpdate { status, text });
        }
    }
}

fn message_description(node: &ChatNode) -> Option<String> {
    let text = node
        .meta
        .as_ref()
        .and_then(|meta| meta.get("description"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            let text = node.content.as_ref()?.to_text();
            (!text.trim().is_empty()).then(|| text.chars().take(400).collect())
        })?;
    Some(text)
}

#[allow(clippy::too_many_arguments)]
pub async fn run_round(
    router: Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    room_id: &str,
    agent_id: &str,
    principal: &str,
    round_seq: u64,
    prompt: String,
    work_path: String,
    progress: mpsc::UnboundedSender<ProgressUpdate>,
) -> Result<String, String> {
    if ctx
        .get(WORKDIR)
        .is_none_or(|workdir| workdir.trim().is_empty())
    {
        let workdir =
            std::env::current_dir().map_err(|error| format!("读取群聊工作目录失败：{error}"))?;
        ctx.set(WORKDIR, workdir.to_string_lossy().into_owned());
    }
    let registry: Arc<dyn symbio_plugin_api::Registry> =
        symbio_plugin_api::collectors::new_registry();
    let bindings = Arc::new(symbio_plugin_api::port::PortBindings::default());
    symbio_plugin_api::collectors::approval_policy_init_slot(ctx);
    symbio_plugin_api::sandbox_init_slot(ctx);
    let traverse = ctx.fork();
    traverse.set(
        PATH,
        symbio_plugin_api::TRAVERSE_AVAILABLE_TOOLS.to_string(),
    );
    traverse.set(CAPABILITY_VISITOR, registry.clone());
    traverse.set(PORT_BINDINGS, bindings.clone());
    router
        .clone()
        .traverse(String::new(), traverse)
        .await
        .map_err(|error| format!("收集智能体端口失败：{error}"))?;
    ctx.set(CAPABILITY_VISITOR, registry.clone());
    ctx.set(PORT_BINDINGS, bindings.clone());
    let (_, model) = bindings.get(PORT_MODEL)?.ok_or("模型端口未装配")?;
    let (_, tool) = bindings
        .get(symbio_plugin_api::vocab::PORT_TOOL)?
        .ok_or("工具端口未装配")?;
    let mut tools = Vec::new();
    for row in registry.list(symbio_plugin_api::family::TOOL).await {
        tools.push(row.meta());
    }
    let aliases: BTreeMap<String, String> = tools
        .iter()
        .map(|tool| (tool.name.clone(), tool.name.clone()))
        .collect();
    let holder = format!("agent:{room_id}:{agent_id}:{round_seq}");
    let _authority = PortExecContext::bind_authority(&holder, principal);
    route_json(
        &router,
        ctx,
        ROUTE_VDFS_MKDIR,
        "agent-work",
        json!({ "path": work_path }),
    )
    .await?;
    let next_index = next_work_index(&router, ctx, &work_path).await?;
    let writer = Arc::new(WorkWriter::new(
        router.clone(),
        ctx.clone(),
        work_path,
        principal.into(),
        progress.clone(),
        next_index,
    ));
    writer
        .apply(attributed(
            ChatNode {
                id: format!("prompt-{round_seq}"),
                msg_type: Some(NodeKind::Body),
                content: Some(MessageContent::Text(prompt.clone())),
                status: Some(NodeStatus::Completed),
                ..Default::default()
            },
            symbio_plugin_api::principal::Principal::from_legacy("user"),
        ))
        .await;
    let facts = Arc::new(Facts::default());
    facts.push(PortFact {
        id: format!("config-{round_seq}"),
        port: String::new(),
        kind: EVENT_SESSION_CONFIG.into(),
        payload: json!({
            "system_prompt": prompt,
            "tools": tools,
            "tool_aliases": aliases,
        }),
    });
    facts.push(PortFact {
        id: format!("user-{round_seq}"),
        port: String::new(),
        kind: EVENT_USER_MESSAGE.into(),
        payload: json!({ "text": "请根据以上群聊上下文完成本轮工作。" }),
    });
    let abort = ExecAbortSignal::new();
    let run = async {
        for step in 0..MAX_MODEL_ROUNDS {
            let outcome = model
                .execute(
                    PortExecContext {
                        abort: abort.clone(),
                        idempotency_key: format!("agent:{room_id}:{agent_id}:{round_seq}:{step}"),
                        sink: ExecEventSink::direct(writer.clone()),
                        emit: PortFactEmit::silent(),
                        ctx: Some(exec_ctx(ctx, &router, principal, &holder)),
                        subject: format!("{room_id}:{round_seq}"),
                        session_id: holder.clone(),
                        origin: None,
                        scratch_dir: None,
                        reader: Some(facts.clone()),
                        source: principal.into(),
                    },
                    PortInput {
                        port: PORT_MODEL.into(),
                        payload: json!({ "root_id": format!("{room_id}:{round_seq}:{step}"), "principal": principal }),
                    },
                )
                .await;
            if let Some((_, error)) = outcome.error {
                return Err(error);
            }
            let Some(payload) = outcome.facts.first() else {
                return Err("模型未返回事实".into());
            };
            facts.push(PortFact {
                id: format!("response-{round_seq}-{step}"),
                port: PORT_MODEL.into(),
                kind: EVENT_RESPONSE.into(),
                payload: {
                    let mut payload = payload.clone();
                    payload[STAMP_KEY] = json!({ STAMP_ROLE: "reader" });
                    payload
                },
            });
            let calls = payload
                .get("tool_calls")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if !calls.is_empty() {
                for call in calls {
                    let call_id = call
                        .get("wire_id")
                        .or_else(|| call.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let name = call.get("name").and_then(Value::as_str).unwrap_or_default();
                    let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
                    if !writer.has_request(&call_id) {
                        writer
                            .apply(attributed(
                                ChatNode {
                                    id: format!("request-{call_id}"),
                                    msg_type: Some(NodeKind::Skeleton),
                                    meta: Some(json!({ "style_tag": "tool" })),
                                    content: Some(MessageContent::Text(format!(
                                        "@{name} {arguments}"
                                    ))),
                                    tool_call_id: Some(call_id.clone()),
                                    status: Some(NodeStatus::Completed),
                                    ..Default::default()
                                },
                                symbio_plugin_api::principal::Principal::from_legacy(principal),
                            ))
                            .await;
                    }
                    let tool_ctx = exec_ctx(ctx, &router, principal, &holder);
                    tool_ctx.set(symbio_plugin_api::TOOL_CALL_ID, call_id.clone());
                    let outcome = tool
                        .execute(
                            PortExecContext {
                                abort: abort.clone(),
                                idempotency_key: format!("agent-tool:{holder}:{call_id}"),
                                sink: ExecEventSink::direct(writer.clone()),
                                emit: PortFactEmit::silent(),
                                ctx: Some(tool_ctx),
                                subject: call_id.clone(),
                                session_id: holder.clone(),
                                origin: None,
                                scratch_dir: None,
                                reader: Some(facts.clone()),
                                source: principal.into(),
                            },
                            PortInput {
                                port: symbio_plugin_api::vocab::PORT_TOOL.into(),
                                payload: json!({ "name": name, "args": arguments, "call_id": call_id }),
                            },
                        )
                        .await;
                    let (text, success) = match outcome.error {
                        Some((_, error)) => (format!("Error: {error}"), false),
                        None => {
                            let fact = outcome.facts.first().cloned().unwrap_or(Value::Null);
                            (
                                fact.get("result_text")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                                fact.get("success").and_then(Value::as_bool).unwrap_or(true),
                            )
                        }
                    };
                    let already_written = writer.has_result(&call_id);
                    if !already_written {
                        let result_node = attributed(
                            ChatNode {
                                id: format!("result-{call_id}"),
                                msg_type: Some(NodeKind::Body),
                                content: Some(MessageContent::Text(text.clone())),
                                tool_call_id: Some(call_id.clone()),
                                status: Some(if success {
                                    NodeStatus::Completed
                                } else {
                                    NodeStatus::Failed
                                }),
                                ..Default::default()
                            },
                            symbio_plugin_api::principal::Principal::tool_principal(name),
                        );
                        writer.apply(result_node).await;
                    }
                    facts.push(PortFact {
                        id: format!("artifact-{round_seq}-{step}-{call_id}"),
                        port: symbio_plugin_api::vocab::PORT_TOOL.into(),
                        kind: EVENT_ARTIFACT_ADDED.into(),
                        payload: json!({ "tool": name, "tool_call_id": call_id, "text": text, "success": success }),
                    });
                }
                continue;
            }
            let answer = payload
                .get("answer")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let answer_id = payload.get("answer_id").and_then(Value::as_str);
            if !writer.has_answer(answer_id, &answer) {
                writer
                    .apply(attributed(
                        ChatNode {
                            id: answer_id
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("answer-{round_seq}-{step}")),
                            msg_type: Some(NodeKind::Body),
                            content: Some(MessageContent::Text(answer.clone())),
                            status: Some(NodeStatus::Completed),
                            ..Default::default()
                        },
                        symbio_plugin_api::principal::Principal::from_legacy(principal),
                    ))
                    .await;
            }
            writer.flush().await?;
            return Ok(answer);
        }
        Err("模型工具轮次超过上限".into())
    };
    let result = tokio::time::timeout(ROUND_TIMEOUT, run).await;
    let result = match result {
        Ok(result) => result,
        Err(_) => {
            abort.abort();
            Err("智能体执行超时".into())
        }
    };
    if let Err(error) = writer.flush().await {
        symbio_plugin_api::plugin_warn!("agent", "收束工作消息失败：{error}");
    }
    result
}

fn attributed(node: ChatNode, principal: symbio_plugin_api::principal::Principal) -> ChatNode {
    ChatNode {
        principal: Some(principal),
        ..node
    }
}

fn exec_ctx(
    ctx: &Arc<dyn PluginInvokeRequest>,
    router: &Arc<dyn Plugin>,
    principal: &str,
    holder: &str,
) -> Arc<dyn PluginInvokeRequest> {
    let call = ctx.fork();
    call.set_parent(Some(Arc::downgrade(router)));
    call.set(AGENT_ID, principal.to_string());
    call.set(SESSION_ID, holder.to_string());
    call
}

/// 工作消息按创建顺序持久编号：新轮次从既有最大编号继续，不覆盖旧轮次。
async fn next_work_index(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    path: &str,
) -> Result<usize, String> {
    let value = route_json(
        router,
        ctx,
        ROUTE_VDFS_LIST,
        "agent-work",
        json!({ "path": path }),
    )
    .await?;
    Ok(value
        .get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("name").and_then(Value::as_str))
                .filter_map(|name| name.strip_suffix(".message"))
                .filter_map(|index| index.parse::<usize>().ok())
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0))
}

async fn route_json(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    path: &str,
    request_id: &str,
    payload: Value,
) -> Result<Value, String> {
    let call = ctx.fork();
    call.set(PATH, path.to_string());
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
    let _ = request_id;
    Ok(value)
}

#[cfg(test)]
#[path = "round.test.rs"]
mod tests;
