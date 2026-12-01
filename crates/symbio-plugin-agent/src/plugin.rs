use crate::model::*;
use crate::round::{NodeSink, RoundInput};
use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use symbio_plugin_api::chat_node::{ChatNode, MessageContent, NodeKind, NodeRole, NodeStatus};
use symbio_plugin_api::routes::{
    ROUTE_VDFS_ACTION, ROUTE_VDFS_LIST, ROUTE_VDFS_READ, ROUTE_VDFS_ROOT, ROUTE_VDFS_WRITE,
};
use symbio_plugin_api::{
    plugin_dir_from_ctx, vdfs_host_ctx, vdfs_notify_change, vdfs_unwatch_changes,
    vdfs_watch_changes, CapabilityRow, DetailAction, DetailDefinition, DetailField, DetailOption,
    DetailSection, Plugin, PluginDir, PluginError, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginInvokeResponse, PluginMeta, PluginPayload, VdfsAccess, VdfsActionResult, VdfsContent,
    VdfsContext, VdfsError, VdfsItem, VdfsNewType, VdfsNode, VdfsProvider, VdfsRequest,
    VdfsResponse, VdfsResult, VdfsWriteResponse, OPTION_VISITOR, PATH, TRAVERSE_AVAILABLE_OPTIONS,
};
use tokio::sync::{mpsc, Mutex};

const PLUGIN_ID: &str = "agent";
use crate::store::AGENT_FILE;
const STATE_FILE: &str = "agent-state.json";
const MAX_ROUND_ATTEMPTS: u8 = 3;
/// 智能体条目的**呈现扩展名**：工作区（对话）渲染器。
///
/// 与群聊房间（`room`）是同一类东西——消息流 + 输入面，只是成员固定为
/// 「我 + 这个智能体」。把它做成交互形态而不是配置表单，是因为「点开一个智能体」
/// 的默认动作是**跟它说话**，而不是先看一张表单再去别处找入口。
pub const EXT_AGENT: &str = "agent";
/// 对话目录（`<id>/conversation`）——只读暴露给 VDFS，供界面读图片与调试。
const CONVERSATION_DIR: &str = crate::store::CONVERSATION_DIR;
/// 动作：发一条消息给这个智能体（对话自己的写操作，与群聊 `send` 同名同义）
const ACTION_SEND: &str = "send";
/// 动作：打开配置页（把「点开智能体 = 对话」与「改它的配置」分成两件事）
const ACTION_CONFIGURE: &str = "configure";
/// 本机这一侧的主体 id（与群聊 / 工作流的 `user` 同一口径）
const SELF_ID: &str = "user";
/// 对话一次性交给界面的节点上限：面板不需要整段历史，而载荷会随对话线性增长
const CONVERSATION_WINDOW: usize = 200;
/// 一条消息的正文上限（与智能体指令同量级：再长也塞不进提示词）
const MAX_MESSAGE_CHARS: usize = 32_000;
/// 一条消息能带几张图（与前端输入区的上限一致）
const MAX_IMAGES: usize = 9;
/// 机器人（与插件挂载点同一张图）：条目也用它，左栏与列表不会各画一个样。
const ICON_AGENT: &str = r#"<rect x="2" y="7" width="20" height="14" rx="2.5"/><path d="M12 7V3.5"/><circle cx="12" cy="2.5" r="1.25"/><path d="M8.5 12.5h.01M12 12.5h.01M15.5 12.5h.01"/><path d="M8.5 17h7"/>"#;

#[derive(Debug, Default)]
struct RoomAgentState {
    last_seq: u64,
    observed_seq: u64,
    running_seq: u64,
    running: bool,
    dirty: bool,
    failures: u8,
}

pub struct AgentPlugin {
    store: Arc<crate::store::Store>,
    router: Option<Weak<dyn Plugin>>,
    states: Mutex<HashMap<(String, String), RoomAgentState>>,
    tasks: Mutex<HashMap<(String, String), tokio::task::JoinHandle<()>>>,
    /// 正在跑对话的智能体（每个智能体同时只有一轮在跑：两轮并跑会交错写同一条流，
    /// 顺序就成了「谁先落盘」而不是「谁先问」）。`Arc` 是因为跑者也要读它，
    /// 而 `dispatch(&self)` 只借到 `&self`。
    conversations: Arc<Mutex<HashSet<String>>>,
    deleted: Mutex<HashSet<String>>,
    lifecycle: Mutex<()>,
}

