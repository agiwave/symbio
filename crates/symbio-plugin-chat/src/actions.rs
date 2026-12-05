//! 群聊资源动作：chat 插件自有的动作词汇与载荷形状。
//!
//! 只在本插件内消费的动作（create / update / join / leave）定义在这里；它们作用在
//! 群聊地址上，不进 `symbio-platform/contract`。跨插件动作（send / progress）按
//! DE-061「一动作一契约模块」住在契约层，这里只 `pub use` 重导出供本插件内部使用，
//! 不与契约层各写一份——agent 作为调用方也从同一处取用。

use serde::{Deserialize, Serialize};
use symbio_plugin_api::ActionRequest;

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
/// 与 `agent` 调度侧共用词汇（名字住在 `symbio_plugin_api::vocab`）。
pub use symbio_plugin_api::chat_room::{
    ROOMS, SNAPSHOT, WATERMARK_READ, WATERMARK_WRITE, WORK_REF,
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

/// 参与方路由请求（`chat.work_ref`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkRefRequest {
    pub principal_adr: String,
}

/// 水位读取请求（`chat.watermark.read`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WatermarkReadRequest {
    pub principal_adr: String,
}

/// 水位写入请求（`chat.watermark.write`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WatermarkWriteRequest {
    pub principal_adr: String,
    #[serde(default)]
    pub last_seq: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WatermarkResponse {
    pub last_seq: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkRefResponse {
    /// 该参与方在本房间内的工作流地址；由 chat owner 生成。
    pub detail_ref: String,
}

impl ActionRequest for WorkRefRequest {
    const ACTION_KEY: &'static str = WORK_REF;
}

impl ActionRequest for WatermarkReadRequest {
    const ACTION_KEY: &'static str = WATERMARK_READ;
}

impl ActionRequest for WatermarkWriteRequest {
    const ACTION_KEY: &'static str = WATERMARK_WRITE;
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
