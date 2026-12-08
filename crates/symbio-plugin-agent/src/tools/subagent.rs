//! agent_run —— 委托型工具：把任务交给另一个已安装的 agent 目录（子智能体）执行。
//!
//! ## 归属：会话级原语，住 agent 插件
//!
//! 新建会话与新建会话的子智能体是同一件事的两层（子智能体的存储归档、收件箱输入面、
//! `parent_agent_adr` 语义全在本插件），委托因此是**会话域**的能力；`persona_id` 只是
//! 一个可选参数，核心机制（子智能体的发起 / 转播 / 恢复）与 agent 的目录、装配无关
//! ——`agent` 插件只管「有哪些智能体、怎么与它们对话」，不承担会话。工具由本插件
//! 在 `traverse(available_tools)` 里无条件注册（见 `super::super::plugin`）。
//!
//! ## 架构定位：普通工具，零特殊化
//!
//! agent_run 与 file_read / shell 等工具完全同构：
//! - 子智能体过程经**执行期出口** `ExecEventSink`（由 ctx 注入，见 `symbio_plugin_api::exec`）
//!   转播到父视图，前端按普通流式工具渲染——工具**不返回通道**；
//! - 子智能体内工具需要用户审批时，产出 `user_prompt(WaitingUserAction)`——与
//!   confirm 类工具走**同一套**审批机制：本工具把子智能体的审批**转成载荷**
//!   （`failure_kind` + `prompt`）回传，节点由 `agent/tools/tool_executor` 以统一 id
//!   构造（工具不得自造节点身份，见 `tool_executor::PendingPrompt`）；
//! - 无注册表、无唤醒队列、无前端专属概念。"子智能体"只是本工具的内部实现：
//!   一个由 agent 插件托管、按 `metadata.parent_agent_adr` 归档到父会话
//!   `agents/` 子目录的普通会话（归属机制见 `agent/store/file`）。
//!
//! ## 执行流程（三种调用形态）
//!
//! 首次调用（args: `persona_id?` / `prompt` / `working_dir?`；续谈改用 `child_agent_adr?`）：
//! 1. 校验目标 agent 目录存在、`working_dir` 合法；
//! 2. `vdfs.write <智能体地址>` 落子智能体元数据（`parent_agent_adr` → 存储归档父会话
//!    子目录、不进用户会话列表；`mode` / `risk_level` / `model_adr` / `sandbox_adr`
//!    随本条原样继承）；
//! 3. `vdfs.write <智能体地址>/inbox` 发起本轮（输入面双轨已退役：`agent/chat/send`
//!    不再存在，而子智能体不是本进程持有的会话实例，跨作用域写者只能走地址面；
//!    该写入**受理即返回**，本轮在后台推进）；
//! 4. 订阅子智能体的实时面（**一条**：`event_bus` + `vdfs.watch <智能体地址>`——
//!    消息流式与智能体运行态都在上面），把子智能体过程经出口转播到
//!    父视图（节点锚定到本工具调用之下）；
//! 5. 子智能体完成（idle 无待审批）→ 工具结果 = 最终文本（末尾附
//!    `[subagent_agent_id]`，供 LLM 后续续会话）；等待审批 → 工具以待审批
//!    **载荷**结束（`prompt.args` 即本工具的续跑参数）。
//!
//! 续会话（args 另带 `agent_id`，LLM 携带上次结果中的子智能体 id）：
//! 存在性校验后按 3-5 把 prompt 作为该子智能体的下一轮消息——委托对话上下文
//! 自然延续，LLM 无需转述历史。
//!
//! 恢复调用（用户在父会话审批后，`agent/resume` 按普通工具恢复机制重执行
//! 本工具，args 只带 `agent_id` / `target_id`）：collectors 验证一次性授权后
//! 在 ctx 写入可信批准标记；本工具据此对 `<智能体地址>/message/<target_id>` 发
//! **动作**（恢复动作的 snake_case 线上词），在子智能体内恢复被审批的工具；随后同
//! 4-5。恢复不走入队——它不是一条新消息，而是对当时那条消息的操作。父子关系
//! 始终由子智能体存储元数据承载，无进程内状态。

use super::behavior::{ASSIGN_WORK, DELEGATION_PROMISE};
use crate::PLUGIN_ID_AGENT;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use symbio_platform::kernel::vdfs::{VdfsContent, VdfsNode};
use symbio_platform::sdk::keys::{SOURCE_PRINCIPAL, TRUSTED_VDFS_WRITE};
use symbio_plugin_api::chat_node::{ChatNode, NodeRole, NodeStatus, ResumeAction, ResumeRequest};
use symbio_plugin_api::port::PortFactEmit;
use symbio_plugin_api::routes::ROUTE_EVENT_BUS_SUBSCRIBE;
use symbio_plugin_api::ActionRequest;
use symbio_plugin_api::{
    action_call, event_bus_resync_of, event_bus_vdfs_change_of, missing_caller, payload_as,
    plugin_error_as_vdfs, EVENT_BUS_KIND_VDFS,
};
use symbio_plugin_api::{message_of_node, SEG_MESSAGES};
use symbio_plugin_api::{
    port_result, ExecAbortSignal, ExecEnv, ExecEventSink, Plugin, PluginError, PluginFrame,
    PluginInvokeRequest, PluginInvokeRequestExt, PluginMessageWire, PluginPayload, PortExecContext,
    PortExecutor, PortInput, PortOutcome, SandboxFact, MODE, MODEL_ADR, RISK_LEVEL, SANDBOX_ADR,
    TOOL_CALL_ID, TOOL_NODE_ID, WORKDIR,
};
use symbio_plugin_api::{VdfsError, VDFS_STATUS_WORKING};

// ── 本工具的身份约定（续跑参数经**载荷**回传，由 tool_executor 落到 meta.prompt）──
/// 工具名。**两处必须同源**：`CapabilityMeta.name`（LLM 看到的短名）与待审批载荷
/// 里的 `prompt.tool_name`（`agent/resume` 据此决定重执行哪个工具）——只改一处
/// 会静默断掉审批续跑，故收敛为一个常量。
const NAME: &str = "agent_run";
/// 子智能体元数据键：父会话完整地址（agent 存储在本域内换算归档键）
const KEY_PARENT_AGENT_ADR: &str = "parent_agent_adr";
use crate::plugin::actions;

use symbio_plugin_api::vdfs_read;

use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_unwatch;
use symbio_plugin_api::vdfs_watch;
use symbio_plugin_api::vdfs_write;
/// 收件箱段名（地址契约 `<aid>/inbox` 的一段）。
///
/// 名字住 `plugin-api` 的词汇面：跨插件共用的地址段只有一个住处，
/// 拼错表现为「消息进不去队列」，不会静默错乱。
use symbio_plugin_api::vocab::{PORT_AGENT_SUBAGENT, SEG_INBOX};

/// agent_run 能力：把任务委托给一个地址（子智能体或平级智能体）。
pub struct AgentRunCapability {
    /// 子智能体默认 workdir（构造时解析：父 ctx > 无）
    workdir: Option<String>,
    /// `agent_id` 的 enum 候选（可用智能体目录 id；构造时由插件实例经容器 VDFS
    /// 视图列 agent 挂载点得到——本能力不认识 agent 目录的存储）
    agent_ids: Vec<String>,
    /// 通讯录（`tools::roster` 渲染好的一段）：随工具描述走，模型看到工具就知道
    /// 能找谁。空串 = 整段不出现。
    roster: String,
    /// 插件间路由入口（composite 容器弱引用，构造时由插件实例捕获）
    router: Option<std::sync::Weak<dyn Plugin>>,
}

/// 恢复动作 → 线上动作标识（每个动作自己拥有 key，不再走通用信封）。
fn resume_action_key(
    action: &symbio_platform::kernel::chat::chat_node::ResumeAction,
) -> &'static str {
    use symbio_platform::kernel::chat::chat_node::ResumeAction;
    match action {
        ResumeAction::RetrySubtree => actions::retry_subtree::ACTION_KEY,
        ResumeAction::Retry => actions::retry::ACTION_KEY,
        ResumeAction::Approve => actions::approve::ACTION_KEY,
        ResumeAction::Reject => actions::reject::ACTION_KEY,
        ResumeAction::Supply => actions::supply::ACTION_KEY,
        ResumeAction::Answer => actions::answer::ACTION_KEY,
        ResumeAction::RetryCompaction => actions::retry_compaction::ACTION_KEY,
    }
}

impl AgentRunCapability {
    pub fn new(
        workdir: Option<String>,
        agent_ids: Vec<String>,
        roster: String,
        router: Option<std::sync::Weak<dyn Plugin>>,
    ) -> Arc<Self> {
        // 出线口径统一成裸 id：agent 插件给的是完整地址，而 persona_id 这个参数面
        // 只收 id。归一化收在构造处，enum 不会混入另一种形状的值。
        let agent_ids = agent_ids
            .into_iter()
            .filter_map(|adr| crate::identity::id_of(&adr).map(str::to_string))
            .collect();
        Arc::new(Self {
            workdir,
            agent_ids,
            roster,
            router,
        })
    }
}

struct SubagentMetadata {
    workdir: Option<String>,
    principal_adr: Option<String>,
}

