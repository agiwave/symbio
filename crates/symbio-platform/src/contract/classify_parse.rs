//! `classify.parse`：把分类器的**自由文本**解析成判决。
//!
//! 解析是**另一次路由**：判决是闭集枚举，模型输出是自由文本。把解析留在 `classify`
//! 侧，编排层就只认枚举；词表归本动作的 owner，两处不会各写一份。

use serde::{Deserialize, Serialize};

use crate::contract::dialog::Verdict;
use crate::kernel::plugin::ActionRequest;

/// 动作：把分类器的自由文本解析成判决。
pub const ACTION_KEY: &str = "classify.parse";

/// `classify/parse` 的回包：判决本身。
pub type Response = Verdict;

/// `classify/parse` 的入参：会话主体与分类器的应答正文。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    /// 会话主体（**主体地址**，插件据此取自己的上下文）。
    pub principal: String,
    /// 分类器的应答正文（自由文本）。
    pub text: String,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}
