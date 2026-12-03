//! 内容编辑动作的请求契约（`vdfs.edit`）。
//!
//! 编辑是**访问层的组合操作**（`vdfs.read` → 精确替换 → `vdfs.write`），不属于
//! 实现方的原语——组合逻辑只写一次。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 编辑 `path` 节点的内容（精确字符串替换）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsEditRequest {
    /// 待查找并替换的文本（必须精确匹配一次）
    pub old_string: String,
    /// 替换为的文本（默认空字符串）
    #[serde(default)]
    pub new_string: String,
}

/// 动作标识：`vdfs.edit`。
pub const ACTION_VDFS_EDIT: &str = "vdfs.edit";

impl ActionRequest for VdfsEditRequest {
    const ACTION_KEY: &'static str = ACTION_VDFS_EDIT;
}
