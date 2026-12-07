//! 网关插件：本应用作为「服务端」的协议与参数配置（仅入站）
//!
//! ## 职责
//!
//! 1. **入站（inbound）**：按配置启动/停止对外 HTTP/WebSocket 服务，使第三方或另一个
//!    Symbio 实例能像前端一样访问本应用。
//! 2. **配置**：`<根>/gateway/PLUGIN.yml` 这一个可寻址文档（`ext = form`，字段定义随节点
//!    `schema` 下发），读写走 `vdfs/read` / `vdfs/write`。
//!
//! ## 出站（前端连向何处）不在本插件范畴
//!
//! 「前端以何种协议连接后端（native 直连 or 远程 http）」由前端「系统目录」切换器
//! 统一管理（localStorage 为权威），经 `initGatewayTransport` 决定。本插件的配置
//! 只描述「本实例如何被调用（入站）」，与「前端连向何处」无关。
//!
//! ## 不做的事
//!
//! 本插件**不定义任何新协议**。所有对外端点都是既有插件路由的一对一映射，
//! 传输的是完全相同的 `PluginMessageWire` / `PluginPayloadWire` / `PluginFrame`。
//! HTTP/WS/SSE 线路机制由 `symbio-http` 提供；本插件的 `server.rs` 只保留入站策略：
//! 只读白名单、Model 调用上下文、幂等与事件总线订阅，再交给既有的分形路由。
mod config;
mod plugin;
mod server;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_GATEWAY: &str = "gateway";

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "gateway", order: 160, optional);
