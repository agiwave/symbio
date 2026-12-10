//! `plugin.rs` 单元测试。

use super::*;
use symbio_plugin_api::{
    action_call, payload_as, IntoPayload, PluginInvokeRequest, PluginInvokeResponse, PluginPayload,
    PluginSimpleRequest,
};

fn ctx_with_caller(caller: Option<VdfsCaller>) -> Arc<dyn PluginInvokeRequest> {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    if let Some(caller) = caller {
        ctx.set(VDFS_CALLER, caller);
    }
    ctx
}

fn manager_ctx() -> Arc<dyn PluginInvokeRequest> {
    ctx_with_caller(Some(VdfsCaller::Manager))
}

fn temp_plugin() -> (EnginePlugin, tempfile::TempDir) {
    let tmp = tempfile::tempdir().expect("临时目录");
    let dir = PluginDir::at(tmp.path(), PLUGIN_ID_ENGINE);
    (EnginePlugin::new(dir), tmp)
}

async fn call(
    plugin: &EnginePlugin,
    path: &str,
    payload: impl IntoPayload,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    let plugin: Arc<dyn Plugin> = Arc::new(plugin.clone());
    action_call(&plugin, path, payload, ctx).await
}

#[tokio::test]
async fn write_then_list_and_stat_round_trips_engine_definition() {
    let (plugin, _tmp) = temp_plugin();
    let ctx = manager_ctx();
    let manifest = serde_json::json!({
        "name": "本地 llama.cpp",
        "kind": "llama_cpp",
        "executable": "llama-server",
        "port": 8099
    });
    let resp = call(
        &plugin,
        "",
        vdfs_write::Request {
            content: VdfsContent::text(manifest.to_string()).with_create(),
        },
        &ctx,
    )
    .await
    .expect("写入引擎定义");
    let written = payload_as::<vdfs_write::Response>(resp).expect("write 回执");
    assert!(written.created);
    let id = written.name.expect("匿名写应回传生成的 id");

    let nodes = payload_as::<Vec<VdfsNode>>(
        call(&plugin, "", vdfs_list::Request::default(), &ctx)
            .await
            .expect("列引擎"),
    )
    .expect("节点列表");
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].title, "本地 llama.cpp");
    assert_eq!(
        nodes[0].attributes.get("endpoint").and_then(Value::as_str),
        Some("http://127.0.0.1:8099/v1")
    );

    let node = payload_as::<VdfsNode>(
        call(&plugin, &id, vdfs_stat::ACTION_KEY, &ctx)
            .await
            .expect("引擎详情"),
    )
    .expect("节点");
    assert_eq!(
        node.attributes.get("running").and_then(Value::as_bool),
        Some(false)
    );
}

#[tokio::test]
async fn load_status_action_reports_only_model_lifecycle() {
    let (plugin, _tmp) = temp_plugin();
    let ctx = manager_ctx();
    call(
        &plugin,
        "e1",
        vdfs_write::Request {
            content: VdfsContent::text(serde_json::json!({ "name": "e1", "port": 1 }).to_string()),
        },
        &ctx,
    )
    .await
    .expect("写入");

    let resp = call(&plugin, "e1", engine_control::load_status::Request {}, &ctx)
        .await
        .expect("模型状态动作");
    let status = payload_as::<engine_control::LoadStatus>(resp).expect("加载状态回执");
    assert!(!status.loaded);
    assert_eq!(status.phase, engine_control::LoadPhase::Idle);
    assert_eq!(status.endpoint, "http://127.0.0.1:1/v1");

    // 跨插件面不泄露引擎内部运行态（托管 / 子进程 / 端口探测细节）。
    let json = serde_json::to_value(&status).expect("序列化");
    assert!(json.get("running").is_none());
    assert!(json.get("managed").is_none());
}

#[tokio::test]
async fn engine_definitions_are_manager_only() {
    let (plugin, _tmp) = temp_plugin();
    let outsider = ctx_with_caller(None);
    let err = call(
        &plugin,
        "e1",
        vdfs_write::Request {
            content: VdfsContent::text(serde_json::json!({ "name": "e1" }).to_string()),
        },
        &outsider,
    )
    .await
    .expect_err("非管理面不得写入引擎定义");
    assert!(format!("{err}").contains("管理界面"));
}

#[test]
fn user_facing_detail_has_no_start_or_stop_actions() {
    let def = crate::detail::engine_detail_definition();
    let ids: Vec<&str> = def.actions.iter().map(|a| a.id.as_str()).collect();
    assert!(
        !ids.contains(&"engine.start"),
        "启停由 model 驱动，不在用户页面"
    );
    assert!(
        !ids.contains(&"engine.stop"),
        "启停由 model 驱动，不在用户页面"
    );
    assert!(ids.contains(&"engine.status"), "只读状态刷新保留");
}
