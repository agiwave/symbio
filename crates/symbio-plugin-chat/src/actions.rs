//! 群聊资源动作：chat 插件自有的动作词汇与载荷形状。
//!
//! 成员关系不在这里：加入 = 向 `<房间>/members` 写入，退出 = 删除成员地址，
//! 都是标准 VDFS 动作。跨插件动作（post / watermark）按 DE-061「一动作一契约
//! 模块」住在契约层，这里只 `pub use` 重导出供本插件内部使用，不与契约层各写
//! 一份。

use serde::{Deserialize, Serialize};

/// 房间地址上的水位读取。
pub use symbio_plugin_api::chat_watermark_read::{
    Request as WatermarkReadRequest, Response as WatermarkResponse, ACTION_KEY as WATERMARK_READ,
};
/// 房间地址上的水位写入。
pub use symbio_plugin_api::chat_watermark_write::{
    Request as WatermarkWriteRequest, ACTION_KEY as WATERMARK_WRITE,
};
/// 房间地址上的发言动作（跨插件契约：agent 也按同一形状发送）。
pub use symbio_plugin_api::message_post::{
    ImageUpload, Request as PostRequest, Response as PostResponse, ACTION_KEY as MESSAGE_POST,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CreateRequest {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub members: Option<Vec<String>>,
}

/// 成员集合（`<房间>/members`）的写入体：写入即加入。
///
/// 主体地址里有 `/`，不能直接当路径段，所以「谁」只能写在体里；成员地址由
/// owner 投影进回执与快照，调用方不自己拼。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemberRequest {
    pub principal_adr: String,
}
