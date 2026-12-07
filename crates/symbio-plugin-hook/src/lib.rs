//! Hooks 子插件模块
//!
//! 提供 Hook 机制，允许在特定事件点执行自定义逻辑
//! Hook 本质上是一个普通插件，通过 PluginMessage/Response 与其他插件通信

mod executor;
mod plugin;
mod registry;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_HOOK: &str = "hook";

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "hook", order: 130);
