//! `types` 模块的单元测试。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`，见 `CONTRIBUTING.md`）：
//! `types.rs` 只保留生产代码，测试全部放本文件。

use super::*;
use serde_json::json;

/// 身份写 `principal`夹具模仿的是**落库面**的消息，`role` 只是读侧残留格。
fn principal_for(
    role: symbio_platform::kernel::chat::chat_node::NodeRole,
) -> symbio_platform::kernel::chat::principal::Principal {
    use symbio_platform::kernel::chat::principal::Principal;
    match role {
        symbio_platform::kernel::chat::chat_node::NodeRole::User => {
            Principal::from_adr(symbio_plugin_api::PRINCIPAL_USER)
        }
        symbio_platform::kernel::chat::chat_node::NodeRole::Assistant => {
            Principal::from_adr(symbio_plugin_api::PRINCIPAL_MAIN)
        }
        symbio_platform::kernel::chat::chat_node::NodeRole::Tool => Principal::from_adr(
            symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "legacy/unknown"),
        ),
        symbio_platform::kernel::chat::chat_node::NodeRole::System => Principal::from_adr(
            symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "system/local"),
        ),
    }
}

fn user_msg(text: &str) -> ChatNode {
    use symbio_platform::kernel::chat::chat_node as cm;
    ChatNode {
        id: "m1".into(),
        principal: Some(principal_for(cm::NodeRole::User)),
        content: Some(cm::MessageContent::Text(text.into())),
        ..Default::default()
    }
}

#[test]
fn derive_title_uses_agent_name_and_short_id_not_content() {
    let mut s = Agent::new("sess-123");
    s.messages = vec![user_msg("你现在有哪些能力？\n这是消息正文")];
    assert_eq!(derive_agent_title(&s), "智能体 · sess-1");

    // 绑定了具体智能体时用它的名字；地址形式只取末段
    s.metadata = json!({ "principal_adr": crate::identity::agent_adr("fullstack-dev") });
    assert_eq!(derive_agent_title(&s), "fullstack-dev · sess-1");

    // 名字与短码都不从消息来：换掉整段对话，标题不变
    s.messages = vec![user_msg("完全不同的内容")];
    assert_eq!(derive_agent_title(&s), "fullstack-dev · sess-1");
}

#[test]
fn derive_title_handles_blank_binding_and_empty_id() {
    let mut s = Agent::new("s");
    s.metadata = json!({ "principal_adr": "  " });
    assert_eq!(derive_agent_title(&s), "智能体 · s");

    let blank = Agent::new("");
    assert_eq!(derive_agent_title(&blank), "智能体");
}

#[test]
fn display_title_prefers_explicit_metadata_title() {
    let mut s = Agent::new("sess-123");
    s.messages = vec![user_msg("帮我查天气")];
    assert_eq!(s.display_title(), "智能体 · sess-1");
    s.metadata = json!({ "title": "自定义名" });
    assert_eq!(s.display_title(), "自定义名");
    s.metadata = json!({ "title": "   " });
    assert_eq!(s.display_title(), "智能体 · sess-1", "空标题不算显式命名");
}

fn assistant_msg(text: &str) -> ChatNode {
    use symbio_platform::kernel::chat::chat_node as cm;
    ChatNode {
        id: "a1".into(),
        principal: Some(principal_for(cm::NodeRole::Assistant)),
        content: Some(cm::MessageContent::Text(text.into())),
        ..Default::default()
    }
}

fn legacy_text_pair() -> [ChatNode; 2] {
    serde_json::from_value(json!([
        { "id": "legacy-user", "role": "user", "content": "旧问题" },
        { "id": "legacy-assistant", "role": "assistant", "content": "旧回答" },
    ]))
    .expect("合法 rootless legacy 文本应可反序列化")
}

#[test]
fn summary_takes_last_assistant_reply() {
    // 摘要 = 最新一条**助手**回复（标题给用户最后说的话，摘要给助手最后的回答）
    let msgs = vec![
        assistant_msg("早先的回答"),
        user_msg("新的问题"),
        assistant_msg("最新的回答\n它的第二行"),
    ];
    assert_eq!(derive_agent_summary(&msgs).as_deref(), Some("最新的回答"));
}

