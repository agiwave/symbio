//! 插件管理插件模块 —— 智能体全部插件的**管理与配置**入口

mod plugin;

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_MANAGER: &str = "plugin_manager";

symbio_plugin_api::submit_plugin_decl!(id: "plugin_manager", order: 10, roles: [ManagerEntry], undisablable, required);
