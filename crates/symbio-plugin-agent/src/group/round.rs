use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{json, Value};
use symbio_platform::kernel::vdfs::VdfsContent;
use symbio_plugin_api::action_call;
use symbio_plugin_api::chat_node::{ChatNode, MessageContent, NodeKind, NodeStatus};
use symbio_plugin_api::events::{
    EVENT_AGENT_CONFIG, EVENT_ARTIFACT_ADDED, EVENT_MESSAGE_ADDED, EVENT_USER_MESSAGE,
};
use symbio_plugin_api::port::PortFactEmit;
use symbio_plugin_api::port::{PortFact, PortFactReader};
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::vocab::PORT_MODEL;
use symbio_plugin_api::EVENT_RESPONSE;
use symbio_plugin_api::{
    ExecAbortSignal, ExecEventSink, ExecTranscriptWriter, Plugin, PluginInvokeRequest,
    PluginInvokeRequestExt, PortExecContext, PortInput, SymbioKey, CAPABILITY_VISITOR,
    PORT_BINDINGS, WORKDIR,
};
use tokio::sync::mpsc;

/// 轮次运行期间不断到达、应当**插入当前轮次**的消息来源。
///
/// 群聊里成员在干活时房间不会停下来：新消息属于正在进行的工作上下文，
/// 不该等这一轮结束再「唤醒一次」。返回的文本会作为一条 user 消息追加到本轮
/// 事实里，模型在下一步请求中就能看到并决定是否继续回应。
#[async_trait]
pub trait IncomingMessages: Send + Sync {
    /// 取出上次投递之后到达的消息；没有新消息返回 `None`。
    async fn next(&self) -> Option<String>;
}

/// 群聊轮的完整房间地址：只在本插件内部从轮次上下文传给 `chat_send` 工具。
pub(crate) struct ChatRoomAdrKey;

impl SymbioKey for ChatRoomAdrKey {
    type Value = String;

    fn name(&self) -> &'static str {
        "chat_room_adr"
    }

    fn parse(&self, value: &str) -> Option<Self::Value> {
        Some(value.to_string())
    }

    fn format(&self, value: &Self::Value) -> String {
        value.clone()
    }
}

pub(crate) const CHAT_ROOM_ADR: ChatRoomAdrKey = ChatRoomAdrKey;

/// 当前群聊轮次的成员地址（完整会话 VAP，只用于 chat 房间身份）。
pub(crate) struct ChatMemberAdrKey;

impl SymbioKey for ChatMemberAdrKey {
    type Value = String;

    fn name(&self) -> &'static str {
        "chat_member_adr"
    }

    fn parse(&self, value: &str) -> Option<Self::Value> {
        Some(value.to_string())
    }

    fn format(&self, value: &Self::Value) -> String {
        value.clone()
    }
}

pub(crate) const CHAT_MEMBER_ADR: ChatMemberAdrKey = ChatMemberAdrKey;

const STAMP_KEY: &str = "stamp";
const STAMP_ROLE: &str = "role";

const ROUND_TIMEOUT: Duration = Duration::from_secs(900);
const MAX_MODEL_ROUNDS: u32 = 32;
const WRITE_INTERVAL: Duration = Duration::from_millis(250);
/// 非终态进度上报的最小间隔（见 `WorkWriter::progress_at`）。
const PROGRESS_INTERVAL: Duration = Duration::from_millis(750);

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
    sink: Arc<dyn NodeSink>,
    principal: String,
    progress: mpsc::UnboundedSender<ProgressUpdate>,
    nodes: Mutex<HashMap<String, ChatNode>>,
    indices: Mutex<HashMap<String, usize>>,
    written: Mutex<HashMap<String, Instant>>,
    /// 上一次进度上报时刻。流式增量逐块到达，若每块都上报，一条长回复会产出
    /// 数千次「读房间 + 写进度」，把群聊插件的全局写锁排满、UI 长时间停在
    /// 「正在处理」。进度只需让人看出还在动，按固定间隔合并即可。
    progress_at: Mutex<Option<Instant>>,
}

/// 工作消息的**落点**：一轮执行产生的节点写到哪儿。
///
/// 两个落点、同一份执行体：
/// - **群聊**：房间的 `participant_data/<成员>/work.stream`，经 VDFS 路由写（房间是
///   另一个插件的目录，它才有权写进去）；
/// - **对话**：智能体自己的 `conversation/`，直接落盘并广播变更——不走 VDFS 写，
///   因为那个地址对外只读：能写它的人就能伪造「智能体说过的话」。
///
/// 抽象放在这里而不是给 `WorkWriter` 加分支：执行体不该知道「这轮属于谁」，
/// 否则每加一种触发方式（群聊 / 对话 / 将来的定时任务）都要改一遍执行体。
#[async_trait]
pub trait NodeSink: Send + Sync {
    /// 为一个**新**节点分配落盘序号（同一节点后续更新沿用第一次分配到的号）
    async fn alloc(&self) -> Result<usize, String>;
    /// 写 / 覆盖一个节点
    async fn write(&self, index: usize, node: &ChatNode) -> Result<(), String>;
}

