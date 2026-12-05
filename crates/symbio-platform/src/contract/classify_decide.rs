//! `classify.decide`：一轮该走哪条路。
//!
//! 请求由编排层（`agent`）装配，执行体归 `classify`。判决结果可能已经判完，也可能
//! 只给出一份**待跑的模型往返计划**；后者由编排层按计划派发，再把应答交回
//! [`crate::contract::classify_parse`]。

use serde::{Deserialize, Serialize};

use crate::contract::dialog::Verdict;
use crate::contract::llm::PromptMessage;
use crate::kernel::chat::chat_node::ChatNode;
use crate::kernel::plugin::ActionRequest;

/// 动作：判决这一轮该直接回答、派给工具循环还是汇报。
pub const ACTION_KEY: &str = "classify.decide";

/// `classify` 的入参：这一轮发生了什么。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    /// 会话主体（**主体地址**，插件据此取自己的上下文；两个插件都不持有会话状态）
    pub principal: String,
    /// 用户这一轮说的话；无用户输入时为 `None`（如后台触发的判定）
    #[serde(default)]
    pub utterance: Option<String>,
    /// **对话线**投影（`agent` 经 `context::conversation_view` 投影后随请求带来）。
    ///
    /// 判「已知事实能否直答」只需要这条线；`classify` 不读存储、不认节点树。
    #[serde(default)]
    pub context: Vec<ChatNode>,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}

/// `classify` 的**判决结果**：判决本身，或一次**待跑的模型往返**。
///
/// 契约把这两件事分成两个变体，编排层据此决定**要不要派发**：
///
/// - [`Response::Decided`]：已经判完（规则短路 / 本轮没有用户发言）——零入账格；
/// - [`Response::NeedsModel`]：请引擎打一次模型，附一份**计划**。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Response {
    /// 判完了（规则短路命中 / 本轮没有用户发言）：**零模型往返**。
    Decided {
        /// 判决（闭集枚举）。
        verdict: Verdict,
    },
    /// 需要一次模型往返：编排层按 [`Plan`] 派发，把应答交回 `classify/parse`。
    NeedsModel {
        /// 这一次往返的**计划**。
        plan: Plan,
    },
}

/// 一次判决模型往返的**计划**（`classify` 备好，编排层执行）。
///
/// 三个字段都是**执行所需的全部**：提示词、消息、模型。三者缺一，编排层就得反过来
/// 猜。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// 系统提示词（内置那份或本插件配置覆盖的那份）。
    pub system_prompt: String,
    /// 消息（对话线投影 + 本轮这句话）。
    pub messages: Vec<PromptMessage>,
    /// 判决偏好的模型配置完整地址（model owner 生产的 `model_adr`）。
    ///
    /// `None` = 用**会话选定**的那一个（地址取不到时也落回它——降级而不失效）。
    #[serde(default)]
    pub model_adr: Option<String>,
}
