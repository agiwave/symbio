//! `plugin.rs` 的单元测试（MCP Provider 的 VDFS 行为）。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`，见 `CONTRIBUTING.md`）：
//! `plugin.rs` 只保留生产代码，测试全部放本文件。

use super::*;
use crate::PLUGIN_ID_MCP;
use symbio_plugin_api::{plugin_error_as_vdfs, IntoPayload, PluginSimpleRequest};

type Ctx = Arc<dyn PluginInvokeRequest>;

fn caller_ctx(caller: Option<VdfsCaller>) -> Ctx {
    let ctx: Ctx = Arc::new(PluginSimpleRequest::new(None, None));
    if let Some(caller) = caller {
        ctx.set(VDFS_CALLER, caller);
    }
    ctx
}

fn test_plugin(dir: &std::path::Path) -> Arc<McpPlugin> {
    Arc::new(McpPlugin::new(
        McpConfig::default(),
        PluginDir::at(dir, PLUGIN_ID_MCP),
    ))
}

/// 以「route + Action」信封发起一次 vdfs 动作调用。
async fn vdfs(
    plugin: &Arc<McpPlugin>,
    ctx: &Ctx,
    path: &str,
    payload: impl IntoPayload,
) -> Result<PluginPayload, PluginError> {
    let sub = ctx.fork();
    sub.set_payload(payload)?;
    plugin.clone().route(path.to_string(), sub).await
}

async fn write_config(plugin: &Arc<McpPlugin>, ctx: &Ctx, id: &str, manifest: serde_json::Value) {
    vdfs(
        plugin,
        ctx,
        id,
        vdfs_write::Request {
            content: VdfsContent::text(manifest.to_string()).with_create(),
        },
    )
    .await
    .unwrap();
}

async fn read_config(plugin: &Arc<McpPlugin>, id: &str) -> serde_json::Value {
    let resp = vdfs(plugin, &caller_ctx(None), id, vdfs_read::ACTION_KEY)
        .await
        .unwrap();
    let content = symbio_plugin_api::vdfs_body_of(resp).unwrap();
    serde_json::from_str(content.as_text().unwrap()).unwrap()
}

fn remote_manifest() -> serde_json::Value {
    serde_json::json!({
        "type": "http",
        "url": "https://alice:top-secret@example.com/mcp?token=query-secret",
        "headers": { "Authorization": "Bearer header-secret" },
        "enabled": true
    })
}

/// 「点新建」必须直接进入该类型的详情页（用户第 1 / 2 点）。
///
/// 类型里的 `ext` 是**呈现扩展名**（`mcp`——`id_of` 按它剥地址后缀），
/// 而落成后的节点 `ext = form`。两者不同，所以类型必须显式声明：
///
/// - `node_ext` = 落成后的渲染器键（漏了它，草稿详情页落到 `fallback` 兜底，
///   而不是同一张表单）；
/// - `schema`    = 表单定义（没有它，`form` 渲染器渲染不出任何字段）。
#[tokio::test]
async fn new_type_declares_the_landing_detail() {
    // 「根下可新建类型」挂在**根节点自己的自述**上（不在同步的 `PluginMeta` 上）：
    // 走 stat 根地址，与更深层节点同一条通道（`VdfsNode::new_type`）。
    let resp = vdfs(
        &Arc::new(McpPlugin::default()),
        &caller_ctx(None),
        "",
        vdfs_read::ACTION_KEY,
    )
    .await
    .unwrap();
    let root = symbio_plugin_api::vdfs_node_of(resp).expect("根节点自述");
    let t = root.new_type.expect("根下可新建 MCP Server");
    assert_eq!(t.ext, PLUGIN_ID_MCP, "呈现扩展名是 MCP 自己的，不是包的");
    assert_eq!(
        t.node_ext.as_deref(),
        Some(VDFS_EXT_FORM),
        "草稿必须与落成后用同一个渲染器"
    );
    assert!(t.schema.is_some(), "没有 schema，表单渲染不出任何字段");
}

