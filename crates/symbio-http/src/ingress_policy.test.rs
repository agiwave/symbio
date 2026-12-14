//! 共享入站策略测试：白名单与幂等键表是本模块自己的不变量。

use super::*;

use serde_json::json;

// 单测部署的根声明：`is_address_route` 判的就是它（生产由 vdfs 插件静态声明）。
symbio_plugin_api::inventory::submit! { symbio_plugin_api::AddrRootDecl("@vfs") }

/// 测试数据：路径根形态（`@vfs`，未链接 VDFS 的单测部署）下的智能体地址声明。
/// 生产部署的根是方案形态（`VAP_ADDR_ROOT = VAP_SCHEME`），声明值与 route 地址
/// 同形态，比对逻辑同一条。
fn declared_agent(name: &str) -> String {
    join_addr("@vfs", &format!("agent/{name}"))
}

#[test]
fn readonly_allowlist() {
    let act = |action: &str| json!({ "action": action });
    let read = act("vdfs.read");

    // 读只有一个动作：空地址上的读就是体系根自述。
    assert!(is_readonly_allowed("", &read));
    // 合并前的两个读动作已从线上退场，残留标识不是一条可放行的路。
    assert!(!is_readonly_allowed("", &act("vdfs.list")));
    assert!(!is_readonly_allowed("", &act("vdfs.stat")));
    assert!(is_readonly_allowed(&join_addr("@vfs", "agent/abc"), &read));
    assert!(!is_readonly_allowed("home/get_homedir", &read));
    assert!(!is_readonly_allowed("home/get_workspace", &read));
    assert!(!is_readonly_allowed("", &act("vdfs.write")));
    assert!(!is_readonly_allowed("", &act("vdfs.delete")));
    assert!(!is_readonly_allowed("", &act("vdfs.delete")));
    assert!(!is_readonly_allowed("agent/stats", &read));
    assert!(!is_readonly_allowed("bogus/path", &read));

    assert!(!is_readonly_allowed(
        &join_addr("@vfs", "gateway/PLUGIN.yml"),
        &read
    ));
    assert!(!is_readonly_allowed(
        &join_addr("@vfs", "web/PLUGIN.yml"),
        &read
    ));
    // 配置文档一律拒：以前 `vdfs.stat` 能只取自述、不取正文，所以有例外；合读后
    // 自述与正文是同一个动作的两面，没有「只给自述」的读，例外随之消失。
    assert!(!is_readonly_allowed(
        &join_addr("@vfs", "web/PLUGIN.yml"),
        &read
    ));
    assert!(!is_readonly_allowed(
        &join_addr("@vfs", "web/PLUGIN.yml"),
        &act("vdfs.stat")
    ));
    assert!(is_readonly_allowed(&join_addr("@vfs", "web"), &read));
}

