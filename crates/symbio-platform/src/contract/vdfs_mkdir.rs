//! 新建目录动作的标识（`vdfs.mkdir`）。
//!
//! 无参动作只有地址，没有请求形状：调用方只把 [`ACTION_KEY`] 写进标记桶，
//! 回包是 [`Response`](crate::contract::vdfs_write::Response)。

/// 动作：在 `path` 处新建目录。
pub const ACTION_KEY: &str = "vdfs.mkdir";
