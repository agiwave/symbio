//! 读节点元数据动作的标识（`vdfs.stat`）。
//!
//! 无参动作只有地址，没有请求 / 回包形状：调用方只把 [`ACTION_KEY`] 写进标记桶，
//! 回包是 [`VdfsNode`](crate::kernel::vdfs::VdfsNode)。

/// 动作：读取 `path` 节点的元数据。
pub const ACTION_KEY: &str = "vdfs.stat";
