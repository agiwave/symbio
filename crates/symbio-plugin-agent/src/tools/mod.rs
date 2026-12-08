//! 会话插件对外发布的**工具面**。
//!
//! - [`subagent`]：`agent_run`（子智能体委托）——新建 / 续会话 / 恢复委托会话。
//!   新建会话与新建会话的子智能体都是会话域的事，委托是会话级原语；
//! - [`behavior`]：`agent_run` 的效果与前置判断（委托 = 跨主体立约；淘汰闸管辖
//!   `assign.work`），经 `ToolBehavior` 交给写口。

pub(crate) mod behavior;
pub(crate) mod subagent;
