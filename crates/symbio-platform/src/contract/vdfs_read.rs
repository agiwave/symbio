//! 读节点内容动作的标识（`vdfs.read`）。
//!
//! 无参动作只有地址，没有请求形状：调用方只把 [`ACTION_KEY`] 写进标记桶，
//! 回包是 [`VdfsContent`](crate::kernel::vdfs::VdfsContent)。

/// 动作：读取 `path` 节点的内容（`r` 位）。
pub const ACTION_KEY: &str = "vdfs.read";
