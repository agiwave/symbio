//! 广播出口：把「状态收敛 + 变更投递」集中到一处。
//!
//! 只有一个出口，只做**投递**，不含业务判定：
//! [`Convergence::emit_agent_state`]：**智能体运行态的唯一出口**——写运行态 → 发一条
//! VDFS 变更（`<aid>` 上 `data` = 全量节点视图，与 `stat` 同源构造 → 消费端零回读）。
//!
//! 它住在 [`Convergence`]（收敛手柄）上而不是 `AgentPlugin` 上：调用方要的是收敛能力，
//! 不是整个插件。
//!
//! ## 为什么运行态要经 VDFS 变更而不是事件
//!
//! 见 `docs/105-node-state-streaming.md`：状态是**节点的属性**，因此幂等、
//! 可交换、丢一次不影响正确性——消费端回读 `stat` 即得当前值；而事件是增量的、
//! 有顺序的（`busy` 与 `idle` 谁先到决定 UI 对错）。随载荷下发的视图是**调用
//! 那一刻**从权威源构造的（与 `stat` 同一构造点），不是缓存副本——幂等不受影响。
//!
//! ## `kind = "agent"` 事件频道已废除
//!
//! 智能体域原先还往事件总线发一整套 `StreamEvent` 帧（`Status` / `Error` / `Abort`
//! / 消息 `Update`），供**进程内**消费者（子智能体转播、CLI）使用。那两个消费者
//! 现已改订阅 VDFS 变更（`kind = "vdfs"` 一频道），端口随之关闭：
//! 后端只发 VDFS 一条频道，`event_bus` 退化为「VDFS 变更的传输层」。
//! 漏掉这条的人会重新长出一条与 VDFS 并行的第二真相——那正是本次要废除的东西。
//!
//! 可见性：两个出口都在 [`Convergence`] 上，`pub(crate)`（宿主与执行期出口都是同一插件内
//! 的持有者）。

use super::active::ActiveAgentState;
use super::chat_agent::Carrier;
use super::declarations::{CHAT_VOCAB, MESSAGE_VOCAB};
use super::plugin::{agent_node, AgentRuntime, OUTCOME_ABORTED, OUTCOME_COMPLETED};
use super::transcript::publish::append_and_publish;
use super::types::AgentSummary;
use serde_json::Value;
use std::sync::Arc;
use symbio_platform::kernel::chat::chat_node as cm;
use symbio_platform::kernel::event::{Entity, Event, Verb};
use symbio_platform::kernel::plugin::PluginError;
use symbio_platform::kernel::vdfs::VdfsNode;
use symbio_platform::sdk::authz::PRINCIPAL_MAIN;
use symbio_platform::sdk::plugin::fact_source::FactSource;
use symbio_plugin_api::events::{
    EVENT_ARTIFACT_ADDED, EVENT_AUTHZ_GRANTED, EVENT_CHAT_ASSISTANT_FALLBACK,
    EVENT_CHAT_ASSISTANT_FINAL, EVENT_USER_ANSWER, EVENT_USER_MESSAGE,
};
use symbio_plugin_api::FactDraft;

/// 智能体运行态的一次变化。
///
/// 用枚举而不是 `(status: &str, error: Option<String>)` 两个参数：后者允许
/// "`busy` 还带着上次的错误"这种非法组合存在，而它的表现是**静默的**——
/// 前端会同时显示"处理中"和"上次失败"。
pub enum AgentStateChange {
    /// 新一轮开始（上一轮的结局随之作废）
    Working,
    /// 一轮结束：正常 / 用户中止 / 以错误结束
    Finished {
        outcome: &'static str,
        error: Option<String>,
    },
}

/// 智能体**收敛**手柄：把一个智能体的运行态与终态落到它身上所需的那四样。
///
/// ## 为什么是手柄而不是插件（ 前置 P2）
///
/// 收敛这件事的调用方是智能体动作（开轮 / 收轮 / 中止收口）——它们要的就是
/// 「打开智能体（存储 + 配置）+ 取智能体摘要（存储）+ 取运行态（名册）+ 写进这一份
/// 智能体状态并发一帧」，把整个插件背进来既多于所需，又把 provider 注册与路由
/// 一起钉住。
///
/// `store` 是**同一个** `OnceCell`（不是解析好的 store）：存储的懒初始化只有一条路，
/// 由 [`super::store::resolve_store`] 承载，插件与手柄共用这一个格子。
#[derive(Clone)]
pub(crate) struct Convergence {
    store: Arc<tokio::sync::OnceCell<Arc<super::store::AgentStore>>>,
    dir: std::path::PathBuf,
    config: Arc<tokio::sync::RwLock<super::config::AgentConfig>>,
    active: Arc<super::active::ActiveAgentManager>,
}

