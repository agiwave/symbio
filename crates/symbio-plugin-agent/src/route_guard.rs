//! 只读出口的两道公共守卫：会话 id 校验与读方身份载荷解析。
//!
//! 几条只读路由的入口逐字同一份读法，集中在此避免多份副本各自漂移。

use std::sync::Arc;

use symbio_platform::kernel::plugin::{
    ActionRequest, PluginError, PluginInvokeRequest, PluginInvokeRequestExt,
};

use crate::stats_reading::ViewerRequest;

/// 取 `metadata.agent_id`：缺席 / 空串 ⇒ 拒绝本路由。
pub(crate) fn require_sid(
    ctx: &Arc<dyn PluginInvokeRequest>,
    route: &str,
) -> Result<String, PluginError> {
    let aid = crate::identity::agent_id_of_ctx(ctx.as_ref());
    if aid.is_empty() {
        return Err(PluginError::ValidationError(format!(
            "{route} 需要 metadata.agent_id"
        )));
    }
    Ok(aid)
}

/// 解析读方身份声明（可选）：声明了却解析不出 ⇒ 拒绝（fail-closed）。
///
/// 「声明」有两种到达形态：动作桶（[`ViewerRequest::ACTION_KEY`]，进程内或带
/// 动作标识的入站）与路径路由的通用体桶（`PLUGIN_PAYLOAD_KEY`，`agent/stats`
/// 这类按 path 分派的 HTTP 调用）。两者都缺席才是「未声明」，按本机默认处理；
/// 声明了、内容却读不出身份的调用在这里挡下（判据见 [`ViewerRequest`] 文档）。
pub(crate) fn viewer_of(
    ctx: &Arc<dyn PluginInvokeRequest>,
    route: &str,
) -> Result<Option<String>, PluginError> {
    let declared = ctx.get_raw(ViewerRequest::ACTION_KEY).is_some()
        || ctx
            .get_raw(symbio_platform::kernel::plugin::PLUGIN_PAYLOAD_KEY)
            .is_some();
    if !declared {
        return Ok(None);
    }
    // 主体就是地址：声明值可能是历史形态（`agent:main` / `user` / 相对地址），
    // 读侧别名归一到地址一次，之后全程一种形态（判等、建行、写 `actor` 同一串）。
    Ok(ctx
        .payload::<ViewerRequest>()
        .map_err(|e| PluginError::ValidationError(format!("{route} 载荷不合法：{e}")))?
        .principal
        .map(|declared| {
            symbio_platform::kernel::chat::Principal::from_legacy(&declared)
                .id
                .to_string()
        }))
}
