//! Home 插件模块 - 根插件，持有 work/agent/plugin_manager 子插件
//!
//! `homedir` 子模块是**全项目唯一**知道系统根的地方（见其文档）：普通插件
//! 一律只认父插件经 `PLUGIN_DIR` 告知的自己的目录。

mod homedir;
mod plugin;
mod schemas;

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_HOME: &str = "home";

symbio_plugin_api::submit_plugin_decl!(id: "home", assembly: none, roles: [Root, SystemProvider]);