impl AgentRunCapability {
    pub(crate) async fn intent_facts(
        args: &Value,
        ctx: &Arc<dyn PluginInvokeRequest>,
        router: Option<&std::sync::Weak<dyn Plugin>>,
    ) -> Result<Vec<SandboxFact>, String> {
        let requested_agent = parse_persona_id(
            args.get("persona_id")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty()),
        )
        .map_err(|error| error.to_string())?;
        let child_agent_adr = args
            .get("child_agent_adr")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty());
        let child_agent_id = child_agent_adr.and_then(crate::identity::id_of);
        let stored = if let Some(agent_id) = child_agent_id {
            let parent = router
                .and_then(|router| router.upgrade())
                .ok_or_else(|| "续会话事实解析缺少路由入口".to_string())?;
            Some(
                validate_subagent_exists(parent, ctx, agent_id)
                    .await
                    .map_err(|error| error.to_string())?,
            )
        } else {
            None
        };
        let principal_adr = match &stored {
            Some(stored) => {
                ensure_continuation_agent(
                    requested_agent.as_deref(),
                    stored.principal_adr.as_deref(),
                )
                .map_err(|error| error.to_string())?;
                stored.principal_adr.clone()
            }
            None => requested_agent.or_else(|| {
                let current = crate::identity::agent_adr_of_ctx(ctx.as_ref());
                (!current.trim().is_empty()).then_some(current)
            }),
        };
        let mut facts = Vec::new();
        if let Some(principal_adr) = principal_adr.filter(|value| !value.trim().is_empty()) {
            facts.push(SandboxFact::new("principal_adr", principal_adr));
        }
        let working_dir = match stored {
            Some(stored) => stored.workdir,
            None => args
                .get("working_dir")
                .and_then(Value::as_str)
                .map(|value| {
                    symbio_plugin_api::plugin_expand_tilde_path(std::path::Path::new(value))
                })
                .or_else(|| ctx.get(WORKDIR).map(std::path::PathBuf::from))
                .map(|path| path.to_string_lossy().to_string()),
        };
        if let Some(working_dir) = working_dir {
            let validated =
                validate_working_dir(&working_dir).map_err(|error| error.to_string())?;
            facts.push(SandboxFact::new(
                "vdfs_path",
                symbio_plugin_api::vdfs_normalize_path(&validated),
            ));
        }
        if let Some(child_agent_adr) = child_agent_adr {
            facts.push(SandboxFact::new("child_agent_adr", child_agent_adr));
        }
        Ok(facts)
    }

    /// 工具描述：**关系规则 + 通讯录**在同一处。
    ///
    /// 「能找谁」与「怎么找」必须一起出现：分成两处（一个工具列名单、一个工具投递）
    /// 时模型会先投递再发现地址不对，多一次往返就是一次失败机会。
    fn description(&self) -> String {
        let mut text = "向一个智能体投递任务，等它这一轮结束，把它本轮的答复作为结果返回。\n\
             ## 两种形态（看你要的是「地址」还是「人格」）\n\
             - 跟通讯录里的智能体对话：`child_agent_adr` 填**通讯录给出的完整地址**\
             + `prompt` ⇒ 它延续自己的上下文作答；平级与子智能体都适用。\n\
             - 新建私有子智能体：`persona_id` 填**裸 id**（从 enum 中选，不带地址前缀）\
             + `prompt` ⇒ 新开一个归你所有的子会话；只有你能调用，随本会话归档，不能入群。\n\
             地址不能填进 `persona_id`，id 也不能填进 `child_agent_adr`；填错会直接报错。\n\
             对方正在处理一轮时直接失败，稍后再调；子智能体不能再创建子智能体。\n"
            .to_string();
        if !self.roster.is_empty() {
            text.push_str("## 通讯录\n");
            text.push_str(&self.roster);
        }
        text
    }

    pub fn meta(&self) -> symbio_plugin_api::CapabilityMeta {
        symbio_plugin_api::CapabilityMeta {
            name: NAME.to_string(),
            // 行为名自声明：本工具提供 `assign.work`（淘汰闸的管辖对象），
            // 且是跨主体立约型工具（承诺记账对象）。执行器读这两个名字判，不认工具名——
            // 作用域投影只换名字、原样透传集合（改名包装器不重判风险的同一条纪律）。
            behaviors: &[ASSIGN_WORK, DELEGATION_PROMISE],
            description: self.description(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "persona_id": {
                        "type": "string",
                        "description": "可选。新建子会话时沿用谁的人格：**裸 id**（从 enum 中选，\
                                不要带地址前缀）；省略则用当前会话的人格。\
                                要跟已存在的智能体对话请用 child_agent_adr 填完整地址",
                        "enum": self.agent_ids.clone()
                    },
                    "prompt": {
                        "type": "string",
                        "description": "交给它的任务或消息"
                    },
                    "working_dir": {
                        "type": "string",
                        "description": "可选。子会话的工作目录（绝对路径，支持 `~`，禁止 `..`）；\
                                省略则继承当前会话的工作目录"
                    },
                    "child_agent_adr": {
                        "type": "string",
                        "description": "可选。已存在的智能体完整地址（通讯录里的）：本次 prompt \
                                作为它的下一轮，保留它的上下文；平级与子智能体都适用。\
                                省略则新建子会话"
                    }
                },
                "required": ["prompt"]
            }),
            category: Some(symbio_plugin_api::CapabilityCategory::Chat),
            examples: Some(vec![
                "child_agent_adr='<通讯录里的地址>', prompt='这个项目的入口在哪？'".to_string(),
            ]),
            ..Default::default()
        }
    }
}

/// 工具即端口（ ③）：`execute` 只做「拆信封」——调用方上下文缺席时诚实失败，
/// 否则从请求折出执行期环境，把载荷与信封交给 [`Self::run`]，出口统一经 `port_result`。
#[async_trait::async_trait]
impl PortExecutor for AgentRunCapability {
    async fn execute(&self, exec: PortExecContext, input: PortInput) -> PortOutcome {
        let Some(ctx) = exec.ctx else {
            return missing_caller();
        };
        let env = ExecEnv::from_request(&*ctx);
        port_result(self.run(input.payload, &env, ctx).await)
    }
}

fn worker_request_metadata(
    ctx: &Arc<dyn PluginInvokeRequest>,
    route: &str,
    child_agent_id: &str,
    effective_workdir: &Option<String>,
) -> Value {
    // 线上只有智能体地址（id 是本插件存储键，出线就换算成地址）。
    let mut metadata = json!({
        "agent_adr": crate::identity::agent_adr(child_agent_id),
        "workdir": ctx.get(WORKDIR).or_else(|| effective_workdir.clone()),
    });
    metadata[symbio_plugin_api::PLUGIN_PATH_KEY] = json!(route);
    if let Some(source) = ctx
        .get(SOURCE_PRINCIPAL)
        .filter(|source| !source.trim().is_empty())
    {
        metadata["source_principal"] = json!(source);
    }
    metadata
}

/// 父会话批准只通过 collectors 消费一次性 grant 后写入的 ctx 标记传递。
/// 模型可伪造的 `args.approved` 不参与恢复动作选择（历史字段仍可被 serde 忽略读取）。
fn resume_action(ctx: &dyn PluginInvokeRequest) -> ResumeAction {
    let approved = ctx
        .get_raw("approved")
        .and_then(|value| value.downcast::<String>().ok())
        .is_some_and(|value| value.as_str() == "true");
    if approved {
        ResumeAction::Approve
    } else {
        ResumeAction::Retry
    }
}

