//! `crates/symbio-plugin-vdfs/src/protocol.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。
//!
//! 请求形状（`vdfs.*` 动作契约）归契约层并有各自的测试；本文件只剩**响应**形状
//! （tree / edit / search 三个访问层组合操作的回包），用例随实现收敛到这里。

use super::*;

/// 截断回执的文案口径只有一处（`finish`）：不截断时静默，截断时自带续查指引
#[test]
fn finish_is_quiet_when_complete_and_guided_when_truncated() {
    let done = VdfsTreeResponse::finish(vec![], false, vec![], 500, ".vdfsv2/docs");
    assert!(!done.truncated);
    assert!(done.pending.is_empty());
    assert!(
        done.message.is_empty(),
        "未截断不得输出任何提示，避免模型误读"
    );

    let truncated = VdfsTreeResponse::finish(
        vec![],
        true,
        vec![".vdfsv2/docs/adr".to_string()],
        500,
        ".vdfsv2/docs",
    );
    assert!(truncated.truncated);
    // pending 语义：因配额耗尽没展开的目录原样回传——续查地址由生产者给，不靠消费者猜
    assert_eq!(truncated.pending, vec![".vdfsv2/docs/adr".to_string()]);
    assert!(truncated.message.contains("树已截断"));
    assert!(truncated.message.contains("500"));
    assert!(
        truncated.message.contains("pending"),
        "文案要点名 pending 字段"
    );
    assert!(
        truncated.message.contains("vdfs_list"),
        "续查统一推荐逐目录列取"
    );
    assert!(truncated.message.contains("不要"), "显式禁止按输出猜子路径");
    // 截断态下 message / pending 必须序列化出来（skip_serializing_if 只作用于空值）
    let v = serde_json::to_value(&truncated).unwrap();
    assert_eq!(
        v["pending"],
        serde_json::json!([".vdfsv2/docs/adr"]),
        "pending 不回传，模型只能猜——这是那次零产出会话的根因"
    );
    assert!(v.get("message").is_some());
}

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
        results: vec![".vdfsv2/x/a.txt".to_string()],
        truncated: false,
    };
    let v = serde_json::to_value(&plain).unwrap();
    assert_eq!(v["results"], serde_json::json!([".vdfsv2/x/a.txt"]));
    assert_eq!(v["truncated"], serde_json::json!(false));

    let back: VdfsSearchResult = serde_json::from_value(v).unwrap();
    assert_eq!(back.results, vec![".vdfsv2/x/a.txt".to_string()]);
    assert!(!back.truncated, "缺省 = 未截断");
}
