//! Event Bus 插件模块
//!
//! 用于把多个插件（agent、explorer 等）的事件统一汇聚，
//! 由前端建立一个连接即可订阅所有事件。
//!
//! 归属规则：发布入口位于 `symbio_platform::sdk::event_bus::EventBus`（平台发布端口），
//! 扩展层插件不得直接引用本模块（保持"插件互不可见"的分层原则）；
//! 消息与运行态的生产方按发布端口投递，不认识这张订阅表。

mod bus;
mod plugin;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_EVENT_BUS: &str = "event_bus";

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "event_bus", order: 20);
