//! VDFS 插件 —— **文件系统本身**（对前端 / 对 LLM 的唯一出入口）
//!
//! 见 `docs/003-design/009-资源树规范.md`。本插件的全部职责就是两件事：
//!
//! 1. 给**前端**提供调用后端文件系统的动作入口（`vdfs.*`）；
//! 2. 给**大模型**提供访问文件系统的工具（`vdfs_*`）。
//!
//! 两者共用同一个 [`fs::UnifiedFs`]（同一条地址规则、同一份分发），
//! 不存在第二套实现。
//!
//! ## 按协议分派（[`protocols`]）
//!
//! ```text
//! http:// · https://  → HttpProtocol  → 只读 GET（共享 SSRF 守卫）
//! vap://…             → VapProtocol   → parent / composite 注册根
//! 其余路径            → LocalProtocol → 本机文件系统（[`physical`]）
//! ```
//!
//! 协议判定只在 [`protocols`] 一处；[`fs::UnifiedFs`] 是薄门面，前端动作链与 LLM
//! 工具链共用它。本插件不持有 `vap://` 下的拓扑知识——有多少子目录、叫什么由容器
//! 与 provider 注册决定；新增协议（ftp / s3 / …）只往协议表加一类实现，工具不动。
//!
//! ## 与其他层的分工
//!
//! - 纯接口（trait + 域类型）：`symbio_plugin_api::vdfs`
//! - 变更订阅与广播：`symbio_platform::sdk::vdfs::changes`
//! - 地址协议判定与分派（**唯一的翻译点**）：本插件的 `protocols` 模块
//! - 统一门面（两条链路共用）：本插件的 `fs` 模块
//! - 物理文件层（磁盘读写 + 路径守卫）：本插件的 `physical` 模块
//! - 前端组合响应（tree / edit / search）：本插件的 `response` 模块
//! - 动作层（取根 / 翻译操作 / 树遍历 / 事件投递）：本插件的 `actions` 模块
//! - LLM 工具链路（权限闸 + 载荷装配 + 对 `UnifiedFs` 的调用）：`tools::fs`
//! - 路径语义上下文段（工具共用，注入一次）：本插件的 `context` 模块
//! - 虚拟层拓扑（容器聚合 + 注册为根）：`crates/symbio-plugin-composite/src/vdfs.rs`

mod actions;
mod behavior;
mod context;
mod fs;
mod limits;
/// 物理磁盘那一半现在住在 `symbio-providers::disk`（容器与工具链共用一份）。
/// 本模块只是别名，好让插件内的既有 `super::physical::…` 引用不必逐处改口径。
mod physical {
    pub(crate) use symbio_providers::disk::*;
}
mod plugin;
pub(crate) mod protocols;
mod response;
mod tools;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_VDFS: &str = "vdfs";

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "vdfs", order: 170, undisablable, required);
