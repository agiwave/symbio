//! 搜索动作的请求契约（`vdfs.search`）。
//!
//! 搜索是**访问层的组合操作**（递归 `vdfs.list` + glob 过滤），不属于实现方的
//! 原语；实现方的安全规则（白名单等）经 `vdfs.list` 自动生效。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 在 `path` 子树内按文件名 Glob 搜索。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsSearchRequest {
    /// 文件名的 Glob 模式（相对、不含 `..` 遍历）
    pub pattern: String,
}

/// 动作标识：`vdfs.search`。
pub const ACTION_VDFS_SEARCH: &str = "vdfs.search";

impl ActionRequest for VdfsSearchRequest {
    const ACTION_KEY: &'static str = ACTION_VDFS_SEARCH;
}
