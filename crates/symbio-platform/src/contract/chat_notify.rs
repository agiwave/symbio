//! 动作：通知某个来源插件「房间里有了新消息」（`chat.notify`）。
//!
//! 跨插件动作：chat 插件调用，agent 作为成员来源插件实现。地址就是来源插件
//! 地址；载荷只回答「哪个房间」。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 动作标识（也是 ctx 载荷桶键）。
pub const ACTION_KEY: &str = "chat.notify";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Request {
    /// 事件发生的群聊房间完整地址；接收方原样保存和路由，不解析内部存储键。
    pub room_adr: String,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}
