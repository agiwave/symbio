use crate::model::*;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use symbio_plugin_api::routes::{
    ROUTE_VDFS_ACTION, ROUTE_VDFS_LIST, ROUTE_VDFS_READ, ROUTE_VDFS_ROOT, ROUTE_VDFS_WRITE,
};
use symbio_plugin_api::{
    plugin_dir_from_ctx, vdfs_notify_change, vdfs_unwatch_changes, vdfs_watch_changes,
    DetailDefinition, DetailField, DetailSection, Plugin, PluginDir, PluginError,
    PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta, PluginPayload,
    VdfsAccess, VdfsContent, VdfsContext, VdfsError, VdfsItem, VdfsNewType, VdfsNode, VdfsProvider,
    VdfsRequest, VdfsResponse, VdfsResult, VdfsWriteResponse, PATH,
};
use tokio::sync::{mpsc, Mutex};

const PLUGIN_ID: &str = "agent";
const AGENT_FILE: &str = "agent.json";
const STATE_FILE: &str = "agent-state.json";
const MAX_ROUND_ATTEMPTS: u8 = 3;
/// 机器人（与插件挂载点同一张图）：条目也用它，左栏与列表不会各画一个样。
const ICON_AGENT: &str = r#"<rect x="4" y="8" width="16" height="12" rx="2"/><path d="M12 8V4"/><circle cx="12" cy="3" r="1"/><circle cx="9" cy="13" r="1"/><circle cx="15" cy="13" r="1"/><path d="M9 17h6"/>"#;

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
    store: crate::store::Store,
    router: Option<Weak<dyn Plugin>>,
    states: Mutex<HashMap<(String, String), RoomAgentState>>,
    tasks: Mutex<HashMap<(String, String), tokio::task::JoinHandle<()>>>,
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
        let store = crate::store::Store::new(dir.dir());
        if let Err(error) = store.ensure_default_sync() {
            symbio_plugin_api::plugin_warn!("agent", "初始化默认智能体失败：{error}");
        }
        Self {
            store,
            router,
            states: Mutex::new(HashMap::new()),
            tasks: Mutex::new(HashMap::new()),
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
        let round = crate::round::run_round(
            router.clone(),
            ctx,
            room_id,
            &agent.id,
            &principal_id,
            round_seq,
            prompt,
            detail_ref.clone(),
            progress_tx,
        );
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

    async fn list(&self, path: &str) -> VdfsResult<Vec<VdfsItem>> {
        if path.is_empty() {
            return Ok(self
                .store
                .list()
                .await
                .map_err(VdfsError::internal)?
                .into_iter()
                .map(|agent| VdfsItem::new(agent_node(&agent)))
                .collect());
        }
        let id = path.trim_end_matches('/');
        if id.contains('/') {
            return Err(VdfsError::not_found(format!("路径不存在：{path}")));
        }
        let agent = self
            .store
            .list()
            .await
            .map_err(VdfsError::internal)?
            .into_iter()
            .find(|agent| agent.id == id)
            .ok_or_else(|| VdfsError::not_found("智能体不存在"))?;
        Ok(vec![VdfsItem::new(
            VdfsNode::file(AGENT_FILE, &agent.name, VdfsAccess::READ_WRITE).with_ext("form"),
        )])
    }

    async fn stat(&self, path: &str) -> VdfsResult<VdfsNode> {
        if path.is_empty() {
            let mut node =
                VdfsNode::dir("", "智能体", VdfsAccess::LIST_WRITE_TRAVERSE).with_ext(PLUGIN_ID);
            node.new_type = Some(Box::new(
                // 类型名就是这类东西的名字（工作台自己拼「新建 X」/「新建第一个 X」）；
                // 写成「新建智能体」会渲染成「新建 新建智能体」。
                VdfsNewType::new(PLUGIN_ID, "智能体")
                    .with_description("新建智能体——填好基本信息与参与行为后保存，即可被邀请进群聊")
                    .with_icon(ICON_AGENT)
                    .with_node_ext("form")
                    .with_schema(serde_json::to_value(agent_definition()).unwrap_or(Value::Null)),
            ));
            return Ok(node);
        }
        if path == "agents.json" {
            return Ok(
                VdfsNode::file("agents.json", "智能体清单", VdfsAccess::READ).with_ext("json"),
            );
        }
        let mut segments = path.split('/');
        let id = segments.next().unwrap_or_default();
        let rest: Vec<&str> = segments.collect();
        let agent = self
            .store
            .list()
            .await
            .map_err(VdfsError::internal)?
            .into_iter()
            .find(|agent| agent.id == id)
            .ok_or_else(|| VdfsError::not_found("智能体不存在"))?;
        match rest.as_slice() {
            [] => Ok(agent_node(&agent)),
            [AGENT_FILE] => {
                let mut node = VdfsNode::file(AGENT_FILE, &agent.name, VdfsAccess::READ_WRITE)
                    .with_ext("form");
                node.schema = serde_json::to_value(agent_definition()).ok();
                Ok(node)
            }
            _ => Err(VdfsError::not_found(format!("路径不存在：{path}"))),
        }
    }

    async fn read(&self, path: &str) -> VdfsResult<VdfsContent> {
        let value = if path == "agents.json" {
            json!(self.store.list().await.map_err(VdfsError::internal)?)
        } else {
            // 条目节点本身就是表单资源（`ext = form`）：详情页读的是 `agent/<id>`，
            // 写接口的兼容形态是 `agent/<id>/agent.json`——两种都指向同一份定义。
            let id = path.strip_suffix(&format!("/{AGENT_FILE}")).unwrap_or(path);
            let agent = self
                .store
                .list()
                .await
                .map_err(VdfsError::internal)?
                .into_iter()
                .find(|agent| agent.id == id)
                .ok_or_else(|| VdfsError::not_found("智能体不存在"))?;
            serde_json::to_value(agent).map_err(|e| VdfsError::internal(e.to_string()))?
        };
        Ok(VdfsContent::text(
            serde_json::to_string_pretty(&value).map_err(|e| VdfsError::internal(e.to_string()))?,
        )
        .with_mime("application/json"))
    }

    async fn write(&self, path: &str, content: &VdfsContent) -> VdfsResult<VdfsWriteResponse> {
        if path == "agents.json" {
            return Err(forbidden("智能体清单由各条目维护"));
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
}

#[async_trait]
impl VdfsProvider for AgentPlugin {
    async fn dispatch(
        &self,
        _ctx: &VdfsContext,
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
                vdfs_notify_change(PLUGIN_ID, path);
                Ok(VdfsResponse::Unit)
            }
            VdfsRequest::Mkdir => Err(forbidden("智能体目录由系统管理")),
            VdfsRequest::Action { .. } => Err(VdfsError::not_found("未知智能体动作")),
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
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Ok(PluginPayload::new(&Vec::<Value>::new()))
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

/// 智能体条目节点：**表单资源**（`ext = form` + 后端下发的定义）。
///
/// 条目自带详情定义，点一下就是可编辑的表单——不必先「进入目录」再点
/// `agent.json`。形状与 model / mcp / skill 的条目一致。
/// 智能体条目 → VDFS 节点（`ext = form` + 后端下发的详情定义）。
///
/// 与**子智能体**的条目同一形态——两者都是「一份静态配置」，
/// 界面上该读起来是同一类东西：
///
/// - 都**显式无状态**（`status` 清空）：缺省是 `active`，不清掉就会在列表里给每一条
///   画一个并不存在的绿点；
/// - 标签由后端定口径（`meta_tags`），列表卡片上直接看出「能不能邀请、会不会自动回复」；
/// - 默认智能体**不给删除入口**（`undeletable`）：`store::delete` 恒拒绝它，摆一个
///   必然失败的按钮只会让用户以为界面坏了。
fn agent_node(agent: &AgentDefinition) -> VdfsNode {
    let mut node = VdfsNode::file(&agent.id, &agent.name, VdfsAccess::READ_WRITE)
        .with_ext("form")
        .with_icon(ICON_AGENT);
    node.status = symbio_plugin_api::VDFS_STATUS_NONE.to_string();
    node.description = Some(agent.description.clone());
    node.schema = serde_json::to_value(agent_definition()).ok();
    node.attributes
        .insert("enabled".into(), json!(agent.enabled));
    node.attributes
        .insert("auto_reply".into(), json!(agent.auto_reply));
    let mut tags = vec![if agent.enabled {
        "已启用"
    } else {
        "已停用"
    }];
    if agent.auto_reply {
        tags.push("自动回复");
    }
    node.attributes.insert("meta_tags".into(), json!(tags));
    if agent.id == AgentDefinition::default_assistant().id {
        node = node.undeletable();
    }
    node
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
