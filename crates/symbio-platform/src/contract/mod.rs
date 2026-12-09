//! 契约层 —— 插件与宿主共享的稳定 ABI。
//!
//! 这一层只放**零运行时状态、零 IO** 的请求 / 响应形状、闭集枚举、线格式常量与纯
//! codec 辅助函数。它可以包含 `truncate_chars` 或事件总线信封解包这类纯函数，但不持有
//! 订阅表、时钟、配置目录或任何可执行副作用。
//!
//! `contract` 与 `kernel` 同住 `symbio-platform`，但职责不同：内核装内核机制会读取的
//! 封闭语法与冻结原语；本层装插件间共享、内核不读取的 ABI。平台内部方向只允许
//! `contract → kernel`，由 V-003 守界。
//!
//! 扩展层插件经 `symbio-plugin-api` 的契约层取用，不直接依赖平台；宿主侧可按影响类
//! 直接依赖。门面白名单只许收窄，每条出口必须有真实消费方。
pub mod action;
pub mod chat;
pub mod chat_join;
pub mod chat_notify;
pub mod chat_progress;
pub mod chat_room_deleted;
pub mod chat_rooms;
pub mod chat_snapshot;
pub mod chat_watermark_read;
pub mod chat_watermark_write;
pub mod chat_work_ref;
pub mod classify_decide;
pub mod classify_parse;
pub mod compose_wording;
pub mod dialog;
pub mod event_bus;
pub mod hook;
pub mod hook_fire;
pub mod llm;
pub mod merge_kernel;
pub mod message_post;
pub mod model_project_tools;
pub mod participants_list;
pub mod plugin_registry;
pub mod text;
pub mod vdfs_delete;
pub mod vdfs_edit;
pub mod vdfs_export;
pub mod vdfs_import;
pub mod vdfs_list;
pub mod vdfs_mkdir;
pub mod vdfs_read;
pub mod vdfs_root;
pub mod vdfs_search;
pub mod vdfs_stat;
pub mod vdfs_test;
pub mod vdfs_tree;
pub mod vdfs_unwatch;
pub mod vdfs_watch;
pub mod vdfs_write;

// ==================== 一动作一模块 ====================
//
// 每个动作一个模块，模块名就是动作的资源域后缀（`vdfs_list` → `vdfs.list`），
// 模块内的名字是**固定三件套**：
//
// - `Request` / `Response`：载荷与回包的纯形状（无载荷 / 无独立回包的动作不造类型）；
// - `ACTION_KEY`：动作标识字符串，也是 ctx 载荷桶键。
//
// 类型名与标识一个 owner，不会漂移；调用方写
// `symbio_plugin_api::vdfs_list::Request` / `vdfs_list::ACTION_KEY`，
// 不再从门面吃平铺出来的 `vdfs_list::Request` 一类私有前缀名。
//
// 「只有地址没有参数」的动作（stat / read / mkdir / root / watch / unwatch）**不定义
// 请求结构体**——为它们造一个空结构体等于给「没有负载」这件事起两个名字（类型名 +
// 动作标识）。它们的模块只剩 `ACTION_KEY`：调用方 `ctx.set_payload(vdfs_stat::ACTION_KEY)`
// 只写标记桶（见 `kernel::plugin::IntoPayload` 的标识形态），route 侧按标记分发。

#[cfg(test)]
#[path = "mod.test.rs"]
mod tests;
