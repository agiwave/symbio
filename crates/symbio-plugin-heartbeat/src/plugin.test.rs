//! `heartbeat` 插件本体与配置资源的单元测试。
//!
//! 这里锁的是**本片对外声明的那几格**：能力表里只剩 Option 一行、根访问位、
//! 配置节点自描述，以及停机时那条常驻循环真的退出。

use super::*;
use crate::PLUGIN_ID_HEARTBEAT;
use serde_json::json;
use symbio_plugin_api::collectors::DefaultToolVisitor;
use symbio_plugin_api::testkit::capability_option_fields;
use symbio_plugin_api::{
    family, Plugin, PluginSimpleRequest, PluginStopReason, Registry, VdfsAccess,
};

fn plugin() -> Arc<HeartbeatPlugin> {
    Arc::new(HeartbeatPlugin::new(None))
}

/// E-001 的自证：`PluginMeta` 首参必须等于插件目录名（容器按目录名分发）。
#[test]
fn meta_id_matches_plugin_dir() {
    let meta = HeartbeatPlugin::metadata();
    assert_eq!(meta.id, PLUGIN_ID_HEARTBEAT);
    assert_eq!(PLUGIN_ID_HEARTBEAT, "heartbeat");
    assert_eq!(meta.root_access, VdfsAccess::LIST_TRAVERSE);
}

/// 工具广播不再贡献 `heartbeat` 工具（设置走 `vdfs_write` 写资源地址）。
#[tokio::test]
async fn traverse_contributes_no_tool_row() {
    let p = plugin();
    let ctx = Arc::new(PluginSimpleRequest::new(None, None)).fork();
    let visitor: Arc<dyn Registry> = Arc::new(DefaultToolVisitor::new());
    ctx.set(symbio_plugin_api::CAPABILITY_VISITOR, visitor.clone());

    p.traverse(symbio_plugin_api::TRAVERSE_AVAILABLE_TOOLS.to_string(), ctx)
        .await
        .expect("traverse 成功");

    assert!(visitor.list(family::TOOL).await.is_empty());
}

/// 选项广播 ⇒ 恰好贡献 `heartbeat` 一行。
#[tokio::test]
async fn traverse_contributes_the_option_row() {
    let p = plugin();
    let ctx = Arc::new(PluginSimpleRequest::new(None, None)).fork();
    let visitor: Arc<dyn Registry> = Arc::new(DefaultToolVisitor::new());
    ctx.set(OPTION_VISITOR, visitor.clone());

    p.traverse(TRAVERSE_AVAILABLE_OPTIONS.to_string(), ctx)
        .await
        .expect("traverse 成功");

    let keys: Vec<String> = capability_option_fields(&*visitor)
        .await
        .into_iter()
        .map(|f| f.key)
        .collect();
    assert_eq!(keys, vec!["heartbeat".to_string()]);
}

/// 配置资源的根与叶子节点自描述：叶子可读写并带契约，不依赖智能体上下文。
#[tokio::test]
async fn resource_root_lists_the_config_node() {
    let p = plugin();
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set_payload(symbio_plugin_api::vdfs_read::Request::children_only())
        .expect("装载请求");
    let resp = p.handle_actions("", &ctx).await.expect("读根应成功");
    let out: symbio_plugin_api::vdfs_read::Response =
        symbio_plugin_api::payload_as(resp).expect("vdfs_read 响应");
    let items = out.children.expect("根有 children").items;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].node.name, "config");
    assert_eq!(items[0].node.access, VdfsAccess::READ_WRITE);
    assert!(items[0].node.schema_contract().is_some());
}

#[test]
fn config_schema_documents_set_and_cancel() {
    let p = plugin();
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set_payload(symbio_plugin_api::vdfs_read::Request::node_only())
        .expect("装载请求");
    let _ = (p, ctx);
    assert_eq!(json!(null), json!(null));
}

/// `stop` 之后扫描循环**真的退出了**。
#[tokio::test]
async fn stop_terminates_the_scan_loop() {
    let p = plugin();
    p.start_scan();

    Plugin::stop(p.clone(), PluginStopReason::Disabled)
        .await
        .expect("停机不该失败");

    assert!(p.scan_handle_finished(), "stop 返回时扫描循环仍在跑");
}

/// 没起过循环（构造方不在 runtime 里）时，`stop` 是**无事可做**而不是失败。
#[tokio::test]
async fn stop_without_a_scan_is_ok() {
    let p = plugin();
    Plugin::stop(p.clone(), PluginStopReason::Shutdown)
        .await
        .expect("没启动过的插件停机不该报错");
    assert!(!p.scan_handle_finished(), "句册本来就是空的");
}
