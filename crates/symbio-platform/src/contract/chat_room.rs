//! 房间动作：chat owner 在群聊根与房间地址上提供的读取与水印动作。
//!
//! 跨插件动作：chat 插件实现，agent 调度侧共用同一组标识。请求形状各自在 owner
//! 与调用方就地定义，这里只收两边必须逐字相同的动作名。

/// 群聊根地址上的房间清单（每项携带可直接路由的 room_adr）。
pub const ROOMS: &str = "chat.rooms";

/// 房间地址上的群聊调度快照。
pub const SNAPSHOT: &str = "chat.snapshot";

/// 房间地址上的参与方工作流信息。
pub const WORK_REF: &str = "chat.work_ref";

/// 房间地址上的水位读取。
pub const WATERMARK_READ: &str = "chat.watermark.read";

/// 房间地址上的水位写入。
pub const WATERMARK_WRITE: &str = "chat.watermark.write";
