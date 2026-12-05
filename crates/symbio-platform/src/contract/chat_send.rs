//! 动作：向群聊房间发言（`chat.send`）。
//!
//! 跨插件动作：chat 插件实现，agent 作为工具调用方共用同一份请求 / 回包形状。
//! 动作作用在房间地址上；地址本身由 `route(path)` 给出。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 动作标识（也是 ctx 载荷桶键）。
pub const ACTION_KEY: &str = "chat.send";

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
pub struct Request {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub principal_adr: Option<String>,
    #[serde(default)]
    pub images: Vec<ImageUpload>,
    #[serde(default)]
    pub quote: Option<String>,
    #[serde(default)]
    pub mentions: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Response {
    pub seq: u64,
    pub id: String,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}
