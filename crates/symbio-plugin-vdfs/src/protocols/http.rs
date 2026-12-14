//! http/https 协议实现 —— 只读 GET，不碰本机文件系统
//!
//! 网络能力在这里才有实现：URL scheme 校验、SSRF / DNS 钉住、逐跳重定向、沙箱
//! 裁决和响应截断全部委托给共享层 `symbio_providers::net`，与 `web_search`
//! 共用同一套判据。本文件只把结果翻译成 VDFS 的读载荷形状。
//!
//! ## 三面里只有两面
//!
//! **一个 URL 就是一个只读叶节点**：自述由地址本身推导（末段即名字），不发网络
//! 请求——存在与否要等真正去取才知道；正文要真去 GET。子项面没有（`l` 位缺），
//! 合读的 `wants` 因此不会来问。
//!
//! 自述面**必须答**：读回包里的 `node` 是必填项，没有它就凑不出一个读回包。

use std::sync::Arc;
use symbio_plugin_api::{
    plugin_error_as_vdfs, respond, sandbox_of, vdfs_read, PluginInvokeRequest,
    PluginInvokeRequestExt, PluginInvokeResponse, PluginPayload, VdfsAccess, VdfsContent,
    VdfsError, VdfsNode,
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
        if action != vdfs_read::ACTION_KEY {
            return Err(VdfsError::invalid(format!(
                "http/https 地址只支持读取（vdfs.read），不支持 {action}"
            ))
            .into());
        }
        let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
        let node = url_node(url);
        let out = vdfs_read::Response::at(url, node)
            .with_body(&req, || async {
                // 只要自述（`parts = ["node"]`）时闭包不被调用，不发网络请求。
                let sandbox = sandbox_of(ctx.as_ref());
                let (status, content_type, body, truncated) =
                    symbio_providers::net::fetch_url_text(
                        url,
                        TIMEOUT,
                        Some("Symbio/0.1.0"),
                        sandbox.as_deref(),
                        "vdfs_read",
                        MAX_RESPONSE,
                    )
                    .await
                    .map_err(plugin_error_as_vdfs)?;

                // 网络回执住在 `body` 面自己的三格里（status / content_type / truncated）：
                // 它们是**这次读**的属性，不是节点的属性，因此不与 `VdfsContent` 平铺。
                let size = body.len() as u64;
                Ok::<_, VdfsError>(vdfs_read::Body {
                    content: VdfsContent {
                        text: Some(body),
                        size,
                        binary: false,
                        mime: Some(content_type.clone()),
                        ..Default::default()
                    },
                    status: Some(status),
                    content_type: Some(content_type),
                    truncated: Some(truncated),
                })
            })
            .await?;
        respond(&out)
    }
}

#[cfg(test)]
#[path = "http.test.rs"]
mod tests;
