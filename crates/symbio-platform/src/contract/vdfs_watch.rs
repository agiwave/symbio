//! 订阅变更动作的标识（`vdfs.watch`）。
//!
//! 无参动作只有地址，没有请求形状：sink 走 ctx 的 `VDFS_SINK` 键（不随 fork 复制），
//! 调用方只把 [`ACTION_KEY`] 写进标记桶。

/// 动作：订阅 `path` 子树的数据变更。
pub const ACTION_KEY: &str = "vdfs.watch";
