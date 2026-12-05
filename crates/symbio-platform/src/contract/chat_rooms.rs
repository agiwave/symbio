//! `chat.rooms`：群聊根地址上的房间清单。
//!
//! 回包是 chat owner 的资源视图（每项携带可直接路由的 `room_adr`），本动作只锁
//! 动作标识；读方按自己的窄形状取 `room_adr`。

/// 动作：在群聊根地址列出房间清单。
pub const ACTION_KEY: &str = "chat.rooms";