impl WorkWriter {
    fn new(
        sink: Arc<dyn NodeSink>,
        principal: String,
        progress: mpsc::UnboundedSender<ProgressUpdate>,
    ) -> Self {
        Self {
            sink,
            principal,
            progress,
            nodes: Mutex::new(HashMap::new()),
            indices: Mutex::new(HashMap::new()),
            written: Mutex::new(HashMap::new()),
            progress_at: Mutex::new(None),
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
        let known = self
            .indices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .copied();
        let index = match known {
            Some(index) => index,
            None => {
                let index = self.sink.alloc().await?;
                self.indices
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key.to_string(), index);
                index
            }
        };
        self.sink.write(index, node).await?;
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

    fn progress_due(&self) -> bool {
        let mut at = self.progress_at.lock().unwrap_or_else(|e| e.into_inner());
        let due = at.is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL);
        if due {
            *at = Some(Instant::now());
        }
        due
    }
}

#[async_trait]
impl ExecTranscriptWriter for WorkWriter {
    async fn apply(&self, mut message: ChatNode) {
        if message.principal.is_none() {
            message.principal =
                symbio_plugin_api::principal::Principal::try_from_adr(&self.principal);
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
            // 终态必发（完成 / 失败要被看见）；过程态按间隔合并，避免每个流式
            // 增量都触发一次跨插件写。
            if terminal || self.progress_due() {
                let _ = self.progress.send(ProgressUpdate { status, text });
            }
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

/// 群聊工作消息的落点：房间的扩展目录，经 VDFS 写（那是**别的插件**的目录，
/// 只有它能往里写，因此这里必须走路由而不是自己动文件系统）。
pub struct VdfsSink {
    router: Arc<dyn Plugin>,
    ctx: Arc<dyn PluginInvokeRequest>,
    dir: String,
    next: Mutex<usize>,
}

impl VdfsSink {
    pub async fn create(
        router: Arc<dyn Plugin>,
        ctx: Arc<dyn PluginInvokeRequest>,
        dir: String,
    ) -> Result<Self, String> {
        // 房间扩展目录归群聊插件：先建目录（key-only mkdir 动作），再按既有
        // 条目续号。`dir` 是含根名的绝对地址 ⇒ route 路径要带 `vdfs/` 前门前缀。
        action_call(
            &router,
            &format!("vdfs/{dir}"),
            symbio_plugin_api::vdfs_mkdir::ACTION_KEY,
            &ctx,
        )
        .await
        .map_err(|e| format!("vdfs/mkdir 调用失败：{e}"))?;
        let next = next_work_index(&router, &ctx, &dir).await?;
        Ok(Self {
            router,
            ctx,
            dir,
            next: Mutex::new(next),
        })
    }
}

#[async_trait]
impl NodeSink for VdfsSink {
    async fn alloc(&self) -> Result<usize, String> {
        let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
        *next += 1;
        Ok(*next)
    }

    async fn write(&self, index: usize, node: &ChatNode) -> Result<(), String> {
        let path = format!("{}/{index:08}.message", self.dir);
        let body = serde_json::to_string(node).map_err(|e| e.to_string())?;
        super::call_vdfs::<vdfs_write::Response>(
            &self.router,
            &self.ctx,
            &path,
            vdfs_write::Request {
                content: VdfsContent::text(body),
            },
        )
        .await?;
        Ok(())
    }
}

/// 一轮执行的全部输入（与「写到哪儿」分开：落点由 [`NodeSink`] 决定）。
pub struct RoundInput {
    /// 作用域标识：群聊 room_adr / 对话的智能体 id。用于幂等键与主体持有者。
    pub scope: String,
    pub agent_id: String,
    /// 授权主体地址（会话 metadata.principal_adr，缺省主智能体）。
    pub principal_adr: String,
    /// 聊天成员地址（会话地址），不等于授权 persona。
    pub member_adr: String,
    /// 本轮起点序号（判「这一轮对应哪条触发消息」）
    pub round_seq: u64,
    /// 系统提示（指令 + 历史上下文）
    pub prompt: String,
    /// 本轮要回应的用户文本（作为模型事实里的那条 user message）
    pub user_text: String,
    /// 起点节点：对话是用户那条消息，群聊是提示词快照。`None` = 不写起点。
    pub seed: Option<ChatNode>,
    /// 群聊轮的完整 room_adr（对话轮为 `None`）。轮内工具据此路由 chat action。
    pub room_adr: Option<String>,
    /// 运行期间插入本轮的后续消息（群聊用；对话轮为 `None`）。
    pub incoming: Option<Arc<dyn IncomingMessages>>,
}

pub async fn run_round(
    router: Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    input: RoundInput,
    sink: Arc<dyn NodeSink>,
    progress: mpsc::UnboundedSender<ProgressUpdate>,
) -> Result<String, String> {
    let RoundInput {
        scope,
        agent_id,
        principal_adr,
        member_adr,
        round_seq,
        prompt,
        user_text,
        seed,
        room_adr: chat_room_adr,
        incoming,
    } = input;
    let principal_adr = principal_adr.as_str();
    let member_adr = member_adr.as_str();
    let agent_adr = crate::identity::agent_adr(&agent_id);
    if symbio_plugin_api::principal::Principal::try_from_adr(principal_adr).is_none() {
        return Err(format!("群聊轮次的主体地址非法：{principal_adr}"));
    }
    if let Some(room_adr) = &chat_room_adr {
        ctx.set(CHAT_ROOM_ADR, room_adr.clone());
    }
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
    traverse.set(CAPABILITY_VISITOR, registry.clone());
    traverse.set(PORT_BINDINGS, bindings.clone());
    router
        .clone()
        .traverse(
            symbio_plugin_api::TRAVERSE_AVAILABLE_TOOLS.to_string(),
            traverse,
        )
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
    let end_turn_tools: std::collections::HashSet<String> = tools
        .iter()
        .filter(|tool| tool.declares(super::tool::END_TURN_AFTER_SUCCESS))
        .map(|tool| tool.name.clone())
        .collect();
    let holder = format!("agent:{scope}:{agent_id}:{round_seq}");
    let _authority = PortExecContext::bind_authority(&holder, principal_adr);
    let writer = Arc::new(WorkWriter::new(sink, member_adr.into(), progress.clone()));
    // 起点节点由调用方给：对话里它是「用户刚发的那条」，群聊里它是提示词快照。
    // 执行体不该自己造这条——它对「这一轮为什么跑」没有答案。
    if let Some(seed) = seed {
        writer.apply(seed).await;
    }
    let facts = Arc::new(Facts::default());
    facts.push(PortFact {
        id: format!("config-{round_seq}"),
        port: String::new(),
        kind: EVENT_AGENT_CONFIG.into(),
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
        payload: json!({ "text": user_text }),
    });
    let abort = ExecAbortSignal::new();
    let mut incoming_count = 0u32;
    let round_key = format!("{scope}:{round_seq}");
    let run = async {
        for step in 0..MAX_MODEL_ROUNDS {
            // 上一轮工作期间房间又来了消息：先插入上下文，再请求模型。
            if let Some(fact) = collect_incoming(&incoming, &round_key, &mut incoming_count).await {
                facts.push(fact);
            }
            let outcome = model
                .execute(
                    PortExecContext {
                        abort: abort.clone(),
                        idempotency_key: format!("agent:{scope}:{agent_id}:{round_seq}:{step}"),
                        sink: ExecEventSink::direct(writer.clone()),
                        emit: PortFactEmit::silent(),
                        ctx: Some(exec_ctx(
                            ctx,
                            &router,
                            principal_adr,
                            member_adr,
                            &agent_adr,
                        )),
                        subject: format!("{scope}:{round_seq}"),
                        principal: principal_adr.to_string(),
                        origin: None,
                        scratch_dir: None,
                        reader: Some(facts.clone()),
                        source: principal_adr.into(),
                    },
                    PortInput {
                        port: PORT_MODEL.into(),
                        payload: json!({ "root_id": format!("{scope}:{round_seq}:{step}"), "principal": principal_adr }),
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
                // 群聊里成功发言就是这一轮的对外动作：发送后立即收束，等下一条
                // 点名或回执再开一轮。否则模型会在同一轮里把“等待对方回复”
                // 理解成继续催办，真实模型上曾连续四次 @同一成员。
                let mut end_turn = false;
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
                                    // `tool_name` 是骨架标题的唯一取值口（前端
                                    // `toolNameOf`）；`style_tag` 只管样式。
                                    meta: Some(json!({ "style_tag": "tool", "tool_name": name })),
                                    content: Some(MessageContent::Text(format!(
                                        "@{name} {arguments}"
                                    ))),
                                    tool_call_id: Some(call_id.clone()),
                                    status: Some(NodeStatus::Completed),
                                    ..Default::default()
                                },
                                symbio_plugin_api::principal::Principal::new(
                                    symbio_plugin_api::principal::PrincipalKind::Agent,
                                    member_adr,
                                ),
                            ))
                            .await;
                    }
                    let tool_ctx = exec_ctx(ctx, &router, principal_adr, member_adr, &agent_adr);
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
                                principal: principal_adr.to_string(),
                                origin: None,
                                scratch_dir: None,
                                reader: Some(facts.clone()),
                                source: principal_adr.into(),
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
                                // 挂到请求骨架下（与会话转写同一结构）：工具返回是
                                // 「那次调用的一段」，不是对话里的独立发言。
                                parent_id: Some(format!("request-{call_id}")),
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
                    if success && end_turn_tools.contains(name) {
                        end_turn = true;
                    }
                }
                writer.flush().await?;
                if end_turn {
                    return Ok(String::new());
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
                        symbio_plugin_api::principal::Principal::new(
                            symbio_plugin_api::principal::PrincipalKind::Agent,
                            member_adr,
                        ),
                    ))
                    .await;
            }
            writer.flush().await?;
            // 回答生成期间房间又来了消息：把它插入本轮上下文继续处理，
            // 而不是等这一轮结束、再单独「唤醒」一次。
            if let Some(fact) = collect_incoming(&incoming, &round_key, &mut incoming_count).await {
                facts.push(fact);
                continue;
            }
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

#[cfg(test)]
mod turn_tests {
    use super::super::tool::END_TURN_AFTER_SUCCESS;
    use symbio_plugin_api::{CapabilityMeta, CapabilityRiskLevel};

