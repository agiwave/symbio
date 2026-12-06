//! 动作：把参与方加入群聊（`chat.join`）。
//!
//! chat 与 agent 共用这一请求形状：智能体可在群聊轮次中邀请已发现的成员。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 动作：加入当前房间。
pub const ACTION_KEY: &str = "chat.join";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Request {
    pub principal_adr: String,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}
