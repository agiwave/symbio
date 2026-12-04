//! 群聊资源动作 —— **由 chat 插件自己拥有**的动作词汇与载荷形状。
//!
//! 这些动作只作用在群聊地址上（群聊根 / 房间），不属于核心文件系统动作，因此
//! 不放进 `symbio-platform/contract`。跨插件调用方按「地址 + 动作标识」调用，
//! 载荷就是这里的请求形状。

use serde::{Deserialize, Serialize};

/// 房间集合根地址上的创建动作。
pub const CREATE: &str = "chat.create";
/// 房间地址上的发言动作。
pub use symbio_plugin_api::vocab::CHAT_ACTION_SEND as SEND;
/// 房间地址上的改名动作。
pub const UPDATE: &str = "chat.update";
/// 房间地址上的加入动作。
pub const JOIN: &str = "chat.join";
/// 房间地址上的退出动作。
pub const LEAVE: &str = "chat.leave";
/// 房间地址上的成员进度动作。
pub use symbio_plugin_api::vocab::CHAT_ACTION_PROGRESS as PROGRESS;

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

/// 随消息上传的一张图片（只出现在请求里，落盘后变成消息附件）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageUpload {
    pub mime: String,
    /// 不含 `data:` 前缀的标准 base64。
    pub b64: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SendRequest {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub principal_id: Option<String>,
    #[serde(default)]
    pub images: Vec<ImageUpload>,
    #[serde(default)]
    pub quote: Option<String>,
    #[serde(default)]
    pub mentions: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SendResponse {
    pub seq: u64,
    pub id: String,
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProgressRequest {
    pub principal_id: String,
    pub status: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub detail_ref: String,
}

macro_rules! local_action {
    ($ty:ty, $key:expr) => {
        impl symbio_plugin_api::ActionRequest for $ty {
            const ACTION_KEY: &'static str = $key;
        }
    };
}

local_action!(CreateRequest, CREATE);
local_action!(SendRequest, SEND);
local_action!(UpdateRequest, UPDATE);
local_action!(JoinRequest, JOIN);
local_action!(LeaveRequest, LEAVE);
local_action!(ProgressRequest, PROGRESS);
