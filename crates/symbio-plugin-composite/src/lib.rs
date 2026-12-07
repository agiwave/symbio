//! Composite 插件模块 - 通用插件容器
//!
//! 本 mod.rs 仅声明子模块 + reexport 跨模块契约。
//! 所有实现细节（Composite 结构体、Plugin trait impl、辅助方法）都在 `composite` 子文件中。

#[allow(clippy::module_inception)]
mod composite;
mod registry;
mod vdfs;

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "composite", assembly: none);
