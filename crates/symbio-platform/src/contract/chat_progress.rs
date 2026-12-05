//! 动作：上报群聊成员的进度（`chat.progress`）。
//!
//! 跨插件动作：chat 插件实现，agent 作为调用方共用同一份请求形状。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 动作：上报群聊成员在当前房间的处理进度。
pub const ACTION_KEY: &str = "chat.progress";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Request {
    pub principal_adr: String,
    pub status: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub detail_ref: String,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}
