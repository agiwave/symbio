//! Event Bus 插件——**帧日志 + 游标订阅**。
//!
//! 本插件做三件事，不多做：
//! 1. **帧日志**：每条变更入日志并分配单调 `seq`（环形缓冲，容量见 [`crate::bus`]）
//! 2. **游标订阅**：连接建立时登记 {游标, 作用域前缀}；投递从游标起取帧、按作用域过滤
//! 3. **握手**：新连接拿到一条 `system` 帧（`connected`）
//!
//! 机制与协议的权威表述见 `docs/003-design/064-事件总线帧日志与游标订阅.md`。
//! 投递实现住 [`crate::bus`]（帧日志 / 订阅表 / 扇出 / 重同步兜底），经 crate 根的
//! `submit_object_creator!` 声明进 sdk 的发布端口——sdk 侧只有线上契约与端口 trait，
//! 不持有订阅者登记表。
//!
//! ## 用法
//!
//! `kind` 取 `symbio_plugin_api::event_bus::KIND_*` 常量（消费方按它分发，裸字面量改名不会
//! 编译失败）：
//!
//! ```ignore
//! // 在 vdfs 宿主中（一切资源的实时变更都走这一条）
//! EventBus::try_publish(EVENT_BUS_KIND_VDFS, None, change_json);
//! ```
//!
//! 订阅方拿到帧后按 `kind` 分派；`principal` 只是 `system` 握手帧的关联信息，
//! **业务身份一律在载荷自己的地址里**（VDFS 变更的 `path`）——智能体域的
//! `kind = "agent"` 频道已废除，见 `docs/003-design/005-协议规范.md` §事件总线频道。
//!
//! ## `subscribe` 路由的请求契约
//!
//! 请求载荷可选带 `scopes: Vec<String>`（作用域前缀列表）。缺省 = 空 = 不限定
//! （收全部业务帧）。作用域是**任意前缀**：服务端不解释段名，只做前缀匹配。
//! 契约由 `docs/003-design/064-事件总线帧日志与游标订阅.md` §3.2 承载。

use crate::PLUGIN_ID_EVENT_BUS;
use async_trait::async_trait;
use serde_json::json;
use std::sync::Arc;
use symbio_plugin_api::SimpleResponse;
use symbio_plugin_api::{
    event_bus_build_envelope, EventBusPublisher, EVENT_BUS_KIND_SYSTEM, EVENT_BUS_SINK,
};
use symbio_plugin_api::{
    Plugin, PluginChannel, PluginError, PluginFrame, PluginInvokeRequest, PluginInvokeResponse,
    PluginMeta, PluginPayload,
};
use uuid::Uuid;

use crate::bus;

/// Event Bus 插件
pub struct EventBusPlugin;

impl EventBusPlugin {
    /// 工厂方法（满足 `submit_object_creator!` 协议）
    pub fn build(_ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        Arc::new(EventBusPlugin) as Arc<dyn Plugin>
    }

