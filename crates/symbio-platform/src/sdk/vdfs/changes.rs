//! VDFS 变更广播：挂载点写 / 删成功后 [`vdfs_notify_change`] 直投事件总线。
//!
//! 机制与协议的权威表述见 `docs/003-design/064-事件总线帧日志与游标订阅.md`。
//! 发布方不认订阅者：写 / 删成功后只发布一条 `{path, data?}` 变更，不登记、
//! 不查询、不关心谁在收。路径过滤是消费端语义（前端 `adrChangeInScope`），
//! 服务端不维护路径订阅表。

use super::VdfsChange;
use serde_json::Value;

/// 广播一次变更（订阅方据此刷新，**非轮询**）。
///
/// 由集中式存储实现（`crate::kernel::capability::providers::vdfs_service` 的三种拓扑）
/// 与目录自管型 provider（agent 目录）在写 / 删成功后调用。
///
/// **它只发无载荷变更**（`VdfsChange::bare`）——绝大多数资源信号长这样。带业务
/// 载荷的变更（消息帧 / 节点视图）由**生产者**直接经发布端口投递：
/// `EventBus::try_publish(EVENT_BUS_KIND_VDFS, None, data)`，见
/// `agent::transcript::Transcript::publish`。
pub fn vdfs_notify_change(kind: &str, path: &str) {
    let change = VdfsChange::bare(path);
    let data = serde_json::to_value(&change).unwrap_or(Value::Null);
    crate::sdk::event_bus::EventBus::try_publish(kind, None, data);
}

#[cfg(test)]
#[path = "changes.test.rs"]
mod tests;