#[test]
fn summary_ignores_user_messages() {
    // 只有提问、还没有回答 ⇒ 没有摘要可给（那句提问已经在标题里了）
    assert_eq!(derive_agent_summary(&[user_msg("只有提问")]), None);
}

#[test]
fn summary_skips_textless_assistant_messages() {
    use symbio_platform::kernel::chat::chat_node as cm;
    // 纯工具调用 / 推理消息没有正文：继续往前找最近一条**有文本**的回复
    let tool_only = ChatNode {
        id: "t1".into(),
        principal: Some(principal_for(cm::NodeRole::Assistant)),
        content: None,
        ..Default::default()
    };
    let msgs = vec![assistant_msg("有文本的回复"), user_msg("再问"), tool_only];
    assert_eq!(derive_agent_summary(&msgs).as_deref(), Some("有文本的回复"));
}

// ==================== merge_metadata_object ====================
//
// 会话 metadata 有**两个**写入入口：`agent/update` 路由（CLI 用）与
// `VdfsProvider::write`（前端用）。下面这几例锁住的是**语义**本身——两处共用
// 同一份实现，因此这些断言同时是两条路径的契约。

#[test]
fn merge_metadata_is_shallow_and_keeps_untouched_keys() {
    let mut s = Agent::new("s1");
    let principal_adr = crate::identity::agent_adr("x");
    s.metadata = json!({ "workdir": "/a", "principal_adr": principal_adr });

    s.merge_metadata_object(&json!({ "metadata": { "workdir": "/b" } }));

    // 提到的键被覆盖，没提到的键**保持不变**（这正是"浅合并"的全部含义）
    assert_eq!(s.metadata["workdir"], json!("/b"));
    assert_eq!(s.metadata["principal_adr"], json!(principal_adr));
}

#[test]
fn merge_metadata_absent_field_leaves_metadata_alone() {
    let mut s = Agent::new("s1");
    s.metadata = json!({ "workdir": "/a" });

    // 只给 title、不给 metadata ⇒ metadata 一个键都不该被动
    s.merge_metadata_object(&json!({ "title": "新名字" }));

    assert_eq!(s.metadata["workdir"], json!("/a"));
    assert_eq!(s.metadata["title"], json!("新名字"));
}

#[test]
fn merge_metadata_non_object_replaces_wholesale() {
    let mut s = Agent::new("s1");
    s.metadata = json!({ "workdir": "/a" });

    // 非对象无法"逐键合并"⇒ 整体替换（与旧 `invoke_update` 的兜底分支一致）
    s.merge_metadata_object(&json!({ "metadata": null }));
    assert_eq!(s.metadata, json!(null));

    // 反向：自身不是对象时也整体替换（否则合并无处落笔）
    let mut s2 = Agent::new("s2");
    s2.metadata = json!("不是对象");
    s2.merge_metadata_object(&json!({ "metadata": { "k": 1 } }));
    assert_eq!(s2.metadata, json!({ "k": 1 }));
}

#[test]
fn merge_metadata_writes_empty_title_verbatim() {
    let mut s = Agent::new("s1");
    s.metadata = json!({ "title": "旧名字" });

    // 本方法**不做**空串判定：空标题是"显式清空"还是"忽略"由使用方决定，
    // 它只负责忠实写入。（新建会话时"路径名 vs 显式 title"的优先级是另一件事，
    // 在 `VdfsProvider::write` 的 create 分支里。）
    s.merge_metadata_object(&json!({ "title": "" }));
    assert_eq!(s.metadata["title"], json!(""));

    // 非字符串 title（如 null）不写 —— 类型不对就不该污染 metadata
    let mut s2 = Agent::new("s2");
    s2.merge_metadata_object(&json!({ "title": null }));
    assert!(s2.metadata.get("title").is_none());
}

#[test]
fn merge_metadata_empty_object_is_a_noop() {
    let mut s = Agent::new("s1");
    s.metadata = json!({ "workdir": "/a", "title": "旧" });

    s.merge_metadata_object(&json!({}));

    // 什么都不给的写入不该有任何副作用（否则"空写入"会变成清空）
    assert_eq!(s.metadata, json!({ "workdir": "/a", "title": "旧" }));
}

