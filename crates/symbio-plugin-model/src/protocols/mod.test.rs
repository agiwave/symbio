//! `crates/symbio-plugin-model/src/protocols/mod.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;

/// SSE 载荷解析必须容忍「那个空格在不在」与行尾 `\r`——
/// 严格匹配 `"data: "` 的后果不是报错而是**静默空流**（连 `[DONE]` 都匹配不上）。
#[test]
fn sse_data_tolerates_missing_space_and_trailing_cr() {
    assert_eq!(sse_data("data: {\"a\":1}"), Some("{\"a\":1}"));
    assert_eq!(sse_data("data:{\"a\":1}"), Some("{\"a\":1}"));
    assert_eq!(sse_data("data:\t{\"a\":1}"), Some("{\"a\":1}"));
    assert_eq!(sse_data("data: {\"a\":1}\r"), Some("{\"a\":1}"));
    assert_eq!(sse_data("data: [DONE]"), Some("[DONE]"));
    assert_eq!(sse_data("data:[DONE]"), Some("[DONE]"));
}

/// 非数据行必须仍然返回 None（否则会被当成 JSON 去解析）
#[test]
fn sse_data_rejects_non_data_lines() {
    assert_eq!(sse_data("event: message_start"), None);
    assert_eq!(sse_data(""), None);
    assert_eq!(sse_data(": keep-alive"), None);
    assert_eq!(sse_data("{\"error\":1}"), None);
    assert_eq!(sse_data("data"), None);
}

/// 连接测试的等待上限跟随 Provider 的 `timeout_secs`，并封顶 120s。
///
/// 固定 10s 会把本地模型的冷加载判成网络故障；不封顶则服务端会比前端
/// 的动作超时更晚放弃，用户先看到前端超时。
#[test]
fn probe_timeout_follows_config_and_is_capped() {
    let mut cfg = ModelProviderConfig {
        timeout_secs: 300,
        ..Default::default()
    };
    assert_eq!(probe_timeout(&cfg), std::time::Duration::from_secs(120));

    cfg.timeout_secs = 45;
    assert_eq!(probe_timeout(&cfg), std::time::Duration::from_secs(45));

    cfg.timeout_secs = 0;
    assert_eq!(probe_timeout(&cfg), std::time::Duration::ZERO);
}

#[test]
fn registered_protocol_ids_resolve_to_themselves() {
    assert_eq!(
        resolve_protocol_id(MODEL_PROTOCOL_OPENAI_CHAT),
        Some(MODEL_PROTOCOL_OPENAI_CHAT)
    );
    assert_eq!(
        resolve_protocol_id(MODEL_PROTOCOL_OPENAI_RESPONSES),
        Some(MODEL_PROTOCOL_OPENAI_RESPONSES)
    );
    assert_eq!(
        resolve_protocol_id(MODEL_PROTOCOL_ANTHROPIC_MESSAGES),
        Some(MODEL_PROTOCOL_ANTHROPIC_MESSAGES)
    );
    assert_eq!(
        resolve_protocol_id(MODEL_PROTOCOL_GEMINI_API),
        Some(MODEL_PROTOCOL_GEMINI_API)
    );
}

/// 未识别值**不兜底**：写错的配置必须在保存 / 收集期可见，而不是悄悄变成
/// `openai_chat` 请求体（兜底反转）。短别名属历史兼容（SP-003 §6 已禁），同样不认。
#[test]
fn unknown_protocol_is_rejected_not_defaulted() {
    for bad in [
        "bogus",
        "",
        "OpenAI",
        "anthropic-messages",
        "chat",
        "responses",
        "anthropic",
        "gemini",
    ] {
        assert_eq!(
            resolve_protocol_id(bad),
            None,
            "「{bad}」不该被解析成任何协议"
        );
    }
}
