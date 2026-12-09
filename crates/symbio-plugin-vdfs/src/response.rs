//! VDFS 线上形状 —— 组合操作的响应类型（插件侧唯一消费）
//!
//! ## 与契约层的分工
//!
//! **请求**形状全部在契约层（`symbio_platform::contract::vdfs_*`，经门面转出）：
//! 一动作一契约，地址是 route 的 `path` 参数不进载荷。本文件只剩**响应**形状：
//!
//! - [`vdfs_list::Response`]（list / root 的响应）归内核 `symbio_plugin_api::vdfs`
//!   ——它有两个 Rust 侧消费方（本插件构造、`agent` 读 `path`），属于领域；
//! - [`VdfsEditResponse`] / [`VdfsSearchResult`] 是 **访问层组合操作**
//!   （edit / search）的回包：它们不属于任何 owner 插件、也不进契约层
//!   （只有 vdfs 插件自己生产与消费），住本文件。
//!
//! 树形展开不在这一层：它是「列一层、对可遍历子目录再列一层」的组合，归调用方
//! 自己做（前端命令面板、工具面都只发 `vdfs.list`）。
//!
//! 原子动作的响应形状（stat → `VdfsNode`、list → `Vec<VdfsItem>`、read →
//! `VdfsContent`、write → `vdfs_write::Response`、action → 动作自己的回包（`action::Outcome`）、
//! delete / mkdir / watch / unwatch → 空载荷）由各实现方经
//! `symbio_plugin_api::respond` 装配，本文件不再复制。

use serde::{Deserialize, Serialize};

// `vdfs.list` 的响应形状定义在 `symbio_plugin_api::vdfs`（`vdfs_list::Response`）：
// 它有两个 Rust 侧消费方（本插件构造、`agent` 读 `path`），按 E-009 后者不能
// `use symbio_plugin_vdfs` 该类型属于领域而不是某个插件——访问层直接从门面取用。

/// `vdfs.edit` 响应 —— 编辑是**访问层的组合操作**（read → 精确替换 → write），
/// **不属于 owner 插件的动作**（owner 只出原子动作，组合逻辑只写一次）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsEditResponse {
    /// 实际替换次数（0 = 内容已为最新，无需修改）
    #[serde(default)]
    pub replaced: usize,
    /// 人类可读说明（成功 / 跳过原因）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `vdfs.search` 响应 —— 搜索是**访问层的组合操作**（递归 list + glob 过滤），
/// **不属于 owner 插件的动作**；owner 的安全规则（白名单等）经 list 自动生效。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsSearchResult {
    pub results: Vec<String>,
    /// 是否因数量上限被截断
    #[serde(default)]
    pub truncated: bool,
}

#[cfg(test)]
#[path = "response.test.rs"]
mod tests;
