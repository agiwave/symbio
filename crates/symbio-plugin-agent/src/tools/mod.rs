//! 智能体插件对外发布的**工具面**。
//!
//! - [`subagent`]：`agent_run`（委托 / 对话）——新建子智能体、与已存在的智能体续谈、恢复委托智能体。
//!   新建智能体与新建智能体的子智能体都是智能体域的事，委托是智能体级原语；
//! - [`roster`]：通讯录——把智能体清单渲染成 `agent_run` 描述里的一段名单（发现面，
//!   不是第三个事实源）；
//! - [`behavior`]：`agent_run` 的效果与前置判断（委托 = 跨主体立约；淘汰闸管辖
//!   `assign.work`），经 `ToolBehavior` 交给写口。

pub(crate) mod behavior;
pub(crate) mod roster;
pub(crate) mod subagent;
