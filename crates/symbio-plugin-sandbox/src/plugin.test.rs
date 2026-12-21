//! `plugin.rs` 的单元测试 —— 收集期发布句柄 + 内置档只读（ / 裁决 B）。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;
use crate::PLUGIN_ID_SANDBOX;
use symbio_plugin_api::collectors::ApprovalGrants;
use symbio_plugin_api::{
    action_call, payload_as, IntoPayload, PluginInvokeRequest, PluginInvokeResponse, PluginPayload,
    PluginSimpleRequest, SymbioKey, PLUGIN_PAYLOAD_KEY, TOOL_CALL_ID,
};

fn ctx() -> Arc<dyn PluginInvokeRequest> {
    Arc::new(PluginSimpleRequest::new(None, None))
}

fn management_ctx() -> Arc<dyn PluginInvokeRequest> {
    let host = ctx();
    host.set(VDFS_CALLER, VdfsCaller::Manager);
    host
}

fn model_ctx() -> Arc<dyn PluginInvokeRequest> {
    let host = ctx();
    host.set(VDFS_CALLER, VdfsCaller::Model);
    host.set(TOOL_CALL_ID, "model-call-1".to_string());
    host
}

/// 以「URI + 请求体」发起一次控制调用。
///
/// `grant` / `grants` / `revoke` 是按 URI 寻址的控制动词：调用信封只有路径与请求体，
/// **不带动作标识**，体落通用体桶（`PLUGIN_PAYLOAD_KEY`），与线上一致。
fn control_ctx<T: serde::Serialize>(body: T) -> Arc<dyn PluginInvokeRequest> {
    let host = ctx();
    host.set(VDFS_CALLER, VdfsCaller::Manager);
    host.set_raw(
        PLUGIN_PAYLOAD_KEY,
        Arc::new(serde_json::to_value(body).unwrap()),
    );
    host
}

/// 以「动作标识 + 契约载荷」发起一次控制动作调用（adr/action 形态）：动作标识进
/// `PLUGIN_ACTION_KEY`（`payload_key()` 据此查动作表），body 落通用体桶——生产上
/// body 也可落在当前动作桶（`from_parts` 的规则），`payload()` 两个桶都认。
fn action_ctx<T: serde::Serialize>(action: &str, body: T) -> Arc<dyn PluginInvokeRequest> {
    let host = control_ctx(body);
    host.set_raw(
        symbio_platform::kernel::plugin::PLUGIN_ACTION_KEY,
        Arc::new(action.to_string()),
    );
    host
}

#[test]
fn profile_adr_is_owner_produced_and_only_owner_parses_it() {
    assert_eq!(
        sandbox_adr("strict"),
        symbio_platform::vap_addr!("sandbox/strict")
    );
    assert_eq!(
        profile_id_of(symbio_platform::vap_addr!("sandbox/strict")),
        Some("strict".to_string())
    );
    assert_eq!(profile_id_of("strict"), None);
    assert_eq!(
        profile_id_of(symbio_platform::vap_addr!("model/strict")),
        None
    );
    assert_eq!(
        profile_id_of(symbio_platform::vap_addr!("sandbox/strict/extra")),
        None
    );
}

/// 以「地址 + Action」发起一次 vdfs 子调用（与生产侧 `action_call` 助手同通道）。
async fn vdfs(
    plugin: Arc<SandboxPlugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    path: &str,
    payload: impl IntoPayload,
) -> PluginInvokeResponse<PluginPayload> {
    let plugin: Arc<dyn Plugin> = plugin;
    action_call(&plugin, path, payload, ctx).await
}

