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
pub mod chat_notify;
pub mod event_bus;
pub mod llm;
pub mod merge_kernel;
pub mod message_post;
pub mod model_project_tools;
pub mod participants_list;
pub mod plugin_registry;
pub mod text;
pub mod vdfs_delete;
pub mod vdfs_export;
pub mod vdfs_import;
pub mod vdfs_read;
pub mod vdfs_test;
pub mod vdfs_write;

// ==================== 一动作一模块 ====================
//
// 每个动作一个模块，模块名就是动作的资源域后缀（`vdfs_read` → `vdfs.read`），
// 模块内的名字是**固定三件套**：
//
// - `Request` / `Response`：载荷与回包的纯形状（无载荷 / 无独立回包的动作不造类型）；
// - `ACTION_KEY`：动作标识字符串，也是 ctx 载荷桶键。
//
// 类型名与标识一个 owner，不会漂移；调用方写
// `symbio_plugin_api::vdfs_read::Request` / `vdfs_read::ACTION_KEY`，
// 不再从门面吃平铺出来的 `vdfs_read::Request` 一类私有前缀名。
//
// 「只有地址没有参数」的动作（如 `plugin.list`）**不定义请求结构体**——为它们造
// 一个空结构体等于给「没有负载」这件事起两个名字（类型名 + 动作标识）。它们的模块
// 只剩 `ACTION_KEY`：调用方 `ctx.set_payload(plugin_registry::list::ACTION_KEY)`
// 只写标记桶（见 `kernel::plugin::IntoPayload` 的标识形态），route 侧按标记分发。
//
// **读只有一个动作**：`vdfs.read` 的 `parts` 决定要哪几面，`vdfs_list` / `vdfs_stat`
// 已退场——两个动作各自成模块的理由是「各有各的载荷」，而它们没有载荷，只有
// 「要哪一面」这一件事。
//
// **建目录不是一个动作**：它是 `vdfs.write` 的一种载荷（`attrs.kind = "dir"`）。
// 同一能力不留第二个入口——`mkdir` 退场后，写目录与写文件走同一条校验、同一份
// 变更广播、同一个审批目标。

#[cfg(test)]
#[path = "mod.test.rs"]
mod tests;
