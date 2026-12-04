//! 群聊动作的**调用方言**（chat 插件拥有动作定义，这里只保留本插件要发的调用）。
//!
//! 群聊动作不属于核心文件系统动作，因此不放进架构契约层；agent 作为调用方只按
//! 「房间地址 + 动作标识」发送 JSON 载荷，回包按自己的窄形状解析。

use serde::{Deserialize, Serialize};

pub use symbio_plugin_api::vocab::{CHAT_ACTION_PROGRESS as PROGRESS, CHAT_ACTION_SEND as SEND};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SendResponse {
    pub seq: u64,
    pub id: String,
}

/// 以「地址 + 插件自有动作」发起子调用。
///
/// 群聊动作的请求类型由 chat 插件拥有，agent 手里是另一份调用方言；载荷因此以
/// JSON 值写入动作桶，接收方按自己的类型反序列化。核心契约动作仍走类型化的
/// `vdfs_call`。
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