impl Convergence {
    pub(crate) fn new(
        store: Arc<tokio::sync::OnceCell<Arc<super::store::AgentStore>>>,
        dir: std::path::PathBuf,
        config: Arc<tokio::sync::RwLock<super::config::AgentConfig>>,
        active: Arc<super::active::ActiveAgentManager>,
    ) -> Self {
        Self {
            store,
            dir,
            config,
            active,
        }
    }

    pub(crate) async fn get_store(&self) -> Result<Arc<super::store::AgentStore>, PluginError> {
        super::store::resolve_store(&self.store, &self.dir).await
    }

    /// 打开智能体引擎（存储 + 配置 + id）——`AgentPlugin::open_chat_agent` 的实现就在这里，
    /// 那里只是门面。
    pub(crate) async fn open_chat_agent(
        &self,
        agent_id: &str,
    ) -> Result<Arc<super::chat_agent::PersistentChatAgent>, PluginError> {
        let store = self.get_store().await?;
        Ok(Arc::new(super::chat_agent::PersistentChatAgent::new(
            agent_id.to_string(),
            self.config.clone(),
            store,
        )))
    }

    /// 智能体运行态变化的**唯一出口**。
    ///
    /// 两件事，顺序写死：
    /// 1. **写运行态**——`list` / `stat` 的数据源（与本函数因此同源）；
    /// 2. **发一条 VDFS 变更**（`<aid>` 上 `data` = 全量节点视图）——消费端
    ///    零回读就地收敛；视图与 `stat` 同源（`agent_node`），口径必然一致。
    ///
    /// 漏掉第 2 步，UI 会永久停在旧状态（角标不转、停止按钮不出现/不消失），
    /// 且没有任何机制会纠正它。
    ///
    /// ## 视图从哪来
    ///
    /// 调用本函数前运行态刚写完，此时经 `agent_node`（与 `list` / `stat` 同一
    /// 构造点）取视图——它读的是**同一份** `ActiveAgentStateInner`，因此发出去
    /// 的就是「此刻的状态」，不是过期副本。智能体已被删时取不到视图，退化为
    /// 无载荷变更（回读 `NotFound` 即收敛）。
    ///
    /// ## 与消息变更的关系：同一条频道，不靠顺序
    ///
    /// 两者都投到同一条事件总线频道（消息投 `<根>/agent/<aid>/message/<mid>`、
    /// 运行态投 `<根>/agent/<aid>`）。到达顺序**没有**机制保证，也**不需要**：
    /// `ChatNode.seq` 决定显示顺序（节点属性），而「本轮是否结束」由智能体节点
    /// 自己的 `status` 决定——消费端回读即得，不依赖谁先到。
    ///
    /// 调用时机：本轮**最后一条**消息帧之后（收尾 / 中止的落点由动作层决定，
    /// 本函数只负责写运行态并投递）。
    pub(crate) async fn emit_agent_state(
        &self,
        state: &Arc<ActiveAgentState>,
        change: AgentStateChange,
    ) {
        // 运行态写路径各只有一个方法（单写者）——见 `active.rs` 的
        // 「运行态的写路径」：写点散回调用方就会重新长出双写面。
        let AgentStateChange::Finished { outcome, error } = change else {
            state.begin_turn().await;
            // 开轮即把**流式进度**的投递接上：此后这一轮的每条消息帧都会顺带
            // 检查「该不该再发一次『这个智能体在动』」（见 `Transcript::maybe_emit_progress`）。
            // 绑定是幂等的，重复开轮只是换同一份工厂。
            self.bind_progress(state).await;
            let rt = self.active.runtime_of(&state.agent_id, None).await;
            self.emit_agent_view(state, &rt).await;
            return;
        };
        // 终态视图直接取迁移入参，不重读事实；先投递再释放轮次，后一轮 Working 不可能越过它。
        let rt = AgentRuntime::finished(outcome, error.clone());
        self.emit_agent_view(state, &rt).await;
        state.finish_turn(outcome, error.clone()).await;
    }

    /// 运行态变更挂在智能体叶子 `<aid>` 上，`data` = 全量节点视图。
    /// 智能体已被删时退化为无载荷变更，消费端回读 `stat` 得到 `NotFound`。
    async fn emit_agent_view(&self, state: &ActiveAgentState, rt: &AgentRuntime) {
        let node = self.agent_view(state, rt).await;
        state.transcript.lock().await.emit_agent_state(node);
    }

