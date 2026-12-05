//! 群聊动作的**调用方言**：本插件只保留要发出的那几个动作。
//!
//! 跨插件动作（send / progress）的标识与请求形状按 DE-061 住在契约层，这里从门面
//! 重导出标识；回包按本插件的窄形状解析。chat 私有的动作（create / join / …）不在此列；
//! 房间读取类动作由两侧共用，名字住 `symbio_plugin_api::vocab`。

use serde::{Deserialize, Serialize};

pub use symbio_plugin_api::chat_progress::ACTION_KEY as PROGRESS;
pub use symbio_plugin_api::chat_room::{
    ROOMS, SNAPSHOT, WATERMARK_READ, WATERMARK_WRITE, WORK_REF,
};
pub use symbio_plugin_api::chat_send::ACTION_KEY as SEND;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SendResponse {
    pub seq: u64,
    pub id: String,
}

/// 以「地址 + 插件自有动作」发起子调用。
///
/// 群聊动作的请求类型由 chat 插件拥有，agent 手里是另一份调用方言；载荷因此以
/// JSON 值写入动作桶，接收方按自己的类型反序列化。核心契约动作仍走类型化的
/// `action_call`。
pub async fn call(
    router: &std::sync::Arc<dyn symbio_plugin_api::Plugin>,
    addr: &str,
    action: &str,
    payload: serde_json::Value,
    ctx: &std::sync::Arc<dyn symbio_plugin_api::PluginInvokeRequest>,
) -> symbio_plugin_api::PluginInvokeResponse<symbio_plugin_api::PluginPayload> {
    use std::sync::Arc;
    use symbio_plugin_api::PLUGIN_ACTION_KEY;

    let sub = ctx.fork();
    sub.set_raw(PLUGIN_ACTION_KEY, Arc::new(action.to_string()));
    sub.set_raw(action, Arc::new(payload));
    router.clone().route(addr.to_string(), sub).await
}
