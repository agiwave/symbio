//! 群聊参与：每个 Agent（= 一份会话）都是可邀请到群聊的成员。
//!
//! 群聊插件只认「成员描述符」与 VDFS `send` 接口；本模块把 Agent 会话投影成
//! 成员，并把房间里的新消息**投递**给成员：空闲时作为本轮输入处理，正在处理时
//! 插入当前轮次。回复通过 `chat_send` 工具发出；发言者身份由运行时注入。

use super::plugin::{root_addr, AgentPlugin};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use symbio_platform::kernel::plugin::{IntoPayload, Plugin, PluginError, PluginInvokeRequest};
use symbio_plugin_api::chat_node::{ChatNode, MessageContent, NodeKind, NodeStatus};

use symbio_plugin_api::PLUGIN_ID_AGENT;
use symbio_plugin_api::{action_call, payload_as, PluginInvokeRequestExt};
use tokio::sync::{mpsc, Mutex};

pub(crate) mod chat_protocol;
pub(crate) mod members;
pub(crate) mod round;
pub(crate) mod tool;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomSnapshot {
    pub room: Room,
    pub members: Vec<Value>,
    pub messages: Vec<RoomMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Room {
    pub title: String,
    #[serde(default)]
    pub last_seq: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Principal {
    pub principal_adr: String,
    pub title: String,
}

/// 一个可参与群聊的 Agent：会话即成员，定义从会话元数据读。
#[derive(Debug, Clone)]
pub(crate) struct GroupAgent {
    pub id: String,
    /// 本轮执行使用的授权主体地址（会话 metadata；与聊天成员地址分开）。
    pub principal_adr: String,
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub enabled: bool,
    pub auto_reply: bool,
    /// 会话自己的工作目录；创建新成员时沿用，而不是读取调度请求的共享上下文。
    pub workdir: Option<String>,
}

impl GroupAgent {
    fn from_summary(summary: &super::types::AgentSummary) -> Result<Self, String> {
        let meta = &summary.metadata;
        let principal_adr = meta
            .get("principal_adr")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|adr| !adr.is_empty())
            .unwrap_or(symbio_plugin_api::PRINCIPAL_MAIN);
        let principal_adr = symbio_plugin_api::principal::Principal::try_from_adr(principal_adr)
            .ok_or_else(|| {
                format!(
                    "会话 {} 的 metadata.principal_adr 不是完整 VAP 主体地址",
                    summary.id
                )
            })?
            .principal_adr;
        let default = crate::group::default_instructions();
        Ok(Self {
            id: summary.id.clone(),
            principal_adr,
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
            workdir: meta
                .get("workdir")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        })
    }
}

pub(crate) fn default_instructions() -> String {
    "你是与用户协作的智能体。请结合历史回答用户最新的消息；在群聊中需要发言时调用 chat_send \
     工具，可以多次发言，也可以在有价值时主动发言。"
        .to_string()
}

/// 聊天成员地址 = 会话地址。存储 id 到 VAP 的换算只住在 agent owner。
pub(crate) fn member_adr(id: &str) -> String {
    crate::identity::agent_adr(id)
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
    room_adr: String,
    self_id: String,
    auto_reply: bool,
    cursor: Mutex<u64>,
}

impl GroupInbox {
    fn new(
        router: Arc<dyn Plugin>,
        ctx: Arc<dyn PluginInvokeRequest>,
        room_adr: String,
        self_id: String,
        auto_reply: bool,
        cursor: u64,
    ) -> Self {
        Self {
            router,
            ctx,
            room_adr,
            self_id,
            auto_reply,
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
        let snapshot = read_room(&self.router, &self.ctx, &self.room_adr)
            .await
            .ok()?;
        let latest = snapshot
            .messages
            .last()
            .map(|message| message.seq)
            .unwrap_or(snapshot.room.last_seq);
        let mut cursor = self.cursor.lock().await;
        let fresh: Vec<(&RoomMessage, bool)> = snapshot
            .messages
            .iter()
            .enumerate()
            .filter(|(index, message)| {
                message.seq > *cursor
                    && should_deliver(&snapshot.messages, *index, &self.self_id, self.auto_reply)
            })
            .map(|(index, message)| {
                (
                    message,
                    handback_dispatcher(&snapshot.messages, index) == Some(self.self_id.as_str()),
                )
            })
            .collect();
        *cursor = (*cursor).max(latest);
        if fresh.is_empty() {
            return None;
        }
        Some(format_incoming(&fresh, &self.self_id))
    }
}

/// 同一条人发言之后，智能体之间最多还能派几次活。
///
/// 群聊里 agent→agent 的往返没有天然终点：真实模型上实测过研究员与写手互相 @
/// 确认十几轮。判据是**最后一条人（非 agent）发言之后，智能体发出的带点名发言数**
/// ——回执（无点名的发言）不消耗预算，因为它一定来自某一次派活。到达上限后 agent
/// 的新派活不再唤醒成员（水位照旧推进），只为被点名的成员写一条可见进展，等人
/// 接手——人再发一条就重新开始计数。
///
/// 上限按「一次人发言能撑起多少步工作」定：主控把需求拆给 设计 → 开发 → 测试 是
/// 3 次派活，留一次返工的余量，取 8。
const MAX_AGENT_DISPATCHES: usize = 8;

/// 同一条人发言之后，房间里智能体最多还能说多少条（派活 + 回执 + 汇报）。
///
/// 调度侧的派活封顶只管「要不要唤醒新成员」，管不住成员在**同一轮里**连续
/// `chat_send`：真实模型上，两个成员把「确认已交付」在一轮内来回说到三十几条，
/// 房间看上去像卡住了。这是发送侧的硬闸：到了上限 `chat_send` 直接返回校验错误，
/// 模型据此收尾，用户也不用刷一屏「收到」。人再发一句即重新计数。
///
/// 16 条对应的是一次人发言里完成「设计 → 开发 → 测试」再加一两轮返工与汇报的余量。
const MAX_AGENT_SPEECH_PER_TURN: usize = 16;

/// 房间末尾连续的智能体发言数（人或其他通道一开口就归零）。
fn agent_speech_since_human(messages: &[RoomMessage]) -> usize {
    messages
        .iter()
        .rev()
        .take_while(|message| crate::identity::is_agent_adr(&message.principal.principal_adr))
        .count()
}

/// 房间末尾**连续**的 agent 派活数（人或其他通道一开口就归零）。
fn agent_dispatches_since_human(messages: &[RoomMessage]) -> usize {
    messages
        .iter()
        .rev()
        .take_while(|message| crate::identity::is_agent_adr(&message.principal.principal_adr))
        .filter(|message| !message.mentions.is_empty())
        .count()
}

/// 一条房间消息是否应进入某个 agent 成员的新轮次或运行中上下文。
///
/// 结构化点名是调度边界：点名了谁就由谁处理，其他成员不抢答。智能体之间没有
/// 点名的发言不会广播，但会**回到派活人**（见 [`handback_dispatcher`]）；人或其他
/// 非 agent 参与方的无点名消息仍按 `auto_reply` 决定是否作为广播处理。
/// 这一轮是否由一次点名派活发起（点名落在本次未读区间里）。
fn was_dispatched(agent: &GroupAgent, snapshot: &RoomSnapshot, unseen_from: u64) -> bool {
    let self_id = member_adr(&agent.id);
    snapshot.messages.iter().any(|message| {
        message.seq > unseen_from
            && message.principal.principal_adr != self_id
            && message.mentions.iter().any(|adr| adr == &self_id)
    })
}

/// 一次「派活」：智能体点名叫了人（回执与人的消息都不是派活）。
fn is_agent_dispatch(message: &RoomMessage) -> bool {
    crate::identity::is_agent_adr(&message.principal.principal_adr) && !message.mentions.is_empty()
}

fn should_deliver(messages: &[RoomMessage], index: usize, self_id: &str, auto_reply: bool) -> bool {
    let Some(message) = messages.get(index) else {
        return false;
    };
    let author = message.principal.principal_adr.as_str();
    if author == self_id {
        return false;
    }
    if !message.mentions.is_empty() {
        return message.mentions.iter().any(|adr| adr == self_id);
    }
    if crate::identity::is_agent_adr(author) {
        return handback_dispatcher(messages, index) == Some(self_id);
    }
    auto_reply
}

/// 「派活回执」的收件人：智能体接手一条点名自己的派活后，**第一条**无点名发言
/// 回到派活人，就像同事做完事直接交代一声。
///
/// 为什么要框架兜这一层：真实模型上，接手者常常做完就结束（不点名任何人），于是
/// 派活的主控永远等不到结果，只能靠模型自己记得回点——而回点又和「不要互相确认」
/// 打架，最后的失败现场是十八轮 `@` 来 `@` 去。回执由框架算出，模型只要把活做完
/// 正常说一句就有结果送到派活人那里。
///
/// 只回一次：派活之后作者的第一条发言才算回执，后续发言不再回到派活人（否则
/// 一句「收到」就能把两个人锁进互相确认）。
fn handback_dispatcher(messages: &[RoomMessage], index: usize) -> Option<&str> {
    let author = &messages.get(index)?.principal.principal_adr;
    if !crate::identity::is_agent_adr(author) || !messages.get(index)?.mentions.is_empty() {
        return None;
    }
    let dispatched_at = messages[..index]
        .iter()
        .rposition(|message| message.mentions.iter().any(|adr| adr == author))?;
    let dispatcher = messages[dispatched_at].principal.principal_adr.as_str();
    if !crate::identity::is_agent_adr(dispatcher) || dispatcher == author {
        return None;
    }
    let spoke_first_since = messages[dispatched_at + 1..index]
        .iter()
        .any(|message| &message.principal.principal_adr == author);
    if spoke_first_since {
        return None;
    }
    Some(dispatcher)
}

/// 「纯回执」判据：整条正文只有「收到 / 好的 / 明白 / 感谢」这类确认，没有新信息。
///
/// 回执已经由框架算（见 [`handback_dispatcher`]）：接手者把活做完正常说一句，
/// 结果就会回到派活人那里。模型再补一句「收到，已确认」只会唤醒对方一轮，两个
/// 成员就能用确认把房间刷满（真实场景：完成回报之后又互相回了三条「感谢」）。
/// 这里只认「整条都是确认」——带任何实际内容（哪怕只有半句）都不算回执，
/// 不因判定过宽而吞掉真正的通报。
fn is_pure_acknowledgment(text: &str) -> bool {
    // 长词在前：`好` 是 `好的` 的前缀，先剥短的会剩下 `的` 而被判成有内容。
    const TOKENS: &[&str] = &[
        "thank you",
        "thankyou",
        "已收到",
        "收到了",
        "明白了",
        "了解了",
        "知道了",
        "没问题",
        "got it",
        "gotit",
        "thanks",
        "roger",
        "noted",
        "收到",
        "好的",
        "明白",
        "了解",
        "知道",
        "谢谢",
        "感谢",
        "多谢",
        "辛苦",
        "可以",
        "okay",
        "sure",
        "ok",
        "行",
        // 语气助词：剥掉确认词之后只剩它们，也仍然是「一句确认」。
        "了",
        "啦",
        "呀",
        "哦",
        "哈",
        "吧",
    ];
    // 标点、空白与表情不承载信息：先剔掉，只留字词与数字。
    let mut rest: String = text
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    if rest.is_empty() || rest.chars().count() > 24 {
        return false;
    }
    loop {
        let Some(token) = TOKENS.iter().find(|token| rest.starts_with(**token)) else {
            return rest.is_empty();
        };
        rest = rest[token.len()..].to_string();
        if rest.is_empty() {
            return true;
        }
    }
}

/// 把运行期间到达的消息写成模型能直接读的一段上下文。
fn format_incoming(messages: &[(&RoomMessage, bool)], self_id: &str) -> String {
    let mut lines = vec![format!(
        "你在处理这一轮时，群聊里又来了 {} 条新消息：",
        messages.len()
    )];
    for (message, handback) in messages {
        lines.push(message_line(message, self_id, *handback));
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
        let agent = GroupAgent::from_summary(&summary)
            .map_err(symbio_platform::kernel::plugin::PluginError::ValidationError)?;
        if !agent.enabled {
            continue;
        }
        out.push(json!({
            "principal": {
                "principal_adr": member_adr(&agent.id),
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
    let resp = action_call(router, &format!("vdfs/{addr}"), payload, ctx)
        .await
        .map_err(|e| format!("vdfs {addr} 调用失败：{e}"))?;
    payload_as::<T>(resp).map_err(|e| format!("vdfs {addr} 响应解析失败：{e}"))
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
        room_adr: &str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let plugin = self.clone();
        let ctx = ctx.clone();
        let room_adr = room_adr.to_string();
        Box::pin(async move {
            if let Err(error) = plugin.schedule_group_inner(&ctx, &room_adr).await {
                symbio_plugin_api::plugin_warn!("agent", "调度群聊 {room_adr} 失败：{error}");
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
        room_adr: &str,
    ) -> Result<(), String> {
        if self.group.deleted.lock().await.contains(room_adr) {
            return Ok(());
        }
        let router = self.group_router().map_err(|error| error.to_string())?;
        let snapshot = read_room(&router, ctx, room_adr).await?;
        let latest = snapshot
            .messages
            .last()
            .map(|message| message.seq)
            .unwrap_or(snapshot.room.last_seq);
        // 派活封顶：最后一条人发言之后 agent 已经派够了活，就不再为新的点名
        // 唤醒下一个成员（见 [`MAX_AGENT_DISPATCHES`]）。人的消息与回执不受影响。
        let chain_closed = agent_dispatches_since_human(&snapshot.messages) >= MAX_AGENT_DISPATCHES;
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
            let agent = GroupAgent::from_summary(&summary).map_err(|error| {
                symbio_platform::kernel::plugin::PluginError::ValidationError(error).to_string()
            })?;
            if !agent.enabled {
                continue;
            }
            let member_adr = member_adr(&agent.id);
            if !snapshot.members.iter().any(|member| {
                member
                    .get("principal")
                    .and_then(|value| value.get("principal_adr"))
                    .and_then(Value::as_str)
                    == Some(member_adr.as_str())
            }) {
                continue;
            }
            live.insert(member_adr.clone());
            let persisted = self
                .read_watermark(&router, ctx, room_adr, &member_adr)
                .await;
            let key = (room_adr.to_string(), member_adr.clone());
            // 被 agent 点名、但因接力封顶而没有派发的那条消息（用于写可见说明）。
            let mut blocked_mention = None;
            let advance_without_round = {
                let mut states = self.group.states.lock().await;
                let state = states.entry(key.clone()).or_insert(RoomAgentState {
                    watermark: persisted,
                    running: false,
                });
                state.watermark = state.watermark.max(persisted);
                let unseen_from = state.watermark;
                let deliverable = snapshot
                    .messages
                    .iter()
                    .enumerate()
                    .any(|(index, message)| {
                        message.seq > unseen_from
                            && should_deliver(
                                &snapshot.messages,
                                index,
                                &member_adr,
                                agent.auto_reply,
                            )
                            && !(chain_closed && is_agent_dispatch(message))
                    });
                if state.running {
                    continue;
                }
                if deliverable {
                    state.running = true;
                    starts.push((key, agent, snapshot.clone(), unseen_from));
                    continue;
                }
                if chain_closed {
                    blocked_mention = snapshot
                        .messages
                        .iter()
                        .find(|message| {
                            message.seq > unseen_from
                                && message.principal.principal_adr != member_adr
                                && is_agent_dispatch(message)
                                && message.mentions.iter().any(|adr| adr == &member_adr)
                        })
                        .map(|message| message.seq);
                }
                // 没有该成员要处理的新消息：这些房间发言仍已「看过」。水位必须落盘，
                // 否则进程恢复或下一次通知会把同一条旧消息重新判成未读。
                latest > unseen_from
            };
            if !advance_without_round {
                continue;
            }
            let written = self
                .write_watermark(&router, ctx, room_adr, &member_adr, latest)
                .await;
            match &written {
                Ok(()) => {
                    let mut states = self.group.states.lock().await;
                    if let Some(state) = states.get_mut(&key) {
                        if !state.running {
                            state.watermark = state.watermark.max(latest);
                        }
                    }
                }
                Err(error) => {
                    symbio_plugin_api::plugin_warn!(
                        "agent",
                        "写入跳过消息的群聊水位失败（{room_adr} / {member_adr}）：{error}"
                    );
                }
            }
            // 接力封顶吃掉一条点名时必须可见：否则用户只看到两条 agent 客气地
            // 互相回不完，而不知道是哪一步断了。
            if written.is_ok() {
                if let Some(seq) = blocked_mention {
                    let detail = work_ref(&router, ctx, room_adr, &member_adr)
                        .await
                        .unwrap_or_default();
                    self.report_progress(
                        ctx,
                        room_adr,
                        &member_adr,
                        "error",
                        &format!(
                            "智能体之间的派活已达上限（同一条消息后 {MAX_AGENT_DISPATCHES} 次），seq={seq} 的点名没有派发；请人接手或再发一条消息。"
                        ),
                        &detail,
                    )
                    .await;
                }
            }
        }
        // 被 @ 但已经没有在线会话的智能体成员（会话被删除 / 打包 / 进程重启后未恢复）：
        // 消息永远送不到，用户得不到任何反馈。这里为该成员写一条一次性可见说明。
        for member in &snapshot.members {
            let Some(id) = member
                .get("principal")
                .and_then(|value| value.get("principal_adr"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            if !crate::identity::is_agent_adr(id) || live.contains(id) {
                continue;
            }
            let persisted = self.read_watermark(&router, ctx, room_adr, id).await;
            let key = (room_adr.to_string(), id.to_string());
            let mentioned = {
                let mut states = self.group.states.lock().await;
                let state = states.entry(key).or_insert(RoomAgentState {
                    watermark: persisted,
                    running: false,
                });
                state.watermark = state.watermark.max(persisted);
                let mentioned = snapshot.messages.iter().any(|message| {
                    message.seq > state.watermark
                        && message.principal.principal_adr != id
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
            let detail = work_ref(&router, ctx, room_adr, id)
                .await
                .unwrap_or_default();
            self.report_progress(
                ctx,
                room_adr,
                id,
                "error",
                "该成员当前不可用（会话已失效），请在群聊成员中重新添加",
                &detail,
            )
            .await;
        }
        for (key, agent, snapshot, unseen_from) in starts {
            let _guard = self.group.lifecycle.lock().await;
            if self.group.deleted.lock().await.contains(room_adr) {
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
            let ctx = ctx.fork();
            if let Some(workdir) = &agent.workdir {
                ctx.set(symbio_plugin_api::WORKDIR, workdir.clone());
            }
            let room_adr = room_adr.to_string();
            let task_key = key.clone();
            let task = tokio::spawn(async move {
                plugin
                    .run_group_agent(task_key, ctx, room_adr, agent, snapshot, unseen_from)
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
        room_adr: String,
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
            .run_group_agent_inner(&ctx, &room_adr, &agent, &snapshot, unseen_from)
            .await;
        if let Err(error) = &result {
            symbio_plugin_api::plugin_warn!(
                "agent",
                "群聊 {room_adr} 中的 {} 失败：{error}",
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
                if let Err(error) = self
                    .write_watermark(&router, &ctx, &room_adr, &member_adr(&agent.id), final_seq)
                    .await
                {
                    symbio_plugin_api::plugin_warn!("agent", "写入群聊水位失败：{error}");
                    succeeded = false;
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
            self.schedule_group(&ctx, &room_adr).await;
        }
    }

    async fn run_group_agent_inner(
        self: &Arc<Self>,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_adr: &str,
        agent: &GroupAgent,
        snapshot: &RoomSnapshot,
        unseen_from: u64,
    ) -> Result<u64, String> {
        let router = self.group_router().map_err(|e| e.to_string())?;
        let member_adr = member_adr(&agent.id);
        let detail_ref = work_ref(&router, ctx, room_adr, &member_adr).await?;
        self.report_progress(
            ctx,
            room_adr,
            &member_adr,
            "working",
            "正在读取群聊",
            &detail_ref,
        )
        .await;
        let prompt = build_prompt(agent, room_adr, snapshot, unseen_from);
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
            room_adr.to_string(),
            member_adr.clone(),
            agent.auto_reply,
            round_seq,
        ));
        let sink = Arc::new(
            round::VdfsSink::create(router.clone(), ctx.clone(), detail_ref.clone()).await?,
        );
        // 群消息当作用户输入交给模型：系统提示只放房间背景，本轮收到的消息
        // 进入 user 事实，模型会把它当作「发给我的消息」来处理。
        let delivery = build_delivery(agent, room_adr, snapshot, unseen_from);
        let seed = ChatNode {
            id: format!("prompt-{round_seq}"),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text(format!("{prompt}\n\n{delivery}"))),
            status: Some(NodeStatus::Completed),
            ..Default::default()
        };
        let input = round::RoundInput {
            scope: room_adr.to_string(),
            agent_id: agent.id.clone(),
            principal_adr: agent.principal_adr.clone(),
            member_adr: member_adr.clone(),
            round_seq,
            prompt,
            user_text: delivery,
            seed: Some(seed),
            room_adr: Some(room_adr.to_string()),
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
            let room_adr = room_adr.to_string();
            let member_adr = member_adr.clone();
            let detail_ref = detail_ref.clone();
            tokio::spawn(async move {
                while let Some(update) = progress_rx.recv().await {
                    // 轮次内部的进展状态是节点状态（`streaming` / `completed` / …），
                    // 成员进度只认 working / idle / error。不归一化的话，调度方看到的
                    // 永远是空的——「正在处理」只在 `working` 上显示，而轮次几乎全部
                    // 时间在报 `streaming`。
                    let (status, text) = match update.status.as_str() {
                        "failed" | "aborted" => ("error", update.text.clone()),
                        _ => ("working", "正在处理".to_string()),
                    };
                    plugin
                        .report_progress(&ctx, &room_adr, &member_adr, status, &text, &detail_ref)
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
                let replied = room_last_seq(&router, ctx, room_adr)
                    .await
                    .is_some_and(|seq| seq > snapshot.room.last_seq);
                if replied {
                    self.report_progress(ctx, room_adr, &member_adr, "idle", "已回复", &detail_ref)
                        .await;
                } else if was_dispatched(agent, snapshot, unseen_from) {
                    // 被点了名却没交东西：调度方看不见「它跑完了但什么也没说」才是最糟的
                    // ——真实模型上出现过程序员只发了内部思考、没调用 chat_send 就结轮，
                    // 主控只能一直等。写成一条可见的失败，调度方可以再派一次或换人。
                    self.report_progress(
                        ctx,
                        room_adr,
                        &member_adr,
                        "error",
                        "被点名后没有在房间里说任何话就结束了本轮（没有调用 chat_send）；可以再派一次或换人。",
                        &detail_ref,
                    )
                    .await;
                } else {
                    self.report_progress(
                        ctx,
                        room_adr,
                        &member_adr,
                        "idle",
                        "本轮结束",
                        &detail_ref,
                    )
                    .await;
                }
            }
            Err(error) => {
                self.report_progress(ctx, room_adr, &member_adr, "error", &error, &detail_ref)
                    .await;
                return Err(error);
            }
        }
        Ok(inbox.cursor().await)
    }

    async fn report_progress(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_adr: &str,
        member_adr: &str,
        status: &str,
        text: &str,
        detail_ref: &str,
    ) {
        let Ok(router) = self.group_router() else {
            return;
        };
        if let Err(error) = chat_protocol::call(
            &router,
            room_adr,
            chat_protocol::PROGRESS,
            json!({
                "principal_adr": member_adr,
                "status": status,
                "text": text.chars().take(4000).collect::<String>(),
                "detail_ref": detail_ref,
            }),
            ctx,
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
        room_adr: &str,
        principal_adr: &str,
    ) -> u64 {
        chat_protocol::call(
            router,
            room_adr,
            chat_protocol::WATERMARK_READ,
            json!({ "principal_adr": principal_adr }),
            ctx,
        )
        .await
        .ok()
        .and_then(|response| payload_as::<Value>(response).ok())
        .and_then(|value| value.get("last_seq").and_then(Value::as_u64))
        .unwrap_or_default()
    }

    async fn write_watermark(
        &self,
        router: &Arc<dyn Plugin>,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_adr: &str,
        principal_adr: &str,
        last_seq: u64,
    ) -> Result<(), String> {
        let response = chat_protocol::call(
            router,
            room_adr,
            chat_protocol::WATERMARK_WRITE,
            json!({ "principal_adr": principal_adr, "last_seq": last_seq }),
            ctx,
        )
        .await
        .map_err(|error| error.to_string())?;
        payload_as::<Value>(response)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn cancel_group_room(&self, room_adr: &str) -> usize {
        let tasks = {
            let _guard = self.group.lifecycle.lock().await;
            self.group.deleted.lock().await.insert(room_adr.to_string());
            let mut tasks = self.group.tasks.lock().await;
            let keys = tasks
                .keys()
                .filter(|(room, _)| room == room_adr)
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
                    "等待群聊 {room_adr} 任务退出失败：{error}"
                ),
            }
        }
        count
    }

    pub(crate) async fn delete_group_room_work(&self, room_adr: &str) {
        self.cancel_group_room(room_adr).await;
        self.group
            .states
            .lock()
            .await
            .retain(|(room, _), _| room != room_adr);
    }

    /// 装配后的恢复：把已有房间里还没接上的成员重新排一轮。
    pub(crate) async fn recover_group_rooms(self: &Arc<Self>, ctx: &Arc<dyn PluginInvokeRequest>) {
        let Ok(router) = self.group_router() else {
            return;
        };
        let Ok(rooms) = chat_protocol::call(&router, "chat", chat_protocol::ROOMS, json!({}), ctx)
            .await
            .and_then(|response| payload_as::<Vec<Value>>(response).map_err(Into::into))
        else {
            return;
        };
        for room in rooms {
            let Some(room_adr) = room.get("room_adr").and_then(Value::as_str) else {
                continue;
            };
            let room_adr = room_adr.to_string();
            let plugin = self.clone();
            let ctx = ctx.clone();
            tokio::spawn(async move {
                plugin.schedule_group(&ctx, &room_adr).await;
            });
        }
    }
}

/// `chat_send` 发送前的硬闸：人开口之前，房间里智能体连续发言已经够多就不再接受。
pub(crate) async fn agent_speech_budget_left(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    room_adr: &str,
) -> Result<usize, String> {
    let snapshot = read_room(router, ctx, room_adr).await?;
    Ok(MAX_AGENT_SPEECH_PER_TURN.saturating_sub(agent_speech_since_human(&snapshot.messages)))
}

async fn work_ref(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    room_adr: &str,
    principal_adr: &str,
) -> Result<String, String> {
    let response = chat_protocol::call(
        router,
        room_adr,
        chat_protocol::WORK_REF,
        json!({ "principal_adr": principal_adr }),
        ctx,
    )
    .await
    .map_err(|error| error.to_string())?;
    let value = payload_as::<Value>(response).map_err(|error| error.to_string())?;
    value
        .get("detail_ref")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "chat.work_ref 未返回 detail_ref".to_string())
}

/// 群聊背景：成员、规则和更早的历史，放在系统提示里。
fn build_prompt(
    agent: &GroupAgent,
    room_adr: &str,
    snapshot: &RoomSnapshot,
    unseen_from: u64,
) -> String {
    let self_id = member_adr(&agent.id);
    let mut history = Vec::new();
    let mut history_bytes = 0usize;
    for (index, message) in snapshot.messages.iter().enumerate().rev() {
        if message.seq > unseen_from && message.principal.principal_adr != self_id {
            continue;
        }
        let handback = handback_dispatcher(&snapshot.messages, index) == Some(self_id.as_str());
        let line = message_line(message, &self_id, handback);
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
        let Some(id) = principal.get("principal_adr").and_then(Value::as_str) else {
            continue;
        };
        let title = principal.get("title").and_then(Value::as_str).unwrap_or(id);
        let tag = if id == self_id {
            "，你"
        } else if crate::identity::is_agent_adr(id) {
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
        // 成员进度是「它现在能不能马上接活」的唯一来源：调度方在派活前要能看见
        // 谁正忙（新消息会插进它当前轮次，不丢），谁上一轮失败了（可以再派一次）。
        // 人没有进度条目 —— 缺 `progress` 就是不显示状态，不是「空闲」的同义词。
        let state = match member
            .get("progress")
            .and_then(|value| value.get("status"))
            .and_then(Value::as_str)
        {
            Some("working") => "· 正在处理",
            Some("error") => "· 上一轮失败",
            _ => "",
        };
        roster.push(format!("- {id}（{title}{tag}{description}）{state}"));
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
         你正在参与群聊「{title}」（房间 id：{room_adr}）。\
         群消息会作为用户消息发给你；需要回复时调用 chat_send 工具发送到这个群聊。\n\
         本房间共有 {members} 位成员：\n{roster}\n\n\
         判断是否要发言：只有你和对方两人时，对方的发言通常就是直接对你说的；\
         多人房间里，没有点名你的消息可能是在对别人说话，按需要决定是否发言。\
         点名是调度边界：只点了别的智能体的消息不会送给你；智能体之间没有点名的发言也不会触发新一轮。
\
         成员后面的「正在处理」表示它这一轮还没结束：此时点名它不会丢消息，消息会插进它当前轮次；
\
         「上一轮失败」表示它的上一轮出错过，可以再派一次；没有状态后缀的成员现在可以直接接活。
\
         多个智能体在场时先看消息点名了谁：点名了别的智能体就让它接，不要替它回答；
\
                  需要别人协助或交接工作时，必须在 chat_send 的 mentions 中填写对方的完整主体地址，不要只在正文写 @名字；任务完成后简短说明结果；\
         交接是有去有回的：接手者做完后的第一条发言会作为「回执」自动送到派活人那里，所以接手者直接说结果就行，不用回点派活人；\
         派活人收到回执后直接进入下一步或收尾；活全部完成、没有新任务时给一句总结就结束本轮，不要再点名——\
         不要发「收到」「已确认」「请确认完成」这类没有新内容的话，也不要要求对方回执确认：\
         真实模型上两个成员就是这样把「确认已交付」来回刷到十几条。\
         智能体之间的派活有上限（同一条消息之后最多 8 次），超过后点名不再派发（只给被点名者写一条说明）；\
         连续发言也有上限（同一条消息之后最多 16 条），到顶后 chat_send 会被拒绝。\
         如果人把一件多步任务交给你负责（例如“你来安排”“你盯着完成”），把自己当负责人：先拆成几步，\
         按顺序一次派一件事给最合适的成员，收到回执再派下一步；卡住或需要决策时告诉人，不要自己重复同一件事。\
         人明确要求多个角色（例如开发者、测试员）时，先逐项核对角色是否都已落实：邀请或创建任何成员之前先调用 chat_members 的 list；\
         候选中有职责匹配的已有智能体就优先 invite，确实缺少该角色时才 create_and_invite。每个角色只落实一次，\
         派活时按对方职责写清任务，不要把刚创建的测试员当成开发者，也不要把同一实现反复派给多人。\
         被点名接活时，这一轮就是把这件事做完：直接在工作目录里动手（写文件、跑命令），做完用 chat_send 汇报；\
         群聊里的交接只走 chat_send 的 mentions——不要另起私有子会话复制同样的活，那样结果不在房间里，也没人收到回执。\
         chat_members 的 create_and_invite 必须写清 title、description、instructions；拿到完整 agent_adr 后再用 chat_send 点名派活；\
         不要重复创建职责相同的成员，也不要凭空编造成员地址。\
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
    room_adr: &str,
    snapshot: &RoomSnapshot,
    unseen_from: u64,
) -> String {
    let self_id = member_adr(&agent.id);
    let mut delivered = Vec::new();
    let mut delivered_bytes = 0usize;
    for (index, message) in snapshot.messages.iter().enumerate().rev() {
        if message.seq <= unseen_from
            || !should_deliver(&snapshot.messages, index, &self_id, agent.auto_reply)
        {
            continue;
        }
        let handback = handback_dispatcher(&snapshot.messages, index) == Some(self_id.as_str());
        let line = message_line(message, &self_id, handback);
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
        "你收到群聊「{title}」（房间 id：{room_adr}）发给你的消息：\n{delivered}\n\n\
         请处理这些消息。需要回复时，调用 chat_send 工具发送到这个群聊：可以一次发送多条，\
         也可以用 quote 引用某条消息（用消息行方括号里的 id），用 mentions 点名成员（用括号里的主体 id）。
\
         如果你同时还在其它群聊，那些房间的消息会各自单独送达，不在本条里；本轮回复只发到本房间。\
         需要另一个智能体接手时，用 chat_send 的 mentions 点名它的完整主体地址；没有点名的智能体消息不会唤醒它。\
         带「派活回执」的是你派出去的活的结果：接手者做完直接说一句就会回到你这里，不用让它回点你；\
         验收后继续派下一步或直接收尾，不要再为了确认、致谢去点它。\
         不需要回复就直接结束本轮——不要输出 [NO_REPLY] 之类的占位符，也不要复述工具调用过程。",
        title = snapshot.room.title,
        room_adr = room_adr,
        delivered = delivered
    )
}

fn message_line(message: &RoomMessage, self_id: &str, handback: bool) -> String {
    let text: String = message.text.chars().take(4000).collect();
    let mut marks = Vec::new();
    if let Some(quote) = &message.quote {
        marks.push(format!("引用 {quote}"));
    }
    if handback {
        marks.push("派活回执".into());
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
        message.id, message.principal.title, message.principal.principal_adr, marks, text
    )
}

async fn read_room(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    room_adr: &str,
) -> Result<RoomSnapshot, String> {
    let response = chat_protocol::call(router, room_adr, chat_protocol::SNAPSHOT, json!({}), ctx)
        .await
        .map_err(|e| format!("读取群聊快照失败：{e}"))?;
    payload_as::<RoomSnapshot>(response).map_err(|e| format!("解析群聊快照失败：{e}"))
}

async fn room_last_seq(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    room_adr: &str,
) -> Option<u64> {
    read_room(router, ctx, room_adr)
        .await
        .ok()
        .map(|snapshot| snapshot.room.last_seq)
}

#[cfg(test)]
#[path = "mod.test.rs"]
mod tests;