    /// 把一个智能体转写接上**流式进度**的投递（幂等）。
    ///
    /// 开轮时调用（见 [`Self::emit_agent_state`] 的 `Working` 分支）：此后这一轮
    /// 的每条消息帧都会顺带检查「该不该再发一次『这个智能体在动』」。绑定的是两份
    /// **同步只读**的闭包——载荷工厂（折全量节点视图）与工作态查询（投递闸），
    /// 它们都不跨异步运行时，因此可以在持着转写 `Mutex` 的上下文里被调用。
    ///
    /// 重复绑定只是换同一份工厂（工厂是无状态闭包，捕获的是 `Convergence` 与
    /// `agent_id`），因此开轮 / 重开轮都经这里，不必各自记得"先解绑"。
    async fn bind_progress(&self, state: &Arc<ActiveAgentState>) {
        let view = self.progress_view_factory(state.agent_id.clone());
        let working = self.working_query(state.agent_id.clone());
        let mut tr = state.transcript.lock().await;
        tr.bind_progress_view(view);
        tr.bind_working_query(working);
    }

    /// 折一份**此刻**的全量节点视图（与 `stat` 同一构造点 `agent_node`）。
    ///
    /// 智能体已被删 / 存储取不到 ⇒ `None`（消费端回读 `NotFound` 即收敛）。
    async fn agent_view(&self, state: &ActiveAgentState, rt: &AgentRuntime) -> Option<VdfsNode> {
        let summary = match self.get_store().await {
            Ok(store) => match store.load_agent_checked(&state.agent_id).await {
                Ok(Some(agent)) => Some(AgentSummary::of(&agent)),
                _ => None,
            },
            Err(_) => None,
        };
        summary.map(|s| agent_node(&s, rt))
    }

    /// **流式进度帧**的载荷工厂（绑定到智能体的转写上，见
    /// [`Transcript::bind_progress_view`]）。
    ///
    /// 与开轮 / 收轮的运行态帧**同形**（`<根>/agent/<aid>` 上 `data` = 全量
    /// 节点视图），因此消费端零回读、幂等落地——不新增任何线上契约。
    ///
    /// ## 为什么是**同步只读**
    ///
    /// 工厂在持着转写 `Mutex` 的同步上下文里被调用（`Transcript::maybe_emit_progress`），
    /// 任何 await 都可能与其他持锁路径互等。因此：
    /// - 运行态走名册的 `runtime_snapshot`（`try_read`，取不到即按忙回答）；
    /// - 视图走 store 的 `summary_sync`（同步读 `agent.json`，与消息量无关）。
    ///
    /// 视图取不到（智能体已删 / 存储不可用）⇒ `None` ⇒ 退化为无载荷变更，
    /// 与资源信号同一条收敛规则。
    ///
    /// ## 最新流文本：列表第二行的实时来源
    ///
    /// 入参 `preview` 是转写侧从**内存图**折出的最新流文本（与持久摘要同一折叠，
    /// 见 `Transcript::latest_preview`）。列表是缩小版窗口，第二行应显示**最新流
    /// 信息**：`Some` 时覆盖视图的 `description`，`None`（流式尚无正文）时保留
    /// 持久摘要——不凭空清空第二行。
    pub(crate) fn progress_view_factory(
        &self,
        agent_id: String,
    ) -> super::transcript::ProgressViewFactory {
        let convergence = self.clone();
        Arc::new(move |preview| {
            let rt = convergence.active.runtime_snapshot(&agent_id);
            let store = convergence.store_blocking();
            let mut summary = store.and_then(|store| store.summary_sync(&agent_id))?;
            if let Some(text) = preview {
                summary.summary = Some(text);
            }
            Some(agent_node(&summary, &rt))
        })
    }

    /// **工作态查询**（绑定到智能体的转写上，见 [`Transcript::bind_working_query`]）：
    /// 进度帧的投递闸。同步只读（名册 `try_read`），不跨异步运行时。
    ///
    /// 空闲 ⇒ 不发进度帧：本轮已收束，终态帧已把结局交代清楚。
    /// 取不到（名册里没有 / 锁被写者持有）⇒ 按忙回答——宁可多投一帧，不可漏投。
    pub(crate) fn working_query(&self, agent_id: String) -> Arc<dyn Fn() -> bool + Send + Sync> {
        let convergence = self.clone();
        Arc::new(move || convergence.active.runtime_snapshot(&agent_id).working)
    }

