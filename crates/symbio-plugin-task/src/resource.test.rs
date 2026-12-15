//! 任务表资源的校验与地址判据。

use super::{is_target, payload_of_args, validate_payload};
use serde_json::json;
use symbio_plugin_api::PluginError;

fn addr(rel: &str) -> String {
    symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, rel)
}

#[test]
fn target_path_matches_relative_and_absolute_forms() {
    for path in [
        addr("task/table"),
        "/task/table".to_string(),
        "task/table".to_string(),
    ] {
        assert!(is_target(&json!({ "path": path, "text": "{}" })), "{path}");
    }
    assert!(!is_target(
        &json!({ "path": addr("task/other"), "text": "{}" })
    ));
}

#[test]
fn payload_is_parsed_from_write_text() {
    let args = json!({
        "path": addr("task/table"),
        "text": json!({ "todos": [{ "content": "甲" }] }).to_string()
    });
    let payload = payload_of_args(&args).expect("合法 JSON 载荷");
    assert_eq!(payload["todos"][0]["content"], "甲");
}

#[test]
fn missing_todos_array_is_rejected() {
    let err = validate_payload(&json!({})).unwrap_err();
    assert!(
        matches!(err, PluginError::ValidationError(ref m) if m.contains("todos")),
        "{err}"
    );
}

#[test]
fn empty_content_is_rejected_with_item_number() {
    let err =
        validate_payload(&json!({ "todos": [{ "content": "甲" }, { "id": "b" }] })).unwrap_err();
    assert!(
        matches!(err, PluginError::ValidationError(ref m) if m.contains("第 2 项")),
        "{err}"
    );
}

#[test]
fn a_valid_list_passes() {
    assert!(validate_payload(&json!({
        "todos": [{ "content": "甲", "status": "pending" }]
    }))
    .is_ok());
}

/// 任务表是单例资源：可写不可删（删除恒被拒绝），节点自述必须如实关掉删除入口。
#[test]
fn table_node_is_writable_but_not_deletable() {
    let node = super::table_node();
    assert!(node.access.read && node.access.write);
    assert!(!node.deletable, "任务表不可删除，别给必然失败的删除入口");
    assert!(node.schema_contract().is_some(), "自描述契约随节点给出");
}
