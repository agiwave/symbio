//! `response.rs` 的单元测试：组合响应形状。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。
//!
//! 请求形状（`vdfs.*` 动作契约）归契约层并有各自的测试；本文件只剩**响应**形状
//! （edit / search 两个访问层组合操作的回包），用例随实现收敛到这里。

use super::*;

/// `vdfs.edit` 回包：`replaced` 是唯一结果位，`message` 只在需要解释时才上线
#[test]
fn edit_response_keeps_replaced_and_hides_empty_message() {
    let edited = VdfsEditResponse {
        replaced: 2,
        message: Some("替换了 2 处".to_string()),
    };
    let v = serde_json::to_value(&edited).unwrap();
    assert_eq!(v["replaced"], serde_json::json!(2));
    assert_eq!(v["message"], serde_json::json!("替换了 2 处"));

    // 0 = 内容已为最新（跳过而非失败）；message 缺省不序列化
    let skipped = VdfsEditResponse::default();
    assert_eq!(skipped.replaced, 0);
    assert!(skipped.message.is_none());
    let v = serde_json::to_value(&skipped).unwrap();
    assert_eq!(v["replaced"], serde_json::json!(0));
    assert!(v.get("message").is_none(), "None 不上线");
    let back: VdfsEditResponse = serde_json::from_value(v).unwrap();
    assert_eq!(back.replaced, 0);
    assert_eq!(back.message, None);
}

/// `vdfs.search` 回包：结果与请求地址同坐标系；`truncated` 缺省即 false
#[test]
fn search_result_defaults_to_untruncated() {
    let plain = VdfsSearchResult {
        results: vec!["vap://x/a.txt".to_string()],
        truncated: false,
    };
    let v = serde_json::to_value(&plain).unwrap();
    assert_eq!(v["results"], serde_json::json!(["vap://x/a.txt"]));
    assert_eq!(v["truncated"], serde_json::json!(false));

    let back: VdfsSearchResult = serde_json::from_value(v).unwrap();
    assert_eq!(back.results, vec!["vap://x/a.txt".to_string()]);
    assert!(!back.truncated, "缺省 = 未截断");
}
