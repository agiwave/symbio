//! `plugin.rs` 的单元测试 —— 配置挂载点读写、落盘与隐藏属性。

use super::*;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    payload_as, plugin_error_as_vdfs, IntoPayload, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginSimpleRequest, VdfsCaller, VdfsContent, PLUGIN_FILE, VDFS_CALLER,
};
use tempfile::TempDir;

fn plugin(tmp: &TempDir, config: UiPrefsConfig) -> Arc<UiPrefsPlugin> {
    Arc::new(UiPrefsPlugin::new(
        PluginDir::at(
            tmp.path().join(crate::PLUGIN_ID_UI_PREFS),
            crate::PLUGIN_ID_UI_PREFS,
        ),
        config,
    ))
}

fn vctx() -> Arc<dyn PluginInvokeRequest> {
    Arc::new(PluginSimpleRequest::new(None, None))
}

fn manager_vctx() -> Arc<dyn PluginInvokeRequest> {
    let host = Arc::new(PluginSimpleRequest::new(None, None)) as Arc<dyn PluginInvokeRequest>;
    host.set(VDFS_CALLER, VdfsCaller::Manager);
    host
}

/// route + Action 信封下发起一次 vdfs 调用（测试侧垫片，语义与旧 dispatch 同形）。
async fn vdfs(
    p: &Arc<UiPrefsPlugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    path: &str,
    payload: impl IntoPayload,
) -> Result<PluginPayload, PluginError> {
    let sub = ctx.fork();
    sub.set_payload(payload)?;
    p.clone().route(path.to_string(), sub).await
}

/// 挂载根下恒为一份配置文档（普通文件形态，ext = form）
#[tokio::test]
async fn mount_serves_the_config_document() {
    let tmp = TempDir::new().unwrap();
    let p = plugin(&tmp, UiPrefsConfig::default());

    let nodes = payload_as::<Vec<VdfsItem>>(
        vdfs(&p, &vctx(), "", vdfs_list::Request::default())
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].node.name, PLUGIN_FILE);
    assert_eq!(
        nodes[0].node.ext.as_deref(),
        Some(symbio_plugin_api::VDFS_EXT_FORM)
    );
}

/// 写入 → 配置槽更新 → 落盘 → 读回一致
#[tokio::test]
async fn write_updates_slot_and_persists() {
    let tmp = TempDir::new().unwrap();
    let p = plugin(&tmp, UiPrefsConfig::default());
    let ctx = manager_vctx();

    let mut value = serde_json::to_value(UiPrefsConfig::default()).unwrap();
    value["theme"] = serde_json::json!("dark");
    value["font_size"] = serde_json::json!("large");
    value["volume"] = serde_json::json!(0.8);
    let content = VdfsContent::text(value.to_string()).with_mime("application/json");
    vdfs(&p, &ctx, PLUGIN_FILE, vdfs_write::Request { content })
        .await
        .unwrap();

    assert_eq!(p.config.read().await.theme, "dark");
    assert_eq!(p.config.read().await.font_size, "large");
    assert_eq!(p.config.read().await.volume, 0.8);
    assert!(
        tmp.path()
            .join(crate::PLUGIN_ID_UI_PREFS)
            .join(PLUGIN_FILE)
            .exists(),
        "配置必须落盘，重启后可重建权威值"
    );

    let text = payload_as::<VdfsContent>(
        vdfs(&p, &ctx, PLUGIN_FILE, vdfs_read::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap()
    .as_text()
    .unwrap_or_default()
    .to_string();
    assert!(text.contains("\"dark\""));
    assert!(text.contains("\"large\""));
}

#[tokio::test]
async fn config_mutation_requires_a_trusted_manager() {
    let tmp = TempDir::new().unwrap();
    let p = plugin(&tmp, UiPrefsConfig::default());
    for caller in [None, Some(VdfsCaller::Model)] {
        let host = Arc::new(PluginSimpleRequest::new(None, None)) as Arc<dyn PluginInvokeRequest>;
        if let Some(caller) = caller {
            host.set(VDFS_CALLER, caller);
        }
        let err = vdfs(
            &p,
            &host,
            PLUGIN_FILE,
            vdfs_write::Request {
                content: VdfsContent::text(r#"{"theme":"dark"}"#),
            },
        )
        .await
        .unwrap_err();
        let kind = format!("{:?}", plugin_error_as_vdfs(err));
        assert!(kind.contains("Forbidden"), "{kind}");
        assert_eq!(p.config.read().await.theme, "light");
        assert!(!tmp
            .path()
            .join(crate::PLUGIN_ID_UI_PREFS)
            .join(PLUGIN_FILE)
            .exists());
    }
}

/// 无效写入被定义拒绝：配置槽与磁盘都不动
#[tokio::test]
async fn invalid_write_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let p = plugin(&tmp, UiPrefsConfig::default());
    let ctx = manager_vctx();

    let mut value = serde_json::to_value(UiPrefsConfig::default()).unwrap();
    value["theme"] = serde_json::json!("neon");
    let content = VdfsContent::text(value.to_string()).with_mime("application/json");
    assert!(vdfs(&p, &ctx, PLUGIN_FILE, vdfs_write::Request { content })
        .await
        .is_err());
    assert_eq!(p.config.read().await.theme, "light");
}

/// 配置型挂载点：不进侧边栏（入口在插件管理的外观分区）
#[test]
fn metadata_is_hidden() {
    let m = UiPrefsPlugin::metadata();
    assert_eq!(m.id, crate::PLUGIN_ID_UI_PREFS);
    assert!(m.hidden, "重复入口会让人不知道该点哪一个");
}

/// 无自有协议路由
#[tokio::test]
async fn plugin_has_no_own_routes() {
    let p = plugin(&TempDir::new().unwrap(), UiPrefsConfig::default());
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    let err = p
        .route("ui_prefs/whatever".to_string(), ctx)
        .await
        .unwrap_err();
    assert!(format!("{err:?}").contains("VDFS"));
}
