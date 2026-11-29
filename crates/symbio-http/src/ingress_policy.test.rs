//! 共享入站策略测试：白名单与幂等键表是本模块自己的不变量。

use super::*;

use serde_json::json;

#[test]
fn readonly_allowlist() {
    let none = json!({});
    let at = |rel: &str| json!({ "path": format!("@vfs/{rel}") });

    assert!(is_readonly_allowed("vdfs/list", &none));
    assert!(is_readonly_allowed("vdfs/root", &none));
    assert!(is_readonly_allowed("vdfs/read", &at("session/abc")));
    assert!(is_readonly_allowed("vdfs/search", &at("model")));

    assert!(!is_readonly_allowed("home/get_homedir", &none));
    assert!(!is_readonly_allowed("home/get_workspace", &none));
    assert!(!is_readonly_allowed("vdfs/write", &none));
    assert!(!is_readonly_allowed("vdfs/delete", &none));
    assert!(!is_readonly_allowed("vdfs/action", &none));
    assert!(!is_readonly_allowed("session/stats", &none));
    assert!(!is_readonly_allowed("bogus/path", &none));

    assert!(!is_readonly_allowed("vdfs/read", &at("gateway/PLUGIN.yml")));
    assert!(!is_readonly_allowed("vdfs/read", &at("web/PLUGIN.yml")));
    assert!(is_readonly_allowed("vdfs/stat", &at("web/PLUGIN.yml")));
    assert!(is_readonly_allowed("vdfs/read", &at("web")));
}

#[test]
fn readonly_rejects_normalized_config_aliases() {
    let read =
        |addr: &str| is_readonly_allowed("vdfs/read", &json!({ "path": format!("@vfs/{addr}") }));
    for addr in [
        "gateway/PLUGIN.yml/.",
        "gateway//PLUGIN.yml",
        r"gateway\PLUGIN.yml",
        "gateway/nested/../PLUGIN.yml",
        "gateway/nested/ .. /PLUGIN.yml",
        " gateway / PLUGIN.yml ",
        "PLUGIN.yml",
        " plugin_manager / gateway ",
        "plugin_manager/gateway",
        r"plugin_manager\gateway",
        "plugin_manager/appearance",
        "plugin_manager/gateway/anything",
    ] {
        assert!(!read(addr), "配置地址必须拒绝：{addr}");
    }
    assert!(read("gateway/PLUGIN.yml.backup"));
    assert!(read("plugin_managerish/gateway"));
    #[cfg(windows)]
    {
        for addr in [
            "gateway/PLUGIN.yml::$DATA",
            "gateway/PLUGIN.yml:secret",
            r"C:\gateway\PLUGIN.yml::$DATA",
            "gateway/PLUGIN.yml.backup:secret",
            "gateway/PLUGIN.yml.",
            "gateway/PLUGIN.yml...",
            "plugin_manager./gateway",
            r"C:\gateway\PLUGIN.yml.",
        ] {
            assert!(!read(addr), "Windows 流别名必须拒绝：{addr}");
        }
        assert!(
            is_readonly_allowed("vdfs/read", &json!({ "path": "C:/docs/readme.txt" })),
            "标准盘符不是备用数据流"
        );
        assert!(!is_readonly_allowed(
            "vdfs/read",
            &json!({ "path": "C:readme.txt" })
        ));
    }
}

#[test]
fn idempotency_rejects_duplicates_until_released() {
    let table = Idempotency::new();
    let ticket = table.reserve("k-1").expect("first reservation");
    assert!(table.reserve("k-1").is_none());
    assert!(table.reserve("k-2").is_some());
    ticket.release();
    assert!(table.reserve("k-1").is_some());
}

#[test]
fn idempotency_forgets_entries_past_ttl() {
    let table = Idempotency::new();
    let stored = Instant::now();
    table
        .seen
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert("stale".to_string(), stored);
    assert!(table
        .reserve_at("stale", stored + IDEMPOTENCY_TTL + Duration::from_secs(1))
        .is_some());
}

#[test]
fn idempotency_evicts_oldest_when_full() {
    let table = Idempotency::new();
    let base = Instant::now();
    {
        let mut seen = table.seen.lock().unwrap_or_else(|error| error.into_inner());
        for index in 0..IDEMPOTENCY_CAPACITY - 1 {
            seen.insert(format!("old-{index}"), base + Duration::from_secs(10));
        }
        seen.insert("oldest".to_string(), base);
    }
    assert!(table
        .reserve_at("fresh", base + Duration::from_secs(500))
        .is_some());
    let seen = table.seen.lock().unwrap_or_else(|error| error.into_inner());
    assert_eq!(seen.len(), IDEMPOTENCY_CAPACITY);
    assert!(!seen.contains_key("oldest"));
}

