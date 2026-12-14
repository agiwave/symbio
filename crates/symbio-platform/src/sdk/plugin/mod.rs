//! 插件核心 Trait（上下文注入版）——宿主侧补充面
//!
//! 契约本体（`Plugin` / 上下文 / 信封 / 错误）在 `crate::kernel::plugin`，
//! 这里保留宿主事实：插件目录与清单（[`dir`]）、遍历端点（[`traverse`]），
//! 能力效果的机制面（[`effects`] / [`behaviors`]，随 `submit_behavior!` 从门面
//! 整块搬来）、上下文贡献的机制面（[`context`]，随 `submit_context_provider!`
//! 整块搬来），以及四个链接期注册表（[`retrieval`] / [`rows`] / [`settle`] /
//! [`fact_source`]，随各自的提交宏整块搬来）；跨插件报表的
//! 登记与读取（[`reports`]）与视图缺席原因（[`views`]）随注册表搬来。
//!
//! ## 依赖边界
//!
//! 本域是插件运行机制中心：可依赖 `kernel` / `contract`，跨域只允许经 `vdfs`
//! 投递目录变更；不得反向依赖 `capability`、`collectors`、`agent`、`drive` 等
//! 消费域，也不得认识具体插件、智能体轮次或部署装配。新增跨域边前先说明哪条
//! 共享机制必须由本域持有；实际边由 V-002/V-003 审计，不另维护手工名单。

// 契约词汇由本域子模块直接从 `crate::kernel::plugin` 取；本域**不再**整模块转出内核的
// 公开面——那会让 `crate::sdk::plugin::<内核符号>` 成为第二条合法路径（DE-018 的 ）。

// 上下文类型也在 `sdk::creator` 以 `CreatorContext` 重导出：`submit_object_creator!`
// 展开在消费方 crate，走 creator 自己的公开路径，不给本域留一条跨域回边。
pub use crate::kernel::plugin::PluginInvokeRequest;

mod dir;
mod traverse;

pub mod behaviors;
pub mod context;
pub mod effects;
pub mod fact_source;
pub mod reports;
pub mod retrieval;
pub mod rows;
pub mod settle;
pub mod views;

// 域内子模块私有，公开面在此显式重导出
pub use dir::{
    plugin_dir_from_ctx, plugin_expand_tilde_path, PluginConfigFile, PluginDir, PluginEntry,
    PLUGIN_DIR, PLUGIN_FILE, PLUGIN_KEY_CAN_DISABLE, PLUGIN_KEY_ENABLED, PLUGIN_KEY_MOUNT_ERROR,
    PLUGIN_KEY_NAME, PLUGIN_KEY_PROVIDER, PLUGIN_KEY_REQUIRED, PLUGIN_KEY_VERSION,
};
// 锁辅助函数不在这里转出：扩展层经门面从 `crate::kernel::plugin::error` 取，
// 本 crate 内没有消费方（DE-018 的：内核符号不留第二条路径）。
pub use traverse::{TRAVERSE_AVAILABLE_OPTIONS, TRAVERSE_AVAILABLE_TOOLS};
