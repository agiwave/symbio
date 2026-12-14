//! 「地址 + Action」调用的**调用方助手**——任何插件都经它按契约发起子调用。
//!
//! 这里是**协议**而不是某个资源域的私有通道：`vdfs.*` 只是动作名的一个族，
//! 与 `chat.*` / `plugin.*` 走同一条 `route(addr)` + 动作标识的路。
//!
//! ## 三件套
//!
//! - [`action_call`]：fork ctx → `set_payload`（动作标识 + 可选负载一次写入）→
//!   `route(addr)`。动作在 [`ActionRequest::ACTION_KEY`] 桶上，地址是 route 的
//!   `path` 参数——调用方不认识目标插件内部怎么分发。
//! - [`respond`]：route 实现**侧**的回包装配——把域响应装进 [`PluginPayload`]。
//!   各插件的地址面动作都用它回答，线上形状由此收敛为一份。
//! - [`payload_as`]：调用方**侧**的回包解析——[`PluginPayload`] → 域类型。
//!
//! ## 与 key-only 动作的关系
//!
//! 无参数动作（如 `plugin.list`）不定义 Request 结构体：调用方传**动作标识
//! 字符串**（`set_payload(plugin_registry::list::ACTION_KEY)`，见 [`IntoPayload`]
//! 的标识形态）即可，载荷桶为空——「只有一个常量 ActionKey」的调用与带负载的
//! 调用走完全相同的通道。
//!
//! 读族**不是**无参数动作：`vdfs.read` 的 `parts` 决定了要哪几面，
//! [`vdfs_read::Request::node_only`] 等三个构造器是它的常见用法。
//!
//! ## 错误约定
//!
//! route 实现侧用 `VdfsError` 表达域错误（`From<VdfsError> for PluginError`
//! 在内核已备，`?` 直通）；调用方侧经 [`payload_as`] 把 `PluginError` 翻回
//! `VdfsError`——两向映射，中间的 `PluginError` 只是通道语言。

use std::sync::Arc;

use serde::{de::DeserializeOwned, Serialize};

use crate::contract::vdfs_read as read_contract;
use crate::kernel::plugin::{
    IntoPayload, Plugin, PluginError, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginInvokeResponse, PluginPayload,
};
use crate::kernel::vdfs::{
    VdfsContent, VdfsError, VdfsItem, VdfsNode, VdfsResult, VdfsValidationError,
};

/// 以「地址 + Action」发起一次子调用。
///
/// `payload` 是 [`IntoPayload`] 的两种形态之一：
/// - 契约请求（`T: ActionRequest`）：动作标识 + 负载一次写入；
/// - 动作标识字符串：key-only 动作，只写标记。
///
/// fork 刻意做在助手内：子调用不得污染调用方的 ctx（动作标记与载荷桶都是
/// 一次性的），调用方因此可以连续发起多个不同动作的子调用。
pub async fn action_call(
    plugin: &Arc<dyn Plugin>,
    addr: &str,
    payload: impl IntoPayload,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    let sub = ctx.fork();
    sub.set_payload(payload)?;
    plugin.clone().route(addr.to_string(), sub).await
}

/// route 实现侧的回包装配：域响应 → [`PluginPayload`]。
pub fn respond<T: Serialize + Clone + Send + Sync + 'static>(
    v: &T,
) -> PluginInvokeResponse<PluginPayload> {
    Ok(PluginPayload::new(v))
}

/// 无形响应动作（delete / mkdir）的回包装配：空载荷。
pub fn respond_empty() -> PluginInvokeResponse<PluginPayload> {
    Ok(PluginPayload::Empty)
}

/// 调用方侧的回包解析：[`PluginPayload`] → 域类型。
///
/// `Empty` 视为类型不匹配（调用方要了带形响应，对端答了空）——按域错误上报，
/// 不静默成 `Default`。
pub fn payload_as<T: DeserializeOwned + Serialize + Clone + Send + Sync + 'static>(
    p: PluginPayload,
) -> VdfsResult<T> {
    match p {
        PluginPayload::Empty => Err(VdfsError::Internal(
            "响应载荷为空：与请求的动作契约不匹配".into(),
        )),
        other => other
            .get::<T>()
            .map_err(|e| VdfsError::Internal(format!("响应载荷解析失败：{e}"))),
    }
}

/// 取读回包的**子项面**；没有子项面（例如叶子只回答了自述）按空清单处理。
///
/// 所有 provider 都按 `vdfs.read` 契约回答 [`vdfs_read::Response`]；这里只做一件事：
/// 取 `children.items`，不再按「信封 / 裸清单」两种历史形状分流。
pub fn vdfs_list_items(p: PluginPayload) -> VdfsResult<Vec<VdfsItem>> {
    Ok(payload_as::<read_contract::Response>(p)?
        .children
        .map(|c| c.items)
        .unwrap_or_default())
}

/// 取读回包的**自述**。
pub fn vdfs_node_of(p: PluginPayload) -> VdfsResult<VdfsNode> {
    payload_as::<read_contract::Response>(p).map(|r| r.node)
}

/// 取读回包的**正文**。
pub fn vdfs_body_of(p: PluginPayload) -> VdfsResult<VdfsContent> {
    payload_as::<read_contract::Response>(p)?
        .body
        .map(|b| b.content)
        .ok_or_else(|| VdfsError::not_found("该地址没有正文面"))
}

/// 把 [`PluginError`] 翻回域错误（调用方侧用的反向映射；实现侧 `?` 走内核的
/// `From<VdfsError> for PluginError`）。
pub fn plugin_error_as_vdfs(e: PluginError) -> VdfsError {
    match e {
        PluginError::NotFound(m) => VdfsError::NotFound(m),
        PluginError::NotImplemented => VdfsError::NotImplemented,
        PluginError::ValidationError(m) => match serde_json::from_str::<VdfsValidationError>(&m) {
            Ok(v) => VdfsError::Invalid(v),
            Err(_) => VdfsError::Invalid(VdfsValidationError::new(m)),
        },
        PluginError::Forbidden(m) => VdfsError::Forbidden(m),
        PluginError::InternalError(m) => VdfsError::Internal(m),
        other => VdfsError::Internal(other.to_string()),
    }
}

#[cfg(test)]
#[path = "action.test.rs"]
mod tests;
