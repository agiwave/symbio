//! 群聊资源动作：chat 插件自有的动作词汇与载荷形状。
//!
//! 只在本插件内消费的动作（create / update / join / leave）定义在这里；它们作用在
//! 群聊地址上，不进 `symbio-platform/contract`。跨插件动作（send / progress /
//! rooms / snapshot / work_ref / watermark）按 DE-061「一动作一契约模块」住在契约层，
//! 这里只 `pub use` 重导出供本插件内部使用，不与契约层各写一份。

use serde::{Deserialize, Serialize};

/// 房间集合根地址上的创建动作。
pub const CREATE: &str = "chat.create";
/// 房间地址上的发言动作（跨插件契约：agent 也按同一形状发送）。
pub use symbio_plugin_api::chat_send::{
    ImageUpload, Request as SendRequest, Response as SendResponse, ACTION_KEY as SEND,
};
/// 房间地址上的改名动作。
pub const UPDATE: &str = "chat.update";
/// 房间地址上的加入动作。
pub const JOIN: &str = "chat.join";
/// 房间地址上的退出动作。
pub const LEAVE: &str = "chat.leave";
/// 房间地址上的成员进度动作（跨插件契约）。
pub use symbio_plugin_api::chat_progress::{Request as ProgressRequest, ACTION_KEY as PROGRESS};
/// 群聊根地址上的房间清单，每项携带可直接路由的 room_adr。
pub use symbio_plugin_api::chat_rooms::ACTION_KEY as ROOMS;
/// 房间地址上的群聊调度快照。
pub use symbio_plugin_api::chat_snapshot::ACTION_KEY as SNAPSHOT;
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
pub struct CreateResponse {
    /// 新房间的完整 VDFS 地址，可直接用于后续 action 路由。
    pub room_adr: String,
    pub created: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateRequest {
    pub title: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateResponse {
    pub title: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct JoinRequest {
    pub principal_adr: String,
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

local_action!(CreateRequest, CREATE);
local_action!(UpdateRequest, UPDATE);
local_action!(JoinRequest, JOIN);
local_action!(LeaveRequest, LEAVE);