#[test]
fn idempotency_key_shape_is_bounded() {
    assert!(valid_idempotency_key(
        "550e8400-e29b-41d4-a716-446655440000"
    ));
    assert!(!valid_idempotency_key(""));
    assert!(!valid_idempotency_key("has space"));
    assert!(!valid_idempotency_key("line\nbreak"));
    assert!(!valid_idempotency_key(
        &"a".repeat(MAX_IDEMPOTENCY_KEY_BYTES + 1)
    ));
}

fn model_message(path: &str, payload: Value) -> PluginMessageWire {
    PluginMessageWire {
        metadata: json!({ "path": path }),
        payload,
    }
}

fn authorize(path: &str, payload: Value) -> Result<PluginMessageWire, String> {
    let mut message = model_message(path, payload);
    authorize_model_message_at(&mut message, Some("@vfs"))?;
    Ok(message)
}

#[test]
fn model_allows_public_chat_routes() {
    for path in [
        "vdfs/list",
        "vdfs/tree",
        "vdfs/stat",
        "vdfs/read",
        "vdfs/search",
        "vdfs/watch",
        "vdfs/unwatch",
    ] {
        assert!(
            authorize(path, json!({ "path": "@vfs/session" })).is_ok(),
            "{path}"
        );
    }
    assert!(authorize("vdfs/root", json!({})).is_ok());
    assert!(authorize("event_bus/subscribe", json!({})).is_ok());
    assert!(authorize(
        "vdfs/write",
        json!({ "path": "@vfs/session/s1/inbox", "text": "hello" })
    )
    .is_ok());
}

#[test]
fn model_denies_internal_and_management_routes() {
    for path in [
        "session/stats",
        "session/worker/ready",
        "hook/list",
        "telegram/status",
        "home/get_homedir",
        "sandbox/grants",
        "plugin_manager/list",
        "local/cmd",
        "gateway/status",
        "vdfs/action",
        "vdfs/delete",
        "vdfs/mkdir",
        "vdfs/edit",
    ] {
        assert!(authorize(path, json!({})).is_err(), "{path}");
    }
}

#[test]
fn model_rejects_scope_and_alias_escapes() {
    for addr in [
        "gateway/PLUGIN.yml",
        "@vfs/gateway/PLUGIN.yml",
        "@vfs/sessionish/s1",
        "@vfs/session/../gateway/PLUGIN.yml",
        r"@vfs\session\..\gateway\PLUGIN.yml",
        "/@vfs/session/s1",
        "C:/@vfs/session/s1",
        "@vfs/session/s1/inbox/../other",
        "@vfs/session/PLUGIN.yml",
    ] {
        assert!(
            authorize("vdfs/read", json!({ "path": addr })).is_err(),
            "地址必须拒绝：{addr}"
        );
    }
    #[cfg(windows)]
    for addr in [
        "@vfs/session/s1/inbox.",
        "@vfs/session/s1/inbox ",
        "@vfs/session/s1/inbox::$DATA",
    ] {
        assert!(
            authorize("vdfs/read", json!({ "path": addr })).is_err(),
            "Windows 地址必须拒绝：{addr:?}"
        );
    }
}

#[test]
fn model_normalizes_allowed_addresses_and_strips_metadata() {
    let mut message = model_message("vdfs/read", json!({ "path": " @vfs/session//s1/message" }));
    message.metadata["trace_id"] = json!("trace-1");
    message.metadata["session_id"] = json!("s1");
    message.metadata["source_principal"] = json!("agent:spoofed");
    message.metadata["workdir"] = json!("/etc");
    message.metadata["approval_grants"] = json!(["*"]);
    message.metadata["unknown"] = json!("drop");
    authorize_model_message_at(&mut message, Some("@vfs")).expect("allowed");
    assert_eq!(message.payload["path"], "@vfs/session/s1/message");
    assert_eq!(
        message.metadata,
        json!({
            "path": "vdfs/read",
            "trace_id": "trace-1",
            "source_principal": "person/gateway",
            "session_id": "s1"
        })
    );
}