fn test_plugin() -> Arc<SandboxPlugin> {
    let dir = std::env::temp_dir().join(format!(
        "sandbox-test-{}-{}",
        std::process::id(),
        TEST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    // pid 与序号会被后续测试进程复用，历史残留目录里可能留有上一轮写入的
    // 坏档案（`broken` 等），会让本轮首次 reload 就失败。先清空再建。
    let _ = std::fs::remove_dir_all(&dir);
    test_plugin_in(dir)
}

fn test_plugin_in(dir: std::path::PathBuf) -> Arc<SandboxPlugin> {
    let grants = Arc::new(GrantStore::load(&dir));
    Arc::new(SandboxPlugin {
        dir: PluginDir::at(dir, PLUGIN_ID_SANDBOX),
        registry: Arc::new(RwLock::new(SandboxRegistry::default())),
        reload_lock: Arc::new(tokio::sync::Mutex::new(())),
        grants,
    })
}

static TEST_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[tokio::test]
async fn traverse_publishes_a_handle_into_the_shared_slot() {
    // 用同一条 ctx lineage：先建空槽，traverse 写入，再从同一 ctx 读回。
    let c = ctx();
    symbio_plugin_api::sandbox_reset_slot(&c);
    let plugin = test_plugin();
    let _ = plugin.clone().traverse(String::new(), c.clone()).await;
    assert!(
        symbio_plugin_api::sandbox_of(&*c).is_some(),
        "traverse 后消费方应能读到句柄"
    );
    assert!(
        symbio_plugin_api::collectors::approval_policy_of(&*c).is_some(),
        "traverse 后消费方应能读到审批策略"
    );
    assert_eq!(
        symbio_plugin_api::collectors::ApprovalGrants::parse(
            &c.get(symbio_plugin_api::collectors::APPROVAL_GRANTS)
                .unwrap_or_default()
        ),
        symbio_plugin_api::collectors::ApprovalGrants::default()
    );
}

#[tokio::test]
async fn config_only_traverse_does_not_reload_or_publish_capabilities() {
    let plugin = test_plugin();
    let c = ctx();
    let configs: Arc<dyn symbio_plugin_api::Registry> =
        symbio_plugin_api::collectors::new_registry();
    c.set(symbio_plugin_api::CONFIGURABLE_VISITOR, configs);
    let _reload = plugin.reload_lock.lock().await;

    let result = tokio::time::timeout(std::time::Duration::from_millis(100), async {
        plugin.clone().traverse(String::new(), c.clone()).await
    })
    .await
    .expect("纯配置声明广播不应等待沙箱重载");
    assert!(result.is_ok());
    assert!(symbio_plugin_api::sandbox_of(&*c).is_none());
    assert!(symbio_plugin_api::collectors::approval_policy_of(&*c).is_none());
}

#[tokio::test]
async fn reload_seeds_builtin_profiles() {
    let plugin = test_plugin();
    plugin.reload().await;
    let reg = plugin.registry.read().unwrap();
    assert!(reg.archives().contains_key("none"));
    assert_eq!(
        reg.archives()
            .get("none")
            .unwrap()
            .risk_threshold
            .as_deref(),
        Some("high")
    );
    assert_eq!(
        reg.archives().get("none").unwrap().approval_mode.as_deref(),
        Some("auto")
    );
    assert!(reg.archives().contains_key("default"));
    assert!(reg.archives().contains_key("strict"));
    assert!(reg.archives().contains_key("unattended"));
    assert!(reg.archives().get("strict").unwrap().builtin);
    assert_eq!(
        reg.archives()
            .get("strict")
            .unwrap()
            .risk_threshold
            .as_deref(),
        Some("low")
    );
    assert_eq!(
        reg.archives()
            .get("default")
            .unwrap()
            .risk_threshold
            .as_deref(),
        Some("medium")
    );
    assert_eq!(
        reg.archives()
            .get("unattended")
            .unwrap()
            .risk_threshold
            .as_deref(),
        Some("medium")
    );
}

#[test]
fn builtin_ids_are_not_writable() {
    for id in ["none", "default", "strict", "unattended"] {
        assert!(builtin_profiles().iter().any(|(k, _)| k == id));
    }
}

#[test]
fn builtin_profiles_state_every_approval_scope_explicitly() {
    // null 与 false 曾在同一张表格里并存：null 的语义是「缺省 = 开」，却读作「没配」。
    // 内置档一律写全布尔值，读面不再出现两种外形表示同一件事。
    for (id, cfg) in builtin_profiles() {
        assert!(
            cfg.allow_agent_approval.is_some(),
            "{id} 的 allow_agent_approval 必须显式"
        );
        assert!(
            cfg.allow_permanent_approval.is_some(),
            "{id} 的 allow_permanent_approval 必须显式"
        );
    }
}

#[test]
fn readonly_archive_exposes_only_copy_action() {
    let (id, cfg) = builtin_profiles()
        .into_iter()
        .find(|(id, _)| id == "strict")
        .unwrap();
    let node = SandboxPlugin::archive_node(&id, &cfg);
    let def: serde_json::Value = node.schema.unwrap();
    let actions: Vec<&str> = def["actions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["id"].as_str())
        .collect();
    assert_eq!(actions, vec![crate::detail::ACTION_COPY]);
}

#[test]
fn archive_node_carries_detail_definition() {
    // form 渲染器的 definition 完全来自 node.schema；漏挂会让右栏空白。
    let cfg = SandboxProfileConfig {
        name: "严格".into(),
        builtin: true,
        ..Default::default()
    };
    let node = SandboxPlugin::archive_node("strict", &cfg);
    assert_eq!(node.ext.as_deref(), Some(VDFS_EXT_FORM));
    let schema = node.schema.expect("档案节点必须自携带详情定义");
    let sections = schema.get("sections").and_then(|v| v.as_array());
    assert!(
        sections.is_some_and(|s| !s.is_empty()),
        "详情定义必须带非空 sections，否则 DetailForm 渲染白屏：{schema}"
    );
    // 表单体与新建类型同源；只有动作按访问位收口（内置档不暴露 save/delete）。
    assert_eq!(
        schema.get("sections"),
        detail_definition().get("sections"),
        "节点表单体与新建类型必须同源"
    );
}

#[tokio::test]
async fn write_accepts_structured_json_fields() {
    // json widget 提交结构化值；字段留空时前端省略该键，serde default 生效。
    let plugin = test_plugin();
    let payload = serde_json::json!({
        "name": "custom",
        "approval_mode": "interactive",
        "risk_threshold": "medium",
        // blocked_tools 留空（前端省略）⇒ 空 HashMap
    })
    .to_string();
    let resp = vdfs(
        plugin.clone(),
        &management_ctx(),
        "",
        vdfs_write::Request {
            content: VdfsContent::text(payload).with_create(),
        },
    )
    .await
    .expect("结构化字段必须能保存（留空 = 不限制）");
    let w = payload_as::<vdfs_write::Response>(resp).expect("期望 Write 响应");
    // 新建 id 由 provider 生成（与 mcp / skill 一致），不是 name 字段。
    let id = w.name.expect("匿名写必须回传生成的 id");
    plugin.reload().await;
    let reg = plugin.registry.read().unwrap();
    let cfg = reg.archives().get(&id).expect("新档案必须落在注册表");
    assert!(cfg.rules.is_empty(), "留空 = 不限制（空规则表）");
    assert!(cfg.blocked_tools.is_empty(), "留空 = 不拦截（空黑名单）");
}

#[tokio::test]
async fn write_roundtrips_structured_json_fields() {
    // json widget 提交的对象能原样落盘、读回（格式化由前端承担，后端只存结构）。
    let plugin = test_plugin();
    let payload = serde_json::json!({
        "name": "structured",
        "approval_mode": "interactive",
        "risk_threshold": "medium",
        "blocked_tools": { "dangerous_tool": { "blocked": true } },
    })
    .to_string();
    let resp = vdfs(
        plugin.clone(),
        &management_ctx(),
        "",
        vdfs_write::Request {
            content: VdfsContent::text(payload).with_create(),
        },
    )
    .await
    .expect("结构化字段必须能保存");
    let w = payload_as::<vdfs_write::Response>(resp).expect("期望 Write 响应");
    let id = w.name.expect("匿名写必须回传生成的 id");
    let read = vdfs(
        plugin.clone(),
        &management_ctx(),
        &id,
        vdfs_read::ACTION_KEY,
    )
    .await
    .expect("读回档案");
    let content = symbio_plugin_api::vdfs_body_of(read).expect("期望 Read 响应");
    let value: serde_json::Value = serde_json::from_str(content.text.as_deref().unwrap_or(""))
        .expect("read 内容应是合法 JSON");
    assert_eq!(
        value.get("blocked_tools").unwrap(),
        &serde_json::json!({
            "dangerous_tool": { "blocked": true }
        })
    );
    // 不再下发 `_json` 字符串字段。
    assert!(value.get("blocked_tools_json").is_none());
}

#[tokio::test]
async fn write_roundtrips_rule_table() {
    // 规则表格提交的对象数组能原样落盘、读回（表格 widget 的存储态就是行对象数组）。
    let plugin = test_plugin();
    let payload = serde_json::json!({
        "name": "rules-profile",
        "approval_mode": "interactive",
        "risk_threshold": "medium",
        "rules": [
            { "kind": "shell_command", "match": "contains", "value": "rm -rf", "action": "deny", "risk": "high" },
            { "kind": "vdfs_path", "match": "glob", "value": "/home/me/**", "action": "allow", "risk": "low" }
        ]
    })
    .to_string();
    let resp = vdfs(
        plugin.clone(),
        &management_ctx(),
        "",
        vdfs_write::Request {
            content: VdfsContent::text(payload).with_create(),
        },
    )
    .await
    .expect("规则表格必须能保存");
    let w = payload_as::<vdfs_write::Response>(resp).expect("期望 Write 响应");
    let id = w.name.expect("匿名写必须回传生成的 id");
    let read = vdfs(
        plugin.clone(),
        &management_ctx(),
        &id,
        vdfs_read::ACTION_KEY,
    )
    .await
    .expect("读回档案");
    let content = symbio_plugin_api::vdfs_body_of(read).expect("期望 Read 响应");
    let value: serde_json::Value = serde_json::from_str(content.text.as_deref().unwrap_or(""))
        .expect("read 内容应是合法 JSON");
    let rules = value
        .get("rules")
        .and_then(|v| v.as_array())
        .expect("rules 数组");
    assert_eq!(rules.len(), 2);
    assert_eq!(rules[0]["kind"], "shell_command");
    assert_eq!(rules[0]["match"], "contains");
    assert_eq!(rules[0]["action"], "deny");
    assert_eq!(rules[0]["risk"], "high");
    assert_eq!(rules[1]["kind"], "vdfs_path");
    assert_eq!(rules[1]["match"], "glob");
}

fn valid_payload(name: &str) -> serde_json::Value {
    serde_json::json!({
        "name": name,
        "approval_mode": "interactive",
        "risk_threshold": "medium",
        "rules": []
    })
}

#[tokio::test]
async fn reload_is_transactional_and_retains_last_known_good_registry() {
    let plugin = test_plugin();
    plugin.reload().await;
    assert_eq!(plugin.registry.read().unwrap().version(), 1);

    plugin
        .store()
        .write_json("custom", &valid_payload("known-good"))
        .await
        .unwrap();
    plugin.reload().await;
    assert_eq!(plugin.registry.read().unwrap().version(), 2);
    assert!(plugin
        .registry
        .read()
        .unwrap()
        .archives()
        .contains_key("custom"));

    plugin
        .store()
        .write_json(
            "custom",
            &serde_json::json!({
                "name": "broken",
                "approval_mode": "interactive",
                "risk_threshold": "critical"
            }),
        )
        .await
        .unwrap();
    plugin.reload().await;

    let registry = plugin.registry.read().unwrap();
    assert_eq!(registry.version(), 2, "失败重载不得递增版本");
    assert_eq!(
        registry.archives().get("custom").unwrap().name,
        "known-good",
        "失败重载必须保留上一份档案"
    );
    assert!(registry.archives().contains_key("strict"));
}

#[tokio::test]
async fn failed_reload_rolls_back_management_write_and_reports_failure() {
    let plugin = test_plugin();
    plugin.reload().await;
    vdfs(
        plugin.clone(),
        &management_ctx(),
        "custom",
        vdfs_write::Request {
            content: VdfsContent::text(valid_payload("before").to_string()).with_create(),
        },
    )
    .await
    .unwrap();
    let before = plugin.store().read_text("custom").await.unwrap();
    let version = plugin.registry.read().unwrap().version();
    let broken = plugin.store().entry_dir("broken").join(MANIFEST);
    tokio::fs::create_dir_all(broken.parent().unwrap())
        .await
        .unwrap();
    tokio::fs::write(&broken, "{not-json").await.unwrap();

    let error = vdfs(
        plugin.clone(),
        &management_ctx(),
        "custom",
        vdfs_write::Request {
            content: VdfsContent::text(valid_payload("after").to_string()).with_create(),
        },
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("已回滚"), "{error}");
    assert_eq!(plugin.store().read_text("custom").await.unwrap(), before);
    let registry = plugin.registry.read().unwrap();
    assert_eq!(registry.version(), version);
    assert_eq!(registry.archives().get("custom").unwrap().name, "before");
    assert!(registry.reload_error.is_some());
}

#[tokio::test]
async fn failed_reload_rolls_back_management_delete_and_copy() {
    let plugin = test_plugin();
    plugin.reload().await;
    vdfs(
        plugin.clone(),
        &management_ctx(),
        "victim",
        vdfs_write::Request {
            content: VdfsContent::text(valid_payload("victim").to_string()).with_create(),
        },
    )
    .await
    .unwrap();
    let broken = plugin.store().entry_dir("broken").join(MANIFEST);
    tokio::fs::create_dir_all(broken.parent().unwrap())
        .await
        .unwrap();
    tokio::fs::write(&broken, "{not-json").await.unwrap();
    let before = plugin.store().entries().await.unwrap().len();

    let delete = vdfs(
        plugin.clone(),
        &management_ctx(),
        "victim",
        vdfs_delete::ACTION_KEY,
    )
    .await
    .unwrap_err();
    assert!(delete.to_string().contains("已回滚"), "{delete}");
    assert!(plugin.store().exists("victim"));

    let copy = vdfs(
        plugin.clone(),
        &management_ctx(),
        "default",
        crate::detail::ACTION_COPY,
    )
    .await
    .unwrap_err();
    assert!(copy.to_string().contains("已回滚"), "{copy}");
    assert_eq!(plugin.store().entries().await.unwrap().len(), before);
}

#[tokio::test]
async fn initial_reload_failure_never_publishes_an_allow_fallback() {
    let plugin = test_plugin();
    plugin
        .store()
        .write_json("broken", &serde_json::json!({"name": "broken"}))
        .await
        .unwrap();
    tokio::fs::write(
        plugin.store().entry_dir("broken").join(MANIFEST),
        "{not-json",
    )
    .await
    .unwrap();

    plugin.reload().await;
    let registry = plugin.registry.read().unwrap();
    assert_eq!(registry.version(), 0);
    assert!(registry.archives().is_empty());
    let engine = Engine::new(plugin.registry.clone(), None);
    let decision = engine.decide(&[], "tool", &serde_json::json!({}));
    assert!(!decision.permitted);
    assert_eq!(decision.profile_version, 0);
    assert!(!engine.permits(&[]));
    assert!(decision
        .reason
        .as_deref()
        .is_some_and(|r| r.contains("no successfully loaded snapshot")));
}

#[tokio::test]
async fn unreadable_archive_also_retains_last_known_good_registry() {
    let plugin = test_plugin();
    plugin.reload().await;
    tokio::fs::create_dir_all(plugin.store().entry_dir("unreadable"))
        .await
        .unwrap();
    plugin.reload().await;
    let registry = plugin.registry.read().unwrap();
    assert_eq!(registry.version(), 1);
    assert!(registry.archives().contains_key("default"));
    assert!(!registry.archives().contains_key("unreadable"));
}

#[tokio::test]
async fn model_context_cannot_write_delete_or_action_sandbox_profiles() {
    let plugin = test_plugin();
    let denied = vdfs(
        plugin.clone(),
        &model_ctx(),
        "model-profile",
        vdfs_write::Request {
            content: VdfsContent::text(valid_payload("model-profile").to_string()).with_create(),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(denied, PluginError::Forbidden(_)));
    assert!(!plugin.store().exists("model-profile"));

    vdfs(
        plugin.clone(),
        &management_ctx(),
        "victim",
        vdfs_write::Request {
            content: VdfsContent::text(valid_payload("victim").to_string()).with_create(),
        },
    )
    .await
    .unwrap();
    let denied = vdfs(
        plugin.clone(),
        &model_ctx(),
        "victim",
        vdfs_delete::ACTION_KEY,
    )
    .await
    .unwrap_err();
    assert!(matches!(denied, PluginError::Forbidden(_)));
    assert!(plugin.store().exists("victim"));

    let denied = vdfs(
        plugin.clone(),
        &model_ctx(),
        "victim",
        crate::detail::ACTION_COPY,
    )
    .await
    .unwrap_err();
    assert!(matches!(denied, PluginError::Forbidden(_)));
}

#[tokio::test]
async fn unknown_or_metadata_forged_caller_cannot_manage_profiles() {
    let plugin = test_plugin();
    let unknown = ctx();
    assert!(matches!(
        ensure_management_context(&unknown),
        Err(VdfsError::Forbidden(_))
    ));

    let mut metadata = serde_json::Map::new();
    metadata.insert(VDFS_CALLER.name().to_string(), serde_json::json!("manager"));
    let forged: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::from_parts(
        serde_json::json!({}),
        Some(&metadata),
    ));
    let denied = vdfs(
        plugin.clone(),
        &forged,
        "forged",
        vdfs_write::Request {
            content: VdfsContent::text(valid_payload("forged").to_string()).with_create(),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(denied, PluginError::Forbidden(_)));
    assert!(!plugin.store().exists("forged"));
}

#[tokio::test]
async fn management_context_can_write_and_delete_profiles() {
    let plugin = test_plugin();
    vdfs(
        plugin.clone(),
        &management_ctx(),
        "custom",
        vdfs_write::Request {
            content: VdfsContent::text(valid_payload("custom").to_string()).with_create(),
        },
    )
    .await
    .expect("管理上下文应允许写入");
    assert!(plugin.store().exists("custom"));
    vdfs(
        plugin.clone(),
        &management_ctx(),
        "custom",
        vdfs_delete::ACTION_KEY,
    )
    .await
    .expect("管理上下文应允许删除");
    assert!(!plugin.store().exists("custom"));

    let action = vdfs(
        plugin.clone(),
        &management_ctx(),
        "custom",
        crate::detail::ACTION_COPY,
    )
    .await
    .unwrap_err();
    assert!(!matches!(action, PluginError::Forbidden(_)));
}

#[tokio::test]
async fn canonical_builtin_ids_are_protected_for_write_and_delete() {
    let plugin = test_plugin();
    for path in ["/strict.sandbox", "/ strict /", "default.sandbox"] {
        let write = vdfs(
            plugin.clone(),
            &management_ctx(),
            path,
            vdfs_write::Request {
                content: VdfsContent::text(valid_payload("overwrite").to_string()).with_create(),
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(write, PluginError::Forbidden(_)), "path={path}");
        let delete = vdfs(
            plugin.clone(),
            &management_ctx(),
            path,
            vdfs_delete::ACTION_KEY,
        )
        .await
        .unwrap_err();
        assert!(matches!(delete, PluginError::Forbidden(_)), "path={path}");
    }
}

#[tokio::test]
async fn empty_write_is_a_validation_error_and_creates_nothing() {
    let plugin = test_plugin();
    let error = vdfs(
        plugin.clone(),
        &management_ctx(),
        "",
        vdfs_write::Request {
            content: VdfsContent::text("  \n").with_create(),
        },
    )
    .await
    .unwrap_err();
    let PluginError::ValidationError(text) = error else {
        panic!("空写入必须是校验错误：{error:?}")
    };
    let validation: VdfsValidationError =
        serde_json::from_str(&text).expect("字段级校验载荷可解析");
    assert!(validation
        .fields
        .iter()
        .any(|field| field.field == "content"));
    assert!(plugin.store().entries().await.unwrap().is_empty());
}

#[tokio::test]
async fn invalid_configs_return_field_paths_and_are_not_written() {
    let plugin = test_plugin();
    let cases = [
        (
            serde_json::json!({
                "name": "bad",
                "approval_mode": "interactive",
                "risk_threshold": "medium",
                "rules": [{"kind": "vdfs_path", "match": "prefix", "value": "  ", "action": "allow", "risk": "low"}]
            }),
            "rules.0.value",
        ),
        (
            serde_json::json!({
                "name": "bad",
                "approval_mode": "interactive",
                "risk_threshold": "medium",
                "rules": [
                    {"kind": "shell_command", "match": "exact", "value": "git", "action": "allow", "risk": "low"},
                    {"kind": "shell_command", "match": "exact", "value": "git", "action": "deny", "risk": "high"}
                ]
            }),
            "rules.1.value",
        ),
        (
            serde_json::json!({
                "name": "bad",
                "approval_mode": "manual",
                "risk_threshold": "medium"
            }),
            "approval_mode",
        ),
        (
            serde_json::json!({
                "name": "bad",
                "approval_mode": "interactive",
                "risk_threshold": "critical"
            }),
            "risk_threshold",
        ),
        (
            serde_json::json!({
                "name": "bad",
                "approval_mode": "interactive",
                "risk_threshold": "medium",
                "rules": [{"kind": "shell_command", "match": "regex", "value": "git", "action": "allow", "risk": "low"}]
            }),
            "rules.0.match",
        ),
    ];
    for (payload, expected_field) in cases {
        let id = format!("bad-{}", symbio_providers::vdfs_auto_id(PLUGIN_ID_SANDBOX));
        let error = vdfs(
            plugin.clone(),
            &management_ctx(),
            &id,
            vdfs_write::Request {
                content: VdfsContent::text(payload.to_string()).with_create(),
            },
        )
        .await
        .unwrap_err();
        let PluginError::ValidationError(text) = error else {
            panic!("非法配置必须是校验错误：{error:?}")
        };
        let validation: VdfsValidationError =
            serde_json::from_str(&text).expect("字段级校验载荷可解析");
        assert!(
            validation
                .fields
                .iter()
                .any(|field| field.field == expected_field),
            "expected {expected_field}, got {validation:?}"
        );
        assert!(!plugin.store().exists(&id));
    }
}

#[tokio::test]
async fn grant_routes_are_manager_only_profile_scoped_and_threshold_checked() {
    let plugin = test_plugin();
    plugin.reload().await;

    let host = action_ctx(
        "sandbox.grant",
        GrantRequest {
            sandbox_adr: Some(symbio_platform::vap_addr!("sandbox/default").into()),
            tool: "shell".into(),
            risk: "medium".into(),
        },
    );
    host.set(VDFS_CALLER, VdfsCaller::Model);
    assert!(matches!(
        plugin
            .clone()
            .route(sandbox_adr("default").to_string(), host)
            .await,
        Err(PluginError::Forbidden(_))
    ));

    let granted = plugin
        .clone()
        .route(
            sandbox_adr("default").to_string(),
            action_ctx(
                "sandbox.grant",
                GrantRequest {
                    sandbox_adr: Some(symbio_platform::vap_addr!("sandbox/default").into()),
                    tool: "shell".into(),
                    risk: "medium".into(),
                },
            ),
        )
        .await
        .unwrap()
        .get::<serde_json::Value>()
        .unwrap();
    assert_eq!(
        granted["sandbox_adr"],
        symbio_platform::vap_addr!("sandbox/default")
    );
    assert_eq!(granted["grants"], serde_json::json!({"shell":"medium"}));

    assert!(matches!(
        plugin
            .clone()
            .route(
                sandbox_adr("default").to_string(),
                action_ctx(
                    "sandbox.grant",
                    GrantRequest {
                        sandbox_adr: Some(symbio_platform::vap_addr!("sandbox/default").into()),
                        tool: "shell".into(),
                        risk: "high".into(),
                    },
                ),
            )
            .await,
        Err(PluginError::Forbidden(_))
    ));
    assert!(matches!(
        plugin
            .clone()
            .route(
                sandbox_adr("strict").to_string(),
                action_ctx(
                    "sandbox.grant",
                    GrantRequest {
                        sandbox_adr: Some(symbio_platform::vap_addr!("sandbox/strict").into()),
                        tool: "shell".into(),
                        risk: "low".into(),
                    },
                ),
            )
            .await,
        Err(PluginError::Forbidden(_))
    ));

    let revoked = plugin
        .clone()
        .route(
            sandbox_adr("default").to_string(),
            action_ctx(
                "sandbox.revoke",
                RevokeRequest {
                    sandbox_adr: symbio_platform::vap_addr!("sandbox/default").into(),
                    tool: "shell".into(),
                },
            ),
        )
        .await
        .unwrap()
        .get::<serde_json::Value>()
        .unwrap();
    assert_eq!(revoked["grants"], serde_json::json!({}));
}

#[tokio::test]
async fn traverse_projects_capped_grants_and_publishes_the_matching_policy() {
    let plugin = test_plugin();
    plugin.reload().await;
    plugin
        .grants
        .grant("default", "shell", CapabilityRiskLevel::High)
        .unwrap();
    plugin
        .grants
        .grant("strict", "shell", CapabilityRiskLevel::High)
        .unwrap();

    let strict_ctx = ctx();
    strict_ctx.set(
        symbio_plugin_api::SANDBOX_ADR,
        symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "sandbox/strict"),
    );
    plugin
        .clone()
        .traverse(String::new(), strict_ctx.clone())
        .await
        .unwrap();
    let projected = ApprovalGrants::parse(
        &strict_ctx
            .get(symbio_plugin_api::collectors::APPROVAL_GRANTS)
            .unwrap(),
    );
    assert_eq!(projected.ceiling("shell"), Some(CapabilityRiskLevel::Low));
    let policy = symbio_plugin_api::collectors::approval_policy_of(&*strict_ctx).unwrap();
    assert!(policy
        .evaluate(
            &[],
            "shell",
            &serde_json::json!({}),
            CapabilityRiskLevel::Medium,
            CapabilityRiskLevel::High,
        )
        .needs_approval());

    let default_ctx = ctx();
    plugin
        .clone()
        .traverse(String::new(), default_ctx.clone())
        .await
        .unwrap();
    let policy = symbio_plugin_api::collectors::approval_policy_of(&*default_ctx).unwrap();
    assert!(policy
        .evaluate(
            &[],
            "shell",
            &serde_json::json!({}),
            CapabilityRiskLevel::Medium,
            CapabilityRiskLevel::Low,
        )
        .is_allowed());
}

#[tokio::test]
async fn grant_storage_failure_blocks_policy_publication_with_an_allow_fallback() {
    let dir = std::env::temp_dir().join(format!(
        "sandbox-bad-grants-{}-{}",
        std::process::id(),
        TEST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("approval-grants.json"), "{broken").unwrap();
    let plugin = test_plugin_in(dir.clone());
    plugin.reload().await;
    assert!(!plugin.registry.read().unwrap().has_snapshot());

    let host = ctx();
    plugin
        .clone()
        .traverse(String::new(), host.clone())
        .await
        .unwrap();
    let policy = symbio_plugin_api::collectors::approval_policy_of(&*host).unwrap();
    assert!(policy
        .evaluate(
            &[],
            "tool",
            &serde_json::json!({}),
            CapabilityRiskLevel::Low,
            CapabilityRiskLevel::High,
        )
        .is_denied());
    let _ = std::fs::remove_dir_all(dir);
}