    #[test]
    fn end_turn_boundary_is_carried_by_tool_metadata() {
        let meta = CapabilityMeta {
            name: "example_turn_end".into(),
            description: String::new(),
            input_schema: serde_json::json!({}),
            risk: Some(CapabilityRiskLevel::Low),
            behaviors: &[END_TURN_AFTER_SUCCESS],
            ..Default::default()
        };
        assert!(meta.declares(END_TURN_AFTER_SUCCESS));
        assert!(!CapabilityMeta::default().declares(END_TURN_AFTER_SUCCESS));
    }
}

/// 把运行期间到达的新消息变成一条 `message.added` 事实，追加到本轮上下文。
///
/// 用 `message.added` 而不是 `user.message`：前者只追加一条消息，不会重置模型端的
/// 请求轮次与「首幕」类上下文段；后者会被读成一次新的用户发言。
async fn collect_incoming(
    incoming: &Option<Arc<dyn IncomingMessages>>,
    round_key: &str,
    count: &mut u32,
) -> Option<PortFact> {
    let text = incoming.as_ref()?.next().await?;
    *count = count.saturating_add(1);
    let id = format!("incoming-{round_key}-{count}");
    let node = ChatNode {
        id: id.clone(),
        // 对模型而言这是一条「收到的消息」，按用户角色读入；发言者身份写在正文里。
        principal: Some(
            symbio_plugin_api::principal::Principal::new(
                symbio_plugin_api::principal::PrincipalKind::Person,
                round_key.to_string(),
            )
            .with_title("群聊"),
        ),
        msg_type: Some(NodeKind::Body),
        content: Some(MessageContent::Text(text)),
        status: Some(NodeStatus::Completed),
        ..Default::default()
    };
    Some(PortFact {
        id,
        port: String::new(),
        kind: EVENT_MESSAGE_ADDED.into(),
        payload: json!({ "messages": [serde_json::to_value(node).ok()?] }),
    })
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
    principal_adr: &str,
    member_adr: &str,
    agent_adr: &str,
) -> Arc<dyn PluginInvokeRequest> {
    let call = ctx.fork();
    call.set_parent(Some(Arc::downgrade(router)));
    // 授权主体与聊天成员是两个事实：前者来自会话 metadata，后者是会话地址。
    call.set(
        symbio_plugin_api::AGENT_PRINCIPAL,
        principal_adr.trim().to_string(),
    );
    call.set(CHAT_MEMBER_ADR, member_adr.to_string());
    symbio_providers::attach_agent_identity(call.as_ref(), agent_adr);
    call
}

/// 工作消息按创建顺序持久编号：新轮次从既有最大编号继续，不覆盖旧轮次。
async fn next_work_index(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    path: &str,
) -> Result<usize, String> {
    // 走的是**入口信封**（`vdfs.list` 在访问层回答 `vdfs_list::Response`），
    // 不是裸清单——地址是含根名的绝对地址，必然经过 vdfs 前门。
    let listed = super::call_vdfs::<symbio_plugin_api::vdfs_list::Response>(
        router,
        ctx,
        path,
        vdfs_list::Request::default(),
    )
    .await?;
    Ok(listed
        .items
        .iter()
        .filter_map(|item| item.node.name.strip_suffix(".message"))
        .filter_map(|index| index.parse::<usize>().ok())
        .max()
        .unwrap_or(0))
}

#[cfg(test)]
#[path = "round.test.rs"]
mod tests;