    /// 发布端口工厂（满足 `submit_object_creator!` 协议）。
    ///
    /// `BusPublisher` 无状态（登记表是进程级静态），构造廉价——满足 creator 的隐含契约。
    pub fn build_publisher(_ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn EventBusPublisher> {
        Arc::new(bus::BusPublisher) as Arc<dyn EventBusPublisher>
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new(PLUGIN_ID_EVENT_BUS, "Event Bus")
            .with_description("统一事件总线：单连接订阅所有插件事件")
            .with_version("0.1.0")
            .with_icon(r#"<circle cx="5" cy="12" r="2"/><circle cx="19" cy="5" r="2"/><circle cx="19" cy="19" r="2"/><line x1="7" y1="11" x2="17" y2="6"/><line x1="7" y1="13" x2="17" y2="18"/>"#)
    }

    /// 处理订阅请求（connect_v2）
    ///
    /// 分配一个 connection_id，建立 PluginChannel，
    /// 返回 peer_channel 供 transport 通过 mpsc 推送到前端。
    pub async fn handle_subscribe(
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // 容量 4096。
        //
        // 这条频道承载**全部**实时面：消息正文的逐帧增量（`VdfsChange.delta`，热路径）
        // 与智能体 / 资源变更（低频）共用它。原先的 2048 是「只有资源变更」时的取值，
        // 承接消息增量后偏小——满了虽不会丢（投递端会补 resync 指令，
        // 消费端重读作用域后自愈），但每次 resync 都换来一次整份重读，代价远大于
        // 多留 2048 个槽位。
        let (peer, mine) = PluginChannel::pair(4096);

        // 注册到本插件的订阅表（表归插件本体，sdk 不再持有）。
        // 作用域前缀从请求载荷读（`scopes` 字段，缺省 = 空 = 不限定）。
        let connection_id = Uuid::new_v4().to_string();
        let scopes: Vec<String> = ctx
            .get_raw(symbio_plugin_api::PLUGIN_PAYLOAD_KEY)
            .and_then(|any| any.downcast_ref::<serde_json::Value>().cloned())
            .and_then(|v| v.get("scopes").cloned())
            .and_then(|v| serde_json::from_value::<Vec<String>>(v).ok())
            .unwrap_or_default();
        bus::register_subscriber(connection_id.clone(), mine.tx.clone(), scopes);

        // 立即推送一个 connected 事件（先于清理任务 spawn：任务会捕获 `mine` 的字段）。
        //
        // 信封走 `event_bus_build_envelope`（形状的唯一构建入口），不自己拼 `json!`：
        // 手拼的那份在形状漂移时不会有任何编译错误。
        let _ = mine
            .tx
            .send(PluginFrame::data(event_bus_build_envelope(
                EVENT_BUS_KIND_SYSTEM,
                None,
                json!({
                    "event": "connected",
                    "connection_id": connection_id,
                }),
            )))
            .await;

        // 异步清理：连接结束（cancel_token 触发）**或**对端收件全断
        // （`tx.closed()`——子智能体桥按路由订阅、按轮摘除，不走 cancel）时反注册。
        let conn_id_for_cleanup = connection_id.clone();
        tokio::spawn(async move {
            // 只持有 rx，不消费
            let _rx = mine.rx;
            let tx = mine.tx;
            tokio::select! {
                // PluginChannel 的 cancel_token 会被断开时触发
                _ = mine.cancel_token.cancelled() => {}
                // 对端收件端全部 drop ⇒ 发送端再无用处，摘除防泄漏
                _ = tx.closed() => {}
            }
            bus::unregister_subscriber(&conn_id_for_cleanup);
        });

        Ok(PluginPayload::Agent(peer))
    }
}

#[async_trait]
impl Plugin for EventBusPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let path = path.strip_prefix('/').unwrap_or(&path);

        match path {
            // 建立进程内帧订阅连接（前端实时面与 CLI 都走它收智能体帧）。
            // 订阅是无动作纯路由：契约（空对象，一切字段忽略）见本文件头
            // 「subscribe 路由的请求契约」，订阅本来就不读 body。
            "subscribe" => EventBusPlugin::handle_subscribe(ctx).await,
            // 存活探测（回一个 pong 与当前订阅数）。
            "ping" => {
                let resp = SimpleResponse::success_with_message(format!(
                    "pong ({} subscribers)",
                    bus::subscriber_count()
                ));
                Ok(PluginPayload::new(&resp))
            }
            _ => Err(PluginError::NotFound(format!(
                "[event_bus] 未知子命令: {}",
                path
            ))),
        }
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Ok(PluginPayload::new(&Vec::<serde_json::Value>::new()))
    }
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID_EVENT_BUS, EventBusPlugin::build, dyn Plugin);
// 发布端口声明：sdk 的 `EventBus::try_publish` 按 `EVENT_BUS_SINK` 装出
// 本实现，投到本插件的订阅表（creator 的第四个类型族）。
symbio_plugin_api::submit_object_creator!(
    EVENT_BUS_SINK,
    EventBusPlugin::build_publisher,
    dyn EventBusPublisher
);

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
