//! 删除动作的契约（`vdfs.delete`）。
//!
//! 地址不在这里——它是 [`Plugin::route`](crate::kernel::plugin::Plugin::route) 的
//! `path` 参数。删除也**没有可选参数**：删一个节点就是连同它的整棵子树一起删掉，
//! 「子树要不要留一层」不是调用方能选的事，而是「删什么」本身。
//!
//! 因此本动作与 `plugin.list` 等一样是 key-only 动作，只有动作标识：
//! 调用方 `ctx.set_payload(vdfs_delete::ACTION_KEY)`，route 侧按标记分发。

/// 动作：删除 `path` 节点，含它的整棵子树。
pub const ACTION_KEY: &str = "vdfs.delete";
