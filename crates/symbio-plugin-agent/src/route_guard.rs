//! 只读出口的两道公共守卫：智能体 id 校验与读方身份载荷解析。
//!
//! 几条只读路由的入口逐字同一份读法，集中在此避免多份副本各自漂移。

use std::sync::Arc;

use symbio_platform::kernel::plugin::{
    ActionRequest, PluginError, PluginInvokeRequest, PluginInvokeRequestExt,
};

use crate::stats_reading::ViewerRequest;

/// 从当前 `agent_adr` 换算 owner 内部存储键：缺席 / 空串 ⇒ 拒绝本路由。
pub(crate) fn require_sid(
    ctx: &Arc<dyn PluginInvokeRequest>,
    route: &str,
) -> Result<String, PluginError> {
    let aid = crate::identity::agent_id_of_ctx(ctx.as_ref());
    if aid.is_empty() {
        return Err(PluginError::ValidationError(format!(
            "{route} 需要当前智能体的完整 agent_adr"
        )));
    }
    Ok(aid)
}

/// 解析读方身份声明（可选）：声明了却解析不出 ⇒ 拒绝（fail-closed）。
///
/// 「声明」有三种到达形态：动作桶（[`ViewerRequest::ACTION_KEY`]，进程内或带
/// 动作标识的入站）、路径路由的通用体桶（`PLUGIN_PAYLOAD_KEY`，旧 `agent/stats`
/// 按 path 分派的 HTTP 调用），以及**当前动作桶**（`payload_key()`——读数口改成
/// `action(<agent_adr>, "agent.stats"|"agent.changes")` 后，body 落在自己名下）。
/// 三者都缺席才是「未声明」，按本机默认处理；声明了、内容却读不出身份的调用
/// 在这里挡下（判据见 [`ViewerRequest`] 文档）。
pub(crate) fn viewer_of(
    ctx: &Arc<dyn PluginInvokeRequest>,
    route: &str,
) -> Result<Option<String>, PluginError> {
    let declared = ctx.get_raw(ViewerRequest::ACTION_KEY).is_some()
        || ctx
            .get_raw(symbio_platform::kernel::plugin::PLUGIN_PAYLOAD_KEY)
            .is_some()
        // adr/action 形态（`action(<agent_adr>, "agent.stats"|"agent.changes")`）：
        // body 落在当前动作桶，而非 ViewerRequest 自己的桶或通用体桶。
        || ctx.payload_key().is_some();
    if !declared {
        return Ok(None);
    }
    // 主体必须是当前完整地址：校验后原样用于判等、建行与写 `actor`，不做旧格式归一。
    let principal = ctx
        .payload::<ViewerRequest>()
        .map_err(|e| PluginError::ValidationError(format!("{route} 载荷不合法：{e}")))?
        .principal;
    if let Some(adr) = principal.as_deref() {
        symbio_platform::kernel::chat::Principal::try_from_adr(adr)
            .ok_or_else(|| PluginError::ValidationError(format!("{route} 非法主体地址：{adr}")))?;
    }
    Ok(principal)
}
