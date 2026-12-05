//! `chat.work_ref`：房间地址上的参与方工作流信息。
//!
//! 请求与回包都是跨插件共享的纯形状，住在契约层；chat 实现，agent 调度侧取用。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 动作：取参与方在本房间内的工作流地址。
pub const ACTION_KEY: &str = "chat.work_ref";

/// 参与方路由请求。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Request {
    pub principal_adr: String,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}

/// 参与方工作流回包。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Response {
    /// 该参与方在本房间内的工作流地址；由 chat owner 生成。
    pub detail_ref: String,
}
