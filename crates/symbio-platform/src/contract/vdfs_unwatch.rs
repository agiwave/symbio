//! 取消订阅动作的标识（`vdfs.unwatch`）。
//!
//! 与 [`vdfs_watch::ACTION_KEY`](crate::contract::vdfs_watch::ACTION_KEY) 严格配对；
//! 无参动作只把 [`ACTION_KEY`] 写进标记桶。

/// 动作：取消订阅（与 `vdfs.watch` 严格配对）。
pub const ACTION_KEY: &str = "vdfs.unwatch";
