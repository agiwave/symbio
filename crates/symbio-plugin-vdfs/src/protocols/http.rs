//! http/https 协议实现 —— 只读 GET，不碰本机文件系统
//!
//! 网络能力在这里才有实现：URL scheme 校验、SSRF / DNS 钉住、逐跳重定向、沙箱
//! 裁决和响应截断全部委托给共享层 `symbio_providers::net`，与 `web_search`
//! 共用同一套判据。本文件只把结果翻译成 VDFS 的读载荷形状。
//!
//! ## 为什么也答 `stat`
//!
//! 模型侧只有一个读工具（`vdfs_read`），它先取节点自述、再按访问位决定给哪一面。
//! 若 http 只答 `read`，那条链路会在第一步就断（「不支持 vdfs.stat」），而模型根本
//! 没有第二个工具可换。所以这里必须答 `stat`：**一个 URL 就是一个只读叶节点**，
//! 自述由地址本身推导（末段即名字），不发网络请求——存在与否要等真正去取才知道。

use super::ReadOutcome;
use std::sync::Arc;
use symbio_plugin_api::{
    respond, sandbox_of, vdfs_read, vdfs_stat, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginInvokeResponse, PluginPayload, VdfsAccess, VdfsContent, VdfsError, VdfsNode,
};

/// 超时与响应上限与 web 插件的默认档对齐。
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const MAX_RESPONSE: usize = 1_048_576; // 1 MB

/// URL → 节点自述：**只读叶节点**，名字取地址末段（去掉 query / fragment）。
///
/// 不联网：`stat` 是「这条路能做什么」的问题，不是「对面有什么」的问题。真正取正文
/// 时才发现 404 / 被拦，错误落在 `read` 那一步——它才是那个动作的语义。
fn url_node(url: &str) -> VdfsNode {
    let bare = url
        .split('#')
        .next()
        .unwrap_or(url)
        .split('?')
        .next()
        .unwrap_or(url)
        .trim_end_matches('/');
    let name = bare.rsplit('/').next().unwrap_or(bare);
    let name = if name.is_empty() { bare } else { name };
    VdfsNode::file(name, name, VdfsAccess::READ)
        .with_description("远程资源（http/https）：只能只读 GET 取正文，没有子项")
}

/// HTTP 协议实现。无状态：每个请求从 ctx 取沙箱，不缓存连接与授权。
pub struct HttpProtocol;

impl HttpProtocol {
    pub fn new() -> Self {
        Self
    }

    pub async fn call(
        &self,
        url: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let action = ctx.payload_key().unwrap_or_default();
        if action == vdfs_stat::ACTION_KEY {
            return respond(&url_node(url));
        }
        if action != vdfs_read::ACTION_KEY {
            return Err(VdfsError::invalid(format!(
                "http/https 地址只支持读取（vdfs.read / vdfs.stat），不支持 {action}"
            ))
            .into());
        }

        let sandbox = sandbox_of(ctx.as_ref());
        let (status, content_type, body, truncated) = symbio_providers::net::fetch_url_text(
            url,
            TIMEOUT,
            Some("Symbio/0.1.0"),
            sandbox.as_deref(),
            "vdfs_read",
            MAX_RESPONSE,
        )
        .await?;

        // 元数据不塞进正文：读工具按 `ReadOutcome` 展平回灌，模型能看到
        // status / content_type / truncated，本地分支则一个附加字段都不多。
        let size = body.len() as u64;
        let content = VdfsContent {
            text: Some(body),
            size,
            binary: false,
            mime: Some(content_type.clone()),
            ..Default::default()
        };
        respond(&ReadOutcome {
            content,
            status: Some(status),
            content_type: Some(content_type),
            truncated: Some(truncated),
        })
    }
}

#[cfg(test)]
#[path = "http.test.rs"]
mod tests;
