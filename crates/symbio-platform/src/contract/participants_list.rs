//! 动作：列出来源插件的群聊参与方（`participants.list`）。
//!
//! 跨插件动作：chat 插件向每个来源插件（profile / agent）主动调用；各来源插件
//! 按同一动作标识应答 `Vec<ParticipantDescriptor>`。动作作用在来源插件地址上，
//! 不需要载荷。

/// 动作标识（也是 ctx 载荷桶键）。
pub const ACTION_KEY: &str = "participants.list";
