//! 群聊参与：每个 Agent（= 一份会话）都是可邀请到群聊的成员。
//!
//! 群聊插件只认「成员描述符」与 VDFS `send` 接口；本模块把 Agent 会话投影成
//! 成员，并在房间有新消息时启动一轮与单人对话相同的执行体
//! （[`round::run_round`]）。发言者身份由运行时注入，`chat_send` 只是适配层。

use super::plugin::{root_addr, route_json, AgentPlugin};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use symbio_platform::kernel::plugin::{Plugin, PluginError, PluginInvokeRequest};
use symbio_plugin_api::chat_node::{ChatNode, MessageContent, NodeKind, NodeStatus};
use symbio_plugin_api::routes::{
    ROUTE_VDFS_ACTION, ROUTE_VDFS_LIST, ROUTE_VDFS_READ, ROUTE_VDFS_WRITE,
};
use symbio_plugin_api::PLUGIN_ID_AGENT;
use tokio::sync::{mpsc, Mutex};

pub(crate) mod round;
pub(crate) mod tool;

const MAX_ROUND_ATTEMPTS: u8 = 3;
const STATE_FILE: &str = "agent-state.json";

#[derive(Debug, Clone, Deserialize)]
pub struct Notification {
    pub room_id: String,
}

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
    last_seq: u64,
    observed_seq: u64,
    running_seq: u64,
    running: bool,
    dirty: bool,
    /// 本轮运行期间又出现的新消息起点。补一轮时用它标记「★新」并重新判断唤醒原因；
    /// 失败重试时退回到上次成功的水位。
    dirty_from: u64,
    failures: u8,
}

/// 本轮为什么被唤醒。成员自己驱动时，模型需要知道本轮是「被点名」「有新消息」
/// 还是「上一轮失败重试」，才能正确判断该回复谁、是否值得回复。
#[derive(Debug, Clone)]
enum WakeReason {
    Mentioned {
        message_ids: Vec<String>,
        new_messages: usize,
    },
    /// 房间里只有你和对方两人：对方的新消息默认就是直接对你说的。
    Direct {
        new_messages: usize,
    },
    NewMessages {
        new_messages: usize,
    },
    Retry,
}

