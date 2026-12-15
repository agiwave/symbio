//! 资源入参的判据：`term` / `definition` 都必须是非空字符串且在声明上界内。

use super::{extract_pair, parse_definition};
use serde_json::json;
use symbio_plugin_api::PluginError;

#[test]
fn a_valid_pair_is_accepted_and_trimmed() {
    let args = json!({ "term": "  债  ", "definition": "  尚未闭合的一笔义务  " });
    assert_eq!(extract_pair(&args).unwrap(), ("债", "尚未闭合的一笔义务"));
}

/// 术语定义是单例资源：可写不可删（术语可覆盖，没有「删掉定义」），
/// 节点自述必须如实关掉机制默认的删除入口。
#[test]
fn define_node_is_writable_but_not_deletable() {
    let node = super::define_node();
    assert!(node.access.read && node.access.write);
    assert!(!node.deletable, "术语定义不可删除，别给必然失败的删除入口");
    assert!(node.schema_contract().is_some(), "自描述契约随节点给出");
}

#[test]
fn a_missing_term_is_rejected() {
    let args = json!({ "definition": "尚未闭合的一笔义务" });
    assert!(matches!(
        extract_pair(&args),
        Err(PluginError::ValidationError(_))
    ));
}

#[test]
fn a_blank_definition_is_rejected() {
    let args = json!({ "term": "债", "definition": "   " });
    assert!(matches!(
        extract_pair(&args),
        Err(PluginError::ValidationError(_))
    ));
}

#[test]
fn a_non_string_term_is_rejected() {
    let args = json!({ "term": 42, "definition": "尚未闭合的一笔义务" });
    assert!(matches!(
        extract_pair(&args),
        Err(PluginError::ValidationError(_))
    ));
}

#[test]
fn an_overlong_definition_is_rejected() {
    let long = "字".repeat(super::MAX_DEFINITION_CHARS + 1);
    let args = json!({ "term": "债", "definition": long });
    assert!(matches!(
        extract_pair(&args),
        Err(PluginError::ValidationError(_))
    ));
}

#[test]
fn invalid_json_text_is_rejected() {
    assert!(matches!(
        parse_definition("{not json"),
        Err(PluginError::ValidationError(_))
    ));
}
