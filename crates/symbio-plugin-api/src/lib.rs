//! 插件 API —— **扩展层插件的唯一宿主依赖**。
//!
//! 本 crate 只做两件事：拥有插件间共享的端口与词汇，以及把 `symbio-platform` 四模块中
//! 扩展层真正需要的条目逐条转出。门面不是第二实现层，也不转发插件类型或会话状态。
//!
//! 平台四模块同住一个 crate：`kernel`（封闭语法与冻结原语）、`contract`（稳定 ABI 与纯
//! codec）、`sdk`（宿主机制）、`deploy`（生成装配事实）。门面按这四模块计件，白名单只许
//! 收窄，每条出口必须有真实扩展消费方；条数与基线由 `plugin-surface-audit` 唯一维护。
//!
//! 扩展层插件只写 `symbio_plugin_api::…`，不得直接依赖 `symbio-platform`、兄弟插件或
//! 装配 crate。控制面按影响类可直接依赖平台，但仍不得依赖兄弟插件或装配 crate。
//!
//! 声明收集与冻结住在平台 SDK；
//! 地址方案与插件动作的边界见 `docs/003-design/061-VAP规范.md`。
//! 动作定义按资源域归 owner，共享拼写才进词汇层。跨插件事件词汇的回落表由本 crate 的生成物持有。收集在
//! 链接期发生，因此插件之间仍保持零编译依赖。
pub mod debt;
pub mod declarations;
pub mod drive;
pub mod events;
pub mod hooks;
pub mod port;
pub mod routes;
pub mod termination;
#[cfg(any(test, feature = "test-fixtures"))]
pub mod testkit;
pub mod vocab;
// 已搬到 `symbio_platform::sdk` 的端口模块不再各留一份转发文件：
// 模块名在根上一行转出，插件照旧写 `symbio_plugin_api::rows::…`。`text` 的实现住在
// `symbio_platform::sdk::text::tokenizer`，沿用它原来的门面名转出。
pub use context::{
    fit_sections, providers as context_providers, sections as context_sections, Cadence,
    ContextProvider, ContextRequest, ContextSection, DelegateVerdict, LiveInputs, RecallFacts,
    RecallLine, SectionFit,
};
pub use declarations::{declared_event_cell, vocab};
pub use symbio_platform::sdk::plugin::reports;
pub use symbio_platform::sdk::plugin::{behaviors, context, effects, retrieval, rows, settle};
pub use symbio_platform::sdk::text::tokenizer as text;
// `sealed_declarations` 的插件消费方全是控制面（loop 驱动器取冻结表；agent 经
// 2026-11-12 的取字同源批改走本门面）——loop 没有 sdk 直连通道（E-009 只另许 kernel），
// 门面是 loop 的唯一合法取径。
pub use symbio_platform::sdk::declarations::sealed_declarations;
// 驱动入口整块归 sdk，门面只留扩展层要的装配根登记。驱动句柄与解析口只有控制面
// agent 用（按影响类运行、不在门面约束面内），直接从 sdk 取——留这里是零消费方空转条目（HS-003）。
pub use effects::{
    apply as apply_effects, apply_before, BeforeDecision, BeforeReadings, BeforeRefusal,
    BeforeRequest, EffectCall, EffectEnv, EffectInput, FactDraft, FileOp, ToolBehavior,
};
pub use symbio_platform::sdk::drive::publish_deployment_root;
// fact_source 登记面不上门面：唯一消费方是控制面 agent（owner）
// 走 sdk 豁免直取本体；`Principal` 留下（扩展层在用）。
pub use symbio_platform::sdk::plugin::fact_source::Principal;
// 宏用 `$crate::inventory` 展开（卫生），与平台 SDK 的 `submit_object_creator!` 同形。
pub use inventory;
// 提交宏随各自的注册表整块搬进 sdk；门面在根上转出，
// 插件侧 `symbio_plugin_api::submit_*!` 的写法不变（E-009）。
pub use port::{
    missing_caller, port_result, register_ports, scoped_port_name, AuthzVerdict, PortBindings,
    PortCapabilities, PortErrorClass, PortExecContext, PortExecutor, PortInput, PortOutcome,
    PortProvider, PORT_BINDINGS, PORT_SCOPE, RESULT_KEY,
};
pub use rows::{RowHandler, RowRequest, PLUGIN_ROW};
pub use settle::{Contribution, Contributor, SettleFace, Settling};
pub use symbio_platform::sdk::submit_behavior;
pub use symbio_platform::sdk::submit_context_provider;
pub use symbio_platform::sdk::submit_contributor;
pub use symbio_platform::sdk::submit_declarations;
pub use symbio_platform::sdk::submit_reports;
pub use symbio_platform::sdk::submit_retriever;
pub use symbio_platform::sdk::submit_row;
// ==================== 扩展层宿主面 ====================
// 本块是**扩展层插件唯一需要认识的宿主入口**：能力包与结构件插件只写
// `symbio_plugin_api::…`，不得直接依赖 `symbio-platform`。HS-001 同时检查源码前缀与
// manifest 依赖边。
//
// **白名单而不是通配**：白名单里每一条都能报出一个真实消费方，新增条目要过棘轮
// （HS-002）。通配导出会让「插件能看见什么」重新变成不可审的隐式集合。
//
// **控制面不在此列**：控制面按影响类运行，可直接依赖平台；把它们压进门面只会逼出
// 假豁免。装配面来自平台的 `deploy` 分支——两个地址段常量、清单与**角色**两组投影函数、`submit_plugin_decl!`。
pub use symbio_platform::deploy::*;

