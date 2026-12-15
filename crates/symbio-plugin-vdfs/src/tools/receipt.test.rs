//! 工具回执形状的判据：结果只出现一次、不变量字段不重复、失败走错误不带 success。

use super::*;
use crate::limits::MAX_SEARCH_RESULTS;

fn result(results: Vec<&str>, truncated: bool) -> VdfsSearchResult {
    VdfsSearchResult {
        results: results.into_iter().map(str::to_string).collect(),
        truncated,
    }
}

#[test]
fn search_receipt_lists_results_once_and_summarises_in_message() {
    let r = SearchReceipt::from_result(result(vec!["b.rs", "a.rs"], false));
    assert_eq!(r.results, vec!["a.rs", "b.rs"], "结果排序后只放 results");
    assert!(!r.truncated);
    assert_eq!(r.message, "匹配 2 个");
    assert!(
        !r.message.contains("a.rs") && !r.message.contains("b.rs"),
        "message 不再重复结果列表（同一信息两份占双倍 token）：{}",
        r.message
    );
}

#[test]
fn search_receipt_reports_truncation_without_repeating_paths() {
    let r = SearchReceipt::from_result(result(vec!["a.rs"], true));
    assert!(r.truncated);
    assert_eq!(r.results, vec!["a.rs"]);
    assert!(
        r.message.contains("截断") && r.message.contains("1"),
        "截断提示要报出显示了多少个：{}",
        r.message
    );
    assert!(!r.message.contains("a.rs"));
}

#[test]
fn search_receipt_guards_against_oversized_lists() {
    let many: Vec<String> = (0..MAX_SEARCH_RESULTS + 5)
        .map(|i| format!("f{i}.rs"))
        .collect();
    let r = SearchReceipt::from_result(VdfsSearchResult {
        results: many,
        truncated: false,
    });
    assert_eq!(r.results.len(), MAX_SEARCH_RESULTS);
    assert!(r.truncated, "越界清单必须被截断并如实标记");
}

#[test]
fn search_receipt_says_so_when_nothing_matches() {
    let r = SearchReceipt::from_result(result(vec![], false));
    assert!(r.results.is_empty());
    assert_eq!(r.message, "未找到匹配的文件。");
}

#[test]
fn write_and_delete_receipts_carry_no_always_true_success_field() {
    let write = serde_json::to_value(WriteReceipt::new("a.md", true, false)).unwrap();
    assert!(write.get("success").is_none(), "失败走错误，成功即回执");
    assert_eq!(write["path"], "a.md");
    assert_eq!(write["created"], true);

    let delete = serde_json::to_value(DeleteReceipt::new("a.md")).unwrap();
    assert!(delete.get("success").is_none());
    assert_eq!(delete["message"], "已删除 a.md");

    let edit = serde_json::to_value(EditReceipt::new("a.md", 1, None)).unwrap();
    assert!(edit.get("success").is_none());
    assert_eq!(edit["replaced"], 1);
}

/// LLM 读取路径下 `node.schema` 只留机制契约：有 contract 就只回 contract，
/// 纯呈现节点（无契约）回 None。呈现定义（sections/presets 等前端表单布局）对
/// LLM 读取是噪声，且随每个节点重复下发；`new_type.schema` 不在此列（新建引导靠它）。
#[test]
fn read_receipt_keeps_only_contract_from_node_schema() {
    use symbio_plugin_api::VdfsAccess;

    // 有契约：只回 contract，丢弃同级的呈现定义。
    let mut node = symbio_plugin_api::VdfsNode::file("cfg", "配置", VdfsAccess::READ_WRITE);
    node.schema = Some(serde_json::json!({
        "sections": [{"title": "基本", "fields": []}],
        "presets": [{"id": "openai"}, {"id": "anthropic"}],
        "contract": {"own": {"properties": {"term": {}}}},
    }));
    let receipt = ReadReceipt::new("x".into(), node).into_value().unwrap();
    let schema = receipt["node"]["schema"].as_object().unwrap();
    assert_eq!(
        schema.keys().collect::<Vec<_>>(),
        vec!["contract"],
        "只留契约，呈现定义（sections/presets）剥离：{schema:?}"
    );
    assert!(schema["contract"]["own"]["properties"]["term"].is_object());

    // 纯呈现节点（无契约）：schema 整体省略，不落 null 键。
    let mut bare = symbio_plugin_api::VdfsNode::file("model", "模型", VdfsAccess::READ_WRITE);
    bare.schema = Some(serde_json::json!({"sections": [], "presets": []}));
    let receipt = ReadReceipt::new("y".into(), bare).into_value().unwrap();
    assert!(
        receipt["node"].get("schema").is_none(),
        "纯呈现节点省略 schema（缺省即无），不压成 null：{}",
        receipt["node"]
    );

    // 本就没有 schema：保持不变。
    let plain = symbio_plugin_api::VdfsNode::file("f", "F", VdfsAccess::READ);
    let receipt = ReadReceipt::new("z".into(), plain).into_value().unwrap();
    assert!(receipt["node"].get("schema").is_none());
}