impl AgentRunCapability {
    async fn run(
        &self,
        args: Value,
        env: &ExecEnv,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> Result<Value, PluginError> {
        #[derive(serde::Deserialize, Clone)]
        struct RunRequest {
            /// 可选：新建子会话时沿用谁的人格（**裸 id**，不是地址）。
            /// 省略 → 默认用当前会话的人格；两者皆空 → 纯对话模式。
            /// 要跟已存在的智能体说话请给 child_agent_adr。
            #[serde(default)]
            persona_id: Option<String>,
            /// 首次调用必填；恢复调用（审批后续跑）可缺省
            #[serde(default)]
            prompt: String,
            /// 子智能体的工作目录（绝对路径）。None = 继承父会话工作目录。
            #[serde(default)]
            working_dir: Option<String>,
            // ── 以下为续会话 / 恢复调用字段 ──
            /// 续会话或审批恢复时的子智能体地址；省略则新开子智能体。
            #[serde(default)]
            child_agent_adr: Option<String>,
            /// 子智能体内待恢复节点 id（仅审批恢复时由 resume 机制注入）
            #[serde(default)]
            target_id: Option<String>,
        }
        let req: RunRequest = serde_json::from_value(args).map_err(|e| {
            PluginError::ValidationError(format!("参数反序列化失败，请核对契约类型或 Schema: {e}"))
        })?;

        if ctx.get(TOOL_CALL_ID).is_none() {
            return Err(PluginError::ValidationError(
                "agent_run 需要 tool_call_id 上下文".to_string(),
            ));
        }
        let parent_agent_adr = crate::identity::agent_adr_of_ctx(ctx.as_ref());
        if parent_agent_adr.is_empty() || crate::identity::id_of(&parent_agent_adr).is_none() {
            return Err(PluginError::ValidationError(
                "需要会话上下文（AGENT_KEY）".to_string(),
            ));
        }
        let parent = self
            .router
            .as_ref()
            .and_then(|w| w.upgrade())
            .ok_or_else(|| {
                PluginError::InternalError(
                    "agent_run 无法获取路由入口（插件构造时未捕获 PLUGIN_PARENT 引用）".to_string(),
                )
            })?;

        // ── 调用方的自身视图：关系判据（我是不是别人的子）+ 来源行的标题 ──
        //
        // 一次 stat 同时回答两个问题；失败时按「无归属、无标题」降级——关系判据
        // 的另一半（目标那一侧）仍会在下面各自校验，不靠这一格兜底。
        let me_id = crate::identity::id_of(&parent_agent_adr).unwrap_or_default();
        let me_node = agent_view(&parent, &ctx, me_id).await;
        let me_title = me_node
            .as_ref()
            .map(|node| node.title.clone())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| parent_agent_adr.clone());
        let me_parent = me_node.as_ref().and_then(parent_of);

        // ── 解析目标智能体：显式参数 > 当前会话绑定的智能体 > None（纯对话子智能体）──
        //
        // ⚠️ **默认值必须在本作用域可解释**（与 `forward_to_sub_agent`
        // 清空 `AGENT_KEY` 是同一条规则：跨作用域不继承「选中」）。
        // 本能力读的 agent 挂载点经**本作用域容器**的 VDFS 视图。默认值先过一遍
        // 本作用域的挂载点：不在我的清单里 ⇒ 我这一层没有默认（跨作用域不继承「选中」）。
        // **显式** `persona_id` 不受此限 —— 那是调用方的指令，仍在下面照旧校验。
        //
        // ## 人格用 id，投递用地址：两种值不同形
        //
        // `persona_id` 是**人格 id**（裸 id），`child_agent_adr` 是**会话地址**
        // （完整 `vap://agent/...`）。同形才最容易填错：浏览器端实测，把通讯录里的
        // `vap://agent/assistant` 抄进旧的 `agent_adr`（人格）会**静默新建**一个同人格
        // UUID 会话，再把它的答复当成 assistant 的答复——错了却毫无痕迹。
        // 把人格收成裸 id 后，地址填进来会当场报错并被引导到 `child_agent_adr`。
        let current_principal = crate::identity::principal_addr_in(ctx.as_ref());
        let current_agent = match current_principal.as_deref() {
            Some(adr) => match crate::identity::id_of(adr) {
                Some(id) if agent_exists(&parent, &ctx, id).await => Some(adr.to_string()),
                _ => None,
            },
            None => None,
        };
        let explicit_agent_adr = parse_persona_id(req.persona_id.as_deref())?;
        let agent_adr = explicit_agent_adr.clone().or(current_agent);
        let agent_id = agent_adr
            .as_deref()
            .and_then(crate::identity::id_of)
            .map(str::to_string);

        // ── 解析有效工作目录（显式参数 > 父会话继承），并校验目标 agent 目录存在 ──
        // 绝不静默降级：agent 目录缺失 / working_dir 非法直接报错回传 LLM。
        let effective_workdir: Option<String> = match req.working_dir.as_deref() {
            Some(provided) => Some(validate_working_dir(provided)?),
            None => self.workdir.clone(),
        };
        if let Some(aid) = &agent_id {
            if !agent_exists(&parent, &ctx, aid).await {
                return Err(PluginError::NotFound(format!(
                    "目标智能体 '{aid}' 不存在，无法委托任务。请检查 persona_id 是否正确。"
                )));
            }
        }

        // ── 子智能体 id + 续跑请求 + 首条消息（三者按调用形态确定）──
        // 三种调用形态：审批恢复（地址 + target_id）/ 续会话（child_agent_adr）/
        // 新建（只给 persona_id，或什么都不给）。判据只看**投递地址给没给**：
        // 给了地址就是跟那个会话说话，没给才是新建一个归我的私有会话。
        let requested_child_id = req
            .child_agent_adr
            .as_deref()
            .and_then(crate::identity::id_of)
            .map(str::to_string)
            .filter(|aid| !aid.is_empty());
        let (child_agent_id, resume_req, first_message): (
            String,
            Option<ResumeRequest>,
            Option<String>,
        ) = match (requested_child_id.as_deref(), req.target_id.as_deref()) {
            (Some(aid), Some(tid)) if !aid.is_empty() && !tid.is_empty() => {
                let stored = validate_subagent_exists(parent.clone(), &ctx, aid).await?;
                ensure_continuation_workdir(req.working_dir.as_deref(), stored.workdir.as_deref())?;
                ensure_continuation_agent(
                    explicit_agent_adr.as_deref(),
                    stored.principal_adr.as_deref(),
                )?;
                // 恢复调用：动作只认 collectors 发布的 ctx 可信标记，不读模型参数。
                let action = resume_action(ctx.as_ref());
                (
                    aid.to_string(),
                    Some(ResumeRequest {
                        target_id: tid.to_string(),
                        action,
                        args: None,
                        reason: None,
                        answer: None,
                    }),
                    None,
                )
            }
            (Some(aid), None) if !aid.is_empty() => {
                // 续会话：prompt 作为该智能体的下一轮用户消息，上下文自然延续。
                // 目标是平级还是我的子，由 `validate_subagent_exists` 按归属判；
                // 但**忙闲必须先判**——否则返回的是它当前那一轮的答案。
                let stored = validate_subagent_exists(parent.clone(), &ctx, aid).await?;
                if let Some(node) = agent_view(&parent, &ctx, aid).await {
                    ensure_idle(&node, "目标智能体")?;
                }
                ensure_continuation_workdir(req.working_dir.as_deref(), stored.workdir.as_deref())?;
                ensure_continuation_agent(
                    explicit_agent_adr.as_deref(),
                    stored.principal_adr.as_deref(),
                )?;
                (
                    aid.to_string(),
                    None,
                    Some(call_delivery(&me_title, &parent_agent_adr, &req.prompt)),
                )
            }
            _ => {
                // 首次调用：创建子智能体并落元数据。
                //
                // **层级封在一层**：子智能体不再获得"创建"这一支。委托的返回值只有
                // 一份，A→B→C 时 B 既是被委托者又是委托者，结果与责任都要二次翻译；
                // 而并行收益在一层内已经拿到。要跟别的智能体说话，它仍可续谈（上面
                // 那一支），只是不能再造新的私有会话。
                // `parent_agent_adr` 是跨模块归属事实，agent 存储在本域内换算归档；
                // `principal_adr` / `workdir` 供 chat 编排与详情展示。
                // `sandbox_adr` / `model_adr` 也随之落成会话属性——它们定义
                // 「这个子智能体怎么跑」，属**会话事实**而非消息属性
                // （地址写入不承载运行选项，归属是会话 metadata）。
                // 安全语义由沙箱承接（裁决 B）：子智能体继承父会话的沙箱选择，
                // 不再分别记 mode / risk_level。
                if let Some(parent_adr) = &me_parent {
                    return Err(PluginError::Forbidden(format!(
                        "子智能体不能再创建子智能体（当前会话归属于 {parent_adr}）。\
                         直接用自己的工具把这件事做完；需要别的角色时向通讯录里的地址投递。"
                    )));
                }
                let aid = uuid::Uuid::new_v4().to_string();
                if let Err(e) = register_subagent(
                    parent.clone(),
                    &ctx,
                    &aid,
                    &json!({
                        KEY_PARENT_AGENT_ADR: parent_agent_adr,
                        "principal_adr": agent_adr,
                        "workdir": effective_workdir,
                        // 资源选择原样继承完整地址；agent 不解析或反查这些资源。
                        "sandbox_adr": ctx.get(SANDBOX_ADR),
                        "mode": ctx.get(MODE),
                        "risk_level": ctx.get(RISK_LEVEL),
                        "model_adr": ctx.get(MODEL_ADR),
                        "title": format!("↳ {}", agent_id.as_deref().unwrap_or("子智能体")),
                    }),
                )
                .await
                {
                    return Err(PluginError::InternalError(format!(
                        "登记子会话安全元数据失败，已中止委托：{e}"
                    )));
                }
                (aid, None, Some(req.prompt.clone()))
            }
        };

        // 宿主装配的内部启动端口只在 worker 请求上下文里存在；缺席时保留进程内
        // 控制面 / 测试上下文路径。冲突必须硬失败，不能当作缺席回落到本进程执行。
        let subagent_executor = match ctx.get(symbio_plugin_api::port::PORT_BINDINGS) {
            Some(bindings) => match bindings.get(PORT_AGENT_SUBAGENT) {
                Ok(Some((_, executor))) => Some(executor),
                Ok(None) => None,
                Err(error) => return Err(PluginError::InternalError(error)),
            },
            None => None,
        };

        // ── 订阅子智能体的实时面（先于发起本轮，避免丢首帧）──
        //
        // 与 CLI / 前端**同一条路径**（转播桥走 `event_bus/subscribe` 路由，
        // 不再经登记表的特权后门）+ `vdfs.watch <智能体地址>` 开闸，**两步缺一不可**
        // （只订阅 = 永不响的频道；只 watch = 没有收件人）。会话域的实时面**只有
        // 这一条**：
        //
        // - 消息流式 = `<aid>/message/<mid>` 的 `updated` + `delta`；
        // - 智能体运行态 = `<aid>` 的 `updated`——**本轮结束的唯一判据**（一轮里根
        //   Turn 会多次定格，只有智能体节点离开 `working` 才是整轮结束）。
        //
        // 两者**不靠到达顺序**协作（那是把数据的属性当成传输的属性）：本桥的收尾
        // 判据是智能体节点的 `status`，而它是**回读**来的——回读永远最新且幂等。
        //
        // 订阅的摘除不再手写配对调用：收件端（`bus_rx`）随本函数返回而 drop，
        // 投递端 `tx.closed()` 感知后由插件的清理任务反注册（错误路径同样覆盖）。
        let bus_rx = subscribe_bus_frames(&parent, &ctx).await?;
        let agent_addr = agent_vdfs_addr(&child_agent_id);
        vdfs_watch(&parent, &ctx, &agent_addr, true).await;

        // ── 发起这一轮：发消息 = 写收件箱；恢复 = 对目标消息做动作 ──
        //
        // `agent/chat/send` 已随输入面双轨退役。进程内入队
        // 从此只剩**会话自己**那两条内部路径（收件箱写路径与它调的自主开轮）；一切跨作用域
        // 的写者——本工具建的子智能体、CLI、telegram、心跳调度插件——都写地址面，
        // 因为它们都不持有（也不该持有）那个 `AgentPlugin` 实例。
        //
        // 地址走**本作用域容器**的组合 vdfs 视图（`action_call`：fork + 动作契约 +
        // route，先例在 `validate_subagent_exists`）：容器把子插件按**实例名**列为
        // 子目录，`agent/<aid>` 命中的正是要写的那个会话插件实例。
        //
        // `mode` / `risk_level` / `model_adr` 随**会话 metadata** 继承
        // （见上面 `register_subagent` 的 json）：它们是会话属性，解析链
        // `req > metadata > 默认` 的第二档已经给了答案，随行携带会让同一事实有两个
        // owner（ 理由 1）。
        let rel = format!("{PLUGIN_ID_AGENT}/{child_agent_id}");
        let started: Result<(), PluginError> = if let Some(executor) = subagent_executor {
            let message = if let Some(m) = &first_message {
                // 信封 = route 路径（资源地址）+ 动作标记 + 契约载荷
                // （写体嵌套在 `content` 里，与前端 / e2e 同一形状）。
                let mut metadata = worker_request_metadata(
                    &ctx,
                    &format!("{agent_addr}/{SEG_INBOX}"),
                    &child_agent_id,
                    &effective_workdir,
                );
                metadata[symbio_plugin_api::PLUGIN_ACTION_KEY] =
                    json!(vdfs_write::Request::ACTION_KEY);
                PluginMessageWire {
                    metadata,
                    payload: json!({
                        "content": { "text": m.clone() },
                    }),
                }
            } else if let Some(r) = &resume_req {
                let mut metadata = worker_request_metadata(
                    &ctx,
                    &format!("{agent_addr}/{SEG_MESSAGES}/{}", r.target_id),
                    &child_agent_id,
                    &effective_workdir,
                );
                metadata[symbio_plugin_api::PLUGIN_ACTION_KEY] =
                    json!(resume_action_key(&r.action));
                PluginMessageWire {
                    metadata,
                    payload: json!({
                        "payload": {
                            "args": r.args,
                            "reason": r.reason,
                            "answer": r.answer,
                            "mode": ctx.get(MODE),
                            "risk_level": ctx.get(RISK_LEVEL),
                        },
                    }),
                }
            } else {
                return Err(PluginError::InternalError(
                    "agent_run 未确定本轮输入（message 与 resume 皆空）".to_string(),
                ));
            };
            let env = ExecEnv::from_request(&*ctx);
            let outcome = executor
                .execute(
                    PortExecContext {
                        abort: env.abort().clone(),
                        idempotency_key: format!(
                            "{PORT_AGENT_SUBAGENT}:{}",
                            ctx.get(TOOL_CALL_ID)
                                .unwrap_or_else(|| child_agent_id.clone())
                        ),
                        sink: env.sink().clone(),
                        emit: PortFactEmit::silent(),
                        ctx: Some(ctx.clone()),
                        subject: ctx
                            .get(TOOL_CALL_ID)
                            .unwrap_or_else(|| child_agent_id.clone()),
                        principal: crate::identity::principal_addr_in(ctx.as_ref())
                            .unwrap_or_else(|| symbio_plugin_api::PRINCIPAL_MAIN.to_string()),
                        origin: None,
                        scratch_dir: None,
                        reader: None,
                        source: crate::identity::principal_addr_in(ctx.as_ref())
                            .unwrap_or_else(|| symbio_plugin_api::PRINCIPAL_MAIN.to_string()),
                    },
                    PortInput {
                        port: PORT_AGENT_SUBAGENT.to_string(),
                        // 线上载荷只传地址：子智能体地址由本插件拼装（identity 收口）。
                        payload: json!({
                            "child_agent_adr": crate::identity::agent_adr(&child_agent_id),
                            "message": message,
                        }),
                    },
                )
                .await;
            if let Some(reason) = outcome.authz.denial() {
                Err(PluginError::InternalError(reason.to_string()))
            } else if let Some((_, why)) = outcome.error {
                Err(PluginError::InternalError(why))
            } else {
                Ok(())
            }
        } else if let Some(message) = first_message {
            action_call(
                &parent,
                &format!("{rel}/{SEG_INBOX}"),
                vdfs_write::Request {
                    content: VdfsContent::text(message),
                },
                &ctx,
            )
            .await
            .map(|_| ())
        } else if let Some(r) = resume_req {
            // 恢复不是「一条新消息」，而是对**当时那条消息**的动作（入队会让它排在
            // 一批新消息之后，等到被消费时候选早已被改写，语义当场失效）。落点 =
            // 目标消息自身，动作名直接取 `ResumeAction` 的 snake_case 线上词——
            // **不另造一套**（同一批语义多一套名字就多一处漂移）。
            let payload = Some(json!({
                "args": r.args,
                "reason": r.reason,
                "answer": r.answer,
                // 恢复也跑解析链，这一档由动作载荷给（实现侧读键）
                "mode": ctx.get(MODE),
                "risk_level": ctx.get(RISK_LEVEL),
            }));
            let addr = format!("{rel}/{SEG_MESSAGES}/{}", r.target_id);
            let out = match r.action {
                symbio_platform::kernel::chat::chat_node::ResumeAction::RetrySubtree => {
                    action_call(
                        &parent,
                        &addr,
                        actions::retry_subtree::Request { payload },
                        &ctx,
                    )
                    .await
                }
                symbio_platform::kernel::chat::chat_node::ResumeAction::Retry => {
                    action_call(&parent, &addr, actions::retry::Request { payload }, &ctx).await
                }
                symbio_platform::kernel::chat::chat_node::ResumeAction::Approve => {
                    action_call(&parent, &addr, actions::approve::Request { payload }, &ctx).await
                }
                symbio_platform::kernel::chat::chat_node::ResumeAction::Reject => {
                    action_call(&parent, &addr, actions::reject::Request { payload }, &ctx).await
                }
                symbio_platform::kernel::chat::chat_node::ResumeAction::Supply => {
                    action_call(&parent, &addr, actions::supply::Request { payload }, &ctx).await
                }
                symbio_platform::kernel::chat::chat_node::ResumeAction::Answer => {
                    action_call(&parent, &addr, actions::answer::Request { payload }, &ctx).await
                }
                symbio_platform::kernel::chat::chat_node::ResumeAction::RetryCompaction => {
                    action_call(
                        &parent,
                        &addr,
                        actions::retry_compaction::Request { payload },
                        &ctx,
                    )
                    .await
                }
            };
            out.map(|_| ())
        } else {
            // 三个调用形态已保证二者必有其一；走到这里说明上面漏了一种形态，
            // 如实报错而不是凭空发起一轮没有输入的执行。
            Err(PluginError::InternalError(
                "agent_run 未确定本轮输入（message 与 resume 皆空）".to_string(),
            ))
        };
        if let Err(e) = started {
            // 委托失败：摘除 vdfs 闸门（订阅随收件端 drop 由插件清理任务反注册），
            // 错误直接作为工具结果回传
            vdfs_watch(&parent, &ctx, &agent_addr, false).await;
            return Err(e);
        }

        // ── 转播子智能体过程 → 父视图（执行期出口）──
        //
        // 出口由**执行期环境**给出（`route()` 直连调用时退化为 `Null`：同一份代码
        // 不发增量）；中止同样来自环境——出口没有可关闭的通道，因此「对端消失」
        // 不再是可依赖的信号，中止必须写成一条 select 分支。
        //
        // 转播任务**spawn**（不是内联 await）：① 与后台推进的子智能体并发排水，
        // 避免订阅通道积压；② 父会话中止时本 future 会被 drop，而 spawn 出去的
        // 任务仍会跑到清理（摘除订阅），不留订阅泄漏。
        let sink = env.sink().clone();
        let abort = env.abort().clone();
        let relay = tokio::spawn(relay_bridge(
            RelayBridge {
                bus_rx,
                router: parent.clone(),
                invoke_ctx: ctx.clone(),
                agent_addr,
                rel_base: format!("{PLUGIN_ID_AGENT}/{child_agent_id}"),
                child_agent_id,
                agent_id,
                // 转播锚 = 本工具调用**在转写里的节点地址**：优先 `TOOL_NODE_ID`
                // （流式累积器分配的工具卡 id，卡的真实地址）；审批续跑等路径
                // 没有这一格时退回 wire id `TOOL_CALL_ID`（旧形状，见
                // `relay_anchor_of` 的单测）。锚错一格的表现：前端按 `parent_id`
                // 建树时找不到父节点，子智能体内容全体升到会话根。
                tool_call_id: relay_anchor_of(ctx.as_ref()),
            },
            sink,
            abort,
        ));
        let outcome = relay
            .await
            .unwrap_or_else(|e| RelayOutcome::Failed(format!("转播任务异常终止: {e}")));

        match outcome {
            RelayOutcome::Done(text) => Ok(json!({ "content": text })),
            // 待用户动作：只回传**意图载荷**（`failure_kind` + `prompt`），
            // 节点由 `agent/tools/tool_executor` 以统一 id 构造。
            RelayOutcome::Pending {
                text,
                prompt,
                failure_kind,
            } => Ok(json!({
                "content": text,
                "success": false,
                "failure_kind": failure_kind,
                "prompt": prompt,
            })),
            RelayOutcome::Failed(e) => Err(PluginError::InternalError(e)),
        }
    }
}

