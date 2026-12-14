//! Gateway 入站策略：只读白名单、可信管理 / Model 身份、幂等与事件总线订阅。
//!
//! HTTP/1.1、WebSocket、SSE、鉴权和大小限制由 `symbio-http` 提供；本模块只实现
//! 该传输的 [`Ingress`] 端口，不复制线路机制。

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
#[cfg(not(test))]
use symbio_http::ingress_policy::authorize_model_message;
#[cfg(test)]
use symbio_http::ingress_policy::authorize_model_message_at;
use symbio_http::ingress_policy::{
    is_readonly_allowed, reserve_idempotency, Idempotency, ModelRealtimeScope,
};
use symbio_http::{
    payload_response, start as start_http, stop as stop_http, CancellationToken, HttpRequest,
    HttpResponse, Ingress, IngressReply, ServerConfig,
};
use symbio_plugin_api::routes::ROUTE_EVENT_BUS_SUBSCRIBE;
use symbio_plugin_api::{
    Plugin, PluginChannel, PluginInvokeRequest, PluginInvokeRequestExt, PluginMessageWire,
    PluginPayload, PluginSimpleRequest, SymbioKey, VdfsCaller, PLUGIN_PATH_KEY, TRACE_ID,
    VDFS_CALLER,
};
use tracing::{debug, error, warn};

use super::config::GatewayConfig;

pub use symbio_http::ServerHandle;

/// 按 gateway 配置启动共享传输；未启用或非 HTTP 协议时不监听。
pub async fn start(
    config: &GatewayConfig,
    parent: Arc<dyn Plugin>,
) -> Result<Option<ServerHandle>, String> {
    if !config.inbound_enabled || config.inbound_protocol != "http" {
        return Ok(None);
    }
    let ingress = Arc::new(GatewayIngress::new(parent, config.inbound_readonly));
    start_http(
        ServerConfig {
            bind: config.inbound_bind.clone(),
            port: config.inbound_port,
            token: config.inbound_token.clone(),
            max_connections: config.inbound_max_connections,
            cors: !config.inbound_token.is_empty(),
            allowed_origin: None,
        },
        ingress,
    )
    .await
    .map(Some)
}

pub async fn stop(handle: ServerHandle) {
    stop_http(handle).await;
}

struct GatewayIngress {
    parent: Arc<dyn Plugin>,
    readonly: bool,
    idempotency: Arc<Idempotency>,
}

impl GatewayIngress {
    fn new(parent: Arc<dyn Plugin>, readonly: bool) -> Self {
        Self {
            parent,
            readonly,
            idempotency: Idempotency::new(),
        }
    }
}

#[async_trait]
impl Ingress for GatewayIngress {
    fn is_public(&self, request: &HttpRequest) -> bool {
        if request.method == "GET" && request.path.starts_with("/api/v1/health") {
            return true;
        }
        // 未匹配路径历来直接回 404；保持该行为，不先用 token 把它改成 401。
        !(request.method == "POST" && request.path.starts_with("/api/v1/invoke")
            || request.method == "GET" && request.path.starts_with("/api/v1/events"))
    }

    async fn handle(&self, request: HttpRequest, _cancel: CancellationToken) -> IngressReply {
        if request.method == "GET" && request.path.starts_with("/api/v1/health") {
            return IngressReply::Response(HttpResponse::json(
                200,
                serde_json::json!({ "ok": true }),
            ));
        }

        if request.method == "GET" && request.path.starts_with("/api/v1/ws") {
            let upgraded = request
                .headers
                .get("upgrade")
                .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
            if !upgraded {
                return IngressReply::Response(HttpResponse::json(
                    400,
                    serde_json::json!({ "error": "WebSocket upgrade required" }),
                ));
            }
            return IngressReply::Upgrade;
        }

        if request.method == "GET" && request.path.starts_with("/api/v1/events") {
            if self.readonly {
                return IngressReply::Response(HttpResponse::json(
                    403,
                    serde_json::json!({ "error": "只读模式下不开放实时订阅" }),
                ));
            }
            return match self.subscribe(&request).await {
                Ok(channel) => IngressReply::Events(channel),
                Err(error) => IngressReply::Response(HttpResponse::json(
                    // 订阅失败只有一个成因：这条传输没有声明地址的能力或权限。
                    403,
                    serde_json::json!({ "error": error }),
                )),
            };
        }

        if request.method == "POST" && request.path.starts_with("/api/v1/invoke") {
            return IngressReply::Response(self.handle_invoke(request, _cancel).await);
        }

        IngressReply::Response(HttpResponse::json(
            404,
            serde_json::json!({ "error": "not found" }),
        ))
    }

