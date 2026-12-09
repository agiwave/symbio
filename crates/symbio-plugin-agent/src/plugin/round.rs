//! 一轮的两半——**会话侧**的写方与投影。
//!
//! - 收件箱队首 → 一条 `user.message` 事实（开轮）。收件箱归本插件，智能体身份也归
//!   本插件，因此这条事实的写方在这里，不在宿主。
//! - 终答事实 → 转写（收束）。`chat.assistant.final` 是本轮已经落下的事实，
//!   本插件把它投影成消息节点；**宿主不写任何业务事实**。
//!
//! 本插件**不调** `drive`（那会变成插件调插件）：它只写事实 / 读事实，宿主看到
//! 新事实再单次驱动那一轮。两半之间的唯一接口是**事实源 + 开轮事实的身份**：
//! 事实源在打开时就绑定会话，`user.message` 的 `seq` / `event_id` 就是这一轮的名字。

use super::*;
use crate::chat_agent::Carrier;
use crate::convergence::AgentStateChange;
use crate::projections::facts::FleetSnapshot;
use crate::route_guard::require_sid;
use crate::transcript::publish::append_and_publish;
use crate::transcript::supplements::merge_supplements;
use symbio_platform::kernel::capability::Registry;
use symbio_platform::kernel::event::{Entity, Event, Verb};
use symbio_platform::kernel::LatencyTier;
use symbio_platform::sdk::authz::PRINCIPAL_MAIN;
use symbio_platform::sdk::drive::DriveEntry;
use symbio_platform::sdk::plugin::fact_source::FactSource;
use symbio_plugin_api::capability_take_errors;
use symbio_plugin_api::debt::{agent_config_id, agent_recall_id};
use symbio_plugin_api::events::{
    EVENT_AGENT_CONFIG, EVENT_ARTIFACT_ADDED, EVENT_SCOPE_DISPATCH, EVENT_USER_MESSAGE,
};
use symbio_plugin_api::model_project_tools::Request as ProjectToolsRequest;
use symbio_plugin_api::retrieval::{retrieve_all, RetrievalRequest};
use symbio_plugin_api::FactDraft;
use symbio_plugin_api::PRINCIPAL_USER;

pub(crate) struct PreparedExecutionContext {
    pub(crate) manager: Arc<dyn Registry>,
    pub(crate) ctx: Arc<dyn PluginInvokeRequest>,
}

impl PreparedExecutionContext {
    pub(crate) fn publish(
        &self,
        store: &super::super::store::AgentStore,
        agent_id: &str,
        source_principal: Option<String>,
    ) {
        store.set_source_principal(agent_id, source_principal);
    }
}

pub(crate) struct RoundOpenError {
    pub(crate) error: PluginError,
    pub(crate) user_seq: Option<u64>,
}

fn execution_context_snapshot(
    store: &super::super::store::AgentStore,
    agent_id: &str,
) -> Option<String> {
    store
        .source_principal_cell(agent_id)
        .read()
        .ok()
        .and_then(|source| source.clone())
}

fn restore_execution_context(
    store: &super::super::store::AgentStore,
    agent_id: &str,
    snapshot: &Option<String>,
) {
    store.set_source_principal(agent_id, snapshot.clone());
}

/// 工具表的**去重**：子 Agent 作用域会把同一能力再注册一遍，而 `PrefixedCapability`
/// 只改名、执行原样透传（owner 插件的作用域访问器），所以对模型
/// 而言两份是同一个能力。
///
/// 哪两个名字是同一能力的两份，由**声明面**回答（`SCOPE_TWIN` 的 `(前缀名, 本名)` 对，
/// ）；本函数只做一次集合判定：前缀名与本名都在本轮工具表里 ⇒ 前缀那份是副本，
/// 去掉。本名缺席（能力被卸载 / 子树独有工具）⇒ 前缀那份必须保留，否则能力会凭空消失。
///
/// 控制面不解析任何名字形状，也不认识前缀规则；判定与写入顺序无关（集合，不是遍历序）。
fn dedup_declared_twins(
    metas: Vec<symbio_platform::kernel::capability::CapabilityMeta>,
    twins: &[(String, String)],
) -> Vec<symbio_platform::kernel::capability::CapabilityMeta> {
    let names: std::collections::HashSet<&str> =
        metas.iter().map(|meta| meta.name.as_str()).collect();
    let dropped: std::collections::HashSet<&str> = twins
        .iter()
        .filter(|(scoped, base)| names.contains(scoped.as_str()) && names.contains(base.as_str()))
        .map(|(scoped, _)| scoped.as_str())
        .collect();
    metas
        .into_iter()
        .filter(|meta| !dropped.contains(meta.name.as_str()))
        .collect()
}

/// 本轮**暴露视图**：显式暴露 ∩ 作用域允许 ∩ 有效绑定 + wire 别名。
///
/// - 有效绑定取装配期收集容器 `PortBindings` 的 `bound()`只有描述行、
///   没有执行体的孤儿行不进清单；只有绑定、没有描述行的内部端口也不进清单。
///   作用域允许由 `AGENT_KEY` 的地址段在同一次收集里保证（会话即智能体）。
/// - **本插件不算别名**：候选集合交给 `model/project_tools`，取回
///   `{ exposed, aliases, collisions }` 原样落 `agent.config`。协议字符集是模型
///   侧的知识，会话不认识 `_` 替换，也不替碰撞做「优先匹配」——碰撞整组退出由投影
///   回答，会话只按回答过滤。
fn candidate_tools(
    metas: Vec<symbio_platform::kernel::capability::CapabilityMeta>,
    bound: &std::collections::HashSet<String>,
) -> Vec<symbio_platform::kernel::capability::CapabilityMeta> {
    metas
        .into_iter()
        .filter(|meta| bound.contains(&meta.name))
        .collect()
}