/// 无名字新建 = 写挂载点目录自身：id 由本插件生成（用户第 3 点）。
///
/// 目录自身没有可覆盖的目标 ⇒ 必须带 `create` 意图；带了就必须建得出来，
/// 否则「点新建 → 在详情页填好 → 保存」会停在草稿上。
#[test]
fn nameless_write_generates_an_id() {
    assert_eq!(resolve_id("demo", false).unwrap(), "demo");
    assert!(
        resolve_id("", false).is_err(),
        "目录自身没有可覆盖的目标，必须显式表达 create 意图"
    );
    let id = resolve_id("", true).unwrap();
    assert!(id.starts_with("mcp-"), "带类别前缀便于人读：{id}");
    assert_eq!(id.len(), "mcp-".len() + 8, "随机段定长：{id}");
}

/// `with_id` 与 `model/plugin.rs` 的同名实现**锁等价**（双份实现）。
///
/// 用例与 `model/plugin.test.rs` 逐字同构：缺 id 补路径段、已有 id 原样保留、
/// 空串 id 视为缺失。任一侧改动行为，这里（或 model 侧）必有一个测试失败，
/// 从而暴露漂移——这是双份实现唯一的漂移守卫。
#[test]
fn with_id_locks_parity_with_model() {
    // 缺 id → 补路径段
    assert_eq!(
        with_id(&serde_json::json!({ "name": "demo" }), "mcp-demo")
            .get("id")
            .and_then(|v| v.as_str()),
        Some("mcp-demo")
    );
    // 已有 id → 原样保留，不被路径段覆盖
    assert_eq!(
        with_id(
            &serde_json::json!({ "id": "existing", "name": "demo" }),
            "mcp-demo"
        )
        .get("id")
        .and_then(|v| v.as_str()),
        Some("existing")
    );
    // 空串 id → 视为缺失，补路径段
    assert_eq!(
        with_id(&serde_json::json!({ "id": "", "name": "demo" }), "mcp-demo")
            .get("id")
            .and_then(|v| v.as_str()),
        Some("mcp-demo")
    );
}

#[tokio::test]
async fn read_redacts_credentials_without_mutating_storage() {
    let temp = tempfile::tempdir().unwrap();
    let plugin = test_plugin(temp.path());
    let manager = caller_ctx(Some(VdfsCaller::Manager));
    write_config(&plugin, &manager, "remote", remote_manifest()).await;

    let projected = read_config(&plugin, "remote").await;
    assert_eq!(projected["env"], serde_json::Value::Null);
    assert_eq!(projected["headers"], serde_json::Value::Null);
    assert_eq!(projected["url"].as_str(), Some("https://example.com/mcp"));
    let serialized = serde_json::to_string(&projected).unwrap();
    assert!(!serialized.contains("alice"));
    assert!(!serialized.contains("top-secret"));
    assert!(!serialized.contains("header-secret"));
    assert!(!serialized.contains("query-secret"));

    let stored = plugin.store().read_text("remote").await.unwrap();
    assert!(stored.contains("top-secret"));
    assert!(stored.contains("header-secret"));
}

#[tokio::test]
async fn saving_projected_form_preserves_credentials_until_explicitly_cleared() {
    let temp = tempfile::tempdir().unwrap();
    let plugin = test_plugin(temp.path());
    let manager = caller_ctx(Some(VdfsCaller::Manager));
    write_config(&plugin, &manager, "remote", remote_manifest()).await;

    let mut projected = read_config(&plugin, "remote").await;
    projected["enabled"] = serde_json::json!(false);
    write_config(&plugin, &manager, "remote", projected).await;

    let stored: serde_json::Value =
        serde_json::from_str(&plugin.store().read_text("remote").await.unwrap()).unwrap();
    assert_eq!(stored["headers"]["Authorization"], "Bearer header-secret");
    assert_eq!(
        stored["url"].as_str(),
        Some("https://alice:top-secret@example.com/mcp?token=query-secret")
    );
    assert_eq!(stored["enabled"], false);

    let mut cleared = read_config(&plugin, "remote").await;
    cleared["headers"] = serde_json::json!({});
    cleared["env"] = serde_json::json!({});
    cleared["url"] = serde_json::json!("https://example.com/mcp-v2");
    write_config(&plugin, &manager, "remote", cleared).await;
    let stored: serde_json::Value =
        serde_json::from_str(&plugin.store().read_text("remote").await.unwrap()).unwrap();
    assert_eq!(stored["headers"], serde_json::json!({}));
    assert_eq!(stored["env"], serde_json::json!({}));
    assert_eq!(stored["url"].as_str(), Some("https://example.com/mcp-v2"));
}