    /// 进度帧工厂用的**同步**存储句柄：`OnceCell` 已就绪时取它，否则 `None`。
    ///
    /// 不用 `blocking_lock().now_or_later()` 之外的任何 await 路径——工厂的
    /// 调用上下文是同步的（见 [`Self::progress_view_factory`]）。`OnceCell`
    /// 未就绪（智能体还没被打开过）时返回 `None`，进度帧退化为无载荷信号。
    fn store_blocking(&self) -> Option<Arc<super::store::AgentStore>> {
        self.store.get().cloned()
    }

    pub(crate) async fn finish_agent_state(
        &self,
        agent_id: &str,
        outcome: &'static str,
        error: Option<String>,
    ) {
        let state = self.active.get_or_create(agent_id).await;
        self.emit_agent_state(&state, AgentStateChange::Finished { outcome, error })
            .await;
    }

    /// 已落下开轮事实、但轮首装配失败：补一条轮级失败收束，再走同一投影路径。
    pub(crate) async fn record_round_open_failure(
        &self,
        agent_id: &str,
        user_seq: u64,
        source: &dyn FactSource,
        error: String,
    ) -> Result<(), PluginError> {
        let events = source.range(0);
        let Some(user) = events.iter().find(|event| {
            event.kind == EVENT_USER_MESSAGE && event.seq.map(|seq| seq.value()) == Some(user_seq)
        }) else {
            return Err(PluginError::NotFound(format!(
                "智能体 {agent_id} 中没有序号 {user_seq} 的开轮事实"
            )));
        };
        let root_id = user.event_id.clone();
        if events.iter().any(|event| {
            event.kind == EVENT_CHAT_ASSISTANT_FALLBACK
                && event.payload.get("root_id").and_then(Value::as_str) == Some(root_id.as_str())
        }) {
            return Ok(());
        }
        source
            .append(
                PRINCIPAL_MAIN.to_string(),
                FactDraft {
                    key: format!("{EVENT_CHAT_ASSISTANT_FALLBACK}:{root_id}"),
                    kind: EVENT_CHAT_ASSISTANT_FALLBACK.to_string(),
                    entity: Entity::Scope,
                    verb: Verb::Closed,
                    payload: serde_json::json!({
                        "root_id": root_id,
                        "status": "failed",
                        "reason": "fallback",
                        "detail": error,
                        "text": "",
                        "principal": PRINCIPAL_MAIN,
                    }),
                    produced_by: Some(user_seq),
                },
            )
            .map_err(|error| {
                PluginError::InternalError(format!("开轮失败收束落格失败: {error}"))
            })?;
        Ok(())
    }

    /// 等本轮驱动空闲后，必要时补开轮失败收束，再投影同一轮终态。
    pub(crate) async fn settle_round(
        &self,
        agent_id: &str,
        user_seq: u64,
        source: &dyn FactSource,
        drive: Option<&Arc<dyn symbio_platform::sdk::drive::DriveEntry>>,
        opening_error: Option<String>,
    ) -> Result<bool, PluginError> {
        if let Some(entry) = drive {
            // 驱动的推进状态按**地址**建键（`DriveTarget.agent_adr`）：这里必须
            // 交同一把键，否则等到的是另一份永远空闲的状态，收轮会在驱动还在跑
            // 时提前投影、然后因没有终答而提前退出——智能体永远停在 working。
            entry.settled(&crate::identity::agent_adr(agent_id)).await;
        }
        if let Some(error) = opening_error {
            self.record_round_open_failure(agent_id, user_seq, source, error)
                .await?;
        }
        self.project_final_turn(agent_id, user_seq, source, drive)
            .await
    }