// ---- 语法导出：平台 kernel 的封闭语法 ----
// 这一分支是内核本来就有的共享类型（事件 / 视图 / 声明容器 / 能力元数据），按来源计件；
// 是否进入门面仍要求有真实扩展消费方。
pub use symbio_platform::contract::dialog::{
    RunSnapshot, Verdict, REASON_ACK, REASON_CLARIFY, REASON_EMPTY, REASON_FROM_CONTEXT,
    REASON_GREETING, REASON_NEEDS_WORK, REASON_REFUSE, REASON_THANKS, REASON_UNCLASSIFIED,
};
pub use symbio_platform::kernel::capability::{
    family, CapabilityCategory, CapabilityMeta, CapabilityRiskLevel, CapabilityRow, Registry,
};
pub use symbio_platform::kernel::chat::{chat_node, principal};
pub use symbio_platform::kernel::decl::{ring, FactDecl, PluginDeclarations, ViewDecl};
pub use symbio_platform::kernel::event::branch::{removed_ids, unselected_roots};
pub use symbio_platform::kernel::event::{
    event_output_text_node_id, ClosureReason, EVENT_FAILED, EVENT_REQUEST, EVENT_RESPONSE,
    EVENT_SENT, EVENT_TRIGGER_KIND_SCHEDULED, EVENT_TRIGGER_META_KEY,
};
pub use symbio_platform::kernel::exec::{
    ExecAbortSignal, ExecEnv, ExecEventSink, ExecTranscriptWriter, ABORT_SIGNAL, EVENT_SINK,
};
pub use symbio_platform::kernel::keys::SymbioKey;
pub use symbio_platform::kernel::plugin::error::{lock_read, lock_write};
pub use symbio_platform::kernel::plugin::{
    ActionRequest, IntoPayload, Plugin, PluginChannel, PluginError, PluginFrame,
    PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse, PluginMessageWire,
    PluginMeta, PluginPayload, PluginSimpleRequest, PluginStopReason, SimpleResponse,
    SuccessResponse, PLUGIN_ACTION_KEY, PLUGIN_PATH_KEY, PLUGIN_PAYLOAD_KEY,
};
pub use symbio_platform::kernel::present::{
    DetailAction, DetailBadge, DetailColumn, DetailCondition, DetailDefinition, DetailField,
    DetailOption, DetailPreset, DetailPresetSpec, DetailSection,
};
pub use symbio_platform::kernel::vdfs::{
    vdfs_derive_ext, vdfs_has_parent_segment, vdfs_normalize_path, vdfs_path_within,
    vdfs_resolve_path, AdrNewType, VdfsAccess, VdfsChange, VdfsChangeSink, VdfsContent, VdfsError,
    VdfsItem, VdfsNode, VdfsResult, VdfsValidationError, NODE_KEY_ICON, VDFS_EXT_FORM,
    VDFS_EXT_ZIP, VDFS_SINK, VDFS_STATUS_ACTIVE, VDFS_STATUS_DISABLED, VDFS_STATUS_FAILED,
    VDFS_STATUS_NONE, VDFS_STATUS_UNKNOWN, VDFS_STATUS_WORKING,
};
// ---- 契约层：Action 契约（一动作一模块）----
//
// 动作契约**不再平铺成类型名**：`vdfs.list` 的请求 / 回包 / 标识分别是
// `vdfs_list::Request` / `vdfs_list::Response` / `vdfs_list::ACTION_KEY`，模块名就是
// 动作的资源域后缀。无参动作（`vdfs.stat` 等）的模块只有 `ACTION_KEY`。
// 门面按模块转出，插件只认 `symbio_plugin_api::{action}::…` 这一种写法。
#[rustfmt::skip] //：锁定转出块排布，动作模块按语义分组
pub use symbio_platform::contract::{
    action, chat_join, chat_notify, chat_progress, chat_room_deleted, chat_rooms, chat_snapshot,
    chat_watermark_read, chat_watermark_write, chat_work_ref, classify_decide, classify_parse, compose_wording,
    hook_fire, message_post, model_project_tools, participants_list, plugin_registry,
    vdfs_delete, vdfs_edit, vdfs_export, vdfs_import, vdfs_list, vdfs_mkdir, vdfs_read, vdfs_root,
    vdfs_search, vdfs_stat, vdfs_test, vdfs_tree, vdfs_unwatch, vdfs_watch, vdfs_write,
};
pub use symbio_platform::kernel::{
    ActorSpec, Entity, Event, EventDecl, FactRole, LatencyTier, Pattern, Scope, Verb,
};
// 一次往返的**产物**五个名字不转出（ 退回 model 插件）：跨侧共享的是事实键名。
pub use symbio_platform::contract::llm::{PromptMessage, PromptToolCall};
#[rustfmt::skip] //：锁定转出块排布；一次性问答载荷与转写·附件地址段，纯形状 + 字面量，agent / compact / model / agent 共享
pub use symbio_platform::contract::chat::{AssistReply, AssistRequest, SEG_ATTACHMENTS, SEG_MESSAGES};
pub use symbio_platform::contract::merge_kernel::truncate_chars;
pub use symbio_platform::contract::text::{text_floor_char_boundary, text_truncate_bytes};
// ---- SDK 面：平台 SDK 的宿主机制 ----
// 这一分支只转出扩展层真实需要的机制入口；每条都须有消费方，白名单只许收窄。
#[rustfmt::skip] //：锁定转出块排布，净零搬迁的机械行口径
pub use symbio_platform::contract::event_bus::{
    event_bus_build_envelope, event_bus_resync_of, event_bus_vdfs_change_of, EVENT_BUS_KIND_SYSTEM,
    EVENT_BUS_KIND_VDFS, EVENT_BUS_RESYNC_MARKER_TYPE,
};
pub use symbio_platform::kernel::capability::failure_kind;
#[rustfmt::skip] pub use symbio_platform::sdk::agent::{agent_home_of, AgentHome, AGENT_KEY}; // 会话作用域一键：地址 + 两个视图；线上地址字段（agent_adr）消费方直取 platform
pub use symbio_platform::sdk::capability::{
    capability_announce_config_snapshot, capability_announce_configurable,
    capability_configurables, capability_prompts, capability_report_error, capability_take_errors,
    capability_vdfs_root, ApprovalGrant, CAPABILITY_VISITOR, CONFIGURABLE_VISITOR, OPTION_VISITOR,
};
pub use symbio_platform::sdk::chat::chat_node::message_of_node;
pub use symbio_platform::sdk::clock::clock_now_ms;
pub use symbio_platform::sdk::creator::{creator_create_object, creator_has, creator_ids};
pub use symbio_platform::sdk::embedding::{EmbeddingService, EMBEDDING_LOCAL};
pub use symbio_platform::sdk::event_bus::{EventBus, EventBusPublisher, EVENT_BUS_SINK};
pub use symbio_platform::sdk::keys::{
    VdfsCaller, AGENT_PRINCIPAL, MODE, MODEL_ADR, PRINCIPAL_MAIN, PRINCIPAL_SCHEDULER,
    PRINCIPAL_USER, REQUIRED_PLUGINS, RISK_LEVEL, SANDBOX_ADR, TOOL_CALL_ID, TOOL_NODE_ID,
    TRACE_ID, VDFS_CALLER, VDFS_PARENT_ADDR, WORKDIR,
};
pub use symbio_platform::sdk::llm::round::{llm_emit_message, llm_removed_frame, llm_short_id};
pub use symbio_platform::sdk::plugin::{
    plugin_dir_from_ctx, plugin_expand_tilde_path, PluginConfigFile, PluginDir, PluginEntry,
    PLUGIN_DIR, PLUGIN_FILE, PLUGIN_KEY_CAN_DISABLE, PLUGIN_KEY_ENABLED, PLUGIN_KEY_NAME,
    PLUGIN_KEY_PROVIDER, PLUGIN_KEY_REQUIRED, PLUGIN_KEY_VERSION, TRAVERSE_AVAILABLE_OPTIONS,
    TRAVERSE_AVAILABLE_TOOLS,
};
pub use symbio_platform::sdk::projection::vocab::CommitmentVocab;
pub const TASK_CAP: usize = 1;
pub use symbio_platform::sdk::round::node_build;
#[rustfmt::skip] // 沙箱横切句柄：发布方与消费方共用机制形状与 ctx 键，不含工具名、策略或配置项；锁定单行排布（同  口径）
pub use symbio_platform::sdk::sandbox::{sandbox_init_slot, sandbox_of, sandbox_publish, SandboxDecision, SandboxFace, SandboxFact, SANDBOX};
pub use symbio_platform::kernel::vdfs::{strip_vap_scheme, VAP_SCHEME};
#[rustfmt::skip] // 单行转出：加 declared_addr_root 不新增行（FA-001 口径）
pub use symbio_platform::sdk::vdfs::{absolute_addr, declared_addr_root, descend_addr, join_addr, vdfs_list_items, AddrRootDecl};
pub use symbio_platform::sdk::vdfs::action::{
    action_call, payload_as, plugin_error_as_vdfs, respond, respond_empty,
};
pub use symbio_platform::sdk::vdfs::changes::{
    vdfs_notify_change, vdfs_unwatch_changes, vdfs_watch_changes,
};
pub use symbio_platform::sdk::{
    collectors, plugin_debug, plugin_error, plugin_info, plugin_warn, submit_object_creator,
};

// ---- 授权判定：SDK 面的一部分 ----
// 只读部署授权表 / ActorSpec / 事件流，不认识轮次与幕；与其它宿主机制同属 SDK 面。
pub use symbio_platform::sdk::actors::{actor_can_assign_work, commitment_events};
pub use symbio_platform::sdk::authz::{
    production_matrix, CAP_ASSERT_VERIFICATION, CAP_DEFINE_WORK, PRINCIPAL_ARBITER,
    PRINCIPAL_AUTONOMOUS,
};
