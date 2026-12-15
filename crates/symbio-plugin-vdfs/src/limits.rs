//! VDFS 机制阈值 —— 访问层与工具层共用的数值口径（**唯一 owner**）。
//!
//! 数值同时登记在 `crates/symbio-plugin-vdfs/README.md` 的「机制阈值」表；改这里
//! 必须同步改那张表。两类不在这里的阈值：
//!
//! - `LIST_SEARCH_MIN_ITEMS` 归共享收尾实现 `symbio_providers::vdfs_answer`——
//!   容器与访问层两条入口共用同一份「是否给检索框」的判定；
//! - 物理层的读上限（10MB）与列目录上限（`symbio-providers::disk`）是实现细节，
//!   与「回给模型的投影上限」不是一件事。

/// `vdfs_read` 的 `children` 面回显给模型的条目上限（超出即 `truncated=true`）。
///
/// 只约束**工具呈现层**的投影；契约层 `children` 窗口（`limit` / `before`）与
/// 物理层列目录上限各自独立。
pub const MAX_CHILDREN_ENTRIES: usize = 2000;

/// 单次 `vdfs_search` 的匹配结果上限。
///
/// `actions::search_via` 按它截断并置 `truncated=true`；`tools/receipt` 再复核一次
/// （防线：别的调用方交来更长清单时仍不越界）。
pub const MAX_SEARCH_RESULTS: usize = 1000;