#[test]
fn readonly_rejects_normalized_config_aliases() {
    let read = |addr: &str| {
        is_readonly_allowed(&join_addr("@vfs", addr), &json!({ "action": "vdfs.read" }))
    };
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
            is_readonly_allowed(
                &join_addr("@vfs", "C:/docs/readme.txt"),
                &json!({ "action": "vdfs.read" })
            ),
            "标准盘符不是备用数据流"
        );
        assert!(!is_readonly_allowed(
            &join_addr("@vfs", "C:readme.txt"),
            &json!({ "action": "vdfs.read" })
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

fn model_message(path: &str, action: &str, payload: Value) -> PluginMessageWire {
    PluginMessageWire {
        metadata: json!({ "path": path, "action": action }),
        payload,
    }
}

fn authorize(path: &str, action: &str, payload: Value) -> Result<PluginMessageWire, String> {
    let mut message = model_message(path, action, payload);
    // 外部 Model 调用**必须**声明智能体地址：收窄后的策略没有「挂载点全域」这个默认域。
    message.metadata[AGENT_ADR_FIELD] = json!(declared_agent("s1"));
    authorize_model_message_at(&mut message, Some("@vfs"))?;
    Ok(message)
}

#[test]
fn model_allows_public_chat_routes() {
    assert!(authorize("@vfs/agent/s1", vdfs_read::ACTION_KEY, json!({})).is_ok());
    // 合并前的两个读动作已不是可调用的路（白名单只认一个读标识）。
    for action in ["vdfs.list", "vdfs.stat"] {
        assert!(
            authorize("@vfs/agent/s1", action, json!({})).is_err(),
            "{action}"
        );
    }
    // 空地址上的读 = 体系根自述，没有域可校验。
    assert!(authorize("", vdfs_read::ACTION_KEY, json!({})).is_ok());
    assert!(authorize("", "vdfs.list", json!({})).is_err());
    assert!(authorize("event_bus/subscribe", "", json!({})).is_ok());
    // 外部 Model 的唯一写面是投递：地址在自己声明的域内。
    assert!(authorize("@vfs/agent/s1", "message.post", json!({ "text": "hello" })).is_ok());
    // 收件箱 `vdfs.write` 已关闭（DE-063 §5）：它不再是一条投递路径。
    assert!(authorize(
        "@vfs/agent/s1/inbox",
        "vdfs.write",
        json!({ "content": { "text": "hello" } })
    )
    .is_err());
}

#[test]
fn model_denies_internal_and_management_routes() {
    for path in [
        "agent/stats",
        "agent/worker/ready",
        "telegram/status",
        "home/get_homedir",
        "sandbox/grants",
        "plugin_manager/list",
        "local/cmd",
    ] {
        assert!(authorize(path, "", json!({})).is_err(), "{path}");
    }
    for action in ["vdfs.delete", "vdfs.write"] {
        assert!(
            authorize("@vfs/agent", action, json!({})).is_err(),
            "{action}"
        );
    }
}

#[test]
fn model_rejects_scope_and_alias_escapes() {
    for addr in [
        "gateway/PLUGIN.yml",
        "@vfs/gateway/PLUGIN.yml",
        "@vfs/agentish/s1",
        "@vfs/agent/../gateway/PLUGIN.yml",
        r"@vfs\agent\..\gateway\PLUGIN.yml",
        "/@vfs/agent/s1",
        "C:/@vfs/agent/s1",
        "@vfs/agent/s1/inbox/../other",
        "@vfs/agent/PLUGIN.yml",
    ] {
        assert!(
            authorize(&join_addr("@vfs", addr), "vdfs.read", json!({})).is_err(),
            "地址必须拒绝：{addr}"
        );
    }
    #[cfg(windows)]
    for addr in [
        "@vfs/agent/s1/inbox.",
        "@vfs/agent/s1/inbox ",
        "@vfs/agent/s1/inbox::$DATA",
    ] {
        assert!(
            authorize(&join_addr("@vfs", addr), "vdfs.read", json!({})).is_err(),
            "Windows 地址必须拒绝：{addr:?}"
        );
    }
}

#[test]
fn model_normalizes_allowed_addresses_and_strips_metadata() {
    let mut message = model_message("@vfs/agent//s1/message", "vdfs.read", json!({}));
    message.metadata["trace_id"] = json!("trace-1");
    message.metadata["agent_adr"] = json!(declared_agent("s1"));
    message.metadata["source_principal"] = json!("agent:spoofed");
    message.metadata["workdir"] = json!("/etc");
    message.metadata["approval_grants"] = json!(["*"]);
    message.metadata["unknown"] = json!("drop");
    authorize_model_message_at(&mut message, Some("@vfs")).expect("allowed");
    assert_eq!(
        message.metadata,
        json!({
            "path": "@vfs/agent/s1/message",
            "action": "vdfs.read",
            "trace_id": "trace-1",
            "source_principal": "person/gateway",
            "agent_adr": declared_agent("s1")
        })
    );
}

#[test]
fn model_checks_agent_and_pagination_confinement() {
    let mut mismatched = model_message("@vfs/agent/s1", "vdfs.read", json!({}));
    mismatched.metadata["agent_adr"] = json!(declared_agent("s2"));
    assert!(authorize_model_message_at(&mut mismatched, Some("@vfs")).is_err());

    // 分页游标（`before`）是 `children` 面的窗口参数，仍随读动作一起校验。
    let mut paged = model_message(
        "@vfs/agent/s1",
        vdfs_read::ACTION_KEY,
        json!({ "before": "@vfs/agent/s1/old" }),
    );
    paged.metadata["agent_adr"] = json!(declared_agent("s1"));
    assert!(authorize_model_message_at(&mut paged, Some("@vfs")).is_ok());
    assert!(authorize(
        "@vfs/agent",
        vdfs_read::ACTION_KEY,
        json!({ "before": "@vfs/gateway/PLUGIN.yml" })
    )
    .is_err());
}

/// 写面只剩投递：`vdfs.write` 一律拒绝（收件箱写口已关闭），`message.post` 只许
/// 打到自己声明的域内——域外地址与别名逃逸照旧拒。
#[test]
fn model_write_face_is_post_only() {
    for (addr, action, payload) in [
        (
            "@vfs/agent/s1/inbox",
            "vdfs.write",
            json!({ "content": { "text": "x" } }),
        ),
        (
            "@vfs/agent/s1",
            "vdfs.write",
            json!({ "content": { "text": "x" } }),
        ),
        (
            "@vfs/agent/s1/message",
            "vdfs.write",
            json!({ "content": { "text": "x" } }),
        ),
        // 投递只能落在自己的域里：别的智能体、域外挂载点都拒。
        ("@vfs/agent/s2", "message.post", json!({ "text": "x" })),
        ("@vfs/gateway", "message.post", json!({ "text": "x" })),
        (
            "@vfs/agent/s1/inbox/../other",
            "message.post",
            json!({ "text": "x" }),
        ),
    ] {
        assert!(
            authorize(addr, action, payload).is_err(),
            "{addr} 必须拒绝（{action}）"
        );
    }
}

#[test]
fn model_realtime_scope_filters_paths_and_control_frames() {
    let mut message = model_message("event_bus/subscribe", "", json!({}));
    message.metadata["agent_adr"] = json!(declared_agent("s1"));
    let scope = authorize_model_message_at(&mut message, Some("@vfs")).expect("scope");
    let vdfs = |path: &str| {
        PluginFrame::data(json!({
            "type": "bus_event",
            "data": { "kind": "vdfs", "data": { "path": path } }
        }))
    };
    assert!(scope.allows_frame(&vdfs("@vfs/agent/s1/message")));
    assert!(scope.allows_frame(&vdfs("@vfs/agent/s1/message/round:r1")));
    assert!(scope.allows_frame(&vdfs("@vfs/agent/s1/message/opening:u1")));
    assert!(scope.allows_frame(&vdfs("@vfs/agent/s1/message/report:1")));
    assert!(!scope.allows_frame(&vdfs("@vfs/agent/s2/message")));
    assert!(!scope.allows_frame(&vdfs("@vfs/gateway/PLUGIN.yml")));
    assert!(!scope.allows_frame(&PluginFrame::data(json!({
        "type": "bus_event",
        "data": { "kind": "vdfs", "data": { "path": "@vfs/agent/s1/../s2" } }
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

#[test]
fn realtime_subscription_requires_a_declared_address() {
    let mut message = model_message("event_bus/subscribe", "", json!({}));
    assert!(
        authorize_model_message_at(&mut message, Some("@vfs")).is_err(),
        "没有地址声明就没有投递口径"
    );
}

#[test]
fn realtime_scope_must_lie_within_the_declared_range() {
    let subscribe = |scope: Value| {
        let mut message = model_message("event_bus/subscribe", "", json!({}));
        message.metadata[AGENT_ADR_FIELD] = json!(declared_agent("s1"));
        message.metadata["scope"] = scope;
        authorize_model_message_at(&mut message, Some("@vfs"))
    };

    // 越界：兄弟智能体、智能体列表根都在「自己那棵子树」之外。
    assert!(subscribe(json!(declared_agent("s2"))).is_err());
    assert!(subscribe(json!(join_addr("@vfs", "agent"))).is_err());

    // 范围内：精确到子树，投递口径就是它。
    let scope = subscribe(json!(format!("{}/message", declared_agent("s1")))).expect("scope");
    let vdfs = |path: &str| {
        PluginFrame::data(json!({
            "type": "bus_event",
            "data": { "kind": "vdfs", "data": { "path": path } }
        }))
    };
    assert!(scope.allows_frame(&vdfs(&format!("{}/message/r1", declared_agent("s1")))));
    assert!(!scope.allows_frame(&vdfs(&format!("{}/inbox", declared_agent("s1")))));
    assert!(!scope.allows_frame(&vdfs(&format!("{}/message", declared_agent("s2")))));
}
