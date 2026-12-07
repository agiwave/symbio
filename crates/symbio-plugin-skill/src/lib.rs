mod contributor;
mod decl;
mod detail;
mod loader;
mod plugin;
mod skill_response;
mod skill_tool;
mod types;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_SKILL: &str = "skill";

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "skill", order: 150);
