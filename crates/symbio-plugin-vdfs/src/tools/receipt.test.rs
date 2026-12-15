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