/// 子智能体转播的**结局**——转播桥的返回值，也是「子智能体跑完了什么」的唯一表达。
///
/// 收口前这些结局以「通道帧」回传（最终文本塞进 `{"content": ...}` 哨兵帧、
/// 错误走 `PluginFrame::Error`、待审批靠节点冒泡），消费端再从帧面反推语义。
/// 现在它们是三个具名变体，消费端（`tool_executor`）直接按变体分派。
enum RelayOutcome {
    /// 子智能体本轮结束，产出最终答复文本。
    Done(String),
    /// 子智能体内出现待用户动作（审批 / 提问）：本工具据此以「待用户响应」结束。
    Pending {
        /// 卡片正文
        text: String,
        /// 本工具的续跑参数（`agent/resume` 重执行 agent_run 时读它）
        prompt: Value,
        /// 子智能体给出的 `failure_kind`（`needs_approval` / `needs_interaction`）
        failure_kind: String,
    },
    /// 子智能体以错误结束（智能体节点 `attributes.error`）。
    Failed(String),
}

/// 目标智能体是否存在（**本作用域**的 agent 挂载点）。
///
/// 判据走地址面（`stat agent/<id>`），不走 owner 插件的存储——E-009 禁兄弟插件依赖，
/// 智能体的存在性由 `agent` 插件经 VDFS 回答。任何错误（挂载点缺席 / 存储故障）↔
/// 「不存在」处理——委托目标缺失是参数问题，不值得把存储抖动上抛成另一条报错。
async fn agent_exists(
    parent: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    agent_id: &str,
) -> bool {
    let addr = format!("{PLUGIN_ID_AGENT}/{agent_id}");
    action_call(parent, &addr, vdfs_stat::ACTION_KEY, ctx)
        .await
        .is_ok()
}

