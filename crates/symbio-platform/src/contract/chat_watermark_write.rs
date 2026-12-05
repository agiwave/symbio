//! `chat.watermark.write`：房间地址上的水位写入。
//!
//! chat 实现，agent 调度侧取用；请求是跨插件共享的纯形状。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 动作：写入参与方在房间内的水位。
pub const ACTION_KEY: &str = "chat.watermark.write";

/// 水位写入请求。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Request {
    pub principal_adr: String,
    #[serde(default)]
    pub last_seq: u64,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}