    async fn invoke(
        &self,
        message: PluginMessageWire,
        cancel: CancellationToken,
    ) -> Result<PluginPayload, String> {
        self.invoke_as(message, VdfsCaller::Model, cancel).await
    }

    async fn invoke_trusted(
        &self,
        message: PluginMessageWire,
        cancel: CancellationToken,
    ) -> Result<PluginPayload, String> {
        self.invoke_as(message, VdfsCaller::Manager, cancel).await
    }
}

impl GatewayIngress {
    async fn invoke_as(
        &self,
        message: PluginMessageWire,
        caller: VdfsCaller,
        _cancel: CancellationToken,
    ) -> Result<PluginPayload, String> {
        let mut message = message;
        if caller == VdfsCaller::Model {
            authorize_model(&mut message)?;
        }
        let path = message
            .metadata
            .get(PLUGIN_PATH_KEY)
            .and_then(Value::as_str)
            .unwrap_or("");
        let trace_id = message
            .metadata
            .get(TRACE_ID.name())
            .and_then(Value::as_str)
            .unwrap_or("-");
        // 动作标识住在 metadata 上（新「地址+动作」信封）——授权分流按它判，
        // 载荷只是契约字段，给载荷判不出读写。
        if self.readonly && !is_readonly_allowed(path, &message.metadata) {
            warn!(trace_id = %trace_id, path = %path, "只读模式下拒绝调用");
            return Err(format!("只读模式下禁止调用: {path}"));
        }

        debug!(trace_id = %trace_id, path = %path, "网关路由");
        if let Some(result) = symbio_http::dispatch_agent_invoke(message.clone(), caller).await {
            let result = result.map_err(|error| {
                error!(trace_id = %trace_id, path = %path, error = %error, "运行时分发失败");
                error
            })?;
            return filter_model_payload(result, caller, &message.metadata);
        }
        // 没有 RuntimeHost 分发器时（独立 ingress 单测）仍走构造期注入的插件树。
        let context = build_ctx(&message, caller);
        let payload = self
            .parent
            .clone()
            .route(path.to_string(), context)
            .await
            .map_err(|error| {
                error!(trace_id = %trace_id, path = %path, error = %error, "网关路由失败");
                error.to_string()
            })?;
        filter_model_payload(payload, caller, &message.metadata)
    }

    async fn subscribe(&self, request: &HttpRequest) -> Result<PluginChannel, String> {
        let caller = if request.trusted_transport {
            VdfsCaller::Manager
        } else {
            VdfsCaller::Model
        };
        let context = Arc::new(PluginSimpleRequest::new(None, None));
        context.set(VDFS_CALLER, caller);
        match self
            .parent
            .clone()
            .route(ROUTE_EVENT_BUS_SUBSCRIBE.to_string(), context)
            .await
        {
            Ok(PluginPayload::Agent(channel)) => {
                if caller == VdfsCaller::Model {
                    // SSE 没有信封，订阅地址随查询串走：`?agent_adr=<地址>`。
                    // 没有地址就没有投递口径，拒绝——不回落到任何"默认域"。
                    let addr = query_param(&request.path, "agent_adr").ok_or_else(|| {
                        "实时订阅必须声明地址：GET /api/v1/events?agent_adr=<地址>".to_string()
                    })?;
                    Ok(filter_model_channel(
                        channel,
                        model_scope(&serde_json::json!({ "agent_adr": addr }))?,
                    ))
                } else {
                    Ok(channel)
                }
            }
            Ok(_) => Err("event_bus/subscribe 返回了非智能体载荷".to_string()),
            Err(error) => Err(error.to_string()),
        }
    }

    async fn handle_invoke(&self, request: HttpRequest, cancel: CancellationToken) -> HttpResponse {
        if !request.is_json() {
            return HttpResponse::json(
                415,
                serde_json::json!({ "error": "Content-Type must be application/json" }),
            );
        }
        let ticket = match reserve_idempotency(&request, &self.idempotency) {
            Ok(ticket) => ticket,
            Err(response) => return response,
        };

        let message: PluginMessageWire = match serde_json::from_slice(&request.body) {
            Ok(message) => message,
            Err(error) => {
                if let Some(ticket) = &ticket {
                    ticket.release();
                }
                return HttpResponse::json(
                    400,
                    serde_json::json!({ "error": format!("invalid request: {error}") }),
                );
            }
        };

        let payload = match if request.trusted_transport {
            self.invoke_trusted(message, cancel).await
        } else {
            self.invoke(message, cancel).await
        } {
            Ok(payload) => payload,
            Err(error) => {
                if let Some(ticket) = &ticket {
                    ticket.release();
                }
                return HttpResponse::json(400, serde_json::json!({ "error": error }));
            }
        };
        match payload_response(payload).await {
            Ok(response) => response,
            Err(error) => {
                if let Some(ticket) = &ticket {
                    ticket.release();
                }
                error.into_response()
            }
        }
    }
}