    /// 该开轮事实的终答事实 → 转写节点，并收束本轮；没有终答 ⇒ `false`（不投影）。
    ///
    /// 配对靠**事实身份**：由 `user.message` 的 `seq` 取回它的 `event_id`，
    /// 再找载荷 `root_id` 指向它的那条终答——不再拿轮号当键。
    /// 节点由 `rebuild` 从**同一条事实**折出（读路径与写路径同一个折叠）。幂等：
    /// 同一条事实再投影一次时，`apply` 见到节点已存在会跳过（不重复追加）。
    ///
    /// `drive` 是**本部署根**的驱动实例（智能体插件经 `drive_entry` 取，收轮任务用
    /// 开轮时绑好的那一份）。这里刻意不读进程级 `declared_drive_entry()`：那是
    /// 主根的一份，子智能体容器的智能体等它会等到别人的空闲上（t29 / ）。
    pub(crate) async fn project_final_turn(
        &self,
        agent_id: &str,
        user_seq: u64,
        source: &dyn FactSource,
        drive: Option<&Arc<dyn symbio_platform::sdk::drive::DriveEntry>>,
    ) -> Result<bool, PluginError> {
        let events = source.range(0);
        let user = events
            .iter()
            .find(|e| {
                e.kind == EVENT_USER_MESSAGE && e.seq.map(|seq| seq.value()) == Some(user_seq)
            })
            .cloned();
        // 终答一落格就踢起一轮驱动，让本轮编码 / 收束贡献都在本轮之内落格（ / t29）。
        // 之后的记忆巩固**不在这里**：它的格位是债（ 订正），由 memory 端口的
        // 执行体在看见本轮 `memory.encoded` 之后自己还，智能体不留调用点。
        if let Some(entry) = drive {
            // 与 `settle_round` 同一把键：驱动状态按地址建键，见彼处的说明。
            entry.settled(&crate::identity::agent_adr(agent_id)).await;
        }
        let events = source.range(0);
        let Some(user) = user else {
            return Ok(false);
        };
        let Some(final_event) = events
            .iter()
            .rev()
            .find(|e| {
                e.kind == EVENT_CHAT_ASSISTANT_FINAL
                    && e.payload.get("root_id").and_then(Value::as_str) == Some(&user.event_id)
            })
            .cloned()
        else {
            // 没有终答：若本轮落了「等用户动作」的产物，本轮就停在卡片上。
            // 这是 interactive 档的正常收束形态（审批卡 / 子智能体冒泡）——运行器
            // 不再推进工具循环，CLI 也据此以退出码 0 结束。归本轮靠 seq：只看
            // 开轮事实之后的这一段，前一轮没答复的卡不会误判。
            let waiting_events: Vec<_> = events
                .iter()
                .filter(|e| e.seq.is_some_and(|seq| seq.value() > user_seq))
                .cloned()
                .collect();
            let waiting_on_user = waits_for_user(&waiting_events);
            // 发言闸拒也是**正常收束**：终答格被拒 ⇒ 不落 `final`，但轮
            // 照样了结——拒绝是记录层的结论，不是静默中断。判据按**格位 + 语音键**
            // 认：写侧闸的否定事实落在 `(Scope, Asserted)`、载荷
            // `key = chat.assistant.final`，`root_id` 归属本轮。名字是写方的私有拼写，
            // 智能体不再按名字取。
            // 没有这一支，智能体停在 `working`、CLI 等不到收束（t73 的 B 侧）。
            let speech_denied = waiting_events.iter().any(|e| {
                CHAT_VOCAB.denies_speech(e)
                    && e.payload.get("root_id").and_then(Value::as_str)
                        == Some(user.event_id.as_str())
            });
            if !waiting_on_user && !speech_denied {
                // 失败也要收束：本轮落了 `failed`（模型 / 工具失败）却没有终答事实，
                // 就没有任何节点承载「这一轮怎么结束的」——智能体停在 working、CLI
                // 等不到收束。这里补一条**失败终态**：正文取 `failed` 的可读原因，
                // 与卡片 / 终答走同一条折叠 + 发布（同一个 closer、同一份事实源，
                // 不新增契约、不新增写点）。
                let failed = waiting_events
                    .iter()
                    .rev()
                    .find(|e| e.kind == symbio_plugin_api::EVENT_FAILED)
                    .cloned()
                    .or_else(|| {
                        waiting_events
                            .iter()
                            .rev()
                            .find(|e| e.kind == EVENT_CHAT_ASSISTANT_FALLBACK)
                            .cloned()
                    });
                let Some(failed) = failed else {
                    return Ok(false);
                };
                // 环侧失败格的键是 `reason`（`ring/engine.rs` 的 `failed` 载荷），
                // 执行体自己落的那条用 `why`；轮首装配失败用已有的 fallback `detail`。
                let why = failed
                    .payload
                    .get("detail")
                    .or_else(|| failed.payload.get("reason"))
                    .or_else(|| failed.payload.get("why"))
                    .and_then(Value::as_str)
                    .unwrap_or("模型调用失败")
                    .to_string();
                // 中止不是失败（中止与失败只在 `status` 上区分）。
                // 中止只落终答格（`status: "aborted"`），**不落兜底、不推失败节点**
                // ——那两条会把「用户按下停止」说成错误，也会把中止样本记进兜底率。
                let aborted = failed.payload.get("status").and_then(Value::as_str)
                    == Some("aborted")
                    || why == "aborted";
                if aborted {
                    let root_id = user.event_id.as_str();
                    // 正文取 `failed` 折出的半截（`output_payload` 的 `answer`），与
                    // 正文节点同源；没有半截（派发前就中止）则为空串。
                    let text = failed
                        .payload
                        .get("answer")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let has_final = events.iter().any(|e| {
                        e.kind == EVENT_CHAT_ASSISTANT_FINAL
                            && e.payload.get("root_id").and_then(Value::as_str) == Some(root_id)
                    });
                    if !has_final {
                        // 终答格是这一轮的**持久收束证据**：重启后 `runtime` 按
                        // `final.status` 判 `outcome=aborted`（映射已有）。
                        source
                            .append(
                                PRINCIPAL_MAIN.to_string(),
                                FactDraft {
                                    key: format!("{EVENT_CHAT_ASSISTANT_FINAL}:{root_id}"),
                                    kind: EVENT_CHAT_ASSISTANT_FINAL.to_string(),
                                    entity: Entity::Scope,
                                    verb: Verb::Closed,
                                    payload: serde_json::json!({
                                        "root_id": user.event_id,
                                        "status": "aborted",
                                        "reason": "interrupted",
                                        "text": &text,
                                        "answer": &text,
                                        // 正文身份与模型端口交回的同源（`{root}-text`）：
                                        // 中止前已流过正文时，`failed` 折出的节点与它同 id，
                                        // 重建按 id 合成一条，不会多出第二个 aborted。
                                        "answer_id": format!("{root_id}-text"),
                                        "principal": PRINCIPAL_MAIN,
                                        // 对话面标记：与正常终答同一个键。
                                        // 中止轮不写正文节点时（`text` 为空）这一轮只剩
                                        // 用户节点上的 `aborted` 交代——不再发一条空正文。
                                        "meta": { "surface": "reply", "reason": "interrupted" },
                                    }),
                                    produced_by: Some(user_seq),
                                },
                            )
                            .map_err(|e| {
                                PluginError::InternalError(format!("中止收束落格失败: {e}"))
                            })?;
                    }
                    // 终答格刚落格：重建要**看得见它**。只折写前那段快照，首读为空、
                    // 重启后又出现——同一轮两条命。重读本段事实再折，与落库面同源。
                    let fresh = source.range(0);
                    let fresh_waiting: Vec<_> = fresh
                        .iter()
                        .filter(|e| e.seq.is_some_and(|seq| seq.value() > user_seq))
                        .cloned()
                        .collect();
                    // 正文节点全部由 `rebuild` 从事实折出：中止前已流过正文时来自
                    // `failed` 的半截，否则来自刚落格的终答（同 id，合一条）。
                    // 中止不推 `failed:` 节点（那是失败路径）。
                    let nodes: Vec<cm::ChatNode> =
                        crate::rebuild::rebuild(&fresh_waiting, &CHAT_VOCAB, &MESSAGE_VOCAB)
                            .into_iter()
                            .map(|mut node| {
                                node.seq = None;
                                node
                            })
                            .collect();
                    if !nodes.is_empty() {
                        let agent = self.open_chat_agent(agent_id).await?;
                        append_and_publish(
                            &agent,
                            nodes,
                            Carrier::Runner,
                            &self.active,
                            agent_id,
                            PRINCIPAL_MAIN,
                        )
                        .await?;
                    }
                    let state = self.active.get_or_create(agent_id).await;
                    self.emit_agent_state(
                        &state,
                        AgentStateChange::Finished {
                            outcome: super::plugin::OUTCOME_ABORTED,
                            error: None,
                        },
                    )
                    .await;
                    return Ok(true);
                }
                // 兜底格（`chat.assistant.fallback`）：本轮没有终答、以失败收束时，
                // 除「哪一步坏了」之外还必须有一条**轮级收束事实**——`slo.fallback`
                // 按它算兜底率，`runtime` 按它判结局（两处声明都在，缺的只是写方，t47）。
                //
                // **与环的 `failed` 的关系**：环的 `failed` 是执行事实（哪个端口、
                // 为什么），先落；这一格是智能体对**这一轮**的收束，后落，两者不重复
                // ——前者回答「哪一步坏了」，后者回答「这一轮以什么结束」。
                // 键按轮固定并在写前查重：重入（CLI 投影 / 后台收轮重复调用）每轮
                // 至多写一条。
                let root_id = user.event_id.as_str();
                let has_fallback = events.iter().any(|e| {
                    e.kind == EVENT_CHAT_ASSISTANT_FALLBACK
                        && e.payload.get("root_id").and_then(Value::as_str) == Some(root_id)
                });
                if !has_fallback {
                    // 两个收轮路径并发（CLI 的 `agent/project` 与后台收轮）：
                    // 两者都用同一个按轮固定的幂等键，后到的拿到 `Duplicate`。
                    // 「已经有兜底格」不是失败——那一轮要的事实已在，重入直接继续。
                    match source.append(
                        PRINCIPAL_MAIN.to_string(),
                        FactDraft {
                            key: format!("{EVENT_CHAT_ASSISTANT_FALLBACK}:{root_id}"),
                            kind: EVENT_CHAT_ASSISTANT_FALLBACK.to_string(),
                            entity: Entity::Scope,
                            verb: Verb::Closed,
                            payload: serde_json::json!({
                                "root_id": user.event_id,
                                "status": "failed",
                                "reason": "fallback",
                                "detail": &why,
                                // 正文由失败节点承载：这一格若再带正文，读面会
                                // 多长出一条同轮正文节点（t77 的空正文判据）。
                                "text": "",
                                "principal": PRINCIPAL_MAIN,
                            }),
                            produced_by: Some(user_seq),
                        },
                    ) {
                        Ok(_) => {}
                        Err(e) if e.contains("Duplicate") => {}
                        Err(e) => {
                            return Err(PluginError::InternalError(format!(
                                "兜底收束落格失败: {e}"
                            )));
                        }
                    }
                }
                let nodes: Vec<cm::ChatNode> =
                    crate::rebuild::rebuild(&waiting_events, &CHAT_VOCAB, &MESSAGE_VOCAB)
                        .into_iter()
                        .map(|mut node| {
                            node.seq = None;
                            node
                        })
                        .collect();
                let failed_node = cm::ChatNode {
                    id: format!("failed:{}", failed.event_id),
                    // 失败正文属于本轮子树；不挂父节点会在切支后留下孤立错误，
                    // 也使按轮装配请求时无法排除未选中支。
                    parent_id: Some(root_id.to_string()),
                    msg_type: Some(cm::NodeKind::Body),
                    content: Some(cm::MessageContent::Text(why.clone())),
                    status: Some(cm::NodeStatus::Failed),
                    error: Some(why.clone()),
                    ..Default::default()
                };
                let agent = self.open_chat_agent(agent_id).await?;
                if !nodes.is_empty() {
                    append_and_publish(
                        &agent,
                        nodes,
                        Carrier::Runner,
                        &self.active,
                        agent_id,
                        PRINCIPAL_MAIN,
                    )
                    .await?;
                }
                // 失败节点**单独一批**走 `Here`：重建节点的事实已由运行器落过，
                // 整批翻成 `Here` 会给它们补第二个 owner；而这条节点没有别的格
                // 可搭车（兜底格 `text` 为空），必须靠自己的诞生事实进读面。
                append_and_publish(
                    &agent,
                    vec![failed_node],
                    Carrier::Here,
                    &self.active,
                    agent_id,
                    PRINCIPAL_MAIN,
                )
                .await?;
                let state = self.active.get_or_create(agent_id).await;
                self.emit_agent_state(
                    &state,
                    AgentStateChange::Finished {
                        outcome: super::plugin::OUTCOME_FAILED,
                        error: Some(why),
                    },
                )
                .await;
                return Ok(true);
            }
            // 卡片节点与终答走同一条折叠 + 发布（读路径与写路径同一份规则）：
            // 本轮所有节点（正文 / 工具调用 / 卡片）一并投影，`apply` 对已存在的
            // 节点幂等跳过。否则实时面只看得到环的协议事实、看不到卡片。
            let nodes: Vec<cm::ChatNode> =
                crate::rebuild::rebuild(&waiting_events, &CHAT_VOCAB, &MESSAGE_VOCAB)
                    .into_iter()
                    .map(|mut node| {
                        node.seq = None;
                        node
                    })
                    .collect();
            let projected: Vec<String> = nodes.iter().map(|node| node.id.clone()).collect();
            if !nodes.is_empty() {
                let agent = self.open_chat_agent(agent_id).await?;
                append_and_publish(
                    &agent,
                    nodes,
                    Carrier::Runner,
                    &self.active,
                    agent_id,
                    PRINCIPAL_MAIN,
                )
                .await?;
            }
            // 发言闸拒：模型在流式期已经把正文推上实时面（`llm_emit_message`），但这一轮
            // 没有终答格来接替它（`chat.assistant.final` 被写侧闸拒）——不撤回落空的那条，
            // 转写里就留下一条永远 `streaming` 的助手正文，与「拒了就不入格」相矛盾
            // （t71 ⑧）。撤销复用既有的 `removed` 帧，不新造状态（同  的口径）。
            if speech_denied {
                let ghosts: Vec<cm::ChatNode> = {
                    let state = self.active.get_or_create(agent_id).await;
                    let live = state.transcript.lock().await.snapshot();
                    live.into_iter()
                        .filter(|node| {
                            node.status == Some(cm::NodeStatus::Streaming)
                                && node.msg_type == Some(cm::NodeKind::Body)
                                && node.tool_call_id.is_none()
                                && !projected.iter().any(|id| id == &node.id)
                        })
                        .map(|node| cm::ChatNode {
                            id: node.id,
                            status: Some(cm::NodeStatus::Removed),
                            ..Default::default()
                        })
                        .collect()
                };
                if !ghosts.is_empty() {
                    self.active.transcript_apply_all(agent_id, ghosts).await;
                }
            }
            let state = self.active.get_or_create(agent_id).await;
            self.emit_agent_state(
                &state,
                AgentStateChange::Finished {
                    outcome: OUTCOME_COMPLETED,
                    error: None,
                },
            )
            .await;
            return Ok(true);
        };

        // 本轮的全部事实（开轮之后、终答为止）：推理 / 正文 / 工具调用都从这一
        // 段折出。只喂终答一格会把工具轮（没有 `chat.assistant.final` 的那一半）
        // 的节点整段丢掉——实时面只剩 user.message 与 final。
        let final_seq = final_event.seq.map(|seq| seq.value()).unwrap_or(u64::MAX);
        let round_events: Vec<_> = events
            .iter()
            .filter(|e| {
                e.seq
                    .is_some_and(|seq| seq.value() > user_seq && seq.value() <= final_seq)
            })
            .cloned()
            .collect();
        let nodes: Vec<cm::ChatNode> =
            crate::rebuild::rebuild(&round_events, &CHAT_VOCAB, &MESSAGE_VOCAB)
                .into_iter()
                .map(|mut node| {
                    // seq 由存储在临界区内权威分配；折叠给的是「从这份切片起」的局部号。
                    node.seq = None;
                    node
                })
                .collect();
        if !nodes.is_empty() {
            let agent = self.open_chat_agent(agent_id).await?;
            append_and_publish(
                &agent,
                nodes,
                Carrier::Runner,
                &self.active,
                agent_id,
                PRINCIPAL_MAIN,
            )
            .await?;
        }

        let state = self.active.get_or_create(agent_id).await;
        // 终答格的 `status` 是这一轮的持久结局：中止轮（`aborted`）与正常轮
        // （`completed`）走同一条收束，但结局不同——重入投影不能把中止覆盖成完成。
        let aborted = final_event.payload.get("status").and_then(Value::as_str) == Some("aborted");
        self.emit_agent_state(
            &state,
            AgentStateChange::Finished {
                outcome: if aborted {
                    OUTCOME_ABORTED
                } else {
                    OUTCOME_COMPLETED
                },
                error: None,
            },
        )
        .await;
        Ok(true)
    }
}

