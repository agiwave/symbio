//! 树状遍历动作的请求契约（`vdfs.tree`）。
//!
//! 树是**访问层的组合操作**（递归 `vdfs.list`），不属于实现方的原语——契约只带
//! 窗口参数，层级由响应里各条目的 `path` 表达（响应形状见 vdfs 插件的
//! `VdfsTreeResponse`，扁平条目列表）。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 递归遍历 `path` 子树（**扁平**返回——层级由每个条目的 `path` 还原）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsTreeRequest {
    /// 最大深度（缺省 3；`0` = 不限）
    #[serde(default)]
    pub depth: Option<u32>,
    /// 最多返回节点数（缺省 500）
    #[serde(default)]
    pub limit: Option<u32>,
}

/// 动作标识：`vdfs.tree`。
pub const ACTION_VDFS_TREE: &str = "vdfs.tree";

impl ActionRequest for VdfsTreeRequest {
    const ACTION_KEY: &'static str = ACTION_VDFS_TREE;
}
