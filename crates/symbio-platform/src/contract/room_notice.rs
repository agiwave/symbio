//! 群聊事件通知的请求契约（`chat.notice`）。
//!
//! 群聊插件把房间内的事件（新消息 / 房间删除）投给**参与方来源插件**（如 agent）的
//! `{source}/{event}` 通知路由。地址不在这里——它是
//! [`Plugin::route`](crate::kernel::plugin::Plugin::route) 的 `path` 参数
//! （`<来源插件>/<事件词>`）；载荷只回答「哪个房间发生了事件」。
//!
//! 动作词（`notify` / `room_deleted`）住 `symbio_plugin_api::vocab` 的
//! `CHAT_NOTIFY` / `CHAT_ROOM_DELETED`，本契约只绑**载荷形状**与桶键——
//! 事件词是路由臂的一部分，通知是「往哪个地址投」，两者不是一个东西。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 群聊事件通知：某个房间里发生了值得参与方处理的事件。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoomNotice {
    /// 事件发生的群聊房间 id
    pub room_id: String,
}

impl ActionRequest for RoomNotice {
    const ACTION_KEY: &'static str = "chat.notice";
}