/// 唤醒一轮所需的上下文：原因 + 上次查看到的位置。
#[derive(Debug, Clone)]
struct WakeContext {
    reason: WakeReason,
    unseen_from: u64,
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
        dirty_only: bool,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let plugin = self.clone();
        let ctx = ctx.clone();
        let room_id = room_id.to_string();
        Box::pin(async move {
            if let Err(error) = plugin
                .schedule_group_inner(&ctx, &room_id, dirty_only)
                .await
            {
                symbio_plugin_api::plugin_warn!("agent", "调度群聊 {room_id} 失败：{error}");
            }
        })
    }

    async fn schedule_group_inner(
        self: &Arc<Self>,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_id: &str,
        dirty_only: bool,
    ) -> Result<(), String> {
        if self.group.deleted.lock().await.contains(room_id) {
            return Ok(());
        }
        let router = self.group_router().map_err(|error| error.to_string())?;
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
                last_seq: persisted,
                observed_seq: persisted,
                ..Default::default()
            });
            let unseen_from = state.observed_seq;
            let pending_from = state.dirty_from;
            let fresh: Vec<&RoomMessage> = snapshot
                .messages
                .iter()
                .filter(|message| message.seq > unseen_from && message.principal.id != principal_id)
                .collect();
            let mentioned_ids: Vec<String> = fresh
                .iter()
                .filter(|message| message.mentions.contains(&principal_id))
                .map(|message| message.id.clone())
                .collect();
            // 补一轮时要看的是「上一轮启动之后」出现的消息，而不是调度水位之后：
            // 调度时水位已经前移，直接复用会让运行期间到达的消息丢失「★新」与点名。
            let pending: Vec<&RoomMessage> = if dirty_only {
                snapshot
                    .messages
                    .iter()
                    .filter(|message| {
                        message.seq > pending_from && message.principal.id != principal_id
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let pending_mentions: Vec<String> = pending
                .iter()
                .filter(|message| message.mentions.contains(&principal_id))
                .map(|message| message.id.clone())
                .collect();
            state.observed_seq = state.observed_seq.max(latest);
            let wanted = if dirty_only {
                followup_wake(
                    state,
                    &pending_mentions,
                    &pending,
                    snapshot.members.len(),
                    agent.auto_reply,
                )
            } else {
                wake_reason(
                    &mentioned_ids,
                    &fresh,
                    snapshot.members.len(),
                    agent.auto_reply,
                )
            };
            let wake = match wanted {
                None => None,
                Some(_) if state.running => {
                    if !dirty_only {
                        state.dirty = true;
                        state.dirty_from = if state.failures > 0 {
                            state.last_seq
                        } else {
                            state.running_seq
                        };
                    }
                    None
                }
                Some(reason) => {
                    state.dirty = false;
                    state.running = true;
                    state.running_seq = latest;
                    if !dirty_only {
                        state.failures = 0;
                    }
                    Some(WakeContext {
                        reason,
                        unseen_from: if dirty_only {
                            pending_from
                        } else {
                            unseen_from
                        },
                    })
                }
            };
            drop(states);
            if let Some(wake) = wake {
                starts.push((key, agent, snapshot.clone(), wake));
            }
        }
        // 被 @ 但已经没有在线会话的智能体成员（会话被删除 / 打包 / 进程重启后未恢复）：
        // 轮次永远不会启动，用户得不到任何反馈。这里为该成员写一条一次性的可见说明。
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
            let key = (room_id.to_string(), id.to_string());
            let mentioned = {
                let mut states = self.group.states.lock().await;
                let state = states.entry(key).or_insert_with(|| RoomAgentState {
                    last_seq: 0,
                    observed_seq: 0,
                    ..Default::default()
                });
                let mentioned = snapshot.messages.iter().any(|message| {
                    message.seq > state.observed_seq
                        && message.principal.id != id
                        && message
                            .mentions
                            .iter()
                            .any(|mention| mention.as_str() == id)
                });
                if mentioned {
                    state.observed_seq = state.observed_seq.max(latest);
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
        for (key, agent, snapshot, wake) in starts {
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
                    .run_group_agent(task_key, ctx, room_id, agent, snapshot, wake)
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
        wake: WakeContext,
    ) {
        let round_seq = snapshot
            .messages
            .last()
            .map(|message| message.seq)
            .unwrap_or(snapshot.room.last_seq);
        let result = self
            .run_group_agent_inner(&ctx, &room_id, &agent, &snapshot, &wake)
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
        self.complete_group_round(&key, succeeded, round_seq).await;
        self.schedule_group(&ctx, &room_id, true).await;
    }

    async fn complete_group_round(&self, key: &(String, String), succeeded: bool, round_seq: u64) {
        let mut states = self.group.states.lock().await;
        if let Some(state) = states.get_mut(key) {
            state.running = false;
            if succeeded {
                state.last_seq = state.last_seq.max(round_seq);
                state.failures = 0;
            } else {
                state.failures = state.failures.saturating_add(1);
                state.dirty = state.failures < MAX_ROUND_ATTEMPTS;
                // 失败重试从最后一次成功的完成点重新标记，避免丢掉没处理到的消息。
                state.dirty_from = state.last_seq;
            }
        }
    }

    async fn run_group_agent_inner(
        self: &Arc<Self>,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_id: &str,
        agent: &GroupAgent,
        snapshot: &RoomSnapshot,
        wake: &WakeContext,
    ) -> Result<(), String> {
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
        let prompt = build_prompt(agent, room_id, snapshot, &wake.reason, wake.unseen_from);
        let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
        let round_seq = snapshot
            .messages
            .last()
            .map(|message| message.seq)
            .unwrap_or(snapshot.room.last_seq);
        let sink = Arc::new(
            round::VdfsSink::create(router.clone(), ctx.clone(), detail_ref.clone()).await?,
        );
        let seed = ChatNode {
            id: format!("prompt-{round_seq}"),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text(prompt.clone())),
            status: Some(NodeStatus::Completed),
            ..Default::default()
        };
        let input = round::RoundInput {
            scope: room_id.to_string(),
            agent_id: agent.id.clone(),
            principal: principal_id.clone(),
            round_seq,
            prompt,
            user_text: "请根据以上群聊上下文完成本轮工作。".into(),
            seed: Some(seed),
            room_id: Some(room_id.to_string()),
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
        let Ok(router) = self.group_router() else {
            return;
        };
        let Ok(root) = root_addr(&router, ctx).await else {
            return;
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
            let room_id = room_id.to_string();
            let plugin = self.clone();
            let ctx = ctx.clone();
            tokio::spawn(async move {
                plugin.schedule_group(&ctx, &room_id, false).await;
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

/// 成员是否应当因为本轮的新消息启动自己的回合。
///
/// - 被点名：必启动。
/// - 两人房间：对方发言默认就是直接对你说，启动。
/// - 多人房间：有新消息且开启自动回复时启动，由模型自行判断说不说。
/// - 只有智能体之间的消息且没有点名：不自动接力，避免成员之间无限互回。
fn wake_reason(
    mentioned_ids: &[String],
    fresh: &[&RoomMessage],
    members: usize,
    auto_reply: bool,
) -> Option<WakeReason> {
    if !mentioned_ids.is_empty() {
        return Some(WakeReason::Mentioned {
            message_ids: mentioned_ids.to_vec(),
            new_messages: fresh.len(),
        });
    }
    if fresh.is_empty() || !auto_reply {
        return None;
    }
    if fresh
        .iter()
        .all(|message| message.principal.id.starts_with("agents/"))
    {
        return None;
    }
    Some(if members == 2 {
        WakeReason::Direct {
            new_messages: fresh.len(),
        }
    } else {
        WakeReason::NewMessages {
            new_messages: fresh.len(),
        }
    })
}

/// 补一轮（上一轮期间又来了消息，或上一轮失败）时的唤醒原因。
///
/// 新消息优先于「重试」：运行期间对方又发了消息或被追加点名时，本轮应把它当成
/// 新消息正常判断，而不是笼统地当作失败重试。
fn followup_wake(
    state: &RoomAgentState,
    pending_mentions: &[String],
    pending: &[&RoomMessage],
    members: usize,
    auto_reply: bool,
) -> Option<WakeReason> {
    if !state.dirty {
        return None;
    }
    match wake_reason(pending_mentions, pending, members, auto_reply) {
        Some(reason) => Some(reason),
        None if state.failures > 0 => Some(WakeReason::Retry),
        None => None,
    }
}

fn build_prompt(
    agent: &GroupAgent,
    room_id: &str,
    snapshot: &RoomSnapshot,
    reason: &WakeReason,
    unseen_from: u64,
) -> String {
    let self_id = principal_id(&agent.id);
    let mut history = Vec::new();
    let mut total = 0usize;
    for message in snapshot.messages.iter().rev() {
        let text: String = message.text.chars().take(4000).collect();
        let mut marks = Vec::new();
        if let Some(quote) = &message.quote {
            marks.push(format!("引用 {quote}"));
        }
        if !message.mentions.is_empty() {
            marks.push(format!("@ {}", message.mentions.join("、")));
        }
        let marks = if marks.is_empty() {
            String::new()
        } else {
            format!("（{}）", marks.join("；"))
        };
        // 上次查看之后出现、且不是自己发的消息：打上「★新」，让模型明确本轮要看什么。
        let fresh = message.seq > unseen_from && message.principal.id != self_id;
        let line = format!(
            "{}[{}] {}. {}（{}）{}：{}",
            if fresh { "★新 " } else { "" },
            message.id,
            message.seq,
            message.principal.title,
            message.principal.id,
            marks,
            text
        );
        total += line.len();
        if total > 32 * 1024 && !history.is_empty() {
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
        roster.push(format!("- {id}（{title}{tag}）"));
    }
    let roster = if roster.is_empty() {
        "（成员列表为空）".to_string()
    } else {
        roster.join("\n")
    };
    let trigger = match reason {
        WakeReason::Mentioned {
            message_ids,
            new_messages,
        } => format!(
            "本轮触发：你被点名（@ 你的消息 id：{}）。本轮共有 {new_messages} 条新消息，历史中标为「★新」。\
             被点名时应当回应，回复时用 quote 指向对方那条消息；如果确实无需回应，也可以不发送。",
            message_ids.join("、")
        ),
        WakeReason::Direct { new_messages } => format!(
            "本轮触发：本房间只有你和对方两位成员，对方的 {new_messages} 条新消息默认就是发给你的。\
             通常应当回应；如果确实没有可说的，也可以结束本轮。"
        ),
        WakeReason::NewMessages { new_messages } => format!(
            "本轮触发：本房间有 {new_messages} 条新消息（历史中标为「★新」），没有人点你。\
             你可以自行判断是否值得发言；没有要说的就直接结束本轮。"
        ),
        WakeReason::Retry => {
            "本轮触发：上一轮没有完成，正在重试，请依据下面的房间上下文继续。".to_string()
        }
    };
    format!(
        "{instructions}\n\n\
         你正在参与群聊「{title}」（房间 id：{room_id}）。{trigger}\n\
         本房间共有 {members} 位成员：\n{roster}\n\n\
         下面的「最近历史」里，标着「★新」的是上次查看之后出现的消息；其余是更早的上下文。\n\
         判断是否该发言：只有你和对方两人时，对方的发言通常就是直接对你说的，应当回应；\
         多人房间里，没有点名你的消息可能是在对别人或全体说话，按需要决定是否发言。\n\
         你只依据本房间的内容判断和回复；其它群聊与本轮无关，不要臆测。\n\n\
         要在这个群聊中发言，请调用 chat_send 工具；本轮可以调用多次来发送多条消息，\
         也可以用 quote 引用哪条消息（用历史每行方括号里的消息 id），\
         或用 mentions 点名成员（用括号里的主体 id）。也可以在没有人要求你说话时主动发言。\n\
         历史行里的「引用 <id>」和「@ <主体 id>」是别的成员留下的指向信息。\n\
         没有要说的就不要调用工具，直接结束本轮即可——不要输出 [NO_REPLY] 之类的占位符。\
         不要复述工具调用过程。\n\n\
         历史：\n{history}",
        instructions = agent.instructions,
        title = snapshot.room.title,
        members = snapshot.members.len(),
        roster = roster,
        trigger = trigger,
        history = history.join("\n")
    )
}

async fn room_last_seq(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    root: &str,
    room_id: &str,
) -> Option<u64> {
    let value = route_json(
        router,
        ctx,
        ROUTE_VDFS_READ,
        room_id,
        json!({ "path": format!("{root}/chat/{room_id}/room.json") }),
    )
    .await
    .ok()?;
    let text = value.get("text")?.as_str()?;
    let snapshot: RoomSnapshot = serde_json::from_str(text).ok()?;
    Some(snapshot.room.last_seq)
}

#[cfg(test)]
#[path = "mod.test.rs"]
mod tests;
