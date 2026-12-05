//! `hook.fire`：触发一次命名 hook。
//!
//! 生产方是工具端口执行体（`symbio_plugin_api::hooks::fire_hook`），消费方是 `hook`
//! 插件；跨 crate 的请求形状与动作标识因此住在契约层。

use serde::{Deserialize, Serialize};

use crate::contract::hook::HookEvent;
use crate::kernel::plugin::ActionRequest;

/// 动作：在关键业务节点触发一次命名 hook。
pub const ACTION_KEY: &str = "hook.fire";

/// `hook/fire` 路由的请求。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub event: HookEvent,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}
