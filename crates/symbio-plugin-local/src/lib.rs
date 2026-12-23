//! 本地工具插件模块
//!
//! 提供 Shell 命令与文件内容搜索等本地相关工具。任务清单工具归 `task` 插件
//! （工具与它落的任务表事实同属一个能力包）。

mod content_search;
mod local_config;
mod plugin;
mod policy;
mod process_tree;
mod sandbox_os;
mod shell;
mod system;

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_LOCAL: &str = "local";

symbio_plugin_api::submit_plugin_decl!(id: "local", order: 90);
