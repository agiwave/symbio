//! 动作：通知某个来源插件「房间已删除」（`chat.room_deleted`）。
//!
//! 跨插件动作：chat 插件调用，agent 作为成员来源插件实现。地址就是来源插件
//! 地址；载荷只回答「哪个房间」。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 动作标识（也是 ctx 载荷桶键）。
pub const ACTION_KEY: &str = "chat.room_deleted";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Request {
    /// 被删除房间的完整地址；接收方原样保存和清理自己的关联状态。
    pub room_adr: String,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}
