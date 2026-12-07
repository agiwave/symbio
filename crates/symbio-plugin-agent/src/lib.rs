//! Agent 插件模块（原 agent 插件：会话即智能体）

mod active;
mod answer;
mod capabilities;
mod changes;
mod chat_agent;
mod close_turn;
mod commands;
pub(crate) mod config;
mod convergence;
mod declarations;
pub(crate) mod group;
mod identity;
pub(crate) mod message_events;
mod opening;
mod options;
mod progress;
// 会话口径的纯折叠（原 core 的 checkpoint / fallback / slo / span / changes，
// DE-025 ）：读方只在本插件，判定跟着调用方走。
pub(crate) mod paths;
pub(crate) mod projections;
pub(crate) mod rebuild;
pub(crate) mod route_guard;
pub(crate) mod runtime;
mod stats;
mod stats_reading;
mod termination;
mod tools;
mod transcript;
pub(crate) mod wording;
mod working;
// `plugin` / `types` 作为公共契约层（crate 内可见），让 `lib.rs` 能直接
// `pub use plugin::xxx::X` 拿到公共类型（避免在 agent 顶层做中间
// reexport 引入 unused_imports 警告）。
pub(crate) mod plugin;
mod store;
pub(crate) mod types;
mod workdir;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_AGENT: &str = "agent";

/// 测试用插件目录：配置文件（`PLUGIN.yml`）的落盘目标
///
/// 单元测试不装配容器，因此没有 `PLUGIN_DIR`；指向临时目录即可——这些用例
/// 要么只读、要么在校验阶段就被拦下，不会真的写盘。
#[cfg(test)]
pub(crate) fn test_dir() -> symbio_plugin_api::PluginDir {
    symbio_plugin_api::PluginDir::at(
        std::env::temp_dir().join("symbio-test-agent"),
        PLUGIN_ID_AGENT,
    )
}

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "agent", order: 27);