/// 写方（模型执行体）把 `context` 交在终答载荷上后，重建出来的 Turn 骨架能让
/// 读侧读到水位——这是「链在」的那一节；读方本身只是投影。
#[test]
fn summary_skips_failed_and_internal_assistant_text() {
    use symbio_platform::kernel::chat::chat_node as cm;
    let mut failed = assistant_msg("请求失败，请稍后重试");
    failed.status = Some(cm::NodeStatus::Failed);
    failed.error = Some("上游不可用".into());
    let mut internal = assistant_msg("内部摘要");
    internal.meta = Some(json!({ "exclude_from_context": true }));
    let mut reasoning = assistant_msg("思考过程");
    reasoning.msg_type = Some(cm::NodeKind::Notice);
    reasoning.meta = Some(json!({ "style_tag": cm::CHAT_STYLE_TAG_REASONING }));

    assert_eq!(
        derive_agent_summary(&[
            assistant_msg("真正的回答"),
            user_msg("再问"),
            failed,
            internal,
            reasoning
        ]),
        Some("真正的回答".into())
    );
}

#[test]
fn first_exchange_requires_a_successful_text_reply_in_the_same_round() {
    use symbio_platform::kernel::chat::chat_node as cm;
    let user = user_msg("第一问");
    let mut reply = assistant_msg("第一答");
    reply.parent_id = Some(user.id.clone());
    reply.msg_type = Some(cm::NodeKind::Body);
    reply.status = Some(cm::NodeStatus::Completed);

    assert!(!has_first_exchange(std::slice::from_ref(&user)));
    let mut unrelated = assistant_msg("不属于这一轮");
    unrelated.parent_id = Some("another-root".into());
    unrelated.msg_type = Some(cm::NodeKind::Body);
    unrelated.status = Some(cm::NodeStatus::Completed);
    assert!(!has_first_exchange(&[user.clone(), unrelated]));
    assert!(has_first_exchange(&[user.clone(), reply.clone()]));

    reply.content = Some(cm::MessageContent::Text("  ".into()));
    assert!(!has_first_exchange(&[user.clone(), reply.clone()]));
    reply.content = Some(cm::MessageContent::Text("第一答".into()));
    reply.status = Some(cm::NodeStatus::Failed);
    assert!(!has_first_exchange(&[user, reply]));
}

#[test]
fn first_exchange_accepts_adjacent_rootless_legacy_text() {
    use symbio_platform::kernel::chat::chat_node as cm;

    let legacy = legacy_text_pair();
    assert!(has_first_exchange(&legacy));

    let mut separated = legacy.to_vec();
    separated.insert(1, ChatNode::default());
    assert!(!has_first_exchange(&separated), "兼容只认相邻文本");

    let mut modern_rootless = legacy;
    modern_rootless[1].msg_type = Some(cm::NodeKind::Body);
    modern_rootless[1].status = Some(cm::NodeStatus::Completed);
    assert!(
        !has_first_exchange(&modern_rootless),
        "现代有类型回复仍必须挂到同一用户根下"
    );
}

