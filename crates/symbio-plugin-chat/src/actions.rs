//! 群聊资源动作：chat 插件自有的动作词汇与载荷形状。
//!
//! 只在本插件内消费的动作（create / update / join / leave）定义在这里；它们作用在
//! 群聊地址上，不进 `symbio-platform/contract`。跨插件动作（send / progress）按
//! DE-061「一动作一契约模块」住在契约层，这里只 `pub use` 重导出供本插件内部使用，
//! 不与契约层各写一份——agent 作为调用方也从同一处取用。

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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CreateRequest {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub members: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CreateResponse {
    pub id: String,
    pub path: String,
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
    pub principal_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LeaveRequest {
    pub principal_id: String,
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