/// 本轮工具投影的读视图（`model/project_tools` 回执的形状）。
///
/// `collisions` 原样透传（形状归投影方解释），`agent.config` 只负责搬运。
#[derive(Debug, Default, Clone, serde::Deserialize, serde::Serialize)]
struct ToolProjectionView {
    #[serde(default)]
    exposed: Vec<String>,
    #[serde(default)]
    aliases: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    collisions: Vec<serde_json::Value>,
}

use super::actions::project::Request as ProjectRequest;

/// 经 route 问模型插件要一次投影；取不到 ⇒ `Err`，由调用方落「本轮无工具」。
///
/// 跨插件只走 route（与 `compose/wording` 同一形态）：子上下文是同一份 ctx 的
/// fork；父句柄取**本插件的挂载父**（`get_parent`，与能力收集同一条路），不依赖
/// 调用方 ctx 上有没有父指针——驱动重建的 ctx 不保证带它。请求载荷是共享契约
/// [`ProjectToolsRequest`]（`model.project_tools`），两侧从同一类型拿桶名。
async fn project_tools(
    parent: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    names: &[String],
) -> Result<ToolProjectionView, PluginError> {
    let child = ctx.fork();
    child.set_payload(ProjectToolsRequest {
        names: names.to_vec(),
    })?;
    let response = parent
        .clone()
        .route(
            symbio_plugin_api::routes::ROUTE_MODEL_PROJECT_TOOLS.to_string(),
            child,
        )
        .await?;
    response
        .get::<ToolProjectionView>()
        .map_err(|e| PluginError::ParseError(format!("模型工具投影回执无法解析: {e}")))
}

impl AgentPlugin {
    /// 收件箱队首 → `user.message` 事实；返回这条事实的 `seq`（无消息 ⇒ `None`）。
    ///
    /// `seq` 由事实源在入库时分配，它就是**开轮事实的身份**：`agent.config` 的
    /// 溯源指向它；`agent.config` 的幂等键则由这条 `user.message` 的入库 id 派生
    /// （`agent_config_id`），让模型债行的 `when_id` 能只认**这一轮**的 config。
    pub(crate) async fn consume_inbox_turn(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        agent_id: &str,
        source: Arc<dyn FactSource>,
    ) -> Result<Option<u64>, PluginError> {
        let state = self.active_mgr.get_or_create(agent_id).await;
        // 忙则留队：出队与开轮是同一件事的两半，忙窗里出队会开出第二条并发轮。
        let Some(item) = self.take_inbox_front(&state).await else {
            return Ok(None);
        };
        let rollback = vec![item.clone()];
        self.consume_item_turn(ctx, agent_id, source, item, rollback)
            .await
    }

    /// 开轮与恢复动作共用的执行上下文准备；返回值供开轮装配系统提示词与工具表。
    ///
    /// 来源主体和 Agent 权限都是进程内状态，worker 重启后必须从本次可信请求与
    /// 会话绑定重新发布，且必须早于第一条会踢驱动的事实。恢复动作只复用这段准备，
    /// 不新建中止信号——中止仍归正在运行的那一轮所有。
    pub(crate) async fn prepare_execution_context(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        agent_id: &str,
    ) -> Result<PreparedExecutionContext, PluginError> {
        let store = self.get_store().await?;
        let round_ctx = ctx.fork();
        // 收集槽归本轮所有；不得从调用方继承上一轮的 OnceLock 或端口容器。
        round_ctx.set(
            symbio_plugin_api::SANDBOX,
            Arc::new(std::sync::OnceLock::new()),
        );
        // 宿主预置绑定是请求级能力；收集器在其副本上追加插件绑定。
        // 这里显式换容器，父插件缺席时也不会把调用方的旧容器直接带回本轮。
        let host_bindings = ctx
            .get(symbio_plugin_api::port::PORT_BINDINGS)
            .map(|bindings| bindings.fresh())
            .unwrap_or_default();
        round_ctx.set(
            symbio_plugin_api::port::PORT_BINDINGS,
            Arc::new(host_bindings),
        );

        // 会话级数据目录：智能体存储布局的唯一 owner 是本插件，收集期把**作用域**
        // 按值递上请求 ctx（memory 的会话记忆据此落位）。地址是身份，目录只在
        // 本插件内部用来构造视图——不再作为独立键递给别的插件。
        let agent_dir = store.agent_dir(agent_id);
        // 作用域 VDFS provider：在真实能力收集前挂上工作区 / 会话两层。
        // 智能体作用域只在 ctx 还没有绑定时补一份——子空间开轮时 ctx 可能已经被
        // 子智能体插件重挂到该子智能体地址，这里不能覆盖，否则子智能体会注入顶层的
        // 人格而不是自己的（T15）。
        let work_dir = ctx
            .get(symbio_plugin_api::WORKDIR)
            .map(std::path::PathBuf::from);
        symbio_providers::attach_round_providers(
            round_ctx.as_ref(),
            Some(symbio_providers::agent_home_from_addr(
                &crate::identity::agent_adr(agent_id),
                agent_dir.as_deref(),
                work_dir.as_deref(),
            )),
        );
        let manager =
            crate::capabilities::collect_capabilities(self.get_parent().as_ref(), &round_ctx).await;
        Ok(PreparedExecutionContext {
            manager,
            ctx: round_ctx,
        })
    }

