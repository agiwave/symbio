//! `chat.snapshot`：房间地址上的群聊调度快照。
//!
//! 回包是 chat owner 的资源视图；本动作只锁动作标识，读方按自己的窄形状解析。

/// 动作：读取房间地址上的群聊调度快照。
pub const ACTION_KEY: &str = "chat.snapshot";