/// 本轮是否仍停在「等用户动作」的卡上。
///
/// 停在卡片上 = 某张 `needs_user_action` 的产物之后**没有**答复 / 批准事实。
/// 两张决策事实在消费侧各有一个读法：
/// - `user.answer{call_id, kind}`：答复 / 批准动作原文（写方：智能体消息面）；
/// - `authz.granted{id, basis:"approved"}`：批准结论（写方：工具端口，风险档从
///   闸门已交回的 `prompt.risk_level` 取，不在消费端重算）。
///
/// 按 seq 比较而不是「出现过」：重问会在答复之后落一张新卡，同一调用应重新计入
/// 等待。没有配对键的卡保守地按仍在等。
fn waits_for_user(events: &[Event]) -> bool {
    events.iter().any(|pending| {
        if pending.kind != EVENT_ARTIFACT_ADDED
            || pending
                .payload
                .get("needs_user_action")
                .and_then(Value::as_bool)
                != Some(true)
        {
            return false;
        }
        let Some(call_id) = pending.payload.get("tool_call_id").and_then(Value::as_str) else {
            return true;
        };
        !events.iter().any(|answer| {
            answer
                .seq
                .zip(pending.seq)
                .is_some_and(|(answer_seq, card_seq)| answer_seq.value() > card_seq.value())
                && ((answer.kind == EVENT_USER_ANSWER
                    && answer.payload.get("call_id").and_then(Value::as_str) == Some(call_id))
                    || (answer.kind == EVENT_AUTHZ_GRANTED
                        && answer.payload.get("id").and_then(Value::as_str) == Some(call_id)))
        })
    })
}

#[cfg(test)]
#[path = "convergence.test.rs"]
mod tests;