/// 一个智能体的节点视图（标题 / 运行态 / metadata）——本工具判断关系与忙闲的唯一读数。
///
/// 走地址面 `stat` 而不是存储：`agent` 目录与运行态的 owner 是 provider，
/// 本工具只消费它的回答（E-009 禁兄弟依赖；`agent_exists` 同理）。
async fn agent_view(
    parent: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    agent_id: &str,
) -> Option<VdfsNode> {
    let addr = format!("{PLUGIN_ID_AGENT}/{agent_id}");
    let resp = action_call(parent, &addr, vdfs_stat::ACTION_KEY, ctx)
        .await
        .ok()?;
    payload_as::<VdfsNode>(resp).ok()
}

/// 节点上的 `metadata.parent_agent_adr`（空 / 自引用按无归属处理，与 `Agent` 同判）。
fn parent_of(node: &VdfsNode) -> Option<String> {
    node.attributes
        .get("metadata")
        .and_then(|meta| meta.get(KEY_PARENT_AGENT_ADR))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|parent| !parent.is_empty() && *parent != crate::identity::agent_adr(&node.name))
        .map(str::to_string)
}

/// 目标正在跑一轮 ⇒ 拒绝投递。
///
/// 为什么不排队：本工具是**同步调用**，它的返回值取自「目标这一轮的终答」。
/// 目标已经在跑一轮时写进去，排队的那条消息会等它当前这轮结束才被消费，而本工具
/// 等的也是「离开 working」——两者会撞在同一刻，返回的却是**别人那一轮**的答案。
/// 与其返回一个错答案，不如明说「它在忙」。
fn ensure_idle(node: &VdfsNode, label: &str) -> Result<(), PluginError> {
    if node.status == VDFS_STATUS_WORKING {
        return Err(PluginError::ValidationError(format!(
            "{label}正在处理一轮任务，现在投递会拿到它上一轮的结果。等它空闲再调用。"
        )));
    }
    Ok(())
}

/// 投递给**已存在的**智能体时的来源行。
///
/// 智能体之间的投递不进"消息"语义（它是同步调用），但收件方看到的就是一条用户消息
/// ——不写清"谁在问、答复去哪"，它会以为这是人发的，于是把结果留在自己的转写里，
/// 调用方永远等不到。这一行是**回复路由**的唯一交代处（群聊那一侧的对应物是
/// `chat_send` 的房间上下文）。
///
/// **只加在续谈上**：新建的子会话没有历史，这条 prompt 就是它全部的背景，多一行
/// 来源只会把任务正文挤下去（「委托的 prompt 原样送达」是一条既有不变量）；
/// 歧义只存在于**已经有历史**的会话——那里才需要回答"这条是谁发的"。
fn call_delivery(from_title: &str, from_adr: &str, body: &str) -> String {
    format!(
        "来自智能体「{from_title}」（{from_adr}）的一次调用：你的本轮答复会作为结果返回给它，\
         不需要回信。\n\n{body}"
    )
}

fn ensure_continuation_workdir(
    provided: Option<&str>,
    stored: Option<&str>,
) -> Result<(), PluginError> {
    if let Some(provided) = provided {
        let provided = validate_working_dir(provided)?;
        let Some(stored) = stored else {
            return Err(PluginError::ValidationError(
                "目标子会话没有工作目录，续会话不能声明 working_dir".to_string(),
            ));
        };
        if symbio_plugin_api::vdfs_normalize_path(&provided)
            != symbio_plugin_api::vdfs_normalize_path(stored)
        {
            return Err(PluginError::ValidationError(
                "续会话不能更改 working_dir；请省略该参数以沿用子会话原工作目录".to_string(),
            ));
        }
    }
    Ok(())
}

fn ensure_continuation_agent(
    provided: Option<&str>,
    stored: Option<&str>,
) -> Result<(), PluginError> {
    let Some(provided) = provided.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(());
    };
    if stored != Some(provided) {
        return Err(PluginError::Forbidden(format!(
            "续会话不能更改 persona_id；目标会话使用的智能体与声明不一致（{provided}）"
        )));
    }
    Ok(())
}

/// `persona_id` 只收**裸 id**，转成地址供内部使用。
///
/// 与 `child_agent_adr` 不同形的理由：两者曾共用 `vap://agent/...` 形状，模型把
/// 通讯录地址抄进人格位后，工具静默新建了一个 UUID 子会话，返回的却是另一个
/// 智能体的答复。现在地址填进人格位会当场报出该去哪个字段——错误在参数面止住，
/// 不进入「创建一个错会话再等下一轮纠正」的路径。
fn parse_persona_id(provided: Option<&str>) -> Result<Option<String>, PluginError> {
    let Some(trimmed) = provided.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if trimmed.contains("://") || trimmed.contains('/') || trimmed.contains('\\') {
        return Err(PluginError::ValidationError(format!(
            "persona_id 只能是人格 id（如 `researcher`），不是地址。\
             要跟一个完整地址对话，请用 child_agent_adr（实际收到：{trimmed}）"
        )));
    }
    Ok(Some(crate::identity::agent_adr(trimmed)))
}

/// 校验 working_dir：绝对路径、拒绝 `..` 段、支持 `~` 展开。
fn validate_working_dir(provided: &str) -> Result<String, PluginError> {
    let trimmed = provided.trim();
    if trimmed.is_empty() {
        return Err(PluginError::ValidationError(
            "working_dir 不能为空".to_string(),
        ));
    }
    if trimmed.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(PluginError::ValidationError(format!(
            "Invalid working_dir '{provided}': `..` components are forbidden."
        )));
    }
    let expanded = symbio_plugin_api::plugin_expand_tilde_path(std::path::Path::new(trimmed));
    if !expanded.is_absolute() && !expanded.has_root() {
        return Err(PluginError::ValidationError(format!(
            "Invalid working_dir '{provided}': must be an absolute path. \
             Examples: `/tmp/proj`, `C:\\repo\\myproj`, `~/work`."
        )));
    }
    Ok(expanded.to_string_lossy().to_string())
}

/// 该地址上的智能体节点在不在：在 ⇒ `Some(节点)`，不在 ⇒ `None`。
///
/// 这是本工具**唯一**的分支判据（见 [`super::super::tools::subagent`] 模块头
/// 「地址在不在」）：投递、新建、续谈、层级封口全都由它一个答案决定，不另设
/// 注册表或状态位。
///
/// ## 探针为什么走 VDFS 纯接口（而不是一条专用协议）
///
/// 会话的**唯一**读入口是 VDFS（`read(<根>/agent/<aid>)`），存在性因此也该由
/// 同一层回答——不需要一条专为回答「在不在」而读回整份历史的专用路由。
///
/// 调用走**本作用域容器**的组合 vdfs 视图（[`action_call`]）：容器把子插件按
/// **实例名**列为子目录，而 `route` 分发用的是同一个键，因此 `agent/<aid>`
/// 命中的正是本工具要写入收件箱的那个会话插件实例——子智能体分形子树里
/// 同样成立。线路形状（`vdfs/*` 的信封）不进本文件，也不新增插件间依赖。
///
/// `NotFound` 折成 `None` 而不是错误：对调用方而言「没有」是一个正常答案，
/// 它据此走新建。其余错误（路由不通、载荷畸形）照旧上抛——那是故障，不是答案。
async fn probe_agent_node(
    parent: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    agent_id: &str,
) -> Result<Option<VdfsNode>, PluginError> {
    let addr = format!("{PLUGIN_ID_AGENT}/{agent_id}");
    match action_call(parent, &addr, vdfs_stat::ACTION_KEY, ctx).await {
        Ok(resp) => Ok(payload_as::<VdfsNode>(resp).ok()),
        Err(e) => {
            let err = plugin_error_as_vdfs(e);
            if matches!(err, VdfsError::NotFound(_)) {
                Ok(None)
            } else {
                Err(err.into())
            }
        }
    }
}

/// 续会话存在性轻校验：该会话必须在**本作用域**的智能体存储里。
///
/// `PersistentChatAgent` 是惰性句柄（`agent/open` 永远成功），无法直接探测
/// 文件存在性；该校验防止 LLM 拼错 agent_id 时 `get_or_create_agent`
/// 静默创建出一个顶层孤儿会话。
///
/// ## 判据只有「在不在」，没有第三种状态
///
/// 判据只有「在不在」：拼错 id 时 stat 返回 `NotFound`，存在但还没说过话的会话
/// 照样可投递——那正是刚建好的智能体，投递给它就是给它第一轮。
async fn validate_subagent_exists(
    parent: Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    agent_id: &str,
) -> Result<SubagentMetadata, PluginError> {
    let current_agent_adr = crate::identity::agent_adr_of_ctx(ctx.as_ref());
    if current_agent_adr.is_empty() {
        return Err(PluginError::ValidationError(
            "续会话需要当前会话上下文（AGENT_KEY）".to_string(),
        ));
    }
    let Some(node) = probe_agent_node(&parent, ctx, agent_id).await? else {
        return Err(PluginError::NotFound(format!(
            "智能体 '{agent_id}' 不存在（地址不在通讯录里）。\
             要新建一个会话请省略地址参数。"
        )));
    };
    let metadata = node
        .attributes
        .get("metadata")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            PluginError::Forbidden("子会话缺少归属元数据，无法继续该对话".to_string())
        })?;
    let owner = metadata
        .get(KEY_PARENT_AGENT_ADR)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    // 归属判据：**我的子**（owner = 我）或**平级**（owner 为空）可续谈；
    // 别人的子智能体不行——它是父会话的私有执行记录，不是公共资源。
    // 「平级可被任何人调用」与「子只归父」是同一条判据的两半，写在一处才不会分叉。
    if !owner.is_empty() && owner != current_agent_adr {
        return Err(PluginError::Forbidden(format!(
            "智能体 '{agent_id}' 是 {owner} 的子智能体，不能由当前会话注入或读取其上下文"
        )));
    }
    Ok(SubagentMetadata {
        workdir: metadata
            .get("workdir")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|workdir| !workdir.is_empty())
            .map(validate_working_dir)
            .transpose()?
            .map(|workdir| symbio_plugin_api::vdfs_normalize_path(&workdir)),
        principal_adr: metadata
            .get("principal_adr")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|adr| !adr.is_empty())
            .map(str::to_string),
    })
}

