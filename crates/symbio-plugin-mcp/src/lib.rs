//! MCP (Model Context Protocol) 插件
//!
//! ## 职责划分
//!
//! - **后端**（`crates/symbio-plugin-mcp/src/`）：MCP **配置管理**（CRUD）+ **客户端
//!   transport**（stdio / http，按需 lazy 加载）—— 与系统工具机制集成，
//!   每次 `parent.traverse` 时把已启用的 MCP server 工具注册到 `tool_visitor`。
//! - **前端**（浏览器）：**仅**负责 MCP Server 的配置管理（CRUD UI），不实现
//!   任何 transport 客户端。
//!
//! ## 模块结构
//!
//! - [`plugin`]：MCP 插件入口（`McpPlugin`），实现 traverse（动态注册工具）+ route（CRUD + 持久化）
//! - [`manager`]：`McpManager` —— 无状态 transport 路由器
//! - [`stdio`]：stdio transport 实现（每次调用临时 spawn 子进程）
//! - [`http`]：http transport 实现（每次调用新建短连接）
//! - [`types`]：JSON-RPC 2.0 协议层类型
//! - [`capability`]：把单个 MCP 工具包装为工具端口执行体（`PortExecutor`）供 agent 工具机制调用
//!
//! ## 存储策略
//!
//! 每个 MCP Server 作为一个独立条目存放在
//! `<本插件目录>/<name>/server.json`。
//!
//! `McpConfig` 的内存视图（`servers: HashMap<name, McpServerConfig>`）
//! 通过从磁盘加载/回写保持一致。

mod capability;
mod detail;
mod http;
mod manager;
mod plugin;
mod schemas;
mod stdio;
pub(crate) mod types;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_MCP: &str = "mcp";

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "mcp", order: 110);