    /// 把**一条已出队**的条目落成本轮（写路径与轮收尾抽干共用同一份落格）。
    ///
    /// 入队形态（`InboxItem`）是两条路径的共同语言：写路径按一条开轮，轮收尾把
    /// 一批补充合并成一条（`merge_supplements`）后同样以一条开下一轮。
    pub(crate) async fn consume_item_turn(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        agent_id: &str,
        source: Arc<dyn FactSource>,
        item: InboxItem,
        rollback: Vec<InboxItem>,
    ) -> Result<Option<u64>, PluginError> {
        let state = self.active_mgr.get_or_create(agent_id).await;
        let snapshot = match self.get_store().await {
            Ok(store) => Some(store),
            Err(error) => {
                self.restore_inbox_front(&state, &rollback).await;
                self.convergence
                    .emit_agent_state(
                        &state,
                        AgentStateChange::Finished {
                            outcome: super::OUTCOME_FAILED,
                            error: Some(error.to_string()),
                        },
                    )
                    .await;
                return Err(error);
            }
        };
        let previous = snapshot
            .as_ref()
            .map(|store| execution_context_snapshot(store, agent_id));
        let source_principal = item.params.source_principal.clone();

        let prepared = match self.prepare_execution_context(ctx, agent_id).await {
            Ok(prepared) => prepared,
            Err(error) => {
                self.restore_inbox_front(&state, &rollback).await;
                self.convergence
                    .emit_agent_state(
                        &state,
                        AgentStateChange::Finished {
                            outcome: super::OUTCOME_FAILED,
                            error: Some(error.to_string()),
                        },
                    )
                    .await;
                return Err(error);
            }
        };
        if let Some(store) = &snapshot {
            prepared.publish(store, agent_id, source_principal);
        }

        let result = self
            .open_reserved_round(
                &prepared.ctx,
                agent_id,
                source.as_ref(),
                item,
                prepared.manager,
            )
            .await;
        match result {
            Ok(seq) => {
                self.convergence
                    .emit_agent_state(&state, AgentStateChange::Working)
                    .await;
                Ok(seq)
            }
            Err(open_error) => {
                if let Some(user_seq) = open_error.user_seq {
                    self.convergence
                        .emit_agent_state(&state, AgentStateChange::Working)
                        .await;
                    self.spawn_round_closer(
                        agent_id.to_string(),
                        user_seq,
                        source,
                        self.drive_entry(),
                        self.get_parent().map(|_| Arc::clone(ctx)),
                        Some(open_error.error.to_string()),
                    );
                } else {
                    if let (Some(store), Some(previous)) = (&snapshot, &previous) {
                        restore_execution_context(store, agent_id, previous);
                    }
                    self.restore_inbox_front(&state, &rollback).await;
                    self.convergence
                        .emit_agent_state(
                            &state,
                            AgentStateChange::Finished {
                                outcome: super::OUTCOME_FAILED,
                                error: Some(open_error.error.to_string()),
                            },
                        )
                        .await;
                }
                Err(open_error.error)
            }
        }
    }

    /// 恢复动作落在原轮根上：等原轮收束后重新占轮，首条答复事实落格前发布可信上下文。
    pub(crate) async fn append_resume_fact(
        &self,
        host: &Arc<dyn PluginInvokeRequest>,
        agent_id: &str,
        call_id: &str,
        source_principal: Option<String>,
        mut draft: FactDraft,
    ) -> Result<(), PluginError> {
        let store = self.get_store().await?;
        let events = store
            .read_events(agent_id)
            .map_err(PluginError::InternalError)?;
        let card_seq = events
            .iter()
            .rev()
            .find(|event| {
                event.kind == EVENT_ARTIFACT_ADDED
                    && event.payload.get("tool_call_id").and_then(Value::as_str) == Some(call_id)
            })
            .and_then(|event| event.seq.map(|seq| seq.value()))
            .ok_or_else(|| {
                PluginError::NotFound(format!("找不到调用 {call_id} 的待答复工具产物"))
            })?;
        let user_seq = events
            .iter()
            .rev()
            .find(|event| {
                event.kind == EVENT_USER_MESSAGE
                    && event.seq.is_some_and(|seq| seq.value() < card_seq)
            })
            .and_then(|event| event.seq.map(|seq| seq.value()))
            .ok_or_else(|| {
                PluginError::InternalError(format!("调用 {call_id} 没有可恢复的轮次根"))
            })?;

        let state = self.active_mgr.get_or_create(agent_id).await;
        state.begin_when_idle().await;
        let previous = execution_context_snapshot(&store, agent_id);
        let prepared = match self.prepare_execution_context(host, agent_id).await {
            Ok(prepared) => prepared,
            Err(error) => return Err(self.fail_reserved_round(&state, error).await),
        };
        let source = match self
            .fact_source_with_bindings(agent_id, host.get(symbio_plugin_api::port::PORT_BINDINGS))
            .await
        {
            Ok(source) => source,
            Err(error) => return Err(self.fail_reserved_round(&state, error).await),
        };
        let Some(anchor) = source
            .range(0)
            .last()
            .and_then(|event| event.seq.map(|seq| seq.value()))
        else {
            return Err(self
                .fail_reserved_round(
                    &state,
                    PluginError::InternalError(
                        "答复未能入格：事实源为空，没有可用的溯源锚".to_string(),
                    ),
                )
                .await);
        };
        draft.produced_by = Some(anchor);
        prepared.publish(&store, agent_id, source_principal);
        if let Err(error) = source.append(symbio_plugin_api::PRINCIPAL_USER.to_string(), draft) {
            restore_execution_context(&store, agent_id, &previous);
            return Err(self
                .fail_reserved_round(
                    &state,
                    PluginError::InternalError(format!("user.answer 落格失败：{error}")),
                )
                .await);
        }

        self.convergence
            .emit_agent_state(&state, AgentStateChange::Working)
            .await;
        let next_ctx = self.get_parent().map(|_| {
            let ctx = host.fork();
            symbio_providers::attach_agent_identity(
                ctx.as_ref(),
                &crate::identity::agent_adr(agent_id),
            );
            ctx.set(FACT_SOURCE, Arc::clone(&source));
            ctx
        });
        self.spawn_round_closer(
            agent_id.to_string(),
            user_seq,
            source,
            self.drive_entry(),
            next_ctx,
            None,
        );
        Ok(())
    }

