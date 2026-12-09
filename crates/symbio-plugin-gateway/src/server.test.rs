//! Gateway 入站策略测试；共享线路机制住在 `symbio-http` 的测试中。

use super::*;

use serde_json::json;
// 单测部署的根声明：只读白名单按「route 是不是地址」判，判据读的就是它
// （生产由装配在启动前经 `AddrRootDecl` 静态声明）。
// 根声明用协议常量，不写字面量（方案根归平台 kernel，见 S-010）
symbio_plugin_api::inventory::submit! { symbio_plugin_api::AddrRootDecl(symbio_plugin_api::VAP_SCHEME) }
use std::collections::HashMap;
use std::time::Duration;
use symbio_plugin_api::{
    ActionRequest, PluginError, PluginFrame, PluginInvokeResponse, PluginMeta,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;

#[test]
fn build_ctx_marks_untrusted_gateway_calls_as_model_and_overwrites_forged_metadata() {
    let mut message = PluginMessageWire {
        metadata: json!({}),
        payload: json!({}),
    };
    for caller in ["model", "manager"] {
        message.metadata[VDFS_CALLER.name()] = Value::String(caller.into());
        let context = build_ctx(&message, VdfsCaller::Model);
        assert_eq!(context.get(VDFS_CALLER), Some(VdfsCaller::Model));
    }
}

struct NopRouter;

#[async_trait]
impl Plugin for NopRouter {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("nop-router", "nop")
    }

    async fn route(
        self: Arc<Self>,
        _path: String,
        _context: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Err(PluginError::NotFound("nop".to_string()))
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _context: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Ok(PluginPayload::new(&Vec::<Value>::new()))
    }
}

#[tokio::test]
async fn gateway_start_refuses_non_loopback_without_token() {
    let config = GatewayConfig {
        inbound_enabled: true,
        inbound_protocol: "http".into(),
        inbound_bind: "0.0.0.0".into(),
        inbound_port: 0,
        inbound_token: String::new(),
        ..Default::default()
    };
    match start(&config, Arc::new(NopRouter)).await {
        Err(error) => assert!(error.contains("必须设置访问令牌")),
        Ok(_) => panic!("non-loopback bind without token must fail"),
    }
}

struct RecordingRouter {
    calls: Mutex<Vec<(String, Option<VdfsCaller>)>>,
}

impl RecordingRouter {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
        })
    }
}

#[async_trait]
impl Plugin for RecordingRouter {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("recording-router", "recording")
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        context: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let caller = context.get(VDFS_CALLER);
        self.calls.lock().await.push((path, caller));
        Ok(PluginPayload::new(&json!({ "ok": true })))
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _context: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Ok(PluginPayload::new(&Vec::<Value>::new()))
    }
}

#[tokio::test]
async fn invoke_enforces_readonly_and_marks_model_caller() {
    let router = RecordingRouter::new();
    let ingress = GatewayIngress::new(router.clone(), true);
    // 动作标识住在 metadata 上：只读白名单按它判读写，载荷判不出。
    let message = |path: &str, action: &str| PluginMessageWire {
        metadata: json!({
            "path": path,
            symbio_plugin_api::PLUGIN_ACTION_KEY: action,
            VDFS_CALLER.name(): "manager",
        }),
        payload: json!({}),
    };

    assert!(ingress
        .invoke(
            message(
                &symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "vdfs/write"),
                symbio_plugin_api::vdfs_write::Request::ACTION_KEY
            ),
            CancellationToken::new()
        )
        .await
        .is_err());
    assert!(router.calls.lock().await.is_empty());
    assert!(ingress
        .invoke(
            message("", symbio_plugin_api::vdfs_list::Request::ACTION_KEY),
            CancellationToken::new()
        )
        .await
        .is_ok());
    let calls = router.calls.lock().await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "", "空 route = 体系根");
    assert_eq!(calls[0].1, Some(VdfsCaller::Model));
    drop(calls);
    assert!(ingress
        .invoke_trusted(
            message(
                &symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent"),
                symbio_plugin_api::vdfs_list::Request::ACTION_KEY
            ),
            CancellationToken::new()
        )
        .await
        .is_ok());
}

#[tokio::test]
async fn model_policy_runs_before_routing_and_manager_keeps_management_access() {
    let router = RecordingRouter::new();
    let ingress = GatewayIngress::new(router.clone(), false);
    for path in ["local/cmd", "agent/stats", "local/cmd"] {
        assert!(ingress
            .invoke(
                PluginMessageWire {
                    metadata: json!({ "path": path }),
                    payload: json!({})
                },
                CancellationToken::new(),
            )
            .await
            .is_err());
    }
    assert!(ingress
        .invoke(
            PluginMessageWire {
                metadata: json!({ "path": "vdfs/read" }),
                payload: json!({ "path": symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "gateway/PLUGIN.yml") }),
            },
            CancellationToken::new(),
        )
        .await
        .is_err());
    assert!(router.calls.lock().await.is_empty());
    ingress
        .invoke_trusted(
            PluginMessageWire {
                metadata: json!({ "path": "local/cmd" }),
                payload: json!({}),
            },
            CancellationToken::new(),
        )
        .await
        .expect("manager route");
    assert_eq!(router.calls.lock().await[0].0, "local/cmd");
}

