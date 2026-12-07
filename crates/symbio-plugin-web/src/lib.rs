//! 网络工具插件模块
//!
//! 提供 Web 搜索、网络请求等网络相关工具

mod http_request;
mod net_guard;
mod plugin;
mod web_config;
mod web_fetch;
mod web_search;

/// 探针端口（仅测试编译）：钉住「新增一个世界端口 = 0 个架构改动」（ / PTS-007）。
#[cfg(test)]
mod probe;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_WEB: &str = "web";

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "web", order: 100);