/// 登记子智能体：经**组合 vdfs 视图**在 `<挂载名>/<aid>` 上写一次。
///
/// 带 `create` 意图 ⇒ 不存在则**就地创建**，且地址末段就是会话 id
/// （写契约的「两种目标形态」表）——子智能体 id 因此仍由本文件
/// 决定（它是 uuid，会出现在 `agent_run` 的 `agent_id` 参数里）。
///
/// ## 为什么不再 `route` 一条路由
///
/// 「写会话 metadata」的第二份实现是 `fork` 一个 ctx、把路径作参数
/// `route` 到 `agent/update` 再拿回执。那条专用路由已退役（2026-09-23）：
/// 而 VDFS 的 `write` 本来就覆盖这件事（同一个实现、同一份浅合并）。
/// 绕路由还为一次纯数据写入白搭了一层 invoke 信封。
///
/// 取视图的方式与 [`validate_subagent_exists`] 同款（先例在那里）：
/// 本作用域容器的 vdfs 视图里，`agent` 就是本工具要写入收件箱的那个插件实例，
/// 子智能体分形子树里同样成立。
async fn register_subagent(
    parent: Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    agent_id: &str,
    metadata: &Value,
) -> Result<(), PluginError> {
    let addr = format!("{PLUGIN_ID_AGENT}/{agent_id}");
    let body = json!({ "metadata": metadata }).to_string();
    let write_ctx = ctx.fork();
    write_ctx.set(TRUSTED_VDFS_WRITE, ());
    action_call(
        &parent,
        &addr,
        vdfs_write::Request {
            content: VdfsContent::text(body).with_create(),
        },
        &write_ctx,
    )
    .await?;
    Ok(())
}

// 实时面的**解包**不在这里：`event_bus_vdfs_change_of` 走 `symbio-sdk` 的公共入口
// （信封形状是跨模块契约，本文件曾是三份手写副本之一）。这里只留「解出来之后怎么用」。

/// 一条变更是否落在**某条消息节点自身**的地址上（`<aid>/message/<mid>`）。
///
/// 判据是**地址形状**，不是「路径等于某个目录」：会话容器的统一形状是
/// `<aid>/<集合段>/<项 id>`，本桥只认「消息」这一段的**项**——集合目录本身
/// （`<aid>/message`）、更深的层级、以及别的集合段（记忆 / 工作目录 / 子智能体）
/// 都不认。这样新增一类集合时，本桥的判据不需要改。
fn is_message_item_addr(msg_prefix: &str, path: &str) -> bool {
    match path.strip_prefix(msg_prefix) {
        Some(rest) => !rest.is_empty() && !rest.contains('/'),
        None => false,
    }
}

/// 转播桥的入参。
///
/// 成组而不是 11 个位置参数：参数表里有一半是「同一件事的两半」（`agent_addr`
/// 与 `rel_base` 是**同一个地址**的展示口径与 provider 口径），摊平之后既看不出
/// 这层关系，也容易在调用点把两个口径传反。
struct RelayBridge {
    /// VDFS 变更的收件端（`event_bus` 那一路）
    bus_rx: tokio::sync::mpsc::Receiver<PluginFrame>,
    /// 回读用的请求上下文（stat / read 经容器 vdfs 视图发起）
    invoke_ctx: Arc<dyn PluginInvokeRequest>,
    /// 摘除 vdfs 闸门要用（`vdfs.unwatch`；订阅摘除随收件端 drop 走插件清理）
    router: Arc<dyn Plugin>,
    /// 子智能体的**展示地址**（`<根>/agent/<aid>`）——判定变更归属
    agent_addr: String,
    /// 子智能体在 provider 子树内的地址（`agent/<aid>`）——回读用
    rel_base: String,
    child_agent_id: String,
    agent_id: Option<String>,
    tool_call_id: String,
}