#[tokio::test]
async fn model_channel_drops_other_scopes_and_keeps_control_frames() {
    let mut subscription = PluginMessageWire {
        metadata: json!({
            "path": "event_bus/subscribe",
            "agent_adr": symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/s1")
        }),
        payload: json!({}),
    };
    let scope =
        authorize_model_message_at(&mut subscription, Some(symbio_plugin_api::VAP_SCHEME)).unwrap();
    let (upstream, producer) = PluginChannel::pair(8);
    let mut downstream = filter_model_channel(upstream, scope);
    producer.tx.send(PluginFrame::data(json!({
        "type": "bus_event", "data": { "kind": "vdfs", "data": { "path": symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/s2/message") } }
    }))).await.unwrap();
    producer.tx.send(PluginFrame::data(json!({
        "type": "bus_event", "data": { "kind": "vdfs", "data": { "path": symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/s1/message") } }
    }))).await.unwrap();
    producer
        .tx
        .send(PluginFrame::data(json!({
            "type": "bus_event", "data": { "kind": "vdfs", "type": "resync" }
        })))
        .await
        .unwrap();
    for expected in [
        symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/s1/message"),
        "resync".to_string(),
    ] {
        let frame = tokio::time::timeout(Duration::from_secs(2), downstream.rx.recv())
            .await
            .expect("frame")
            .expect("open");
        let value = frame.value().unwrap();
        if expected == "resync" {
            assert_eq!(value["data"]["type"], "resync");
        } else {
            assert_eq!(value["data"]["data"]["path"], expected, "frame={value}");
        }
    }
    downstream.cancel_token.cancel();
    assert!(upstream_cancelled(&producer.cancel_token).await);
}

async fn upstream_cancelled(token: &CancellationToken) -> bool {
    tokio::time::timeout(Duration::from_secs(2), token.cancelled())
        .await
        .is_ok()
}

#[tokio::test]
async fn model_channel_closes_when_upstream_closes() {
    let mut subscription = PluginMessageWire {
        metadata: json!({
            "path": "event_bus/subscribe",
            // 订阅必须先声明可见范围：实时面按地址投递，没有范围就没有订阅。
            "agent_adr": symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/s1")
        }),
        payload: json!({}),
    };
    let scope =
        authorize_model_message_at(&mut subscription, Some(symbio_plugin_api::VAP_SCHEME)).unwrap();
    let (upstream, producer) = PluginChannel::pair(1);
    let mut downstream = filter_model_channel(upstream, scope);
    drop(producer);
    assert!(
        tokio::time::timeout(Duration::from_secs(2), downstream.rx.recv())
            .await
            .expect("upstream close should propagate")
            .is_none()
    );
}

#[tokio::test]
async fn trusted_transport_uses_manager_and_overwrites_forged_caller() {
    let router = RecordingRouter::new();
    let ingress = GatewayIngress::new(router.clone(), false);
    let message = PluginMessageWire {
        metadata: json!({
            "path": symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "vdfs/write"),
            VDFS_CALLER.name(): "model",
        }),
        payload: json!({}),
    };

    ingress
        .invoke_trusted(message, CancellationToken::new())
        .await
        .expect("trusted invoke");
    let calls = router.calls.lock().await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, Some(VdfsCaller::Manager));
}

#[tokio::test]
async fn http_invoke_reserves_idempotency_before_dispatch() {
    let router = RecordingRouter::new();
    let ingress = GatewayIngress::new(router.clone(), false);
    let request = |key: &str| HttpRequest {
        method: "POST".into(),
        path: "/api/v1/invoke".into(),
        headers: HashMap::from([
            ("content-type".into(), "application/json".into()),
            ("idempotency-key".into(), key.into()),
        ]),
        body: serde_json::to_vec(&PluginMessageWire {
            metadata: json!({ "path": "vdfs/list" }),
            payload: json!({}),
        })
        .unwrap(),
        trusted_transport: true,
    };

    assert_eq!(
        ingress
            .handle_invoke(request("same"), CancellationToken::new())
            .await
            .status,
        200
    );
    assert_eq!(
        ingress
            .handle_invoke(request("same"), CancellationToken::new())
            .await
            .status,
        409
    );
    assert_eq!(router.calls.lock().await.len(), 1);
    assert_eq!(
        ingress
            .handle_invoke(request("bad key"), CancellationToken::new())
            .await
            .status,
        400
    );
    let mut non_json = request("not-reserved");
    non_json.headers.remove("idempotency-key");
    non_json
        .headers
        .insert("content-type".into(), "text/plain".into());
    assert_eq!(
        ingress
            .handle_invoke(non_json, CancellationToken::new())
            .await
            .status,
        415
    );
}

struct OneFrameRouter;

#[async_trait]
impl Plugin for OneFrameRouter {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("one-frame-router", "one")
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        context: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        if path != ROUTE_EVENT_BUS_SUBSCRIBE {
            return Err(PluginError::NotFound(path));
        }
        if context.get(VDFS_CALLER) != Some(VdfsCaller::Model) {
            return Err(PluginError::InternalError(
                "event_bus caller must be Model".into(),
            ));
        }
        let (peer, mine) = PluginChannel::pair(4);
        mine.tx
            .send(PluginFrame::data(json!({
                "type": "bus_event",
                "data": {"kind": "system", "principal": null, "data": {"event": "connected"}},
            })))
            .await
            .map_err(|error| PluginError::InternalError(error.to_string()))?;
        Ok(PluginPayload::Agent(peer))
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _context: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Ok(PluginPayload::new(&Vec::<Value>::new()))
    }
}

async fn start_gateway(readonly: bool, token: &str) -> (ServerHandle, std::net::SocketAddr) {
    let config = GatewayConfig {
        inbound_enabled: true,
        inbound_protocol: "http".into(),
        inbound_bind: "127.0.0.1".into(),
        inbound_port: 0,
        inbound_token: token.to_string(),
        inbound_readonly: readonly,
        ..Default::default()
    };
    let handle = start(&config, Arc::new(OneFrameRouter))
        .await
        .expect("start gateway")
        .expect("HTTP listener");
    let address = handle.local_addr();
    (handle, address)
}

async fn get_once(address: std::net::SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(address).await.expect("connect gateway");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");
    let mut buffer = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut buffer))
        .await
        .expect("response should finish")
        .expect("read response");
    String::from_utf8_lossy(&buffer).into_owned()
}

