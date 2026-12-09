//! 群聊资源动作：chat 插件自有的动作词汇与载荷形状。
//!
//! 只在本插件内消费的动作（join / leave）定义在这里；它们作用在群聊地址上，
//! 不进 `symbio-platform/contract`。跨插件动作（post / work_ref / watermark）按
//! DE-061「一动作一契约模块」住在契约层，这里只 `pub use` 重导出供本插件内部使用，
//! 不与契约层各写一份。

use serde::{Deserialize, Serialize};

/// 房间地址上的加入动作（跨插件契约：agent 可邀请已发现的参与方）。
pub use symbio_plugin_api::chat_join::{Request as JoinRequest, ACTION_KEY as JOIN};
/// 房间地址上的发言动作（跨插件契约：agent 也按同一形状发送）。
pub use symbio_plugin_api::message_post::{
    ImageUpload, Request as PostRequest, Response as PostResponse, ACTION_KEY as MESSAGE_POST,
};
/// 房间地址上的退出动作。
pub const LEAVE: &str = "chat.leave";
/// 房间地址上的水位读取。
pub use symbio_plugin_api::chat_watermark_read::{
    Request as WatermarkReadRequest, Response as WatermarkResponse, ACTION_KEY as WATERMARK_READ,
};
/// 房间地址上的水位写入。
pub use symbio_plugin_api::chat_watermark_write::{
    Request as WatermarkWriteRequest, ACTION_KEY as WATERMARK_WRITE,
};
/// 房间地址上的参与方工作流信息。
pub use symbio_plugin_api::chat_work_ref::{
    Request as WorkRefRequest, Response as WorkRefResponse, ACTION_KEY as WORK_REF,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CreateRequest {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub members: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LeaveRequest {
    pub principal_adr: String,
}

macro_rules! local_action {
    ($ty:ty, $key:expr) => {
        impl symbio_plugin_api::ActionRequest for $ty {
            const ACTION_KEY: &'static str = $key;
        }
    };
}

local_action!(LeaveRequest, LEAVE);