#[test]
fn model_checks_session_and_pagination_confinement() {
    let mut mismatched = model_message("vdfs/read", json!({ "path": "@vfs/session/s1" }));
    mismatched.metadata["session_id"] = json!("s2");
    assert!(authorize_model_message_at(&mut mismatched, Some("@vfs")).is_err());

    let mut paged = model_message(
        "vdfs/list",
        json!({ "path": "@vfs/session/s1", "before": "@vfs/session/s1/old" }),
    );
    paged.metadata["session_id"] = json!("s1");
    assert!(authorize_model_message_at(&mut paged, Some("@vfs")).is_ok());
    assert!(authorize(
        "vdfs/list",
        json!({ "path": "@vfs/session", "before": "@vfs/gateway/PLUGIN.yml" })
    )
    .is_err());
}

#[test]
fn model_inbox_write_is_text_only_and_exact() {
    for payload in [
        json!({ "path": "@vfs/session/s1/inbox", "b64": "aGVsbG8=" }),
        json!({ "path": "@vfs/session/s1/inbox", "text": "x", "b64": "eA==" }),
        json!({ "path": "@vfs/session/s1/message", "text": "x" }),
        json!({ "path": "@vfs/session/s1/inbox/extra", "text": "x" }),
        json!({ "path": "@vfs/session/s1/inbox", "text": 4 }),
    ] {
        assert!(authorize("vdfs/write", payload).is_err());
    }
}

#[test]
fn model_realtime_scope_filters_paths_and_control_frames() {
    let mut message = model_message("event_bus/subscribe", json!({ "session_id": "s1" }));
    message.metadata["session_id"] = json!("s1");
    let scope = authorize_model_message_at(&mut message, Some("@vfs")).expect("scope");
    let vdfs = |path: &str| {
        PluginFrame::data(json!({
            "type": "bus_event",
            "data": { "kind": "vdfs", "data": { "path": path } }
        }))
    };
    assert!(scope.allows_frame(&vdfs("@vfs/session/s1/message")));
    assert!(scope.allows_frame(&vdfs("@vfs/session/s1/message/round:r1")));
    assert!(scope.allows_frame(&vdfs("@vfs/session/s1/message/opening:u1")));
    assert!(scope.allows_frame(&vdfs("@vfs/session/s1/message/report:1")));
    assert!(!scope.allows_frame(&vdfs("@vfs/session/s2/message")));
    assert!(!scope.allows_frame(&vdfs("@vfs/gateway/PLUGIN.yml")));
    assert!(!scope.allows_frame(&PluginFrame::data(json!({
        "type": "bus_event",
        "data": { "kind": "vdfs", "data": { "path": "@vfs/session/s1/../s2" } }
    }))));
    assert!(scope.allows_frame(&PluginFrame::data(json!({
        "type": "bus_event",
        "data": { "kind": "vdfs", "type": "resync" }
    }))));
    assert!(scope.allows_frame(&PluginFrame::data(json!({
        "type": "bus_event",
        "data": { "kind": "system", "data": { "event": "connected" } }
    }))));
    assert!(!scope.allows_frame(&PluginFrame::Error("secret".into(), None)));
}

fn request_with_key(key: Option<&str>) -> HttpRequest {
    let mut headers = HashMap::new();
    if let Some(key) = key {
        headers.insert("idempotency-key".to_string(), key.to_string());
    }
    HttpRequest {
        method: "POST".to_string(),
        path: "/api/v1/invoke".to_string(),
        headers,
        body: Vec::new(),
        trusted_transport: false,
    }
}

#[test]
fn reserve_idempotency_maps_invalid_and_duplicate_keys_to_http_errors() {
    let table = Idempotency::new();
    assert!(reserve_idempotency(&request_with_key(None), &table)
        .expect("absent key")
        .is_none());
    assert_eq!(
        reserve_idempotency(&request_with_key(Some("bad key")), &table)
            .expect_err("invalid key")
            .status,
        400
    );

    let ticket = reserve_idempotency(&request_with_key(Some("same")), &table)
        .expect("first key")
        .expect("reserved");
    assert_eq!(
        reserve_idempotency(&request_with_key(Some("same")), &table)
            .expect_err("duplicate key")
            .status,
        409
    );
    ticket.release();
    assert!(reserve_idempotency(&request_with_key(Some("same")), &table)
        .expect("released key")
        .is_some());
}
