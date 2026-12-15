//! 心跳配置资源的静态判据（契约与视图）。

use super::*;
use serde_json::json;

#[test]
fn view_matches_config_slots() {
    let hb = HeartbeatConfig {
        enabled: true,
        interval_seconds: 60,
        prompt: "巡检".into(),
        include_history: false,
    };
    let v = hb.view();
    assert_eq!(v["enabled"], json!(true));
    assert_eq!(v["interval_seconds"], json!(60));
    assert_eq!(v["prompt"], json!("巡检"));
    assert_eq!(v["include_history"], json!(false));
}

#[test]
fn config_node_carries_contract_and_read_write_access() {
    let node = config_node();
    assert_eq!(node.name, "config");
    assert_eq!(node.access, symbio_plugin_api::VdfsAccess::READ_WRITE);
    assert!(
        !node.deletable,
        "心跳配置不可删除：节点要关掉机制默认的删除入口"
    );
    let contract = node.schema_contract().expect("自描述契约");
    assert!(contract["own"]["properties"]["action"]["enum"]
        .as_array()
        .is_some_and(|a| a.contains(&json!("set")) && a.contains(&json!("cancel"))));
}

#[test]
fn address_uses_the_plugin_mount() {
    assert!(config_adr().ends_with("heartbeat/config"));
}
