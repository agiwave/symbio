//! VDFS 地址协议层 —— 一条地址按 scheme 落到唯一一个实现
//!
//! 本模块把「地址是什么协议、该交给谁」从工具和前端链路里收成一张路由表：
//!
//! ```text
//! vdfs_read / vdfs.list / …
//!        │
//!        ▼
//!   UnifiedFs（规范化 + 唯一分流）
//!        │
//!        ├─ http:// · https://  → HttpProtocol（只读 GET；共享 SSRF 守卫）
//!        ├─ vap://…             → VapProtocol（parent / composite 注册根）
//!        └─ 其余路径            → LocalProtocol（本机文件系统）
//! ```
//!
//! 三种实现都回答同一组 VDFS 动作的形状（`PluginInvokeResponse<PluginPayload>`）；
//! **不支持的动作显式报错**，不静默走本地——`http://` 地址绝不能因为「读不到」
//! 就退化成工作目录里一个名字叫 `https:` 的目录。
//!
//! 扩展新协议（ftp / s3 / …）只需要：在本模块加一个 `AddressKind` 分支、一个
//! 实现方和一个 Router 臂；工具层与前端链路不动。这是本层存在的唯一理由。

use super::fs::{normalize_addr, to_display, VAP_ADDR_ROOT};
use std::ops::Deref;
use std::sync::Arc;
use symbio_plugin_api::{
    respond, vdfs_list, vdfs_path_within, vdfs_stat, ActionRequest, PluginInvokeRequest,
    PluginInvokeRequestExt, PluginInvokeResponse, PluginPayload, VdfsAccess, VdfsContent,
    VdfsError, VdfsItem, VdfsNode, VDFS_PARENT_ADDR,
};

pub mod http;
pub mod local;
pub mod vap;

/// 地址属于哪个协议。变体里带着**该协议要用的地址形态**：
/// - `Http(url)` 保留原始 URL（不经过 VDFS 路径规范化，query / fragment / `//` 原样）；
/// - `Vap(rel)` 是容器树内相对地址；
/// - `Local(path)` 是规范化后的本机路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddressKind {
    /// http/https 只读内容分支
    Http(String),
    /// 系统资源树，落到 parent（composite 注册根）
    Vap(String),
    /// 工作目录相对 / 操作系统绝对路径
    Local(String),
}

impl AddressKind {
    /// URL 判定只看 scheme 前缀，且早于 VDFS 路径规范化。
    ///
    /// `vdfs_normalize_path` 会把 `//` 折叠、把 `..` 段当穿越拒掉——那对文件路径
    /// 是守卫，对 URL 却是篡改（query 里的 `..`、scheme 后的 `//` 都有意义）。
    /// 因此协议判定必须发生在规范化之前。
    pub fn is_http(raw: &str) -> bool {
        let lower = raw.trim().to_ascii_lowercase();
        lower.starts_with("http://") || lower.starts_with("https://")
    }

    /// 唯一分类入口。返回的地址形态已可直接交给对应实现。
    pub fn classify(raw: &str) -> Result<Self, VdfsError> {
        if Self::is_http(raw) {
            return Ok(Self::Http(raw.trim().to_string()));
        }
        let addr = normalize_addr(raw)?;
        if vdfs_path_within(&addr, VAP_ADDR_ROOT) {
            Ok(Self::Vap(
                symbio_plugin_api::strip_vap_scheme(&addr).to_string(),
            ))
        } else {
            Ok(Self::Local(addr))
        }
    }
}

/// 网络读取的附加回执：与 `VdfsContent` 展平在同一份载荷上。
///
/// 不往 core 的 `VdfsContent` 加字段——那是跨模块公共数据面，只许收窄。
/// HTTP 实现回 `status` / `content_type` / `truncated`，本地与虚拟分支为
/// `None` 并在序列化时消失，因而两条老链路的载荷一个字节不变。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ReadOutcome {
    #[serde(flatten)]
    pub content: VdfsContent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
}

impl ReadOutcome {
    pub fn local(content: VdfsContent) -> Self {
        Self {
            content,
            status: None,
            content_type: None,
            truncated: None,
        }
    }
}

/// 让 `read` 工具与既有测试继续按 `VdfsContent` 读字段。
impl Deref for ReadOutcome {
    type Target = VdfsContent;

    fn deref(&self) -> &Self::Target {
        &self.content
    }
}

/// 协议路由表：持有三个实现，按 [`AddressKind`] 分发。
pub struct Router {
    http: http::HttpProtocol,
    vap: vap::VapProtocol,
    local: local::LocalProtocol,
}

impl Router {
    pub fn new(
        vap_root: Option<Arc<dyn symbio_plugin_api::Plugin>>,
        local: local::LocalFs,
    ) -> Self {
        Self {
            http: http::HttpProtocol::new(),
            vap: vap::VapProtocol::new(vap_root),
            local: local::LocalProtocol::new(local),
        }
    }

    pub async fn call(
        &self,
        raw: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        match AddressKind::classify(raw)? {
            AddressKind::Http(url) => self.http.call(&url, ctx).await,
            AddressKind::Vap(rel) => self.vap.call(raw, &rel, ctx).await,
            AddressKind::Local(path) => self.local.call(&path, ctx).await,
        }
    }
}

/// 虚拟半的展示口径与降级空目录供 `vap` 实现复用。
pub(crate) fn retag(items: &mut [VdfsItem]) {
    for it in items.iter_mut() {
        if !it.path.is_empty() {
            it.path = to_display(&it.path);
        }
    }
}

pub(crate) fn empty_virtual(action: &str, rel: &str) -> PluginInvokeResponse<PluginPayload> {
    match action {
        vdfs_list::Request::ACTION_KEY if rel.is_empty() => respond(&Vec::<VdfsItem>::new()),
        vdfs_stat::ACTION_KEY if rel.is_empty() => {
            respond(&VdfsNode::dir("", "系统", VdfsAccess::LIST_TRAVERSE))
        }
        _ => Err(VdfsError::not_found(rel).into()),
    }
}

/// 虚拟调用要把父地址重置为方案根：调用 ctx 可能来自 `vap://agent/<id>` 的工具轮次，
/// 带着它去全局组合根会把绝对资源错接到会话目录下。
pub(crate) fn root_ctx(ctx: &Arc<dyn PluginInvokeRequest>) -> Arc<dyn PluginInvokeRequest> {
    let fork = ctx.fork();
    fork.set(VDFS_PARENT_ADDR, VAP_ADDR_ROOT.to_string());
    fork
}

/// 供 `path_facts` 与工具层复用：URL 不参与目录黑名单，其余地址按路径语义裁决。
pub fn is_outbound_url(path: &str) -> bool {
    AddressKind::is_http(path)
}

#[cfg(test)]
#[path = "mod.test.rs"]
mod tests;