/// 子智能体转播任务：把子智能体的**实时面**汇入**执行期出口**。
///
/// ## 一条通道，两类地址（与 `apps/cli/src/client.rs` 同构）
///
/// 会话域的实时面只有一条，落点恒为**被变更节点自身的地址**：
///
/// - `<aid>` = **智能体运行态**（容器节点）——本轮结束的唯一判据（一轮里根 Turn 会
///   多次定格，只有智能体节点离开 `working` 才是整轮结束）。变更随 `data` 带全量节点
///   视图（与 `stat` 同源构造）⇒ 零回读；无载荷 ⇒ 回读兜底。
/// - `<aid>/<集合段>/<项 id>` = **集合项**，对消息即 `<aid>/message/<mid>`——`data`
///   就是那条 `ChatNode`，语义在字段上：`delta` 追加 / `content` 替换 /
///   `status = removed` 移除。全量帧自给自足；窄增量帧撞上未知身份 ⇒ 回读基线。
///
/// 于是本桥的读策略是**按字段省**：`delta` 且该 id 已知 ⇒ 一次 I/O 都不做
/// （流式正文的绝大多数帧走这里）；全量帧 ⇒ 直接用载荷；仅「无正文且身份未知」
/// ⇒ `stat` + `read`。
///
/// ## 与「顺序」的关系
///
/// 两类变更**不靠到达顺序**协作。旧版靠「同一条流 + 同一个 `seq` 计数器」推出
/// 「读到不忙 ⇒ 本轮消息帧都已处理」；那条推理的前提（顺序是**传输**属性）已被
///  纠正为「顺序是**节点**属性」（`ChatNode.seq` 决定显示顺序）。现在
/// 的收尾判据是智能体节点的 `status` 本身——回读即得，与谁先到无关。
///
/// ## 本桥是「子智能体 → 父视图」的**唯一翻译点**
///
/// 收口前，翻译散在两处：本桥把节点原样转发到工具输出通道，`tool_executor`
/// 再对每一帧做二次分派（user 角色过滤、`parent_id` 锚定、`Assistant → Tool`
/// 角色改写、`Reset`/`Warn` 丢弃）。两处翻译意味着**规则会漂移**，而且
/// `tool_executor` 必须为「工具可以返回事件流」这件事付出一整段帧循环的代价。
/// 现在翻译只剩这里一处，出口下游（转写唯一写入点）只做落地。
///
/// 这里做**编排**（读帧、回读、累积正文、收尾），翻译本身分三个有名字的纯函数——
/// [`pending_bubble_of`]（审批与提问冒泡识别）、[`message_fate`]（消息过滤，地址形状那一半
/// 在 [`is_message_item_addr`]）、[`relabel_for_parent`]（节点改写）。每组语义因此可以被
/// 单独引用与单测：读的人能指着一段说「这里错了」，而不是「那 238 行里某处错了」。
///
/// ## 收尾
///
/// 返回 [`RelayOutcome`]：最终答复（= 最后一条**已完成**的助手正文）/
/// 待用户动作载荷 / 子智能体错误。优先级与收口前一致——错误 > 待审批 > 文本。
async fn relay_bridge(b: RelayBridge, sink: ExecEventSink, abort: ExecAbortSignal) -> RelayOutcome {
    let RelayBridge {
        mut bus_rx,
        invoke_ctx,
        router,
        agent_addr,
        rel_base,
        child_agent_id,
        agent_id,
        tool_call_id,
    } = b;
    // 消息变更的落点：信封的 `path` 恒为**那条消息节点自身**的地址
    // （`<aid>/message/<mid>`）。会话是容器、其下是并列的集合，因此本桥按**地址形状**
    // 认人（`<agent_addr>/<集合段>/<项 id>`），而不是「目录 + 载荷里的 id」——
    // 后者要求消费端把地址反推回来，且无法推广到第二类集合（任务 / 请求队列）。
    let msg_prefix = format!("{agent_addr}/{SEG_MESSAGES}/");

    // 助手正文累积（按消息 id）：最终结果取「最后一条**已完成**的助手正文」而非
    // 「最后处理到的文本」——流式片段或子 agent 的内部独白不能被误当成最终答案。
    let mut text_by_id: HashMap<String, String> = HashMap::new();
    let mut text_order: Vec<String> = Vec::new();
    let mut completed_ids: HashSet<String> = HashSet::new();
    // 已回读过身份的消息 id —— 带 `delta` 的帧据此走**零回读**路径
    let mut known: HashSet<String> = HashSet::new();
    // 最近一次回读到的完整记录（锚定判定要用它的 `parent_id`）
    let mut records: HashMap<String, ChatNode> = HashMap::new();
    // 被 Withheld 的节点 id（子智能体每轮的 user 委托 prompt）。全量帧的 parent_id
    // 指向这些轮根，而它们不进父视图——父 id 在父会话里不存在，前端建树时判为
    // 孤儿、全体升根。记住它们，节点改写才知道哪些 parent_id 必须改锚。
    let mut withheld_ids: HashSet<String> = HashSet::new();
    let mut relay_error: Option<String> = None;
    // 子智能体内的待用户动作：只**捕获载荷**，不落出口——节点由 `tool_executor`
    // 以派生 id（调用 id → 结果节点 id）构造。若此处也落一个（子智能体自己的 id），前端
    // 会收到两个 id 但同 parent_id 的审批卡：重复 UI，且 resume 只删得掉一个。
    let mut pending: Option<RelayOutcome> = None;

    loop {
        tokio::select! {
            // 父会话中止 / 本轮收尾（`AbortGuard` 注销时置位）→ 停止转播。
            // 出口没有可关闭的通道，因此中止必须**显式**感知；这条路由取代了
            // 「send 失败 ⇒ 对端已消失」那个隐式信号（它曾把每一次正常收尾
            // 都误读成中止）。
            _ = abort.cancelled() => break,

            // ── VDFS 变更：智能体运行态 + 消息（**同一条通道**）──
            maybe = bus_rx.recv() => {
                let Some(frame) = maybe else {
                    // 订阅被摘除：已没有第二条通道可等，直接收尾。
                    break;
                };
                let Some(change) = event_bus_vdfs_change_of(&frame) else {
                    // 不是变更：只可能是**背压重同步指令**（通道满时后端丢帧并补送它，
                    // 含义是「你可能漏了帧，按自己的作用域重读」）。漏掉它的代价在本桥是
                    // 不对称的——消息面另有「身份未知 ⇒ 回读基线」兜底，而智能体运行态那一帧
                    // 一旦漏掉，本轮结束就没人宣告：子智能体早已收尾，这里却一直等到父会话中止。
                    if event_bus_resync_of(&frame, EVENT_BUS_KIND_VDFS) {
                        if let Some(node) = stat_node(&router, &invoke_ctx, &rel_base).await {
                            if let Some(err) = round_end_of(&node) {
                                relay_error = err;
                                break;
                            }
                        }
                    }
                    continue;
                };

                // ① 智能体运行态：本轮结束的唯一判据。`data` = 全量节点视图（与
                // `stat` 同源构造，零回读）；无载荷 ⇒ 回读兜底。
                if change.path == agent_addr {
                    let node = match change.data {
                        Some(v) => serde_json::from_value::<VdfsNode>(v).ok(),
                        None => stat_node(&router, &invoke_ctx, &rel_base).await,
                    };
                    let Some(node) = node else { continue; };
                    if let Some(err) = round_end_of(&node) {
                        // 子智能体以错误结束时，错误本身仍是子智能体节点的持久状态，
                        // 这里只把它取出来作为本桥的结局（不再经错误帧转播）。
                        relay_error = err;
                        break;
                    }
                    continue;
                }

                // ② 消息变更：落点是那条消息**节点自身**的地址
                // （`<agent_addr>/message/<mid>`）——集合目录本身、记忆 / 工作目录 /
                // 子智能体 / 别的会话 / 更深层级一律不认；`data` 缺失 ⇒ 无载荷，
                // 回读收敛不归本桥管。
                if !is_message_item_addr(&msg_prefix, &change.path) {
                    continue;
                }
                let Some(data) = change.data else { continue };
                let Ok(message) = serde_json::from_value::<ChatNode>(data) else { continue };
                let mid = message.id.clone();

                // 删除优先：本地索引与父视图同步移除——身份改写、正文累积对已删
                // 节点没有意义。判据在 [`message_fate`]（与 user 过滤同一条）。
                if matches!(message_fate(&message), MessageFate::Removal) {
                    text_by_id.remove(&mid);
                    text_order.retain(|x| x != &mid);
                    completed_ids.remove(&mid);
                    known.remove(&mid);
                    records.remove(&mid);
                    withheld_ids.remove(&mid);
                    // 删除按 id 生效（不依赖父子锚点），原样转发。
                    sink.emit(symbio_plugin_api::llm_removed_frame(&mid)).await;
                    continue;
                }

                // ③ 纯增量 + 身份已知 ⇒ **零回读**（流式正文的绝大多数帧）
                if let Some(delta) = message.delta.clone() {
                    if known.contains(&mid) {
                        // 过滤按**已知身份**判，不按这一帧判：窄增量帧没有角色格，
                        // 拿它当「不是 user」放行，等于把已经拦下的委托 prompt 从
                        // 流式面漏回父视图（那条 id 不在父智能体存储里，前端只能编辑失败）。
                        let Some(record) = records.get(&mid) else { continue };
                        if matches!(message_fate(record), MessageFate::Withheld) {
                            withheld_ids.insert(mid.clone());
                            continue;
                        }
                        if let Some(buf) = text_by_id.get_mut(&mid) {
                            buf.push_str(&delta);
                        }
                        let mut out = ChatNode {
                            id: mid.clone(),
                            delta: Some(delta),
                            ..Default::default()
                        };
                        // 改写走同一条判据（[`relabel_for_parent`]）。这一帧只有 id 与
                        // 增量，折不出 `Assistant`，因此它得到的只有锚定——角色与主体
                        // **不**在这里改写，父会话早已按首次回读的完整帧记下了改写后的角色。
                        relabel_for_parent(&mut out, &tool_call_id, &withheld_ids);
                        sink.emit(out).await;
                        continue;
                    }
                }

                // ④ 全量帧：自给自足——身份 / 正文 / 状态都在载荷里，不再回读。
                //    只有「窄增量帧撞上未知身份」（订阅晚于流开始）或既无 `content`
                //    又无 `delta` 的状态帧才回读基线（历史面 `read` 地址不变）。
                let mut message = if message.content.is_some() {
                    message
                } else {
                    let rel = format!("{rel_base}/{SEG_MESSAGES}/{mid}");
                    let Some(node) = stat_node(&router, &invoke_ctx, &rel).await else {
                        continue;
                    };
                    let text = read_text(&router, &invoke_ctx, &rel).await.unwrap_or_default();
                    let Some(m) = message_of_node(&node, text) else { continue };
                    m
                };
                known.insert(mid.clone());
                records.insert(mid.clone(), message.clone());

                // 助手正文：**在锚定之前**累积——锚定会把顶层节点的角色改写成
                // Tool，而"最终答复"的判据是助手正文。
                if message.node_role() == Some(NodeRole::Assistant)
                    && (message.is_text() || message.msg_type.is_none())
                {
                    if !text_by_id.contains_key(&mid) {
                        text_order.push(mid.clone());
                    }
                    text_by_id.insert(
                        mid.clone(),
                        message.content.as_ref().map(|c| c.to_text()).unwrap_or_default(),
                    );
                }
                if matches!(
                    message.status,
                    Some(NodeStatus::Completed)
                        | Some(NodeStatus::Failed)
                        | Some(NodeStatus::Aborted)
                ) {
                    completed_ids.insert(mid.clone());
                }

                // ── 审批 / 提问冒泡：转成**载荷**，不落节点 ──
                // 判据与载荷形状都在 [`pending_bubble_of`] 里（那里有「为什么不落节点」）。
                if let Some(bubble) = pending_bubble_of(
                    &message,
                    text_by_id.get(&mid).map(String::as_str).unwrap_or_default(),
                    agent_id.as_deref(),
                    &child_agent_id,
                ) {
                    pending = Some(bubble);
                    continue;
                }

                // ── 消息过滤：这一帧不落父视图 ──
                if matches!(message_fate(&message), MessageFate::Withheld) {
                    withheld_ids.insert(mid.clone());
                    continue;
                }

                // ── 节点改写 → 落出口 ──
                relabel_for_parent(&mut message, &tool_call_id, &withheld_ids);
                sink.emit(message).await;
            }
        }
    }

    // 摘除 vdfs 闸门；总线订阅随本函数返回（收件端 drop）由插件清理任务反注册
    vdfs_watch(&router, &invoke_ctx, &agent_addr, false).await;

    // ── 结局判定：错误 > 待审批 > 文本（与收口前逐字一致）──
    if let Some(err) = relay_error {
        return RelayOutcome::Failed(err);
    }
    if let Some(pending) = pending {
        return pending;
    }
    let mut final_result = text_order
        .iter()
        .rev()
        .find(|id| completed_ids.contains(*id))
        .or(text_order.last())
        .and_then(|id| text_by_id.get(id).cloned())
        .unwrap_or_default();
    if final_result.is_empty() {
        final_result = "（子智能体已结束，未产生文本输出）".to_string();
    }
    // 附加子智能体地址：LLM 下次原样传入 child_agent_adr 即可继续此对话。
    final_result.push_str(&format!(
        "\n\n[subagent_agent_adr: {}]",
        crate::identity::agent_adr(&child_agent_id)
    ));
    RelayOutcome::Done(final_result)
}

/// 转播桥语义之一：**冒泡识别**——这一帧是不是「要用户在父视图里回应」。
///
/// 两条判据缺一不算：`msg_type = Interaction`（审批卡与提问卡同格，靠
/// `meta.failure_kind` 分家）+ `status = WaitingUserAction`（同一条 Interaction 在
/// 别的状态下只是**过去**的交互，再弹一次卡等于让用户回答已经回答过的问题）。
///
/// 冒出去的是**载荷**不是节点：节点身份由 `tool_executor` 以派生 id（调用 id →
/// 结果节点 id）构造。本桥若也落一个（子智能体自己的 id），前端会得到两张同 `parent_id` 的审批卡，
/// 而 resume 只删得掉一张。`prompt.args` 是**本工具的续跑参数**——`agent/resume`
/// 重执行 `agent_run` 时据此续跑那条子智能体；`failure_kind` 原样带上（驱动前端审批 UI）。
fn pending_bubble_of(
    message: &ChatNode,
    prior_text: &str,
    agent_id: Option<&str>,
    child_agent_id: &str,
) -> Option<RelayOutcome> {
    if !(message.is_interaction() && message.status == Some(NodeStatus::WaitingUserAction)) {
        return None;
    }
    Some(RelayOutcome::Pending {
        text: prior_text.to_string(),
        prompt: json!({
            "tool_name": NAME,
            "args": {
                "persona_id": agent_id.map(|value| crate::identity::id_of(value).unwrap_or(value)),
                "child_agent_adr": crate::identity::agent_adr(child_agent_id),
                "target_id": message.id,
            }
        }),
        failure_kind: message
            .meta
            .as_ref()
            .and_then(|m| m.get("failure_kind"))
            .and_then(Value::as_str)
            .unwrap_or(symbio_plugin_api::failure_kind::NEEDS_APPROVAL)
            .to_string(),
    })
}