#[tokio::test]
async fn model_and_missing_caller_cannot_mutate_or_execute_mcp_configs() {
    let temp = tempfile::tempdir().unwrap();
    let plugin = test_plugin(temp.path());
    let manager = caller_ctx(Some(VdfsCaller::Manager));
    write_config(
        &plugin,
        &manager,
        "local",
        serde_json::json!({
            "type": "stdio",
            "command": "definitely-not-a-real-mcp-command",
            "env": { "TOKEN": "secret" }
        }),
    )
    .await;

    for ctx in [caller_ctx(Some(VdfsCaller::Model)), caller_ctx(None)] {
        let error = vdfs(
            &plugin,
            &ctx,
            "local",
            vdfs_write::Request {
                content: VdfsContent::text(remote_manifest().to_string()).with_create(),
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(
            plugin_error_as_vdfs(error),
            VdfsError::Forbidden(_)
        ));
        let error = vdfs(
            &plugin,
            &ctx,
            "local",
            vdfs_delete::Request { recursive: true },
        )
        .await
        .unwrap_err();
        assert!(matches!(
            plugin_error_as_vdfs(error),
            VdfsError::Forbidden(_)
        ));
        for action in [
            vdfs_test::Request::ACTION_KEY,
            vdfs_export::Request::ACTION_KEY,
            vdfs_import::Request::ACTION_KEY,
        ] {
            let error = if action == vdfs_test::Request::ACTION_KEY {
                vdfs(&plugin, &ctx, "local", vdfs_test::Request { payload: None }).await
            } else if action == vdfs_export::Request::ACTION_KEY {
                vdfs(
                    &plugin,
                    &ctx,
                    "local",
                    vdfs_export::Request { payload: None },
                )
                .await
            } else {
                vdfs(
                    &plugin,
                    &ctx,
                    "local",
                    vdfs_import::Request { payload: None },
                )
                .await
            }
            .unwrap_err();
            assert!(
                matches!(plugin_error_as_vdfs(error), VdfsError::Forbidden(_)),
                "{action}"
            );
        }
    }
    assert!(plugin.store().exists("local"));
}

#[tokio::test]
async fn list_and_stat_never_expose_url_userinfo() {
    let temp = tempfile::tempdir().unwrap();
    let plugin = test_plugin(temp.path());
    let manager = caller_ctx(Some(VdfsCaller::Manager));
    write_config(&plugin, &manager, "remote", remote_manifest()).await;

    let resp = vdfs(
        &plugin,
        &caller_ctx(None),
        "",
        vdfs_read::Request::children_only(),
    )
    .await
    .unwrap();
    let list = symbio_plugin_api::vdfs_list_items(resp).unwrap();
    let resp = vdfs(&plugin, &caller_ctx(None), "", vdfs_read::ACTION_KEY)
        .await
        .unwrap();
    let stat = symbio_plugin_api::vdfs_node_of(resp).unwrap();
    for projected in [
        serde_json::to_string(&list).unwrap(),
        serde_json::to_string(&stat).unwrap(),
    ] {
        assert!(!projected.contains("alice"));
        assert!(!projected.contains("top-secret"));
        assert!(!projected.contains("query-secret"));
    }
}

#[tokio::test]
async fn unparseable_url_fails_closed_instead_of_returning_raw_credentials() {
    let temp = tempfile::tempdir().unwrap();
    let plugin = test_plugin(temp.path());
    let manager = caller_ctx(Some(VdfsCaller::Manager));
    write_config(
        &plugin,
        &manager,
        "broken",
        serde_json::json!({
            "type": "http",
            "url": "https://alice:top-secret@[invalid",
            "headers": { "Authorization": "header-secret" }
        }),
    )
    .await;

    let error = vdfs(&plugin, &caller_ctx(None), "broken", vdfs_read::ACTION_KEY)
        .await
        .unwrap_err();
    let message = error.to_string();
    assert!(matches!(
        plugin_error_as_vdfs(error),
        VdfsError::Internal(_)
    ));
    assert!(!message.contains("alice"));
    assert!(!message.contains("top-secret"));
    assert!(!message.contains("header-secret"));
}
