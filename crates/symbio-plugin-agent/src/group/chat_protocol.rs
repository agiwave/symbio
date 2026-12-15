//! 群聊动作的**调用方言**：本插件只保留要发出的那几个动作。
//!
//! 跨插件动作（`message.post`）的标识与请求 / 回包形状按 DE-009-资源树规范 §6.2 住在契约层，
//! 这里从门面重导出。房间成员、处理进度这类资源不再有专用动作，本插件按地址直接
//! 发标准 `vdfs.read` / `vdfs.write`。

pub use symbio_plugin_api::message_post::{Response as PostResponse, ACTION_KEY as MESSAGE_POST};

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