#[test]
fn first_exchange_legacy_compatibility_still_rejects_non_conversation_nodes() {
    use symbio_platform::kernel::chat::chat_node as cm;

    let legacy = legacy_text_pair();
    let mut reply = legacy[1].clone();
    reply.msg_type = Some(cm::NodeKind::Notice);
    reply.meta = Some(json!({ "style_tag": cm::CHAT_STYLE_TAG_REASONING }));
    assert!(!has_first_exchange(&[legacy[0].clone(), reply]));

    let mut reply = legacy[1].clone();
    reply.meta = Some(json!({ "style_tag": cm::CHAT_STYLE_TAG_REASONING }));
    assert!(!has_first_exchange(&[legacy[0].clone(), reply]));

    let mut reply = legacy[1].clone();
    reply.msg_type = Some(cm::NodeKind::Skeleton);
    reply.meta = Some(json!({ "style_tag": cm::CHAT_STYLE_TAG_TOOL }));
    assert!(!has_first_exchange(&[legacy[0].clone(), reply]));

    let mut reply = legacy[1].clone();
    reply.meta = Some(json!({ "style_tag": cm::CHAT_STYLE_TAG_TOOL }));
    assert!(!has_first_exchange(&[legacy[0].clone(), reply]));

    let mut reply = legacy[1].clone();
    reply.meta = Some(json!({ "exclude_from_context": true }));
    assert!(!has_first_exchange(&[legacy[0].clone(), reply]));

    let mut reply = legacy[1].clone();
    reply.status = Some(cm::NodeStatus::Failed);
    assert!(!has_first_exchange(&[legacy[0].clone(), reply]));

    let mut user = legacy[0].clone();
    user.meta = Some(json!({ "compacted": true }));
    assert!(!has_first_exchange(&[user, legacy[1].clone()]));

    let mut reply = legacy[1].clone();
    reply.content = Some(cm::MessageContent::Text("  ".into()));
    assert!(!has_first_exchange(&[legacy[0].clone(), reply]));
}

#[test]
fn first_exchange_accepts_attachments_but_rejects_internal_triggers_and_compaction() {
    use symbio_platform::kernel::chat::chat_node as cm;
    let mut attachment = user_msg("");
    attachment.content = Some(cm::MessageContent::Parts(vec![cm::ContentPart::ImageUrl {
        image_url: cm::ImageUrl {
            url: "file:///tmp/a.png".into(),
            detail: None,
        },
    }]));
    let mut reply = assistant_msg("看到了");
    reply.parent_id = Some(attachment.id.clone());
    reply.msg_type = Some(cm::NodeKind::Body);
    reply.status = Some(cm::NodeStatus::Completed);
    assert!(has_first_exchange(&[attachment.clone(), reply.clone()]));

    let mut trigger = attachment.clone();
    trigger.meta = Some(json!({ "trigger": { "kind": "heartbeat" } }));
    assert!(!has_first_exchange(&[trigger, reply.clone()]));
    let mut compacted = attachment;
    compacted.meta = Some(json!({ "compacted": true }));
    assert!(!has_first_exchange(&[compacted, reply]));
}

#[test]
fn first_exchange_projection_defaults_false_only_for_unknown_legacy_summaries() {
    let legacy: serde_json::Value = serde_json::from_str(
        r#"{"id":"s","title":"旧会话","created_at":1,"updated_at":2,"metadata":{},"message_count":2,"summary":null,"meta_tags":[],"context":null}"#,
    )
    .unwrap();
    let summary: AgentSummary = serde_json::from_value(legacy).unwrap();
    assert!(!summary.has_first_exchange);
}

#[test]
fn latest_context_watermark_reads_what_the_writer_put_on_the_final_fact() {
    use symbio_platform::kernel::event::{Entity, Verb};

    let events = vec![
        symbio_platform::kernel::event::Event::pending(
            "e1",
            symbio_plugin_api::events::EVENT_USER_MESSAGE,
            Entity::Scope,
            Verb::Opened,
            "user",
        )
        .with_payload(json!({ "text": "问", "id": "T1" })),
        symbio_platform::kernel::event::Event::pending(
            "e2",
            symbio_plugin_api::events::EVENT_CHAT_ASSISTANT_FINAL,
            Entity::Scope,
            Verb::Closed,
            symbio_plugin_api::PRINCIPAL_MAIN,
        )
        .with_payload(json!({
            "text": "答",
            "root_id": "T1",
            "text_id": "T1-text",
            "tool_calls": [],
            "rounds": [],
            "status": "completed",
            "context": { "request_tokens": 64, "limit_tokens": 131_072 },
        })),
    ];

    let nodes = crate::rebuild::rebuild(
        &events,
        &crate::declarations::CHAT_VOCAB,
        &crate::declarations::MESSAGE_VOCAB,
    );
    let got = latest_context_watermark(&nodes).expect("末轮水位应可读");
    assert_eq!(got["request_tokens"], 64);
    assert_eq!(got["limit_tokens"], 131_072);
}
