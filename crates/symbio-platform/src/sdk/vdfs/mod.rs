//! VDFS（Virtual Dynamic File System）—— 统一的资源与数据访问层（宿主侧）
//!
//! 规范：`../../../../../docs/003-design/009-VDFS规范.md`。
//!
//! ## 模块边界（重要）
//!
//! ```text
//! crates/symbio-platform/src/kernel/vdfs/*.rs     纯接口：域类型与路径词法
//! crates/symbio-platform/src/contract/vdfs_*.rs   线上契约：一动作一请求（route + Action 分发面）
//! crates/symbio-platform/src/sdk/vdfs/action.rs    调用、响应解析与错误转换
//! crates/symbio-platform/src/sdk/vdfs/changes.rs   变更订阅与广播
//! crates/symbio-platform/src/sdk/vdfs/address.rs   当前父地址机制：根的静态声明 + 拼接
//! crates/symbio-providers/src/vdfs_service/       存储实现：单文件 / 目录 / 内存三种拓扑
//! crates/symbio-plugin-vdfs/src/response.rs        tree / edit / search 的组合响应
//! crates/symbio-plugin-vdfs/src/fs.rs              根名 + 虚拟 / 物理策略 + 展示口径映射
//! crates/symbio-plugin-vdfs/src/actions.rs         动作层：取「根服务者」+ 翻译操作 + 树遍历 + 事件投递
//! crates/symbio-plugin-vdfs/src/tools/fs.rs        LLM 工具的权限闸、审计与统一 FS 调用
//! crates/symbio-plugin-composite/src/vdfs.rs       拓扑：包含子目录列表的 provider（子目录 = 子插件名）
//! ```
//!
//! **纯接口与路径词法在 kernel**；本模块提供动作调用、变更订阅与父地址三项 SDK 服务。
//! 线上形状与动作层都在 vdfs 插件内部。读写经 **route + Action 契约**分发
//! （`payload_key()` 认动作、`payload::<T>()` 取负载），不再有独立的 provider trait。
//!
//! ## 四条不变量
//!
//! 1. **一个协议**：所有资源只用 `vdfs/*` 一组操作访问，不新造私有协议。
//! 2. **provider 自持**：读写校验、状态、呈现描述都由实现方负责；机制只认
//!    [`VdfsAccess`] 的四个访问位，不做任何按类型的特判。
//! 3. **路径是唯一地址**：provider 只见自己子树内的相对路径（`""` = 自身根），
//!    绝不见外层目录前缀；展示地址由宿主门面（crates/symbio-plugin-vdfs/src/fs.rs）统一映射。
//! 4. **根名只有一个所有者**：挂载点叫什么归 vdfs 插件（静态声明）；其它模块的
//!    绝对地址一律从**上下文里的当前父地址 + 相对地址**拼接
//!    （`address::absolute_addr`），不得持有根名。

// 契约词汇只供本域子模块取用（`super::…`）；本域**不再**整模块转出内核的公开面
// ——那会让 `crate::sdk::vdfs::<内核符号>` 成为第二条合法路径（DE-018 的 ）。
use crate::kernel::vdfs::*;

pub mod action;
pub mod address;
pub mod changes;

// ---- 「地址 + Action」调用助手 ----
pub use action::{action_call, payload_as, plugin_error_as_vdfs, respond, vdfs_list_items};

// ---- 当前父地址机制（根声明 + 拼接；消费方全在本 crate 内）----
pub use address::{absolute_addr, declared_addr_root, descend_addr, join_addr, AddrRootDecl};
// 路径守卫（`..` 段判定 / 前缀段比较）已随纯接口住内核，经上面的 glob 取用

// ---- 变更订阅与广播 ----
pub use changes::{
    vdfs_notify_change, vdfs_unwatch_changes, vdfs_watch_changes, VdfsChangeSubscriptions,
};