    async fn fail_reserved_round(
        &self,
        state: &Arc<crate::active::ActiveAgentState>,
        error: PluginError,
    ) -> PluginError {
        self.convergence
            .emit_agent_state(
                state,
                AgentStateChange::Finished {
                    outcome: super::OUTCOME_FAILED,
                    error: Some(error.to_string()),
                },
            )
            .await;
        error
    }

    async fn open_reserved_round(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        agent_id: &str,
        source: &dyn FactSource,
        item: InboxItem,
        manager: Arc<dyn Registry>,
    ) -> Result<Option<u64>, RoundOpenError> {
        let text = item
            .message
            .content
            .as_ref()
            .map(|c| c.to_text())
            .unwrap_or_default();
        // `meta` 必须随用户格事实入格：读路径由 `rebuild::user_node` 从载荷复刻，
        // 落在节点上而不在载荷里就等于只有实时面看得到——重开会话后合并标记消失，
        // 同一条发言在两面成了两个身份（t19 的 A 线读的就是重建面）。
        let payload = match item.message.meta.as_ref() {
            Some(meta) => json!({ "text": text, "id": item.id, "meta": meta }),
            None => json!({ "text": text, "id": item.id }),
        };
        let draft = FactDraft {
            key: item.id.clone(),
            kind: EVENT_USER_MESSAGE.to_string(),
            entity: Entity::Scope,
            verb: Verb::Opened,
            payload,
            produced_by: None,
        };
        let seq = source
            .append(PRINCIPAL_USER.to_string(), draft)
            .map_err(|error| RoundOpenError {
                error: PluginError::InternalError(format!("user.message 落格失败: {error}")),
                user_seq: None,
            })?;

        let result: Result<(), PluginError> = async {
            // 幕级派发格（ / ）：`tier` 是档位的**唯一来源**，写侧在开轮处。
            // 快路（技能命中直接作答）随 ` B2` 整条退场后，本幕没有第二条执行路径——
            // 档位折自「还能落到别处吗」的答案恒为 `Deep`（「否则 Deep」一支）。
            // `root_id` 与收束格的同名字段取同一个值（开轮事实的 event id），SLO 的
            // `declared_tier` 按它把收束格归回本幕；`budget_ms` 由档位数据面派生，两者
            // 不许各写一个数（`C5` 读的是这一格）。
            let tier = LatencyTier::Deep;
            source
                .append(
                    PRINCIPAL_MAIN.to_string(),
                    FactDraft {
                        key: format!("{EVENT_SCOPE_DISPATCH}:{}", item.id),
                        kind: EVENT_SCOPE_DISPATCH.to_string(),
                        entity: Entity::Scope,
                        verb: Verb::Asserted,
                        payload: json!({
                            "root_id": item.id,
                            "tier": tier.name(),
                            "budget_ms": tier.budget_ms(),
                            "principal": PRINCIPAL_MAIN,
                        }),
                        // 溯源指同一轮刚落的 `user.message`（seq 就是它的号）。
                        produced_by: Some(seq),
                    },
                )
                .map_err(|e| PluginError::InternalError(format!("scope.dispatch 落格失败: {e}")))?;

            // 轮首装配的收尾：`agent.config`（系统提示词 + 工具表 + 本轮生效设置）。
            //
            // 写方是本插件（会话编排权归 agent）：模型端口只读「最近一条 agent.config」，
            // 读不到就退化为空提示词。提示词里的 VDFS 地址由收集期的 `descend_addr` 归一
            // （根名取自 vdfs 插件的装配期声明，不是本插件里的字面量），**不是**在这里把
            // 绝对路径再相对化。
            //
            // 能力视图只在本轮**装配**（系统提示词 / 工具表 / 分类开关）里读；收尾面
            // 只投影终答，不再补写它——`agent.answer` 行在驱动内落格。
            //
            // 系统提示词**不随模型走**：它住在智能体配置里（`metadata.system_prompt`，
            // 由定义页 `<id>/definition` 改）。开轮时把它作为一段注册进能力表，
            // 与人格 / 记忆等段一起拼进系统提示词。留空 = 不注册（不占上下文）。
            //
            // ## 回落：`system_prompt_override` 三态决定取哪一份
            //
            // 智能体插件自己有一份默认系统提示词（`<根>/agent/PLUGIN.yml` 的
            // `default_system_prompt`），它是「关了覆盖」的智能体的兜底人格。
            // 取哪一份由智能体的 `system_prompt_override`（定义页的开关）决定：
            //
            // - 键**缺席**（存量智能体 / 直接写 metadata 的入口）⇒ 用智能体自己的
            //   `metadata.system_prompt`（向后兼容：开关引入之前，写了就用）；
            // - 键为**真**（开了覆盖）⇒ 用智能体自己的 `metadata.system_prompt`；
            // - 键为**假**（关了覆盖）⇒ 回落插件级默认（空 = 无兜底，不注入）。
            //
            // 生效的那份为空 ⇒ 不注入（与引入默认提示词之前逐字一致）。
            let mut prompt_segments: Vec<(String, String)> = Vec::new();
            let cfg = self.config.read().await;
            // `system_prompt_override` 三态（键在不在 / 真 / 假）：
            // - 键**缺席**（存量智能体、直接写 metadata 的入口）⇒ 用智能体自己的
            //   `system_prompt`（向后兼容：本开关引入之前，写了就用）；
            // - 键为**真**（定义页开了覆盖）⇒ 用智能体自己的 `system_prompt`；
            // - 键为**假**（定义页关了覆盖）⇒ 回落插件级默认 `default_system_prompt`。
            let (override_flag, has_override_key, own_prompt, default_prompt) =
                match self.agent_of(agent_id).await.ok() {
                    Some(agent) => {
                        let has_key = agent.metadata.get("system_prompt_override").is_some();
                        let flag = agent
                            .metadata
                            .get("system_prompt_override")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let own = agent
                            .metadata
                            .get("system_prompt")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        (
                            flag,
                            has_key,
                            own,
                            cfg.default_system_prompt.trim().to_string(),
                        )
                    }
                    // 会话取不到（极端情况）：按「没开覆盖」处理，落插件级默认。
                    None => (
                        false,
                        false,
                        None,
                        cfg.default_system_prompt.trim().to_string(),
                    ),
                };
            drop(cfg);
            let effective_prompt = match (override_flag, has_override_key) {
                // 没写过开关键 ⇒ 用智能体自己的提示词（向后兼容）
                (_, false) => own_prompt,
                // 开了覆盖 ⇒ 用智能体自己的提示词
                (true, true) => own_prompt,
                // 关了覆盖 ⇒ 回落插件级默认
                (false, true) => (!default_prompt.is_empty()).then_some(default_prompt),
            };
            if let Some(prompt) = effective_prompt {
                prompt_segments.push((
                    "agent-persona".to_string(),
                    format!("【系统提示词】{prompt}"),
                ));
            }
            // 系统内部资源树（`resource_tree_enabled`）：开轮时把根下两层资源摊进
            // 提示词，智能体据此用 vdfs_* 寻址。**排在能力段之前**——资源树是
            // 「我是谁、我有什么」，能力段是「我能干什么」，后者压前者的措辞习惯。
            // 取不到根 / 列不出 ⇒ 空串 ⇒ 不注入（降级，见 `resource_tree` 模块文档）。
            if self.config.read().await.resource_tree_enabled {
                let tree = super::resource_tree::list_resource_tree(&manager, ctx).await;
                let rendered = super::resource_tree::render_resource_tree(
                    &super::resource_tree::root_addr(),
                    &tree,
                );
                if !rendered.trim().is_empty() {
                    prompt_segments.push(("agent-resource-tree".to_string(), rendered));
                }
            }
            // 两级指令（AGENTS.md，工作区级覆盖智能体级，至多一条）：原属 setting
            // 插件，随唯一的消费方（本插件的开轮装配）迁入（见 `instructions` 模块文档）。
            // 两级都没有 ⇒ `None` ⇒ 不注入（缺省不改任何一轮的提示词）。
            if let Some(seg) = super::instructions::resolve(ctx).await {
                prompt_segments.push((
                    "agent-instructions".to_string(),
                    super::instructions::render(&seg),
                ));
            }
            prompt_segments.extend(symbio_plugin_api::capability_prompts(&*manager).await);
            let system_prompt = prompt_segments
                .into_iter()
                .map(|(_, prompt)| prompt)
                .filter(|prompt| !prompt.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
            let twins = symbio_platform::sdk::capability::capability_scope_twins(&*manager).await;
            // 有效绑定 = 装配期收集到的端口名（ / ）：描述与执行两视图由
            // **同一次收集**得出，不维护第二份注册事实。冲突键不在 `bound()` 里——
            // 它们已在收集期落进错误桶（上面那句 `capability_errors` 会读到）。
            let bound_ports: std::collections::HashSet<String> = ctx
                .get(symbio_plugin_api::port::PORT_BINDINGS)
                .map(|bindings| bindings.bound().into_iter().collect())
                .unwrap_or_default();
            // 候选 = 显式暴露 ∩ 作用域 ∩ 有效绑定；协议命名（别名与碰撞）由模型插件的
            // 投影回答。投影缺席 ⇒ 本轮无工具：字符集规则不可用时不能把内部
            // canonical 名直接当线上名送出去。
            let candidates = candidate_tools(
                dedup_declared_twins(
                    manager
                        .list(symbio_platform::kernel::capability::family::TOOL)
                        .await
                        .into_iter()
                        .map(|row| row.meta())
                        .collect(),
                    &twins,
                ),
                &bound_ports,
            );
            let names: Vec<String> = candidates.iter().map(|meta| meta.name.clone()).collect();
            let projected = if names.is_empty() {
                Some(ToolProjectionView::default())
            } else if let Some(parent) = self.get_parent() {
                match project_tools(&parent, ctx, &names).await {
                    Ok(view) => Some(view),
                    Err(e) => {
                        symbio_plugin_api::plugin_warn!("agent", "model/project_tools 不可用：{e}");
                        None
                    }
                }
            } else {
                symbio_plugin_api::plugin_warn!(
                    "agent",
                    "model/project_tools 不可用：没有父容器句柄"
                );
                None
            };
            let projection_unavailable = projected.is_none();
            let (tools, tool_aliases, alias_collisions) = match projected {
                Some(view) => {
                    let exposed: std::collections::HashSet<&str> =
                        view.exposed.iter().map(String::as_str).collect();
                    let tools = candidates
                        .into_iter()
                        .filter(|meta| exposed.contains(meta.name.as_str()))
                        .collect();
                    (tools, view.aliases, view.collisions)
                }
                None => (Vec::new(), Default::default(), Vec::new()),
            };
            // 收集过程的失败信号（traverse 侧记在 ctx 的桶里）：能力表为空/有错都要落 config，
            // 只是把原因写进载荷。**不造新事件类型**——模型行依赖的是 `agent.config` 这条
            // 输入本身，它必须在每一轮都出现，否则模型行会永远等不到输入。
            let capability_errors = capability_take_errors(ctx).await;
            let tools_empty_reason = if tools.is_empty() {
                Some(if projection_unavailable {
                    "projection_unavailable"
                } else if !alias_collisions.is_empty() {
                    "wire_alias_collision"
                } else if capability_errors.is_empty() {
                    "no_tool_rows"
                } else {
                    "capability_error"
                })
            } else {
                None
            };
            // 当轮配置快照 = 会话基底格 + 能力包在开轮 traverse 里各自贡献的格。
            //
            // 两半的分工就是「谁的真源谁写」：`opening_*` / `progress_*` 的真源在本插件
            // （实现体也仍在本插件，归属裁决见 DE-055 ），
            // 故**在这里直接投影**——不绕一次广播，也就不依赖本插件 `traverse` 与这次
            // 写格的先后。能力开关的真源在能力包，本插件不认识它们的键名，只按 owner
            // 合并收集口给出的那一张表；不按插件名去债表查「谁在场」——卸载一个能力包，
            // 它的格子自然缺席，读方按自己的出厂值收敛（T3）。决策仍只读这一条开轮事实。
            let mut config_payload = serde_json::Map::new();
            config_payload.insert("system_prompt".to_string(), json!(system_prompt));
            config_payload.insert("tools".to_string(), json!(tools));
            // 本轮暴露快照的别名表（内部身份 → wire）：由模型插件的投影交出，
            // 清单、协议序列化、返回调用解析三处读同一份数据；碰撞组已在
            // 投影里整组退出清单，这里只记原因。
            config_payload.insert("tool_aliases".to_string(), json!(tool_aliases));
            config_payload.insert("tool_alias_collisions".to_string(), json!(alias_collisions));
            // 兜底表达：空表原因 / 收集错误明细（均为既有 config 载荷的字段，
            // 不是新事件类型）。非空表时前者为 null，后者为空数组。
            config_payload.insert("tools_empty_reason".to_string(), json!(tools_empty_reason));
            config_payload.insert(
                "capability_errors".to_string(),
                json!(capability_errors
                    .iter()
                    .map(|e| json!({ "plugin": e.plugin, "message": e.message }))
                    .collect::<Vec<_>>()),
            );
            {
                let cfg = self.config.read().await;
                config_payload.insert("opening_enabled".to_string(), json!(cfg.opening_enabled));
                config_payload.insert("progress_enabled".to_string(), json!(cfg.progress_enabled));
                config_payload.insert(
                    "progress_interval_ms".to_string(),
                    json!(cfg.progress_interval_ms),
                );
                config_payload.insert(
                    "progress_max_per_turn".to_string(),
                    json!(cfg.progress_max_per_turn),
                );
                config_payload.insert(
                    "progress_min_rounds".to_string(),
                    json!(cfg.progress_min_rounds),
                );
                config_payload.insert(
                    "progress_lease_ms".to_string(),
                    json!(cfg.progress_lease_ms),
                );
                config_payload.insert(
                    "progress_max_attempts".to_string(),
                    json!(cfg.progress_max_attempts),
                );
            }
            config_payload.extend(
                symbio_platform::sdk::capability::capability_config_snapshot(&*manager).await,
            );
            let config_draft = FactDraft {
                key: agent_config_id(&item.id),
                kind: EVENT_AGENT_CONFIG.to_string(),
                entity: Entity::Scope,
                verb: Verb::Asserted,
                payload: serde_json::Value::Object(config_payload),
                // 溯源指同一轮刚落的 `user.message`（seq 就是它的号）。
                produced_by: Some(seq),
            };
            // 轮首召回：跨会话枚举 + 可见域收放（宿主侧隔离面）→ 检索面 → 一格读数。
            //
            // 段 → provider → 落点的实际收集路径（以后加段照抄这一条）：
            // 1. **本插件**在轮首取快照、按可见域收放（`recall_snapshots` 只在这里读，`pub(crate)`）；
            // 2. 把收放后的**切片值**交给 `retrieve_all`（能力包注册的 `Retriever` 折成读数）；
            // 3. 读数落一格事实（`agent.recall`），不把切片写进 `agent.config`；
            // 4. **能力包的 `ContextProvider`** 在 `model::turn_input` 收集时从 `req.facts`
            //    按名字读这一格并渲染段 → 进请求前缀。
            // `plugin-model` 不认识任何段名：加一段 = 加一个 provider + 它在轮首的那一格读数。
            //
            // **先于 `agent.config` 落格**：config 是这一轮模型债的 `when`，而模型执行体
            // 只读事实。若 config 先落，驱动可能在读数落格之前就发出本轮请求——新会话首轮
            // 没有上一轮读数可借，请求包里就整段缺席。
            self.append_recall(agent_id, source, &item.id, seq, &text)
                .await?;

            source
                .append(PRINCIPAL_MAIN.to_string(), config_draft)
                .map_err(|e| PluginError::InternalError(format!("agent.config 落格失败: {e}")))?;

            let mut message = item.message;
            message.seq = None;
            let agent = self.open_chat_agent(agent_id).await?;
            append_and_publish(
                &agent,
                vec![message],
                Carrier::Runner,
                &self.active_mgr,
                agent_id,
                PRINCIPAL_MAIN,
            )
            .await?;

            Ok(())
        }
        .await;
        result.map_err(|error| RoundOpenError {
            error,
            user_seq: Some(seq),
        })?;
        Ok(Some(seq))
    }

    /// 开轮之后的**收尾**：等写口踢出的驱动空闲 → 投影终答 → 把排队的补充
    /// 抽干成**下一轮**。
    ///
    /// 起后台任务而不是在写路径里等：写入的回执语义是「已经开轮」，不是「这一轮
    /// 已经跑完」。收尾也不靠时间——`settled` 等的是驱动自己的空闲通知
    /// （`DriveEntry::settled`），驱动跑到 `NoDebt` 才可能返回。
    ///
    /// ## 为什么抽干挂在这里（t19 的 A 线）
    ///
    /// 写路径在忙窗只入队、不开轮（`take_inbox_front` 的忙门）。没有批次边界的轮
    /// （无工具调用）结束后，排队条目只能由**后台消费者**接手；本任务就是那个
    /// 消费者：本轮收尾后抽一批、合并成一条、开下一轮，直到队列排空。
    ///
    /// 合并沿用 [`merge_supplements`]（`supplements_enabled = false` 时它退化取一条，
    /// 叠加后的行为与「一条消息 = 一轮」逐字一致）。
    pub(crate) fn spawn_round_closer(
        &self,
        agent_id: String,
        user_seq: u64,
        source: Arc<dyn FactSource>,
        drive: Option<Arc<dyn DriveEntry>>,
        next_ctx: Option<Arc<dyn PluginInvokeRequest>>,
        opening_error: Option<String>,
    ) {
        let had_opening_error = opening_error.is_some();
        // 后台任务需要一个 `'static` 的自持句柄；`build` 期登记的弱自引用就是它。
        // 直接 `new` 出来的实例没有它（收不到自引用）——保留旧行为：只投影、不抽干。
        let Some(plugin) = self.self_ref.get().and_then(|weak| weak.upgrade()) else {
            let this = self.convergence.clone();
            tokio::spawn(async move {
                match this
                    .settle_round(&agent_id, user_seq, &*source, drive.as_ref(), opening_error)
                    .await
                {
                    Ok(true) => {}
                    Ok(false) if drive.is_none() => {
                        this.finish_agent_state(
                            &agent_id,
                            if had_opening_error {
                                super::OUTCOME_FAILED
                            } else {
                                super::OUTCOME_COMPLETED
                            },
                            None,
                        )
                        .await;
                    }
                    Ok(false) => {}
                    Err(error) => {
                        symbio_plugin_api::plugin_warn!(
                            "agent",
                            "收轮投影失败（{agent_id}）：{error}"
                        );
                        if had_opening_error || drive.is_none() {
                            this.finish_agent_state(
                                &agent_id,
                                super::OUTCOME_FAILED,
                                Some(error.to_string()),
                            )
                            .await;
                        }
                    }
                }
            });
            return;
        };
        tokio::spawn(async move {
            let mut seq = user_seq;
            let mut opening_error = opening_error;
            loop {
                match plugin
                    .convergence
                    .settle_round(
                        &agent_id,
                        seq,
                        &*source,
                        drive.as_ref(),
                        opening_error.take(),
                    )
                    .await
                {
                    Ok(true) => {}
                    Ok(false) if drive.is_none() => {
                        let state = plugin.active_mgr.get_or_create(&agent_id).await;
                        plugin
                            .convergence
                            .emit_agent_state(
                                &state,
                                AgentStateChange::Finished {
                                    outcome: if had_opening_error {
                                        super::OUTCOME_FAILED
                                    } else {
                                        super::OUTCOME_COMPLETED
                                    },
                                    error: None,
                                },
                            )
                            .await;
                        return;
                    }
                    Ok(false) => return,
                    Err(error) => {
                        symbio_plugin_api::plugin_warn!(
                            "agent",
                            "收轮投影失败（{agent_id}）：{error}"
                        );
                        if had_opening_error || drive.is_none() {
                            let state = plugin.active_mgr.get_or_create(&agent_id).await;
                            plugin
                                .convergence
                                .emit_agent_state(
                                    &state,
                                    AgentStateChange::Finished {
                                        outcome: super::OUTCOME_FAILED,
                                        error: Some(error.to_string()),
                                    },
                                )
                                .await;
                        }
                        return;
                    }
                }
                // 没有可信基底 ctx（`agent/project` 路径）就开不了下一轮：不抽队，
                // 条目留给下一次写入按空闲路径处理。能力收集始终从它 fork 出 round_ctx。
                let Some(ctx) = next_ctx.as_ref() else {
                    return;
                };
                let state = plugin.active_mgr.get_or_create(&agent_id).await;
                let batch = plugin.take_inbox_batch_when_idle(&state).await;
                let Some(message) = merge_supplements(&batch) else {
                    return;
                };
                let item = InboxItem {
                    id: message.id.clone(),
                    message,
                    params: batch[0].params.clone(),
                    workdir: batch[0].workdir.clone(),
                };
                match plugin
                    .consume_item_turn(ctx, &agent_id, Arc::clone(&source), item, batch.clone())
                    .await
                {
                    Ok(Some(next)) => seq = next,
                    Ok(None) => return,
                    Err(e) => {
                        symbio_plugin_api::plugin_warn!(
                            "agent",
                            "轮收尾抽干开轮失败（{agent_id}）：{e}"
                        );
                        return;
                    }
                }
            }
        });
    }

    /// 轮首召回读数：可见切片 → 检索面 → 一格 `agent.recall` 事实。
    ///
    /// 读数（而不是切片）落格：条目带着来源 `seq`、正文与认知标签，能力包的 provider
    /// 据此渲染段；别的会话的原始事件集不进本会话 WAL。
    async fn append_recall(
        &self,
        agent_id: &str,
        source: &dyn FactSource,
        user_fact_id: &str,
        user_seq: u64,
        query: &str,
    ) -> Result<(), PluginError> {
        let store = self.get_store().await?;
        let viewer = store.agent_principal(agent_id);
        let snapshots = store.recall_snapshots(agent_id);
        let visible = recall_visible_slice(snapshots, &viewer);
        let query = query.trim();
        let query = (!query.is_empty()).then_some(query);
        let Some(retrieval) = retrieve_all(&RetrievalRequest {
            events: &visible,
            query,
        }) else {
            return Ok(());
        };
        let draft = FactDraft {
            key: agent_recall_id(user_fact_id),
            kind: crate::declarations::EVENT_AGENT_RECALL.to_string(),
            entity: Entity::Scope,
            verb: Verb::Asserted,
            payload: json!({
                "degraded": retrieval.degraded,
                "entries": retrieval
                    .entries
                    .iter()
                    .map(|entry| json!({
                        "seq": entry.seq,
                        "content": entry.content,
                        "tag": entry.tag,
                    }))
                    .collect::<Vec<_>>(),
            }),
            produced_by: Some(user_seq),
        };
        source
            .append(PRINCIPAL_MAIN.to_string(), draft)
            .map_err(|e| PluginError::InternalError(format!("agent.recall 落格失败: {e}")))?;
        Ok(())
    }

    /// 路由 `agent/consume`：把队首落成事实，返回开轮事实的 `seq`。
    pub(crate) async fn handle_consume(
        &self,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let aid = require_sid(&ctx, "agent/consume")?;
        let source = self.fact_source_for(&ctx, &aid).await?;
        let seq = self
            .consume_inbox_turn(&ctx, &aid, Arc::clone(&source))
            .await?;
        Ok(PluginPayload::new(&json!({ "seq": seq })))
    }

    /// 路由 `agent/project`：把该开轮事实的终答投影回转写并收束。
    pub(crate) async fn handle_project(
        &self,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let aid = require_sid(&ctx, "agent/project")?;
        let seq = ctx
            .payload::<ProjectRequest>()?
            .seq
            .ok_or_else(|| PluginError::ValidationError("agent/project 需要 seq".into()))?;
        let source = self.fact_source_for(&ctx, &aid).await?;
        // 等的是**本根**那一份驱动（不是进程级主根入口）：CLI 与子智能体容器的
        // `agent/project` 都必须等到自己这一根空闲。取不到（单测未装配）就不等。
        let drive = self.drive_entry();
        // 终答已在驱动内由 `agent.answer` 行落格；这里只做幂等投影。
        let projected = self
            .convergence
            .project_final_turn(&aid, seq, &*source, drive.as_ref())
            .await?;
        Ok(PluginPayload::new(&json!({ "projected": projected })))
    }
}

/// 可见切片：跨会话快照 → **收放之后**的事件集（新近在前）。
///
/// 快照是存储层交回的值（枚举平级会话、mtime 新近优先、文件数与字节双预算都在
/// `AgentStore::recall_snapshots`）；这里只做隔离面那一步——逐条按读方主体收放，
/// 交出去的是**收放之后**的切片，检索面不需要、也拿不到「哪个会话是谁的」。
fn recall_visible_slice(snapshots: Vec<FleetSnapshot>, viewer: &str) -> Vec<Event> {
    let mut events: Vec<Event> = Vec::new();
    for snap in snapshots {
        events.extend(snap.events.into_iter().filter(|e| {
            let is_memory = e.entity == Entity::Memory
                && (e.kind == symbio_plugin_api::events::EVENT_MEMORY_ENCODED
                    || e.kind == symbio_plugin_api::events::EVENT_MEMORY_CONSOLIDATED);
            !is_memory || memory_visible(e, snap.own, viewer)
        }));
    }
    events.sort_by(|a, b| b.ts.cmp(&a.ts));
    events
}

/// 一条记忆事件对 `viewer` 可见吗——读侧预过滤的**唯一判定点**。
///
/// 本会话自己的内容恒可见；别的会话的 `shared` / `public` 走 core 的读侧闸
/// （`content_visible`，与 `stats` 同一份判据）。缺省（无 `vis_scope`）= 私有。
fn memory_visible(e: &Event, own: bool, viewer: &str) -> bool {
    use symbio_platform::sdk::governance::VisScope;
    match VisScope::of_event(e) {
        VisScope::ThreadPrivate => own,
        s => own || symbio_platform::sdk::authz::content_visible(s, viewer),
    }
}

#[cfg(test)]
#[path = "round.test.rs"]
mod tests;
