//! 群聊资源动作：chat 插件自有的动作词汇与载荷形状。
//!
//! 成员关系与处理进度都不在这里：加入 = 向 `<房间>/members` 写入、退出 = 删除成员
//! 地址、进度 = 读写 `participant_data/<键>/agent-state.json`，全是标准 VDFS
//! 动作。跨插件动作（`message.post`）按 DE-009-资源树规范 §6.2「一动作一契约模块」住在契约层，
//! 这里只 `pub use` 重导出供本插件内部使用，不与契约层各写一份。

use serde::{Deserialize, Serialize};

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

/// 成员处理进度资源（`participant_data/<键>/agent-state.json`）的写入体。
///
/// 地址说明「谁处理到哪」，体只给目标位置；写入由 owner 取新旧较大值（只前进）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StateRequest {
    #[serde(default)]
    pub last_seq: u64,
}
