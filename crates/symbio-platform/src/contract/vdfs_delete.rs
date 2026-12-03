//! 删除动作的请求契约（`vdfs.delete`）。
//!
//! 地址不在这里——它是 [`Plugin::route`](crate::kernel::plugin::Plugin::route) 的
//! `path` 参数。无附加字段的动作不必为本契约造结构体（见
//! `contract::mod` 的 key-only 常量），本动作是**仅有的例外**：删除带一个
//! 「目录要不要递归」的附加位，形状躲不开。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 删除 `path` 节点；`recursive` 仅对目录有意义。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsDeleteRequest {
    /// 删除目录时是否递归
    #[serde(default)]
    pub recursive: bool,
}

/// 动作标识：`vdfs.delete`。
pub const ACTION_VDFS_DELETE: &str = "vdfs.delete";

impl ActionRequest for VdfsDeleteRequest {
    const ACTION_KEY: &'static str = ACTION_VDFS_DELETE;
}
