//! Hook 事件契约 —— 事件枚举与 fire 路由的请求形状。
//!
//! ## 为什么在契约层
//!
//! [`HookEvent`] 的生产方（工具端口执行体经 `symbio_plugin_api::hooks::fire_hook`
//! 触发）与消费方（`hook` 插件的 fire 分支）分处两个 crate，≥2 个 Rust 侧消费方
//! ∧ 纯 serde 形状 ∧ 零状态零 IO ⇒ 住契约层（迁自门面 `hooks.rs`：门面只该是
//! 转发面，不该长着词汇本体）。`HookOutput` 仍住门面——它只有 `fire_hook` 一个
//! 读取口径，没有第二个消费者。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// Hook 事件枚举，用于在关键业务节点触发外部通知或拦截
///
/// ## 哪些变体真的会响
///
/// 14 个变体里**只有三个有产者**：`PreToolUse` / `PostToolUse`（工具端口执行体，调用前后）、
/// `PreCompact`（压缩端口执行体，压缩前）。三者都是**动作的前后沿**——它们发生之前没有任何
/// 格可以订阅。
///
/// 其余十一个**没有产者，且不补**：要通知的事情都已经是一条**事实**（逐个注明是哪条），
/// 订阅方读事实（名字经 `shared_events` 投影成生成常量）。同一件事两条通道正是漂移的来源。
/// 设计参考 LangChain / LlamaIndex 的生命周期模式（Pre/Post 成对、可拦截），但那里的事件
/// 没有事实面。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", content = "data")]
pub enum HookEvent {
    /// 工具调用前 - 可用于权限检查、审计日志、调用拦截
    PreToolUse {
        tool_name: String,
        tool_input: serde_json::Value,
    },
    /// 工具调用成功后 - 可用于结果记录、数据处理、后续工作流
    PostToolUse {
        tool_name: String,
        tool_input: serde_json::Value,
        tool_output: serde_json::Value,
    },
    /// 工具调用失败 - **无产者**：失败是产物格的事实（`artifact.added` 带
    /// `success = false` 与 `failure_kind`）。
    PostToolUseFailure {
        tool_name: String,
        tool_input: serde_json::Value,
        error: String,
    },
    /// 通用通知 - **无产者**：无业务语义；真通知该是自己的事实（带 owner 与格位），
    /// 不是一条通用字符串通道。
    Notification {
        message: String,
        notification_type: String,
    },
    /// 用户提示提交 - **无产者**：用户提交就是 `user.message`（开轮的溯源也指向它）。
    UserPromptSubmit { prompt: String },
    /// 会话开始 - **无产者**：由 `user.message` + `agent.config`（本轮生效的
    /// 提示词 / 工具表 / 设置）表达。
    AgentStart { source: String, model: String },
    /// 会话结束 - **无产者**：结束是 `agent.terminated`（`(Scope, Closed)`），
    /// 收束另有 `agent.settled`。
    AgentEnd { reason: String },
    /// 对话停止 - **无产者**：一轮的停止由 `chat.assistant.final`（终答）与
    /// `agent.settled` 表达；「为什么停」在驱动的返回里，不是一条通用字符串。
    Stop { last_message: String },
    /// 子代理启动 - **无产者**：委托是一次工具调用（`agent_run`），开合落在
    /// `artifact.added`（带工具名、参数与结果）。
    SubagentStart { subagent_name: String, task: String },
    /// 子代理停止 - **无产者**：同 [`HookEvent::SubagentStart`]（结果在
    /// `tool = agent_run` 的产物格，含 `success` / `text`）。
    SubagentStop {
        subagent_name: String,
        task: String,
        result: String,
    },
    /// 消息压缩前 - 可用于备份原始消息、记录压缩前状态
    PreCompact,
    /// 消息压缩后 - **无产者**：压缩完成落 `agent.consolidated`（`generation` /
    /// `fidelity` / `sources`）。「压缩前后消息数」是**读数**不是事件载荷：它属上下文管线的
    /// 统计，塞进钩子只会让订阅方按一个没有来源的数字评估压缩效果。
    PostCompact {
        original_message_count: usize,
        compacted_message_count: usize,
    },
    /// 权限请求 - **无产者**：授权结论是事实——`authz.granted` / `authz.denied`
    /// 带工具名与拒因；「请求」那一步由会话的答复路径承载。
    PermissionRequest { tool_name: String, reason: String },
    /// 停止失败 - **无产者**：驱动卡住落 `driver.stalled`（安全阀出口，
    /// `Exhausted` / `Stalled` 共用一种形状）。
    StopFailure { error: String, error_type: String },
}

impl HookEvent {
    pub fn event_name(&self) -> &'static str {
        match self {
            HookEvent::PreToolUse { .. } => "PreToolUse",
            HookEvent::PostToolUse { .. } => "PostToolUse",
            HookEvent::PostToolUseFailure { .. } => "PostToolUseFailure",
            HookEvent::Notification { .. } => "Notification",
            HookEvent::UserPromptSubmit { .. } => "UserPromptSubmit",
            HookEvent::AgentStart { .. } => "AgentStart",
            HookEvent::AgentEnd { .. } => "AgentEnd",
            HookEvent::Stop { .. } => "Stop",
            HookEvent::SubagentStart { .. } => "SubagentStart",
            HookEvent::SubagentStop { .. } => "SubagentStop",
            HookEvent::PreCompact => "PreCompact",
            HookEvent::PostCompact { .. } => "PostCompact",
            HookEvent::PermissionRequest { .. } => "PermissionRequest",
            HookEvent::StopFailure { .. } => "StopFailure",
        }
    }
}

/// `hook/fire` 路由的请求（原 `hook` 插件私有的 `HookFireRequest`，随事件枚举
/// 一并上移：构造方在门面 `fire_hook`，读取方在 `hook` 插件——跨 crate 形状）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookFireRequest {
    pub agent_id: String,
    pub event: HookEvent,
}

impl ActionRequest for HookFireRequest {
    const ACTION_KEY: &'static str = "hook.fire";
}
