//! `chat.watermark.read`：房间地址上的水位读取。
//!
//! chat 实现，agent 调度侧取用；请求与回包是跨插件共享的纯形状。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 动作：读取参与方在房间内的水位。
pub const ACTION_KEY: &str = "chat.watermark.read";

/// 水位读取请求。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Request {
    pub principal_adr: String,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}

/// 水位回包（读与写共用）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Response {
    pub last_seq: u64,
}
