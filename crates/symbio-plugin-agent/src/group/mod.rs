//! 群聊参与：每个 Agent（= 一份会话）都是可邀请到群聊的成员。
//!
//! 群聊插件只认「成员描述符」与 VDFS `send` 接口；本模块把 Agent 会话投影成
//! 成员，并把房间里的新消息**投递**给成员：空闲时作为本轮输入处理，正在处理时
//! 插入当前轮次。回复通过 `chat_send` 工具发出；发言者身份由运行时注入。

use super::plugin::{root_addr, AgentPlugin};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use symbio_platform::kernel::plugin::{IntoPayload, Plugin, PluginError, PluginInvokeRequest};
use symbio_platform::kernel::vdfs::{VdfsContent, VdfsItem};
use symbio_plugin_api::chat_node::{ChatNode, MessageContent, NodeKind, NodeStatus};
use symbio_plugin_api::vdfs_action;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::PLUGIN_ID_AGENT;
use symbio_plugin_api::{payload_as, vdfs_call, VDFS_KIND_DIR};
use tokio::sync::{mpsc, Mutex};

pub(crate) mod round;
pub(crate) mod tool;

const STATE_FILE: &str = "agent-state.json";

#[derive(Debug, Clone, Deserialize)]
pub struct RoomSnapshot {
    pub room: Room,
    pub members: Vec<Value>,
    pub messages: Vec<RoomMessage>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Room {
    pub title: String,
    #[serde(default)]
    pub last_seq: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RoomMessage {
    #[serde(default)]
    pub id: String,
    pub seq: u64,
    pub principal: Principal,
    pub text: String,
    #[serde(default)]
    pub quote: Option<String>,
    #[serde(default)]
    pub mentions: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Principal {
    pub id: String,
    pub title: String,
}

/// 一个可参与群聊的 Agent：会话即成员，定义从会话元数据读。
#[derive(Debug, Clone)]
pub(crate) struct GroupAgent {
    pub id: String,
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub enabled: bool,
    pub auto_reply: bool,
}

impl GroupAgent {
    fn from_summary(summary: &super::types::AgentSummary) -> Self {
        let meta = &summary.metadata;
        let default = crate::group::default_instructions();
        Self {
            id: summary.id.clone(),
            name: summary.title.clone(),
            description: meta
                .get("description")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .map(str::to_string)
                .or_else(|| summary.summary.clone())
                .unwrap_or_default(),
            instructions: meta
                .get("instructions")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .map(str::to_string)
                .unwrap_or(default),
            enabled: meta.get("enabled").and_then(Value::as_bool).unwrap_or(true),
            auto_reply: meta
                .get("auto_reply")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        }
    }
}

pub(crate) fn default_instructions() -> String {
    "你是与用户协作的智能体。请结合历史回答用户最新的消息；在群聊中需要发言时调用 chat_send \
     工具，可以多次发言，也可以在有价值时主动发言。"
        .to_string()
}

pub(crate) fn principal_id(id: &str) -> String {
    format!("agents/{id}")
}

#[derive(Debug, Default)]
struct RoomAgentState {
    /// 已经处理到的消息序号。
    watermark: u64,
    /// 该成员在这个房间里是否正有一轮在处理。
    running: bool,
}

/// 正在跑的群聊轮次的收件口。
///
/// 房间是共享环境，成员工作期间别人仍会发言。这里只做**增量读取**：游标之后、
/// 且不是自己发的消息会插入当前轮次的上下文；不是「等空闲再唤醒一次」。
struct GroupInbox {
    router: Arc<dyn Plugin>,
    ctx: Arc<dyn PluginInvokeRequest>,
    root: String,
    room_id: String,
    self_id: String,
    cursor: Mutex<u64>,
}

impl GroupInbox {
    fn new(
        router: Arc<dyn Plugin>,
        ctx: Arc<dyn PluginInvokeRequest>,
        root: String,
        room_id: String,
        self_id: String,
        cursor: u64,
    ) -> Self {
        Self {
            router,
            ctx,
            root,
            room_id,
            self_id,
            cursor: Mutex::new(cursor),
        }
    }

    /// 已经处理到的消息序号。
    async fn cursor(&self) -> u64 {
        *self.cursor.lock().await
    }
}

#[async_trait]
impl round::IncomingMessages for GroupInbox {
    async fn next(&self) -> Option<String> {
        let snapshot = read_room(&self.router, &self.ctx, &self.root, &self.room_id)
            .await
            .ok()?;
        let latest = snapshot
            .messages
            .last()
            .map(|message| message.seq)
            .unwrap_or(snapshot.room.last_seq);
        let mut cursor = self.cursor.lock().await;
        let fresh: Vec<&RoomMessage> = snapshot
            .messages
            .iter()
            .filter(|message| message.seq > *cursor && message.principal.id != self.self_id)
            .collect();
        *cursor = (*cursor).max(latest);
        if fresh.is_empty() {
            return None;
        }
        Some(format_incoming(&fresh, &self.self_id))
    }
}

/// 把运行期间到达的消息写成模型能直接读的一段上下文。
fn format_incoming(messages: &[&RoomMessage], self_id: &str) -> String {
    let mut lines = vec![format!(
        "你在处理这一轮时，群聊里又来了 {} 条新消息：",
        messages.len()
    )];
    for message in messages {
        let text: String = message.text.chars().take(4000).collect();
        let mut marks = Vec::new();
        if let Some(quote) = &message.quote {
            marks.push(format!("引用 {quote}"));
        }
        if message.mentions.iter().any(|id| id == self_id) {
            marks.push("点名了你".into());
        } else if !message.mentions.is_empty() {
            marks.push(format!("@ {}", message.mentions.join("、")));
        }
        let marks = if marks.is_empty() {
            String::new()
        } else {
            format!("（{}）", marks.join("；"))
        };
        lines.push(format!(
            "[{}] {}（{}）{}：{}",
            message.id, message.principal.title, message.principal.id, marks, text
        ));
    }
    lines.push(
        "这些消息紧接在你当前的工作之后；需要回应就继续调用 chat_send，不需要就结束本轮。".into(),
    );
    lines.join("\n")
}

/// 群聊运行的进程内状态：水位、在跑的任务、已删除房间的墓碑。
#[derive(Default)]
pub(crate) struct GroupRuntime {
    states: Mutex<HashMap<(String, String), RoomAgentState>>,
    tasks: Mutex<HashMap<(String, String), tokio::task::JoinHandle<()>>>,
    deleted: Mutex<HashSet<String>>,
    lifecycle: Mutex<()>,
}

/// 本插件在群聊里的成员清单（`participants/list`）。
///
/// 每个顶层 Agent 会话都是一名可邀请成员；子 Agent 不直接出现在群聊成员表里，
/// 它们由父 Agent 通过 `agent_run` 委托。
pub(crate) async fn participants(
    plugin: &AgentPlugin,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> Result<Vec<Value>, PluginError> {
    let router = plugin.group_router()?;
    let root = root_addr(&router, ctx).await?;
    let store = plugin.convergence.get_store().await?;
    let agents = store.list_agents_window(None, None).await?;
    let mut out = Vec::new();
    for summary in agents
        .into_iter()
        .filter(|s| !crate::types::is_packed(&s.metadata))
    {
        let agent = GroupAgent::from_summary(&summary);
        if !agent.enabled {
            continue;
        }
        out.push(json!({
            "principal": {
                "id": principal_id(&agent.id),
                "title": agent.name,
            },
            "source_plugin": PLUGIN_ID_AGENT,
            "description": agent.description,
            "detail_ref": format!("{root}/{PLUGIN_ID_AGENT}/{}", agent.id),
            "membership": {
                "auto_join": false,
                "required": false,
                "removable": true,
            }
        }));
    }
    Ok(out)
}

/// 经父容器发起一次 vdfs 动作调用并把回包折成契约类型（群聊侧的统一调用形）。
///
/// 房间、水位与进度文件都在**别的插件的目录**里，本插件没有直写权——跨插件
/// 只走 route（与轮次 / 工具同一条路）。`addr` 是树内相对地址（[`root_addr`]
/// 给出根，再拼房间路径），`payload` 是动作契约。
///
/// 根地址是**绝对地址**（含根名），父容器不认识它——统一信封要求 route 路径为
/// `vdfs/<资源地址>`，由 vdfs 访问层按根名分流到虚拟层。
pub(crate) async fn call_vdfs<T>(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    addr: &str,
    payload: impl IntoPayload,
) -> Result<T, String>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Clone + Send + Sync + 'static,
{
    let resp = vdfs_call(router, &format!("vdfs/{addr}"), payload, ctx)
        .await
        .map_err(|e| format!("vdfs {addr} 调用失败：{e}"))?;
    payload_as::<T>(resp).map_err(|e| format!("vdfs {addr} 响应解析失败：{e}"))
}

/// 读取一个 vdfs 节点的文本（read 动作；读不到 / 解析失败折成字符串由调用方兜底）。
pub(crate) async fn vdfs_read_text(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    addr: &str,
) -> Result<String, String> {
    call_vdfs::<VdfsContent>(router, ctx, addr, symbio_plugin_api::vdfs_read::ACTION_KEY)
        .await
        .map(|content| content.text.unwrap_or_default())
}

impl AgentPlugin {
    pub(crate) fn group_router(&self) -> Result<Arc<dyn Plugin>, PluginError> {
        self.get_parent()
            .ok_or_else(|| PluginError::InternalError("缺少父容器路由".into()))
    }
    /// 房间有新消息：按成员水位与被 @ 情况为每个 Agent 排一轮。
    pub(crate) fn schedule_group(
        self: &Arc<Self>,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_id: &str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let plugin = self.clone();
        let ctx = ctx.clone();
        let room_id = room_id.to_string();
        Box::pin(async move {
            if let Err(error) = plugin.schedule_group_inner(&ctx, &room_id).await {
                symbio_plugin_api::plugin_warn!("agent", "调度群聊 {room_id} 失败：{error}");
            }
        })
    }

    /// 房间里有新消息时把消息**送给**每位成员。
    ///
    /// 这里没有「唤醒」：群消息就是对成员的一次投递。成员空闲就把这些消息作为
    /// 本轮输入开始处理；已经在处理时由轮次自己的收件口插入，不打断当前工作。
    async fn schedule_group_inner(
        self: &Arc<Self>,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_id: &str,
    ) -> Result<(), String> {
        if self.group.deleted.lock().await.contains(room_id) {
            return Ok(());
        }
        let router = self.group_router().map_err(|error| error.to_string())?;
        let root = root_addr(&router, ctx).await.map_err(|e| e.to_string())?;
        let snapshot = read_room(&router, ctx, &root, room_id).await?;
        let latest = snapshot
            .messages
            .last()
            .map(|message| message.seq)
            .unwrap_or(snapshot.room.last_seq);
        let store = self
            .convergence
            .get_store()
            .await
            .map_err(|error| error.to_string())?;
        let agents = store
            .list_agents_window(None, None)
            .await
            .map_err(|error| error.to_string())?;
        let mut starts = Vec::new();
        let mut live = HashSet::new();
        for summary in agents
            .into_iter()
            .filter(|s| !crate::types::is_packed(&s.metadata))
        {
            let agent = GroupAgent::from_summary(&summary);
            if !agent.enabled {
                continue;
            }
            let principal_id = principal_id(&agent.id);
            if !snapshot.members.iter().any(|member| {
                member
                    .get("principal")
                    .and_then(|value| value.get("id"))
                    .and_then(Value::as_str)
                    == Some(principal_id.as_str())
            }) {
                continue;
            }
            live.insert(principal_id.clone());
            let persisted = self
                .read_watermark(&router, ctx, &root, room_id, &principal_id)
                .await;
            let key = (room_id.to_string(), principal_id.clone());
            let mut states = self.group.states.lock().await;
            let state = states.entry(key.clone()).or_insert(RoomAgentState {
                watermark: persisted,
                running: false,
            });
            state.watermark = state.watermark.max(persisted);
            let unseen_from = state.watermark;
            let unseen: Vec<&RoomMessage> = snapshot
                .messages
                .iter()
                .filter(|message| message.seq > unseen_from && message.principal.id != principal_id)
                .collect();
            // 点名会越过「自动处理」开关：被点名的消息总是要处理。
            let mentioned = unseen
                .iter()
                .any(|message| message.mentions.contains(&principal_id));
            if unseen.is_empty() || state.running || (!agent.auto_reply && !mentioned) {
                continue;
            }
            state.running = true;
            starts.push((key, agent, snapshot.clone(), unseen_from));
        }
        // 被 @ 但已经没有在线会话的智能体成员（会话被删除 / 打包 / 进程重启后未恢复）：
        // 消息永远送不到，用户得不到任何反馈。这里为该成员写一条一次性可见说明。
        for member in &snapshot.members {
            let Some(id) = member
                .get("principal")
                .and_then(|value| value.get("id"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            if !id.starts_with("agents/") || live.contains(id) {
                continue;
            }
            let persisted = self.read_watermark(&router, ctx, &root, room_id, id).await;
            let key = (room_id.to_string(), id.to_string());
            let mentioned = {
                let mut states = self.group.states.lock().await;
                let state = states.entry(key).or_insert(RoomAgentState {
                    watermark: persisted,
                    running: false,
                });
                state.watermark = state.watermark.max(persisted);
                let mentioned = snapshot.messages.iter().any(|message| {
                    message.seq > state.watermark
                        && message.principal.id != id
                        && message
                            .mentions
                            .iter()
                            .any(|mention| mention.as_str() == id)
                });
                if mentioned {
                    state.watermark = state.watermark.max(latest);
                }
                mentioned
            };
            if !mentioned {
                continue;
            }
            let detail = work_path(&root, room_id, id);
            self.report_progress(
                ctx,
                room_id,
                id,
                "error",
                "该成员当前不可用（会话已失效），请在群聊成员中重新添加",
                &detail,
            )
            .await;
        }
        for (key, agent, snapshot, unseen_from) in starts {
            let _guard = self.group.lifecycle.lock().await;
            if self.group.deleted.lock().await.contains(room_id) {
                if let Some(state) = self.group.states.lock().await.get_mut(&key) {
                    state.running = false;
                }
                continue;
            }
            self.group
                .tasks
                .lock()
                .await
                .retain(|_, task| !task.is_finished());
            let plugin = self.clone();
            let ctx = ctx.clone();
            let room_id = room_id.to_string();
            let task_key = key.clone();
            let task = tokio::spawn(async move {
                plugin
                    .run_group_agent(task_key, ctx, room_id, agent, snapshot, unseen_from)
                    .await;
            });
            self.group.tasks.lock().await.insert(key, task);
        }
        Ok(())
    }

    async fn run_group_agent(
        self: Arc<Self>,
        key: (String, String),
        ctx: Arc<dyn PluginInvokeRequest>,
        room_id: String,
        agent: GroupAgent,
        snapshot: RoomSnapshot,
        unseen_from: u64,
    ) {
        let round_seq = snapshot
            .messages
            .last()
            .map(|message| message.seq)
            .unwrap_or(snapshot.room.last_seq);
        let result = self
            .run_group_agent_inner(&ctx, &room_id, &agent, &snapshot, unseen_from)
            .await;
        if let Err(error) = &result {
            symbio_plugin_api::plugin_warn!(
                "agent",
                "群聊 {room_id} 中的 {} 失败：{error}",
                agent.id
            );
        }
        // 运行期间插入过的新消息会把水位推到更后面；水位只记「已经处理到哪」。
        let final_seq = match &result {
            Ok(seq) => *seq,
            Err(_) => round_seq,
        };
        let mut succeeded = result.is_ok();
        if succeeded {
            if let Ok(router) = self.group_router() {
                match root_addr(&router, &ctx).await {
                    Ok(root) => {
                        if let Err(error) = self
                            .write_watermark(
                                &router,
                                &ctx,
                                &root,
                                &room_id,
                                &principal_id(&agent.id),
                                final_seq,
                            )
                            .await
                        {
                            symbio_plugin_api::plugin_warn!("agent", "写入群聊水位失败：{error}");
                            succeeded = false;
                        }
                    }
                    Err(error) => {
                        symbio_plugin_api::plugin_warn!("agent", "写入群聊水位失败：{error}");
                        succeeded = false;
                    }
                }
            } else {
                succeeded = false;
            }
        }
        {
            let mut states = self.group.states.lock().await;
            if let Some(state) = states.get_mut(&key) {
                state.running = false;
                if succeeded {
                    state.watermark = state.watermark.max(final_seq);
                }
            }
        }
        // 收尾前可能又有消息到：只把「还没送进这一轮」的消息再送一次。
        // 失败则不自动重跑，等下一条群消息触发新的一轮。
        if succeeded {
            self.schedule_group(&ctx, &room_id).await;
        }
    }

    async fn run_group_agent_inner(
        self: &Arc<Self>,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_id: &str,
        agent: &GroupAgent,
        snapshot: &RoomSnapshot,
        unseen_from: u64,
    ) -> Result<u64, String> {
        let router = self.group_router().map_err(|e| e.to_string())?;
        let root = root_addr(&router, ctx).await.map_err(|e| e.to_string())?;
        let principal_id = principal_id(&agent.id);
        let detail_ref = work_path(&root, room_id, &principal_id);
        self.report_progress(
            ctx,
            room_id,
            &principal_id,
            "working",
            "正在读取群聊",
            &detail_ref,
        )
        .await;
        let prompt = build_prompt(agent, room_id, snapshot, unseen_from);
        let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
        let round_seq = snapshot
            .messages
            .last()
            .map(|message| message.seq)
            .unwrap_or(snapshot.room.last_seq);
        // 房间是共享环境：这一轮跑着的时候别人还会发言。收件口只做增量，
        // 插入的新消息会推进游标，轮末据此写水位、把没插入的消息再投递一次。
        let inbox = Arc::new(GroupInbox::new(
            router.clone(),
            ctx.clone(),
            root.clone(),
            room_id.to_string(),
            principal_id.clone(),
            round_seq,
        ));
        let sink = Arc::new(
            round::VdfsSink::create(router.clone(), ctx.clone(), detail_ref.clone()).await?,
        );
        // 群消息当作用户输入交给模型：系统提示只放房间背景，本轮收到的消息
        // 进入 user 事实，模型会把它当作「发给我的消息」来处理。
        let delivery = build_delivery(agent, room_id, snapshot, unseen_from);
        let seed = ChatNode {
            id: format!("prompt-{round_seq}"),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text(format!("{prompt}\n\n{delivery}"))),
            status: Some(NodeStatus::Completed),
            ..Default::default()
        };
        let input = round::RoundInput {
            scope: room_id.to_string(),
            agent_id: agent.id.clone(),
            principal: principal_id.clone(),
            round_seq,
            prompt,
            user_text: delivery,
            seed: Some(seed),
            room_id: Some(room_id.to_string()),
            incoming: Some(inbox.clone()),
        };
        let round = round::run_round(router.clone(), ctx, input, sink, progress_tx);
        // 进展上报**必须**与轮次落在不同任务上。
        //
        // 轮次的展示帧要经 VDFS 写进房间，而群聊插件的写入口全程持着一把全局
        // `mutation` 锁（写目录 / 写进度共享它）。若在同一个任务里用 `select!`
        // 同时等「轮次完成」和「进度上报」，就会出现：轮次在持锁的 `await` 上让出，
        // 同一个任务的进度分支去抢同一把锁——自己等自己，永不唤醒。表现是模型流
        // 已停止但节点不落库、UI 永久「正在处理」，且群聊的所有写操作一起冻住。
        // 拆成两个任务后，锁只会在持有者交出控制权后被另一方拿到。
        let drain = {
            let plugin = self.clone();
            let ctx = ctx.clone();
            let room_id = room_id.to_string();
            let principal_id = principal_id.clone();
            let detail_ref = detail_ref.clone();
            tokio::spawn(async move {
                while let Some(update) = progress_rx.recv().await {
                    let text = if update.status == "failed" || update.status == "aborted" {
                        update.text.clone()
                    } else {
                        "正在处理".to_string()
                    };
                    plugin
                        .report_progress(
                            &ctx,
                            &room_id,
                            &principal_id,
                            &update.status,
                            &text,
                            &detail_ref,
                        )
                        .await;
                }
            })
        };
        let outcome = round.await;
        // 轮次结束即关闭进度通道；等队列排空，保证「已回复 / 失败」写在最后。
        if let Err(error) = drain.await {
            symbio_plugin_api::plugin_warn!("agent", "群聊进度上报任务异常结束：{error}");
        }
        match outcome {
            Ok(_) => {
                let replied = room_last_seq(&router, ctx, &root, room_id)
                    .await
                    .is_some_and(|seq| seq > snapshot.room.last_seq);
                let text = if replied { "已回复" } else { "本轮结束" };
                self.report_progress(ctx, room_id, &principal_id, "idle", text, &detail_ref)
                    .await;
            }
            Err(error) => {
                self.report_progress(ctx, room_id, &principal_id, "error", &error, &detail_ref)
                    .await;
                return Err(error);
            }
        }
        Ok(inbox.cursor().await)
    }

    async fn report_progress(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_id: &str,
        principal_id: &str,
        status: &str,
        text: &str,
        detail_ref: &str,
    ) {
        let Ok(router) = self.group_router() else {
            return;
        };
        let Ok(root) = root_addr(&router, ctx).await else {
            return;
        };
        if let Err(error) = call_vdfs::<vdfs_action::Response>(
            &router,
            ctx,
            &format!("{root}/chat/{room_id}"),
            vdfs_action::Request {
                action: "progress".to_string(),
                payload: Some(json!({
                    "principal_id": principal_id,
                    "status": status,
                    "text": text.chars().take(4000).collect::<String>(),
                    "detail_ref": detail_ref
                })),
            },
        )
        .await
        {
            symbio_plugin_api::plugin_warn!("agent", "更新成员进展失败：{error}");
        }
    }

    async fn read_watermark(
        &self,
        router: &Arc<dyn Plugin>,
        ctx: &Arc<dyn PluginInvokeRequest>,
        root: &str,
        room_id: &str,
        principal_id: &str,
    ) -> u64 {
        let path = state_path(root, room_id, principal_id);
        match vdfs_read_text(router, ctx, &path).await {
            Ok(text) => serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|value| value.get("last_seq").and_then(Value::as_u64))
                .unwrap_or_default(),
            Err(_) => 0,
        }
    }

    async fn write_watermark(
        &self,
        router: &Arc<dyn Plugin>,
        ctx: &Arc<dyn PluginInvokeRequest>,
        root: &str,
        room_id: &str,
        principal_id: &str,
        last_seq: u64,
    ) -> Result<(), String> {
        let path = state_path(root, room_id, principal_id);
        call_vdfs::<vdfs_write::Response>(
            router,
            ctx,
            &path,
            vdfs_write::Request {
                content: VdfsContent::text(json!({ "last_seq": last_seq }).to_string()),
            },
        )
        .await
        .map(|_| ())
    }

    pub(crate) async fn cancel_group_room(&self, room_id: &str) -> usize {
        let tasks = {
            let _guard = self.group.lifecycle.lock().await;
            self.group.deleted.lock().await.insert(room_id.to_string());
            let mut tasks = self.group.tasks.lock().await;
            let keys = tasks
                .keys()
                .filter(|(room, _)| room == room_id)
                .cloned()
                .collect::<Vec<_>>();
            keys.into_iter()
                .filter_map(|key| tasks.remove(&key))
                .collect::<Vec<_>>()
        };
        let count = tasks.len();
        for task in tasks {
            task.abort();
            match task.await {
                Ok(()) => {}
                Err(error) if error.is_cancelled() => {}
                Err(error) => symbio_plugin_api::plugin_warn!(
                    "agent",
                    "等待群聊 {room_id} 任务退出失败：{error}"
                ),
            }
        }
        count
    }

    pub(crate) async fn delete_group_room_work(&self, room_id: &str) {
        self.cancel_group_room(room_id).await;
        self.group
            .states
            .lock()
            .await
            .retain(|(room, _), _| room != room_id);
    }

    /// 装配后的恢复：把已有房间里还没接上的成员重新排一轮。
    pub(crate) async fn recover_group_rooms(self: &Arc<Self>, ctx: &Arc<dyn PluginInvokeRequest>) {
        let Ok(router) = self.group_router() else {
            return;
        };
        let Ok(root) = root_addr(&router, ctx).await else {
            return;
        };
        let Ok(items) = call_vdfs::<Vec<VdfsItem>>(
            &router,
            ctx,
            &format!("{root}/chat"),
            vdfs_list::Request::default(),
        )
        .await
        else {
            return;
        };
        for item in items {
            if item.node.kind != VDFS_KIND_DIR {
                continue;
            }
            let room_id = item.node.name;
            let plugin = self.clone();
            let ctx = ctx.clone();
            tokio::spawn(async move {
                plugin.schedule_group(&ctx, &room_id).await;
            });
        }
    }
}

fn state_path(root: &str, room_id: &str, principal_id: &str) -> String {
    let key = member_key(principal_id);
    format!("{root}/chat/{room_id}/participant_data/{key}/{STATE_FILE}")
}

fn member_key(value: &str) -> String {
    value.bytes().map(|byte| format!("{byte:02x}")).collect()
}

fn work_path(root: &str, room_id: &str, principal_id: &str) -> String {
    format!(
        "{root}/chat/{room_id}/participant_data/{}/work.stream",
        member_key(principal_id)
    )
}

/// 群聊背景：成员、规则和更早的历史，放在系统提示里。
fn build_prompt(
    agent: &GroupAgent,
    room_id: &str,
    snapshot: &RoomSnapshot,
    unseen_from: u64,
) -> String {
    let self_id = principal_id(&agent.id);
    let mut history = Vec::new();
    let mut history_bytes = 0usize;
    for message in snapshot.messages.iter().rev() {
        if message.seq > unseen_from && message.principal.id != self_id {
            continue;
        }
        let line = message_line(message, &self_id);
        history_bytes += line.len();
        if history_bytes > 16 * 1024 && !history.is_empty() {
            break;
        }
        history.push(line);
    }
    history.reverse();
    let mut roster = Vec::new();
    for member in &snapshot.members {
        let Some(principal) = member.get("principal") else {
            continue;
        };
        let Some(id) = principal.get("id").and_then(Value::as_str) else {
            continue;
        };
        let title = principal.get("title").and_then(Value::as_str).unwrap_or(id);
        let tag = if id == self_id {
            "，你"
        } else if id.starts_with("agents/") {
            "，智能体"
        } else {
            ""
        };
        // 成员简介是「这个成员能做什么」的唯一来源：缺了它，多智能体房间里
        // 只能凭名字猜谁适合接手，协作退化成所有人重复回答同一条消息。
        let description = member
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| format!("：{}", value.chars().take(200).collect::<String>()))
            .unwrap_or_default();
        roster.push(format!("- {id}（{title}{tag}{description}）"));
    }
    let roster = if roster.is_empty() {
        "（成员列表为空）".to_string()
    } else {
        roster.join("\n")
    };
    let history = if history.is_empty() {
        "（无）".to_string()
    } else {
        history.join("\n")
    };
    format!(
        "{instructions}\n\n\
         你正在参与群聊「{title}」（房间 id：{room_id}）。\
         群消息会作为用户消息发给你；需要回复时调用 chat_send 工具发送到这个群聊。\n\
         本房间共有 {members} 位成员：\n{roster}\n\n\
         判断是否要发言：只有你和对方两人时，对方的发言通常就是直接对你说的；\
         多人房间里，没有点名你的消息可能是在对别人说话，按需要决定是否发言。\
         多个智能体在场时先看消息点名了谁：点名了别的智能体就让它接，不要替它回答；
\
         需要别人协助时用 mentions 点名（被点名的一方会收到这条消息），任务完成后简短说明结果；
\
         同一个智能体可能同时参与多个群聊：每个群聊的消息分成独立轮次送达，
\
         本轮的历史与回复只属于本房间，不要把其它房间的上下文混进来。\n\n\
         更早的历史（本次收到的消息不在这里）：\n{history}",
        instructions = agent.instructions,
        title = snapshot.room.title,
        members = snapshot.members.len(),
        roster = roster,
        history = history
    )
}

/// 把「群聊发给成员的消息」写成这一轮的用户输入。
///
/// 群消息对成员就是一次投递：消息来自哪个群、内容是什么、要回复就调用哪个工具。
/// 这里不解释「为什么开始这一轮」——投递就是原因。
fn build_delivery(
    agent: &GroupAgent,
    room_id: &str,
    snapshot: &RoomSnapshot,
    unseen_from: u64,
) -> String {
    let self_id = principal_id(&agent.id);
    let mut delivered = Vec::new();
    let mut delivered_bytes = 0usize;
    for message in snapshot.messages.iter().rev() {
        if message.seq <= unseen_from || message.principal.id == self_id {
            continue;
        }
        let line = message_line(message, &self_id);
        delivered_bytes += line.len();
        if delivered_bytes > 32 * 1024 && !delivered.is_empty() {
            break;
        }
        delivered.push(line);
    }
    delivered.reverse();
    let delivered = if delivered.is_empty() {
        "（本次没有新消息）".to_string()
    } else {
        delivered.join("\n")
    };
    format!(
        "你收到群聊「{title}」（房间 id：{room_id}）发给你的消息：\n{delivered}\n\n\
         请处理这些消息。需要回复时，调用 chat_send 工具发送到这个群聊：可以一次发送多条，\
         也可以用 quote 引用某条消息（用消息行方括号里的 id），用 mentions 点名成员（用括号里的主体 id）。
\
         如果你同时还在其它群聊，那些房间的消息会各自单独送达，不在本条里；本轮回复只发到本房间。\
         不需要回复就直接结束本轮——不要输出 [NO_REPLY] 之类的占位符，也不要复述工具调用过程。",
        title = snapshot.room.title,
        room_id = room_id,
        delivered = delivered
    )
}

fn message_line(message: &RoomMessage, self_id: &str) -> String {
    let text: String = message.text.chars().take(4000).collect();
    let mut marks = Vec::new();
    if let Some(quote) = &message.quote {
        marks.push(format!("引用 {quote}"));
    }
    if message.mentions.iter().any(|id| id == self_id) {
        marks.push("点名了你".into());
    } else if !message.mentions.is_empty() {
        marks.push(format!("@ {}", message.mentions.join("、")));
    }
    let marks = if marks.is_empty() {
        String::new()
    } else {
        format!("（{}）", marks.join("；"))
    };
    format!(
        "[{}] {}（{}）{}：{}",
        message.id, message.principal.title, message.principal.id, marks, text
    )
}

async fn read_room(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    root: &str,
    room_id: &str,
) -> Result<RoomSnapshot, String> {
    let text = vdfs_read_text(router, ctx, &format!("{root}/chat/{room_id}/room.json"))
        .await
        .map_err(|e| format!("读取群聊快照失败：{e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("解析群聊快照失败：{e}"))
}

async fn room_last_seq(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    root: &str,
    room_id: &str,
) -> Option<u64> {
    read_room(router, ctx, root, room_id)
        .await
        .ok()
        .map(|snapshot| snapshot.room.last_seq)
}

#[cfg(test)]
#[path = "mod.test.rs"]
mod tests;
