//! `compose.wording`：执行上游判决，产出给用户看的一句话。
//!
//! 措辞**执行**判决，不重新判决；判决与文本的边界见 [`crate::contract::dialog`]。

use serde::{Deserialize, Serialize};

use crate::contract::dialog::{RunSnapshot, Verdict};
use crate::kernel::chat::chat_node::ChatNode;
use crate::kernel::plugin::ActionRequest;

/// 动作：执行上游判决并产出给用户看的措辞。
pub const ACTION_KEY: &str = "compose.wording";

/// `compose` 的入参。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    /// 会话主体（**主体地址**）。
    pub principal: String,
    /// 上游判决结果 —— 措辞**执行**判决，不重新判决。
    pub verdict: Verdict,
    /// **对话线**投影（与 [`crate::contract::classify_decide::Request::context`] 同一份
    /// 规则、同一个函数）。
    #[serde(default)]
    pub context: Vec<ChatNode>,
    /// **运行现状**（[`RunSnapshot`]）。`Report` 的措辞据此组织。
    #[serde(default)]
    pub snapshot: RunSnapshot,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}

/// `compose/wording` 的出参。
///
/// 答话可能由一次**静默 LLM 往返**生成；思考内容与耗时随回执如实带回，模板产线
/// 恒为 `None` / `0`。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    /// 答话文本（对话面节点正文）。
    pub text: String,
    /// 生成这次答话的思考内容（模板路径为 `None`）。
    #[serde(default)]
    pub reasoning: Option<String>,
    /// 思考子节点 id（与 `reasoning` 同源；`None` = 没有思考）。
    #[serde(default)]
    pub reasoning_id: Option<String>,
    /// 这次措辞往返在 adapter 边界的**实测耗时**（毫秒；模板路径为 `0`）。
    #[serde(default)]
    pub cost_ms: u64,
}