#[tokio::test]
async fn health_is_public_even_when_gateway_token_is_configured() {
    let (handle, address) = start_gateway(false, "s3cret").await;
    let response = get_once(
        address,
        "GET /api/v1/health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200 OK"));
    assert!(response.ends_with("{\"ok\":true}"));
    stop(handle).await;
}

#[tokio::test]
async fn empty_token_disables_cors_and_rejects_foreign_origins() {
    let (handle, address) = start_gateway(false, "").await;
    let preflight = get_once(
        address,
        "OPTIONS /api/v1/invoke HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://attacker.example\r\nAccess-Control-Request-Method: POST\r\n\r\n",
    )
    .await;
    assert!(preflight.starts_with("HTTP/1.1 403 Forbidden"));
    assert!(!preflight.contains("Access-Control-Allow-Origin"));
    stop(handle).await;
}

#[tokio::test]
async fn configured_token_enables_cors_preflight_without_bypassing_auth() {
    let (handle, address) = start_gateway(false, "s3cret").await;
    let preflight = get_once(
        address,
        "OPTIONS /api/v1/invoke HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://console.example\r\nAccess-Control-Request-Method: POST\r\n\r\n",
    )
    .await;
    assert!(preflight.starts_with("HTTP/1.1 204 No Content"));
    assert!(preflight.contains("Access-Control-Allow-Origin: *"));
    stop(handle).await;
}

#[tokio::test]
async fn readonly_mode_forbids_sse_and_sse_requires_trusted_transport() {
    let (readonly_handle, readonly_address) = start_gateway(true, "").await;
    let denied = get_once(
        readonly_address,
        "GET /api/v1/events HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    )
    .await;
    assert!(denied.starts_with("HTTP/1.1 403 Forbidden"));
    assert!(denied.contains("只读模式下不开放实时订阅"));
    stop(readonly_handle).await;

    let (handle, address) = start_gateway(false, "").await;
    // 无同源证据 = 非可信传输：实时面按地址投递，SSE 没有地址就拒绝。
    let denied_model = get_once(
        address,
        "GET /api/v1/events HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    )
    .await;
    assert!(denied_model.starts_with("HTTP/1.1 403 Forbidden"));
    assert!(denied_model.contains("实时订阅必须声明地址"));

    // 地址随查询串声明：`?agent_adr=<地址>`。
    let allowed = get_once(
        address,
        "GET /api/v1/events?agent_adr=vap%3A%2F%2Fagent%2Fs1 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    )
    .await;
    assert!(allowed.starts_with("HTTP/1.1 200 OK"));
    assert!(allowed.contains(r#""event":"connected""#));
    stop(handle).await;
}