/// 一条子智能体消息帧在**父视图**里的去向（转播桥语义之二：消息过滤）。
enum MessageFate {
    /// 删除：本地索引摘除 + 一条 `llm_removed` 帧（按 id 生效，不依赖父子锚点）。
    ///
    /// `status = removed` 是消息词汇里的**删除语义**——信封上没有 deleted 这个取值。
    Removal,
    /// 不透传：子智能体的委托 prompt（`role = user`）。其内容已可见于 ToolCall 的请求
    /// 参数（`args.prompt`），而临时 user 节点会在前端拿到「编辑」入口——这个 id 不在
    /// 父智能体存储里，操作必然失败。
    Withheld,
    /// 转播成父视图节点（改写见 [`relabel_for_parent`]）。
    Relay,
}

/// 本桥**唯一**的「这帧要不要进父视图」判据。
///
/// 有两个调用点、读的是**同一条**判据：帧自身（删除语义在帧上，窄帧也带得动），以及
/// 已知身份的那条记录（窄增量帧没有角色格，只能按身份过滤——按帧过滤会把 user 节点的
/// 后续增量漏进父视图）。写两遍就会漂，漂的那一侧表现为「父视图里多出一张编辑必败的卡」。
fn message_fate(message: &ChatNode) -> MessageFate {
    if message.status == Some(NodeStatus::Removed) {
        return MessageFate::Removal;
    }
    if message.node_role() == Some(NodeRole::User) {
        return MessageFate::Withheld;
    }
    MessageFate::Relay
}

/// 转播锚的选值：**优先工具卡的真实节点地址**（`TOOL_NODE_ID`，流式累积器在首个
/// 增量分配、会话内唯一），缺它（审批续跑、单测直呼等旧路径）退回 wire id
/// `TOOL_CALL_ID`。
///
/// 为什么两个键不能混用：wire id（provider 交回的 `call.id`，如 `call_0`）跨轮可被
/// OpenAI 兼容网关复用，**不是**节点的地址——工具卡在转写里的 id 格是 `node_id`，
/// wire id 只存在卡的 `meta.tool_call_id`。锚指到 wire id 上，前端按 `parent_id`
/// 建树时找不到父节点，子智能体内容全体升根（孤儿升根，`useChatConnection.ts` 的
/// rootMessages 判据）。判据独立成函数才有单测可言。
fn relay_anchor_of(ctx: &dyn PluginInvokeRequest) -> String {
    let node_id = ctx.get(TOOL_NODE_ID).unwrap_or_default();
    if node_id.is_empty() {
        ctx.get(TOOL_CALL_ID).unwrap_or_default()
    } else {
        node_id
    }
}

/// 转播桥语义之三：**节点改写**——把子智能体的节点改成父视图的形状。
///
/// 改锚的判据不是「`parent_id` 是否为空」，而是「`parent_id` 在父视图里是否
/// 指向一个存在的节点」：
/// - `parent_id = None`（顶层节点，窄增量帧也是这一形状）→ 挂到本工具调用之下；
/// - `parent_id` 指向**被 Withheld 的轮根**（子智能体的 user 委托 prompt）——
///   `stream.rs` 给正文 / 思考 / 工具卡都盖了 `parent_id = 轮根 id`，而轮根 user
///   被 `message_fate` 过滤、不进父视图。父 id 在父会话里不存在，前端按 `parent_id`
///   建树时判为孤儿、全体升根。这类也改锚到工具卡；
/// - `parent_id` 指向别的节点（子智能体内部真实父子结构）→ 原样带过来。
///
/// 顶层助手正文挂到本工具调用之下，族改成 `Tool`（工具响应）而非 `Assistant`，
/// 以符合分型结构 `ToolCall(Assistant) → Turn(Tool)`，并能被 flatten 的
/// `find_tool_result` 正确识别。
///
/// **身份只有一份写**：`node_role()`
/// 以 `principal.kind` 为先，所以这里改完主体，折叠当场就读回 `Tool`——
/// 不需要再往 `role` 格补一份，也就不存在「主体改写必须排在角色改写之后」这种
/// 顺序纪律。两格都写时，顺序写反就会让 `role` 格永远补不上
/// （表现是前端与 flatten 都认不出这张卡的类型），那段纪律随第二份写一起消失。
fn relabel_for_parent(message: &mut ChatNode, tool_call_id: &str, withheld_ids: &HashSet<String>) {
    // 只有「父 id 在父视图里不存在」的两种形状才改锚：无父，或父被 Withheld。
    // 子智能体内部真实嵌套（父会被一并转播）原样保留，避免把内部层级拍平。
    let orphan = match message.parent_id.as_deref() {
        None => true,
        Some(parent) => withheld_ids.contains(parent),
    };
    if !orphan {
        return;
    }
    message.parent_id = Some(tool_call_id.to_string());
    if message.node_role() == Some(NodeRole::Assistant) {
        // 改写到哪一格就跟到哪一格：这张卡现在是 **agent_run 工具的响应**，族归
        // 工具自己——带着子智能体 agent 主体的转播节点会被读侧可见域判据当作第三方私有。
        message.principal = Some(symbio_plugin_api::principal::Principal::tool_principal(
            NAME,
        ));
    }
}

/// 智能体节点视图 → **本轮是否结束**：`None` = 仍在 `working`（继续等）；
/// `Some(错误)` = 已收尾（正常结束为 `Some(None)`，带 `error` 属性则为该错误）。
///
/// 本桥对「结束」有**两个读数来源**——会话变更帧自带的载荷、以及收到背压重同步指令后的
/// 回读——判据因此只许有一份：各写一遍就会漂，而漂的那一侧表现为「子智能体早已收尾、
/// 父会话却仍在等」。结局错误取节点属性（与 `cli` 的 `round_end_of`、telegram 的 `finish` 同判据）。
fn round_end_of(node: &VdfsNode) -> Option<Option<String>> {
    if node.status == VDFS_STATUS_WORKING {
        return None;
    }
    Some(
        node.attributes
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string),
    )
}

/// 回读一个节点的**视图**（变更不带载荷，状态只能这么拿）。
async fn stat_node(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    rel: &str,
) -> Option<VdfsNode> {
    let resp = action_call(router, rel, vdfs_stat::ACTION_KEY, ctx)
        .await
        .ok()?;
    payload_as::<VdfsNode>(resp).ok()
}

/// 回读一个节点的**正文**。读不到（已删 / 无视图）返回 `None`。
async fn read_text(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    rel: &str,
) -> Option<String> {
    let resp = action_call(router, rel, vdfs_read::ACTION_KEY, ctx)
        .await
        .ok()?;
    payload_as::<VdfsContent>(resp).ok()?.text
}

/// 子智能体在地址树上的**完整地址**（`<根>/agent/<aid>`）。
///
/// 根名是**静态声明**（`AddrRootDecl`，装配前就登记好了），不需要问任何插件；
/// 挂载段是容器的分发键——目录名 = 实例名，故取 `PLUGIN_ID_AGENT`。
fn agent_vdfs_addr(agent_id: &str) -> String {
    symbio_plugin_api::join_addr(
        symbio_plugin_api::declared_addr_root().unwrap_or(symbio_plugin_api::VAP_SCHEME),
        &format!("{PLUGIN_ID_AGENT}/{agent_id}"),
    )
}

/// 登记 / 摘除一条 VDFS 订阅（与 `vdfs.watch` 的引用计数严格配对）。
///
/// 失败只告警不中断：登记的收益是「能收到中间帧」，而失败的最坏结果是转播
/// 看不到过程（最终文本仍由收尾帧给出）——为此把整个委托判失败不成比例。
///
/// 订阅**只需一个地址**（智能体叶子）：`VdfsChangeSubscriptions::notify` 的「相关」判定
/// 是同一子树（自身 / 祖先 / 后代），因此 `<aid>` 的订阅天然覆盖
/// `<aid>/message/<mid>`——一条 `vdfs.watch` 同时收运行态与消息。
async fn vdfs_watch(
    parent: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    addr: &str,
    subscribe: bool,
) {
    let c = ctx.fork();
    // 地址在 route 的 path 上；动作只写标记桶。
    let _ = c.set_payload(if subscribe {
        vdfs_watch::ACTION_KEY
    } else {
        vdfs_unwatch::ACTION_KEY
    });
    if let Err(e) = parent.clone().route(addr.to_string(), c).await {
        symbio_plugin_api::plugin_warn!(
            "agent",
            "agent_run: {} 登记失败（{}）: {}",
            if subscribe {
                vdfs_watch::ACTION_KEY
            } else {
                vdfs_unwatch::ACTION_KEY
            },
            addr,
            e
        );
    }
}

/// 经协议路径建立事件总线订阅，交回**收件端**。
///
/// 与 CLI / 前端 / 网关同一条 `event_bus/subscribe` 路由——转播桥不再经登记表的
/// 特权后门（`event_bus_register_subscriber` 已从 sdk 撤销）。订阅的
/// 摘除不需要本侧配对调用：收件端 drop ⇒ 投递端 `tx.closed()` ⇒ 插件清理任务
/// 反注册；首个 `connected` 握手帧由转播循环按「非变更帧」跳过。
async fn subscribe_bus_frames(
    parent: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> Result<tokio::sync::mpsc::Receiver<PluginFrame>, PluginError> {
    let c = ctx.fork();
    match parent
        .clone()
        .route(ROUTE_EVENT_BUS_SUBSCRIBE.to_string(), c)
        .await?
    {
        PluginPayload::Agent(channel) => Ok(channel.rx),
        other => Err(PluginError::InternalError(format!(
            "event_bus/subscribe 返回了非会话载荷: {other:?}"
        ))),
    }
}

#[cfg(test)]
#[path = "subagent.test.rs"]
mod tests;