fn filter_model_payload(
    payload: PluginPayload,
    caller: VdfsCaller,
    metadata: &Value,
) -> Result<PluginPayload, String> {
    match (caller, payload) {
        (VdfsCaller::Model, PluginPayload::Agent(channel)) => Ok(PluginPayload::Agent(
            filter_model_channel(channel, model_scope(metadata)?),
        )),
        (_, payload) => Ok(payload),
    }
}

fn model_scope(metadata: &Value) -> Result<ModelRealtimeScope, String> {
    let mut message = PluginMessageWire {
        metadata: metadata.clone(),
        payload: serde_json::json!({}),
    };
    message.metadata[PLUGIN_PATH_KEY] = Value::String(ROUTE_EVENT_BUS_SUBSCRIBE.to_string());
    authorize_model(&mut message)
}

/// 查询串参数（只做 `%XX` / `+` 解码——地址里可能带 `://` 与 `/`）。
///
/// SSE 的 `GET /api/v1/events` 没有信封，订阅地址只能随查询串走。
fn query_param(path: &str, key: &str) -> Option<String> {
    let (_, query) = path.split_once('?')?;
    query.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        (name == key).then(|| percent_decode(value))
    })
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 3 <= bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&value[index + 1..index + 3], 16) {
                decoded.push(byte);
                index += 3;
                continue;
            }
        }
        decoded.push(if bytes[index] == b'+' {
            b' '
        } else {
            bytes[index]
        });
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn authorize_model(message: &mut PluginMessageWire) -> Result<ModelRealtimeScope, String> {
    // Gateway 单测不链接 VDFS provider；根名取方案前缀形态，与生产声明同形。
    #[cfg(test)]
    {
        authorize_model_message_at(message, Some(symbio_plugin_api::VAP_SCHEME))
    }
    #[cfg(not(test))]
    {
        authorize_model_message(message)
    }
}

fn filter_model_channel(upstream: PluginChannel, scope: ModelRealtimeScope) -> PluginChannel {
    // 总线是进程级广播，外部 Model 必须在出口按智能体域过滤。
    let (downstream, output_rx) = PluginChannel::pair(4096);
    let downstream_tx = downstream.tx.clone();
    let downstream_cancel = downstream.cancel_token.clone();
    let mut upstream_rx = upstream.rx;
    let upstream_tx = upstream.tx;
    let upstream_cancel = upstream.cancel_token.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = downstream_cancel.cancelled() => {
                    upstream_cancel.cancel();
                    break;
                }
                _ = upstream_cancel.cancelled() => {
                    downstream_cancel.cancel();
                    break;
                }
                frame = upstream_rx.recv() => {
                    match frame {
                        Some(frame) if scope.allows_frame(&frame) => {
                            if downstream_tx.send(frame).await.is_err() {
                                upstream_cancel.cancel();
                                break;
                            }
                        }
                        Some(_) => {}
                        None => {
                            downstream_cancel.cancel();
                            break;
                        }
                    }
                }
            }
        }
    });
    PluginChannel {
        tx: upstream_tx,
        rx: output_rx.rx,
        cancel_token: downstream.cancel_token,
    }
}

/// 由线路消息构造与桌面调用一致的上下文，并覆盖客户端伪造的 caller。
fn build_ctx(message: &PluginMessageWire, caller: VdfsCaller) -> Arc<dyn PluginInvokeRequest> {
    let context = Arc::new(PluginSimpleRequest::from_parts(
        message.payload.clone(),
        message.metadata.as_object(),
    ));
    // 入站身份：客户端报**智能体地址**（`metadata.agent_adr`），宿主按它展开智能体作用域。
    symbio_providers::adopt_inbound_agent(context.as_ref());
    context.set(VDFS_CALLER, caller);
    context
}

#[cfg(test)]
#[path = "server.test.rs"]
mod tests;