impl AgentPlugin {
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        let dir = plugin_dir_from_ctx(&*ctx, PLUGIN_ID);
        let plugin = Arc::new(Self::new(dir, ctx.parent()));
        let recovery = plugin.clone();
        let recovery_ctx = ctx.clone();
        tokio::spawn(async move { recovery.recover(&recovery_ctx).await });
        plugin as Arc<dyn Plugin>
    }

    pub fn new(dir: PluginDir, router: Option<Weak<dyn Plugin>>) -> Self {
        let store = Arc::new(crate::store::Store::new(dir.dir()));
        if let Err(error) = store.ensure_default_sync() {
            symbio_plugin_api::plugin_warn!("agent", "初始化默认智能体失败：{error}");
        }
        Self {
            store,
            router,
            states: Mutex::new(HashMap::new()),
            tasks: Mutex::new(HashMap::new()),
            conversations: Arc::new(Mutex::new(HashSet::new())),
            deleted: Mutex::new(HashSet::new()),
            lifecycle: Mutex::new(()),
        }
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new("agent", "智能体")
            .with_description("协同智能体定义、参与方发现与群聊回复")
            .with_version("0.1.0")
            // 机器人：与「子智能体」（会话派生的分身，用户头像）刻意不同形。
            .with_icon(ICON_AGENT)
            .with_root_access(VdfsAccess::LIST_WRITE_TRAVERSE)
    }

    fn router(&self) -> Result<Arc<dyn Plugin>, String> {
        self.router
            .as_ref()
            .and_then(Weak::upgrade)
            .ok_or_else(|| "缺少父容器路由".into())
    }

    async fn recover(self: &Arc<Self>, ctx: &Arc<dyn PluginInvokeRequest>) {
        let Ok(router) = self.router() else { return };
        let Ok(root) = root_addr(&router, ctx).await else {
            return;
        };
        let Ok(response) = route_json(
            &router,
            ctx,
            ROUTE_VDFS_LIST,
            "agent-recover",
            json!({ "path": format!("{root}/chat") }),
        )
        .await
        else {
            return;
        };
        let Some(items) = response.get("items").and_then(Value::as_array) else {
            return;
        };
        for item in items {
            if item.get("kind").and_then(Value::as_str) != Some("dir") {
                continue;
            }
            let Some(room_id) = item.get("name").and_then(Value::as_str) else {
                continue;
            };
            self.schedule(ctx, room_id, false).await;
        }
    }

    async fn participants(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> Result<Vec<Participant>, PluginError> {
        let router = self.router().map_err(PluginError::InternalError)?;
        let root = root_addr(&router, ctx).await?;
        let mut participants = Vec::new();
        for agent in self
            .store
            .list()
            .await
            .map_err(PluginError::InternalError)?
        {
            if !agent.enabled {
                continue;
            }
            participants.push(Participant {
                principal: Principal {
                    id: principal_id(&agent.id),
                    title: agent.name,
                    avatar_ref: None,
                },
                source_plugin: PLUGIN_ID.into(),
                description: agent.description,
                detail_ref: format!("{root}/{PLUGIN_ID}/{}/{AGENT_FILE}", agent.id),
                membership: Membership {
                    auto_join: false,
                    required: false,
                    removable: true,
                },
            });
        }
        Ok(participants)
    }

    fn schedule(
        self: &Arc<Self>,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_id: &str,
        dirty_only: bool,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let plugin = self.clone();
        let ctx = ctx.clone();
        let room_id = room_id.to_string();
        Box::pin(async move {
            if let Err(error) = plugin.schedule_inner(&ctx, &room_id, dirty_only).await {
                symbio_plugin_api::plugin_warn!("agent", "调度群聊 {room_id} 失败：{error}");
            }
        })
    }

    async fn schedule_inner(
        self: &Arc<Self>,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_id: &str,
        dirty_only: bool,
    ) -> Result<(), String> {
        if self.deleted.lock().await.contains(room_id) {
            return Ok(());
        }
        let router = self.router()?;
        let root = root_addr(&router, ctx).await.map_err(|e| e.to_string())?;
        let content = route_json(
            &router,
            ctx,
            ROUTE_VDFS_READ,
            room_id,
            json!({ "path": format!("{root}/chat/{room_id}/room.json") }),
        )
        .await?;
        let text = content
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| "群聊快照缺少 text 字段".to_string())?;
        let snapshot: RoomSnapshot =
            serde_json::from_str(text).map_err(|e| format!("解析群聊快照失败：{e}"))?;
        let latest = snapshot
            .messages
            .last()
            .map(|message| message.seq)
            .unwrap_or(snapshot.room.last_seq);
        let agents = self.store.list().await?;
        let mut starts = Vec::new();
        for agent in agents {
            if !agent.enabled || !agent.auto_reply {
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
            let persisted = self
                .read_watermark(&router, ctx, &root, room_id, &principal_id)
                .await;
            let key = (room_id.to_string(), principal_id.clone());
            let mut states = self.states.lock().await;
            let state = states.entry(key.clone()).or_insert(RoomAgentState {
                last_seq: persisted,
                observed_seq: persisted,
                ..Default::default()
            });
            let unseen = snapshot.messages.iter().any(|message| {
                message.seq > state.observed_seq && message.principal.id != principal_id
            });
            state.observed_seq = state.observed_seq.max(latest);
            let start = if dirty_only {
                if state.dirty {
                    state.dirty = false;
                    if state.running {
                        state.dirty = true;
                        false
                    } else {
                        state.running = true;
                        state.running_seq = latest;
                        true
                    }
                } else {
                    false
                }
            } else if unseen {
                if state.running {
                    state.dirty = true;
                    false
                } else {
                    state.running = true;
                    state.running_seq = latest;
                    state.failures = 0;
                    true
                }
            } else {
                false
            };
            drop(states);
            if start {
                starts.push((key, agent, snapshot.clone()));
            }
        }
        for (key, agent, snapshot) in starts {
            let _guard = self.lifecycle.lock().await;
            if self.deleted.lock().await.contains(room_id) {
                if let Some(state) = self.states.lock().await.get_mut(&key) {
                    state.running = false;
                }
                continue;
            }
            self.tasks
                .lock()
                .await
                .retain(|_, task| !task.is_finished());
            let plugin = self.clone();
            let ctx = ctx.clone();
            let room_id = room_id.to_string();
            let task_key = key.clone();
            let task = tokio::spawn(async move {
                plugin
                    .run_agent(task_key, ctx, room_id, agent, snapshot)
                    .await;
            });
            self.tasks.lock().await.insert(key, task);
        }
        Ok(())
    }

    async fn run_agent(
        self: Arc<Self>,
        key: (String, String),
        ctx: Arc<dyn PluginInvokeRequest>,
        room_id: String,
        agent: AgentDefinition,
        snapshot: RoomSnapshot,
    ) {
        let round_seq = snapshot
            .messages
            .last()
            .map(|message| message.seq)
            .unwrap_or(snapshot.room.last_seq);
        let result = self
            .run_agent_inner(&ctx, &room_id, &agent, &snapshot)
            .await;
        if let Err(error) = &result {
            symbio_plugin_api::plugin_warn!(
                "agent",
                "群聊 {room_id} 中的 {} 失败：{error}",
                agent.id
            );
        }
        let mut succeeded = result.is_ok();
        if succeeded {
            if let Ok(router) = self.router() {
                match root_addr(&router, &ctx).await {
                    Ok(root) => {
                        if let Err(error) = self
                            .write_watermark(
                                &router,
                                &ctx,
                                &root,
                                &room_id,
                                &principal_id(&agent.id),
                                round_seq,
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
        self.complete_round(&key, succeeded, round_seq).await;
        self.schedule(&ctx, &room_id, true).await;
    }

    async fn complete_round(&self, key: &(String, String), succeeded: bool, round_seq: u64) {
        let mut states = self.states.lock().await;
        if let Some(state) = states.get_mut(key) {
            state.running = false;
            if succeeded {
                state.last_seq = state.last_seq.max(round_seq);
                state.failures = 0;
            } else {
                state.failures = state.failures.saturating_add(1);
                state.dirty = state.failures < MAX_ROUND_ATTEMPTS;
            }
        }
    }

    async fn run_agent_inner(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_id: &str,
        agent: &AgentDefinition,
        snapshot: &RoomSnapshot,
    ) -> Result<(), String> {
        let router = self.router()?;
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
        let prompt = build_prompt(agent, snapshot);
        let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
        let round_seq = snapshot
            .messages
            .last()
            .map(|message| message.seq)
            .unwrap_or(snapshot.room.last_seq);
        let sink = Arc::new(
            crate::round::VdfsSink::create(router.clone(), ctx.clone(), detail_ref.clone()).await?,
        );
        // 群聊的起点节点是提示词快照：房间里看到的是「智能体这一轮拿到了什么上下文」，
        // 而不是被它挤进聊天的某个用户消息。
        let seed = ChatNode {
            id: format!("prompt-{round_seq}"),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text(prompt.clone())),
            status: Some(NodeStatus::Completed),
            ..Default::default()
        };
        let input = crate::round::RoundInput {
            scope: room_id.to_string(),
            agent_id: agent.id.clone(),
            principal: principal_id.clone(),
            round_seq,
            prompt,
            user_text: "请根据以上群聊上下文完成本轮工作。".into(),
            seed: Some(seed),
        };
        let round = crate::round::run_round(router.clone(), ctx, input, sink, progress_tx);
        tokio::pin!(round);
        let outcome = loop {
            tokio::select! {
                result = &mut round => break result,
                Some(update) = progress_rx.recv() => {
                    self.report_progress(ctx, room_id, &principal_id, &update.status, &update.text, &detail_ref).await;
                }
            }
        };
        match outcome {
            Ok(text) if text.trim().is_empty() || text.trim() == "[NO_REPLY]" => {
                self.report_progress(ctx, room_id, &principal_id, "idle", "无需回复", &detail_ref)
                    .await;
            }
            Ok(text) => {
                route_json(
                    &router,
                    ctx,
                    ROUTE_VDFS_ACTION,
                    &detail_ref,
                    json!({
                        "path": format!("{root}/chat/{room_id}"),
                        "action": "send",
                        "payload": { "text": text, "principal_id": principal_id }
                    }),
                )
                .await?;
                self.report_progress(ctx, room_id, &principal_id, "idle", "已回复", &detail_ref)
                    .await;
            }
            Err(error) => {
                self.report_progress(ctx, room_id, &principal_id, "error", &error, &detail_ref)
                    .await;
                return Err(error);
            }
        }
        Ok(())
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
        let router = match self.router() {
            Ok(router) => router,
            Err(error) => {
                symbio_plugin_api::plugin_warn!("agent", "更新成员进展失败：{error}");
                return;
            }
        };
        let root = match root_addr(&router, ctx).await {
            Ok(root) => root,
            Err(error) => {
                symbio_plugin_api::plugin_warn!("agent", "更新成员进展失败：{error}");
                return;
            }
        };
        if let Err(error) = route_json(
            &router,
            ctx,
            ROUTE_VDFS_ACTION,
            "agent-progress",
            json!({
                "path": format!("{root}/chat/{room_id}"),
                "action": "progress",
                "payload": {
                    "principal_id": principal_id,
                    "status": status,
                    "text": text.chars().take(4000).collect::<String>(),
                    "detail_ref": detail_ref
                }
            }),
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
        match route_json(
            router,
            ctx,
            ROUTE_VDFS_READ,
            "agent-state",
            json!({ "path": path }),
        )
        .await
        {
            Ok(value) => value
                .get("text")
                .and_then(Value::as_str)
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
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
        route_json(
            router,
            ctx,
            ROUTE_VDFS_WRITE,
            "agent-state",
            json!({
                "path": path,
                "text": json!({ "last_seq": last_seq }).to_string()
            }),
        )
        .await?;
        Ok(())
    }

    async fn cancel_room(&self, room_id: &str) -> usize {
        let tasks = {
            let _guard = self.lifecycle.lock().await;
            self.deleted.lock().await.insert(room_id.to_string());
            let mut tasks = self.tasks.lock().await;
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

    async fn delete_room_work(&self, room_id: &str) {
        self.cancel_room(room_id).await;
        self.states
            .lock()
            .await
            .retain(|(room, _), _| room != room_id);
    }

    // ==================== 对话：一个智能体一份 ====================
    //
    // 与群聊的关系：**同一份执行体**（`round::run_round`），不同的落点与触发。
    // 群聊是「有人在一个多人房间里说话」，对话是「我跟这个智能体说了一句话」——
    // 后者的历史只有一条线，因此不存在「谁该回复」的判断，也不需要水位。

    /// 记一条用户消息并触发回应。
    async fn send_message(
        &self,
        ctx: &VdfsContext,
        agent: &AgentDefinition,
        request: SendRequest,
    ) -> VdfsResult<u64> {
        if !agent.enabled {
            return Err(forbidden("智能体已停用，启用后才能对话"));
        }
        let text = request.text.trim().to_string();
        if text.is_empty() && request.images.is_empty() {
            return Err(VdfsError::invalid("消息不能为空"));
        }
        if text.chars().count() > MAX_MESSAGE_CHARS {
            return Err(VdfsError::invalid(format!(
                "消息不能超过 {MAX_MESSAGE_CHARS} 个字符"
            )));
        }
        if request.images.len() > MAX_IMAGES {
            return Err(VdfsError::invalid(format!(
                "一条消息最多带 {MAX_IMAGES} 张图片"
            )));
        }
        // 先占号再落盘：序号是消息的身份（节点文件名），占号与写文件之间不允许
        // 插入第二条消息——否则两条消息会落到同一个文件名上，后写的把先写的盖掉。
        let index = self
            .store
            .reserve_index(&agent.id)
            .await
            .map_err(VdfsError::internal)?;
        let mut images = Vec::new();
        for (ordinal, upload) in request.images.iter().enumerate() {
            images.push(
                self.store
                    .write_attachment(&agent.id, index, ordinal, upload)
                    .await
                    .map_err(VdfsError::invalid)?,
            );
        }
        let mut node = ChatNode {
            id: format!("user-{index}"),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text(text)),
            status: Some(NodeStatus::Completed),
            principal: Some(symbio_plugin_api::principal::Principal::from_legacy(
                SELF_ID,
            )),
            ..Default::default()
        };
        if !images.is_empty() {
            node.meta = Some(json!({ "images": images }));
        }
        self.store
            .put_node(&agent.id, index, &node)
            .await
            .map_err(VdfsError::internal)?;
        // 待办序号：`answered` 不动，`pending` 指向这条——「还有没有要回应的输入」
        // 因此是一次数值比较，不必去扫对话里的节点。
        self.store
            .update_state(&agent.id, |state| {
                state.pending = state.pending.max(index);
                state.status = symbio_plugin_api::VDFS_STATUS_WORKING.to_string();
                state.activity = "正在响应".to_string();
            })
            .await
            .map_err(VdfsError::internal)?;
        vdfs_notify_change(PLUGIN_ID, &agent.id);
        let host = vdfs_host_ctx(ctx)
            .map_err(|error| VdfsError::internal(format!("缺少宿主上下文：{error}")))?;
        self.spawn_conversation(host, agent.id.clone());
        Ok(index)
    }

    /// 起一个对话跑者（每个智能体同时只有一个在跑）。
    fn spawn_conversation(&self, ctx: Arc<dyn PluginInvokeRequest>, agent_id: String) {
        let runner = ConversationRunner {
            store: self.store.clone(),
            router: self.router.clone(),
            running: self.conversations.clone(),
        };
        tokio::spawn(async move { runner.run(ctx, agent_id).await });
    }

    async fn list(&self, path: &str) -> VdfsResult<Vec<VdfsItem>> {
        if path.is_empty() {
            // 条目**只描述自己**：标题 / 最新动态 / 运行态 / 条数。参与方候选不在这里
            // 发现——列一次清单换来一次跨插件扇出，而收益只是填一份表单。
            let mut items = Vec::new();
            for agent in self.store.list().await.map_err(VdfsError::internal)? {
                let state = self.store.read_state(&agent.id).await;
                items.push(VdfsItem::new(agent_node(&agent, &state)));
            }
            return Ok(items);
        }
        let mut segments = path.trim_end_matches('/').split('/');
        let id = segments.next().unwrap_or_default();
        let rest: Vec<&str> = segments.collect();
        let agent = self.find(id).await?;
        match rest.as_slice() {
            [] => Ok(vec![VdfsItem::new(
                VdfsNode::file(AGENT_FILE, &agent.name, VdfsAccess::READ_WRITE).with_ext("form"),
            )]),
            [CONVERSATION_DIR] => self.list_conversation(id).await,
            _ => Err(VdfsError::not_found(format!("路径不存在：{path}"))),
        }
    }

    /// 对话目录：消息节点 + 附件目录（**只读**——对话由智能体自己写）。
    async fn list_conversation(&self, id: &str) -> VdfsResult<Vec<VdfsItem>> {
        let mut items: Vec<VdfsItem> = self
            .store
            .read_indexed_nodes(id, 0)
            .await
            .map_err(VdfsError::internal)?
            .iter()
            .map(|(index, node)| {
                let mut item = VdfsNode::file(
                    format!("{index:08}.message"),
                    node_title(node),
                    VdfsAccess::READ,
                )
                .with_ext("message");
                item.status = String::new();
                item.description = node
                    .content
                    .as_ref()
                    .map(|content| content.to_text().chars().take(120).collect());
                item
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(VdfsItem::new)
            .collect();
        items.push(VdfsItem::new(
            VdfsNode::dir(
                crate::store::ATTACHMENTS_DIR,
                "附件",
                VdfsAccess::dir(true, false),
            )
            .with_ext("dir"),
        ));
        Ok(items)
    }

    async fn stat(&self, path: &str) -> VdfsResult<VdfsNode> {
        if path.is_empty() {
            let mut node =
                VdfsNode::dir("", "智能体", VdfsAccess::LIST_WRITE_TRAVERSE).with_ext(PLUGIN_ID);
            node.new_type = Some(Box::new(
                // 类型名就是这类东西的名字（工作台自己拼「新建 X」/「新建第一个 X」）；
                // 写成「新建智能体」会渲染成「新建 新建智能体」。
                //
                // 落成后默认打开**对话**（`node_ext` 缺省 = `ext`）：新建智能体时先问
                // 名字与指令（草稿页），建好就应该是能直接说话的地方——再让用户去
                // 别处找入口，等于把「刚建好」这件事变成一次导航。
                VdfsNewType::new(EXT_AGENT, "智能体")
                    .with_description("新建智能体——填好基本信息与参与行为后保存，即可与它对话")
                    .with_icon(ICON_AGENT)
                    .with_schema(serde_json::to_value(agent_definition()).unwrap_or(Value::Null)),
            ));
            return Ok(node);
        }
        let mut segments = path.split('/');
        let id = segments.next().unwrap_or_default();
        let rest: Vec<&str> = segments.collect();
        let agent = self.find(id).await?;
        match rest.as_slice() {
            [] => {
                let state = self.store.read_state(id).await;
                Ok(agent_node(&agent, &state))
            }
            [AGENT_FILE] => {
                let mut node = VdfsNode::file(AGENT_FILE, &agent.name, VdfsAccess::READ_WRITE)
                    .with_ext("form");
                node.schema = serde_json::to_value(agent_definition()).ok();
                Ok(node)
            }
            [CONVERSATION_DIR] => {
                Ok(
                    VdfsNode::dir(CONVERSATION_DIR, "对话", VdfsAccess::dir(true, false))
                        .with_ext("dir"),
                )
            }
            [CONVERSATION_DIR, tail @ ..] if !tail.is_empty() => {
                let rel = tail.join("/");
                match tokio::fs::metadata(
                    self.store.agent_dir(id).join(CONVERSATION_DIR).join(&rel),
                )
                .await
                {
                    Ok(meta) if meta.is_file() => {
                        let name = tail.last().copied().unwrap_or_default();
                        let ext = if name.ends_with(".message") {
                            "message"
                        } else {
                            "binary"
                        };
                        Ok(VdfsNode::file(name, name, VdfsAccess::READ).with_ext(ext))
                    }
                    _ => Err(VdfsError::not_found(format!("路径不存在：{path}"))),
                }
            }
            _ => Err(VdfsError::not_found(format!("路径不存在：{path}"))),
        }
    }

    async fn read(&self, path: &str) -> VdfsResult<VdfsContent> {
        if path == "agents.json" {
            let value = json!(self.store.list().await.map_err(VdfsError::internal)?);
            return Ok(VdfsContent::text(
                serde_json::to_string_pretty(&value)
                    .map_err(|e| VdfsError::internal(e.to_string()))?,
            )
            .with_mime("application/json"));
        }
        let mut segments = path.trim_matches('/').split('/');
        let id = segments.next().unwrap_or_default();
        let rest: Vec<&str> = segments.collect();
        let agent = self.find(id).await?;
        match rest.as_slice() {
            // 条目地址 → 整份工作区载荷（智能体 + 对话 + 运行态）
            [] => {
                let state = self.store.read_state(id).await;
                let nodes = self
                    .store
                    .read_nodes(id, CONVERSATION_WINDOW)
                    .await
                    .map_err(VdfsError::internal)?;
                let workspace = AgentWorkspace {
                    agent: AgentProfile::from(&agent),
                    self_id: SELF_ID.to_string(),
                    messages: nodes
                        .iter()
                        .map(serde_json::to_value)
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|e| VdfsError::internal(e.to_string()))?,
                    status: conversation_status(&agent, &state).to_string(),
                    activity: state.activity.clone(),
                    updated_at: state.updated_at,
                };
                let text = serde_json::to_string(&workspace)
                    .map_err(|e| VdfsError::internal(e.to_string()))?;
                Ok(VdfsContent::text(text).with_mime("application/json"))
            }
            // 配置页读的是定义正文（表单渲染器的取值来源）
            [AGENT_FILE] => Ok(VdfsContent::text(
                serde_json::to_string_pretty(&agent)
                    .map_err(|e| VdfsError::internal(e.to_string()))?,
            )
            .with_mime("application/json")),
            // 对话内的文件：`.message` 是节点 JSON，其余按二进制回 base64
            [CONVERSATION_DIR, tail @ ..] if !tail.is_empty() => {
                let path = self
                    .store
                    .agent_dir(id)
                    .join(CONVERSATION_DIR)
                    .join(tail.join("/"));
                let bytes = tokio::fs::read(&path)
                    .await
                    .map_err(|e| VdfsError::not_found(format!("读取对话文件失败：{e}")))?;
                if tail.last().is_some_and(|name| name.ends_with(".message")) {
                    return Ok(VdfsContent::text(
                        String::from_utf8_lossy(&bytes).into_owned(),
                    ));
                }
                Ok(VdfsContent::binary(
                    BASE64.encode(&bytes),
                    bytes.len() as u64,
                ))
            }
            _ => Err(VdfsError::not_found(format!("路径不存在：{path}"))),
        }
    }

    async fn write(&self, path: &str, content: &VdfsContent) -> VdfsResult<VdfsWriteResponse> {
        // 单段路径只能指向**已存在**的智能体目录（改名 / 改配置）。新建一律走
        // 根地址，否则任意单段名都会被当成一个 id 落成目录（`agents.json` 就是
        // 一个例子）。
        if !path.is_empty() && !path.contains('/') && !self.store.agent_dir(path).is_dir() {
            return Err(forbidden("智能体不存在；新建请使用当前目录的新建入口"));
        }
        // 对话目录对外只读：能写它的人就能伪造「智能体说过的话」。
        if path.split('/').nth(1) == Some(CONVERSATION_DIR) {
            return Err(forbidden("对话由智能体自己维护，不能直接写"));
        }
        let mut agent: AgentDefinition =
            serde_json::from_slice(content.text.as_deref().unwrap_or_default().as_bytes())
                .map_err(|e| VdfsError::invalid(format!("智能体定义格式错误：{e}")))?;
        let id = if path.contains('/') {
            path.strip_suffix(&format!("/{AGENT_FILE}"))
                .ok_or_else(|| forbidden("只能写智能体定义"))?
                .to_string()
        } else if path.trim().is_empty() {
            // 新建草稿写的是挂载点目录自身：使用方没给名字（通用表单不提交 id），
            // id 由 provider 生成——与 model / mcp / skill 的新建形态一致。
            new_agent_id(&agent.name)
        } else {
            path.to_string()
        };
        agent.id = id.clone();
        let created = self
            .store
            .upsert(&agent)
            .await
            .map_err(VdfsError::invalid)?;
        vdfs_notify_change(PLUGIN_ID, &id);
        Ok(VdfsWriteResponse {
            // 回执里只有**匿名写**才给名字：地址里已经带了名字的（`<id>/agent.json`
            // 或 `<id>`）由调用方自己知道，再回一遍只会让人以为名字变了。
            name: path.trim().is_empty().then_some(agent.id),
            created,
        })
    }

    /// 智能体条目的动作。
    ///
    /// **只有两个**：说话（`send`）与打开配置页（`configure`）。前者是这一页自己的
    /// 数据操作（与群聊面板发消息同一分工），后者的执行侧是「打开一个地址」——
    /// 由后端在 `effects` 里回答，前端因此不认识「配置」这个词，也不需要知道
    /// 配置页在哪儿。
    async fn action(
        &self,
        ctx: &VdfsContext,
        path: &str,
        action: &str,
        payload: Option<&Value>,
    ) -> VdfsResult<VdfsActionResult> {
        let id = path.trim_matches('/');
        if id.is_empty() || id.contains('/') {
            return Err(VdfsError::not_found(format!("未知智能体动作：{action}")));
        }
        let agent = self.find(id).await?;
        let data = match action {
            ACTION_SEND => {
                let request: SendRequest =
                    serde_json::from_value(payload.cloned().unwrap_or_else(|| json!({})))
                        .map_err(|e| VdfsError::invalid(format!("发送消息参数错误：{e}")))?;
                let seq = self.send_message(ctx, &agent, request).await?;
                json!({ "seq": seq })
            }
            ACTION_CONFIGURE => {
                let host = vdfs_host_ctx(ctx)
                    .map_err(|e| VdfsError::internal(format!("缺少宿主上下文：{e}")))?;
                let router = self.router().map_err(VdfsError::internal)?;
                let root = root_addr(&router, &host)
                    .await
                    .map_err(|e| VdfsError::internal(e.to_string()))?;
                json!({
                    "effects": [{
                        "kind": "open",
                        "address": format!("{root}/{PLUGIN_ID}/{id}/{AGENT_FILE}")
                    }]
                })
            }
            _ => return Err(VdfsError::not_found(format!("未知智能体动作：{action}"))),
        };
        Ok(VdfsActionResult {
            action: action.to_string(),
            ok: true,
            message: "操作成功".to_string(),
            data: Some(data),
        })
    }

    async fn find(&self, id: &str) -> VdfsResult<AgentDefinition> {
        self.store
            .list()
            .await
            .map_err(VdfsError::internal)?
            .into_iter()
            .find(|agent| agent.id == id)
            .ok_or_else(|| VdfsError::not_found("智能体不存在"))
    }
}

/// 对话的执行者。
///
/// 单独一个类型而不是 `AgentPlugin` 的方法，是因为**触发点在 VDFS 分发里**
/// （`dispatch(&self)` 只借到 `&self`，拿不到 `Arc<Self>` 也就 spawn 不了）。
/// 它只持有「跑一轮需要的东西」：存储、父路由、正在跑的集合——把 `AgentPlugin`
/// 的其余状态（房间调度、删除标记）挡在外面，跑者就不可能顺手改到别人的账。
struct ConversationRunner {
    store: Arc<crate::store::Store>,
    router: Option<Weak<dyn Plugin>>,
    running: Arc<Mutex<HashSet<String>>>,
}

impl ConversationRunner {
    fn router(&self) -> Result<Arc<dyn Plugin>, String> {
        self.router
            .as_ref()
            .and_then(Weak::upgrade)
            .ok_or_else(|| "缺少父容器路由".into())
    }

    /// 把这个智能体的待办跑完。
    ///
    /// 循环而不是「一问一答」：用户可以在上一轮还没结束时再发一条，那条消息的
    /// `send` 只会落地并起跑者（此时已有跑者，直接返回）。跑者在每轮结束后重看
    /// 一次待办，因此排队的消息**紧接着**被处理，而不是等到下一次交互。
    async fn run(self, ctx: Arc<dyn PluginInvokeRequest>, agent_id: String) {
        if !self.claim(&agent_id).await {
            return;
        }
        // 外层是「收尾竞态」的兜底，内层是「把这个智能体的待办跑完」。不写成
        // 末尾再 spawn 一个自己：那样递归的返回类型是自己，编译器判不出 `Send`。
        loop {
            loop {
                match self.answer_once(&ctx, &agent_id).await {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(error) => {
                        symbio_plugin_api::plugin_warn!("agent", "对话 {agent_id} 失败：{error}");
                        break;
                    }
                }
            }
            self.running.lock().await.remove(&agent_id);
            // 摘标记与「又来一条」可能擦肩而过：那条消息的 `send` 看到跑者还在，
            // 直接返回，于是没人接着跑。这里重新判一次待办并**抢回**标记——
            // 抢不到说明已经有新跑者接手了。
            if self.pending_index(&agent_id).await == 0 || !self.claim(&agent_id).await {
                return;
            }
        }
    }

    /// 抢这个智能体的执行权（同一时刻只有一个跑者）
    async fn claim(&self, agent_id: &str) -> bool {
        self.running.lock().await.insert(agent_id.to_string())
    }

    /// 待回应的序号（0 = 没有）。`pending` 与 `answered` 都单调：一条消息只回应
    /// 一次，重复回应会让同一条输入在对话里出现两轮。
    async fn pending_index(&self, agent_id: &str) -> u64 {
        let state = self.store.read_state(agent_id).await;
        if state.pending > state.answered {
            state.pending
        } else {
            0
        }
    }

    async fn answer_once(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        agent_id: &str,
    ) -> Result<bool, String> {
        let pending = self.pending_index(agent_id).await;
        if pending == 0 {
            return Ok(false);
        }
        let agent = match self
            .store
            .list()
            .await?
            .into_iter()
            .find(|agent| agent.id == agent_id)
        {
            Some(agent) if agent.enabled => agent,
            // 停用 / 删除：把待办结掉，否则会一直重试一个不该跑的目标
            _ => {
                self.store
                    .update_state(agent_id, |state| {
                        state.status = symbio_plugin_api::VDFS_STATUS_ACTIVE.to_string();
                        state.activity = "已停用".to_string();
                        state.answered = state.pending;
                    })
                    .await?;
                return Ok(false);
            }
        };
        let nodes = self.store.read_nodes(agent_id, 0).await?;
        let user_text = nodes
            .iter()
            .rev()
            .find(|node| node.node_role() == Some(NodeRole::User))
            .and_then(|node| node.content.as_ref().map(|content| content.to_text()))
            .unwrap_or_default();
        let prompt = build_conversation_prompt(&agent, &nodes);
        let router = self.router()?;
        let sink = Arc::new(LocalSink {
            store: self.store.clone(),
            agent_id: agent_id.to_string(),
        });
        let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
        let round = crate::round::run_round(
            router,
            ctx,
            RoundInput {
                scope: format!("conversation:{agent_id}"),
                agent_id: agent_id.to_string(),
                principal: principal_id(&agent.id),
                round_seq: pending,
                prompt,
                user_text,
                // 用户那条消息已经落盘（`send_message` 写的），执行体只负责它的回答
                seed: None,
            },
            sink,
            progress_tx,
        );
        tokio::pin!(round);
        let outcome = loop {
            tokio::select! {
                result = &mut round => break result,
                Some(update) = progress_rx.recv() => {
                    self.record_activity(agent_id, &update.status, &update.text).await;
                }
            }
        };
        match outcome {
            Ok(_) => {
                self.store
                    .update_state(agent_id, |state| {
                        state.status = symbio_plugin_api::VDFS_STATUS_ACTIVE.to_string();
                        state.activity = "已回复".to_string();
                        // 只推进到**这一轮回应的那条**：`pending` 可能已经被新消息推高，
                        // 直接对齐会把它当成本轮已答，那条消息就永远没人回了。
                        state.answered = state.answered.max(pending);
                        state.turns += 1;
                        state.updated_at = crate::store::now_ms();
                    })
                    .await?;
            }
            Err(error) => {
                self.store
                    .update_state(agent_id, |state| {
                        state.status = symbio_plugin_api::VDFS_STATUS_FAILED.to_string();
                        state.activity = error.chars().take(200).collect();
                        // 失败不推进 `answered`：这条输入仍然待办，但**不自动重放**——
                        // 重试由用户决定（再发一次 / 修好配置后重发），自动重放只会
                        // 让一次配错的模型连续烧三轮。
                        state.pending = state.answered;
                    })
                    .await?;
                let index = self.store.reserve_index(agent_id).await?;
                let notice = ChatNode {
                    id: format!("error-{index}"),
                    msg_type: Some(NodeKind::Notice),
                    content: Some(MessageContent::Text(format!("本轮没有完成：{error}"))),
                    status: Some(NodeStatus::Failed),
                    principal: Some(symbio_plugin_api::principal::Principal::from_legacy(
                        SELF_ID,
                    )),
                    ..Default::default()
                };
                self.store.put_node(agent_id, index, &notice).await?;
            }
        }
        vdfs_notify_change(PLUGIN_ID, agent_id);
        // 跑过一轮：外层再判一次待办（用户可能在这轮期间又发了一条）
        Ok(true)
    }

    /// 把执行进展写进状态（列表卡片的「最新动态」就是这一格）。
    async fn record_activity(&self, agent_id: &str, status: &str, text: &str) {
        let text: String = text.chars().take(200).collect();
        if let Err(error) = self
            .store
            .update_state(agent_id, |state| {
                state.activity = text;
                // 进展的状态词与节点词表同一套：`failed` 之外一律算在跑
                state.status = if status == symbio_plugin_api::VDFS_STATUS_FAILED {
                    symbio_plugin_api::VDFS_STATUS_FAILED
                } else {
                    symbio_plugin_api::VDFS_STATUS_WORKING
                }
                .to_string();
            })
            .await
        {
            symbio_plugin_api::plugin_warn!("agent", "记录对话进展失败：{error}");
        }
        vdfs_notify_change(PLUGIN_ID, agent_id);
    }
}

#[async_trait]
impl VdfsProvider for AgentPlugin {
    async fn dispatch(
        &self,
        ctx: &VdfsContext,
        path: &str,
        req: VdfsRequest,
    ) -> VdfsResult<VdfsResponse> {
        let path = path.trim_matches('/');
        match req {
            VdfsRequest::List { .. } => Ok(VdfsResponse::List(self.list(path).await?)),
            VdfsRequest::Stat => Ok(VdfsResponse::Stat(self.stat(path).await?)),
            VdfsRequest::Read => Ok(VdfsResponse::Read(self.read(path).await?)),
            VdfsRequest::Write { content } => {
                Ok(VdfsResponse::Write(self.write(path, &content).await?))
            }
            VdfsRequest::Delete { .. } => {
                if path.is_empty() || path.contains('/') {
                    return Err(forbidden("只能删除完整智能体条目"));
                }
                self.store.delete(path).await.map_err(VdfsError::invalid)?;
                // 对话与状态随条目一起删：没有主人的对话目录没有入口，删掉即无痕
                self.store
                    .delete_conversation(path)
                    .await
                    .map_err(VdfsError::internal)?;
                self.conversations.lock().await.remove(path);
                vdfs_notify_change(PLUGIN_ID, path);
                Ok(VdfsResponse::Unit)
            }
            VdfsRequest::Mkdir => Err(forbidden("智能体目录由系统管理")),
            VdfsRequest::Action { action, payload } => Ok(VdfsResponse::Action(
                self.action(ctx, path, &action, payload.as_ref()).await?,
            )),
            VdfsRequest::Watch { sink } => {
                vdfs_watch_changes(PLUGIN_ID, path, sink).await?;
                Ok(VdfsResponse::Unit)
            }
            VdfsRequest::Unwatch => {
                vdfs_unwatch_changes(PLUGIN_ID, path).await?;
                Ok(VdfsResponse::Unit)
            }
        }
    }
}

#[async_trait]
impl Plugin for AgentPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    fn get_vfs_provider(self: Arc<Self>) -> Option<Arc<dyn VdfsProvider>> {
        Some(self)
    }

    async fn route(
        self: Arc<Self>,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let path = ctx.get(PATH).unwrap_or_default();
        let path = path.strip_prefix('/').unwrap_or(&path);
        match path {
            // 列出可参与群聊的成员。
            "participants/list" => Ok(PluginPayload::new(&self.participants(&ctx).await?)),
            // 控制：按新消息调度本房间的智能体。
            "notify" => {
                let notification: Notification = ctx.payload()?;
                let plugin = self.clone();
                let ctx = ctx.clone();
                let room_id = notification.room_id;
                tokio::spawn(async move { plugin.schedule(&ctx, &room_id, false).await });
                Ok(PluginPayload::new(&json!({ "ok": true })))
            }
            // 控制：房间删除后停止其任务；工作流由 chat 随扩展目录一并删除。
            "room_deleted" => {
                let notification: Notification = ctx.payload()?;
                let plugin = self.clone();
                let room_id = notification.room_id;
                tokio::spawn(async move { plugin.delete_room_work(&room_id).await });
                Ok(PluginPayload::new(&json!({ "ok": true })))
            }
            _ => Err(PluginError::NotFound("[agent] 未知路由".into())),
        }
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        if ctx.get(PATH).unwrap_or_default() == TRAVERSE_AVAILABLE_OPTIONS {
            if let Some(visitor) = ctx.get(OPTION_VISITOR) {
                let agents = self.store.list().await.unwrap_or_else(|error| {
                    symbio_plugin_api::plugin_warn!("agent", "贡献会话选项时读智能体失聵：{error}");
                    Vec::new()
                });
                visitor
                    .put(CapabilityRow::option(
                        ORDER_AGENT,
                        agent_option_field(&agents),
                    ))
                    .await;
            }
        }
        Ok(PluginPayload::new(&Vec::<Value>::new()))
    }
}

/// 会话选项「智能体」的展示顺序号段（见 `session::options` 模块文档的号段约定）。
const ORDER_AGENT: i32 = 20;

/// 会话选项「智能体」的字段声明。
///
/// **只有一个来源**：候选就是 agent 插件自己的成员清单——不存在第二份「可用智能体」
/// 枚举。值写进会话 `metadata.agent_id`（与其它选项同一落库通道），会话驱动据此
/// 设主体键；空串 = 不绑定智能体（以宿主身份运行）。
fn agent_option_field(agents: &[AgentDefinition]) -> DetailField {
    let mut options = vec![DetailOption {
        value: String::new(),
        label: "不使用智能体".to_string(),
        description: Some("会话以宿主身份运行，不注入智能体指令".to_string()),
    }];
    options.extend(agents.iter().map(|agent| DetailOption {
        value: agent.id.clone(),
        label: agent.name.clone(),
        description: Some(if agent.description.trim().is_empty() {
            agent.id.clone()
        } else {
            agent.description.clone()
        }),
    }));
    DetailField {
        key: "agent_id".to_string(),
        label: "智能体".to_string(),
        widget: "select".to_string(),
        options,
        default: Some(Value::String(String::new())),
        ..DetailField::text(
            "agent_id",
            "智能体",
            "选择这一轮由哪个智能体参与，不选则以宿主身份运行",
        )
    }
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID, AgentPlugin::build, dyn Plugin);

fn forbidden(message: &str) -> VdfsError {
    VdfsError::Forbidden(message.to_string())
}

fn principal_id(id: &str) -> String {
    format!("agents/{id}")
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

/// 新建智能体的 id：按名称派生 slug，再拼一个时间尾数（与群聊房间同一套形态）。
///
/// 名称可以是中文——路径段允许非 ASCII，别把用户取的名字悄悄变成 `resource`。
/// 名字为空时退成 `agent`；尾数保证同名可共存（id 不是展示名，改名字不影响它）。
fn new_agent_id(name: &str) -> String {
    let slug: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
        .take(48)
        .collect();
    let slug = if slug.is_empty() {
        "agent".to_string()
    } else {
        slug
    };
    let tail = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_micros())
        .unwrap_or(0);
    format!("{slug}-{tail}")
}

/// 智能体条目节点：**对话工作区**（`ext = agent`）。
///
/// 「点开一个智能体」的默认结果应该是**跟它说话**——条目因此是工作区资源，
/// 与群聊房间同一形态（消息流 + 输入面），配置退到详情页右上角的动作里。
///
/// 列表卡片与会话卡片读同一批字段，面板不用为智能体再解释一遍：
/// - `description` = 最新动态（正在做什么 / 最后一条消息 / 职责说明，逐级退回）；
/// - `updated_at` = 最后活动时间（没聊过则不给：卡片不显示一个凭空的时间）；
/// - `status` = 运行态（`working` / `active` / `failed` / `disabled`）——与「会不会
///   自动回复」是两件事，停用的智能体连点开都该看得出来；
/// - `meta_tags` = 轮数与参与方式，口径由后端给，前端原样渲染。
///
/// 默认智能体**不给删除入口**（`undeletable`）：`store::delete` 恒拒绝它，
/// 摆一个必然失败的按钮只会让用户以为界面坏了。
fn agent_node(agent: &AgentDefinition, state: &ConversationState) -> VdfsNode {
    let mut node = VdfsNode::file(&agent.id, &agent.name, VdfsAccess::READ_WRITE)
        .with_ext(EXT_AGENT)
        .with_icon(ICON_AGENT);
    node.status = conversation_status(agent, state).to_string();
    node.description = Some(latest_activity(agent, state));
    node.updated_at = (state.updated_at > 0).then_some(state.updated_at);
    node.schema = serde_json::to_value(agent_workspace_definition()).ok();
    node.attributes
        .insert("enabled".into(), json!(agent.enabled));
    node.attributes
        .insert("auto_reply".into(), json!(agent.auto_reply));
    node.attributes
        .insert("message_count".into(), json!(state.turns));
    let mut tags = vec![if state.turns > 0 {
        format!("{} 轮对话", state.turns)
    } else {
        "还没聊过".to_string()
    }];
    if !agent.enabled {
        tags.push("已停用".to_string());
    }
    if agent.auto_reply {
        tags.push("自动回复".to_string());
    }
    node.attributes.insert("meta_tags".into(), json!(tags));
    if agent.id == AgentDefinition::default_assistant().id {
        node = node.undeletable();
    }
    node
}

/// 运行态：**停用优先**（一个停用的智能体哪怕上一次跑挂了，也不该显示成「失败」——
/// 用户要做的第一件事是把它打开，而不是去查那次失败）。
fn conversation_status(agent: &AgentDefinition, state: &ConversationState) -> &'static str {
    use symbio_plugin_api::{
        VDFS_STATUS_ACTIVE, VDFS_STATUS_DISABLED, VDFS_STATUS_FAILED, VDFS_STATUS_WORKING,
    };
    if !agent.enabled {
        return VDFS_STATUS_DISABLED;
    }
    match state.status.as_str() {
        VDFS_STATUS_WORKING => VDFS_STATUS_WORKING,
        VDFS_STATUS_FAILED => VDFS_STATUS_FAILED,
        _ => VDFS_STATUS_ACTIVE,
    }
}

/// 列表卡片那一行：正在做什么 → 最后一条消息 → 职责说明。
///
/// 三级退回而不是只取一个：没聊过的智能体也得有一行像样的描述，否则列表上
/// 一排空行，读者只能靠名字猜它是干什么的。
fn latest_activity(agent: &AgentDefinition, state: &ConversationState) -> String {
    if !state.activity.trim().is_empty() {
        return state.activity.clone();
    }
    if !state.last_message.trim().is_empty() {
        return state.last_message.clone();
    }
    agent.description.clone()
}

/// 对话工作区的详情定义：**没有字段**，只有动作。
///
/// 它与配置页（`agent.json` 的 `ext = form`）是两件事：这里能做的只有「配置」，
/// 而配置页才有名字 / 指令 / 开关。分成两份定义而不是一份带动作的表单，
/// 是因为「点开 = 对话」这件事本身不该附带一张随时可编辑的表。
fn agent_workspace_definition() -> DetailDefinition {
    let mut definition = DetailDefinition::plain("智能体");
    definition.actions.push(DetailAction {
        id: ACTION_CONFIGURE.into(),
        label: "配置".into(),
        style: "icon".into(),
        icon: Some("settings".into()),
        ..Default::default()
    });
    definition
}

/// 对话的落点：智能体自己的 `conversation/` 目录。
///
/// 不经 VDFS 写：那个地址对外只读（见 `write` 的拒绝分支），而执行体每 250ms
/// 就要落一次流式正文——绕一圈路由既不快，也会让「谁能伪造智能体发言」变成
/// 一个权限问题。落盘之后广播变更，界面照样实时。
struct LocalSink {
    store: Arc<crate::store::Store>,
    agent_id: String,
}

#[async_trait]
impl NodeSink for LocalSink {
    async fn alloc(&self) -> Result<usize, String> {
        self.store
            .reserve_index(&self.agent_id)
            .await
            .map(|index| index as usize)
    }

    async fn write(&self, index: usize, node: &ChatNode) -> Result<(), String> {
        self.store
            .put_node(&self.agent_id, index as u64, node)
            .await?;
        vdfs_notify_change(
            PLUGIN_ID,
            &format!("{}/{}/{index:08}.message", self.agent_id, CONVERSATION_DIR),
        );
        Ok(())
    }
}

/// 对话轮的提示词：指令 + 这一段对话。
///
/// 历史只取**用户与我**两类节点：工具请求 / 返回已经在执行体内部回灌过（作为
/// 事实），再抄进历史等于让模型把同一次工具结果读两遍——既费上下文，又容易让它
/// 复述调用过程。倒序累加、超预算即停（与群聊的 `build_prompt` 同一手法）。
fn build_conversation_prompt(agent: &AgentDefinition, nodes: &[ChatNode]) -> String {
    let mut history: Vec<String> = Vec::new();
    let mut total = 0usize;
    for node in nodes.iter().rev() {
        let Some(role) = node.node_role() else {
            continue;
        };
        let who = match role {
            NodeRole::User => "用户",
            NodeRole::Assistant => "你",
            _ => continue,
        };
        let text = node
            .content
            .as_ref()
            .map(|content| content.to_text())
            .unwrap_or_default();
        if text.trim().is_empty() {
            continue;
        }
        let text: String = text.chars().take(4000).collect();
        total += text.len();
        if total > 32 * 1024 && !history.is_empty() {
            break;
        }
        history.push(format!("{who}：{text}"));
    }
    history.reverse();
    format!(
        "{}\n\n以下是这个对话最近的历史（按时间顺序）：\n{}\n\n请直接回复用户最新的一条消息。不要复述工具调用过程；需要调用工具时直接调用。",
        agent.instructions,
        history.join("\n")
    )
}

/// 对话里一条节点的标题（VDFS 清单项读它：有主体名用主体名，否则用 id）。
fn node_title(node: &ChatNode) -> String {
    node.principal
        .as_ref()
        .and_then(|principal| principal.title.clone())
        .unwrap_or_else(|| {
            node.principal
                .as_ref()
                .map(|principal| principal.id.clone())
                .unwrap_or_else(|| node.id.clone())
        })
}

/// 智能体详情定义：**按段组织**，与子智能体的概览页同一读法。
///
/// 分组不是装饰：子智能体的详情是「一段说它能干什么、一段说它从哪来」；一张平铺
/// 的裸表（名字、介绍、指令、两个开关混排）看不出「哪些是身份、哪些是行为」。
/// 这里沿用同一套骨架——
///
/// - **基本信息**：它叫什么（群聊里显示的名字与一句话职责）；
/// - **参与行为**：它怎么参与（每轮注入的指令、是否可被邀请、是否自动回复）；
/// - **元数据**：只读的标识（其它插件按这个 id 认它）。
///
/// 保存动作沿用骨架自带的「保存配置」（`DetailDefinition::form` 的 `binding = option`：
/// 取值来自 `vdfs/read`，保存只交回纯字段值）；「删除」由访问层按访问位补，
/// 默认智能体在节点上声明 `undeletable` 因此不会出现。
fn agent_definition() -> DetailDefinition {
    let mut definition = DetailDefinition::form(
        "智能体",
        vec![
            DetailField::text("name", "名称", "群聊中显示的名称"),
            DetailField::text("description", "介绍", "一句话说明职责"),
        ],
    );
    definition.sections[0].title = Some("基本信息".to_string());
    definition.sections.push(DetailSection {
        title: Some("参与行为".to_string()),
        collapsed: false,
        fields: vec![
            DetailField {
                widget: "textarea".into(),
                full_width: true,
                ..DetailField::text("instructions", "指令", "每轮参与群聊时注入的职责与回复规则")
            },
            DetailField::toggle("enabled", "启用", "关闭后不作为可邀请参与方出现", true),
            DetailField::toggle(
                "auto_reply",
                "自动回复",
                "新消息到达后是否自动决定是否回复（关闭则只由显式触发执行）",
                true,
            ),
        ],
    });
    // 元数据段只读：`id` 不是可编辑字段（它由 provider 按地址回填），但它是其它
    // 插件引用这个智能体时用的名字，用户需要看得见。
    definition.sections.push(DetailSection {
        title: Some("元数据".to_string()),
        collapsed: false,
        fields: vec![DetailField {
            widget: "static".into(),
            full_width: true,
            ..DetailField::text("id", "标识", "")
        }],
    });
    definition
}

fn build_prompt(agent: &AgentDefinition, snapshot: &RoomSnapshot) -> String {
    let mut history = Vec::new();
    let mut total = 0usize;
    for message in snapshot.messages.iter().rev() {
        let text: String = message.text.chars().take(4000).collect();
        let line = format!("{}. {}：{}", message.seq, message.principal.title, text);
        total += line.len();
        if total > 32 * 1024 && !history.is_empty() {
            break;
        }
        history.push(line);
    }
    history.reverse();
    format!(
        "{}\n\n你正在参与群聊「{}」。以下是最近历史：\n{}\n\n请自行判断是否与你的职责有关。需要回复时直接给出要发到群聊的正文；无需回复时只输出 [NO_REPLY]。不要重复工具调用过程。",
        agent.instructions,
        snapshot.room.title,
        history.join("\n")
    )
}

async fn root_addr(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> Result<String, PluginError> {
    let call = ctx.fork();
    call.set(PATH, ROUTE_VDFS_ROOT.to_string());
    call.set_payload(json!({}))?;
    let response = router.clone().route(call).await?;
    let value = response
        .get::<Value>()
        .map_err(PluginError::InternalError)?;
    value
        .get("path")
        .and_then(Value::as_str)
        .map(|path| path.trim_end_matches('/').to_string())
        .filter(|path| !path.is_empty())
        .ok_or_else(|| PluginError::InternalError("vdfs/root 未返回根地址".into()))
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
    call.set(symbio_plugin_api::SESSION_ID, session_id.to_string());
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

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
