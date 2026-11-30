//! 单轮回复累积与消息地址识别的纯逻辑测试。

use super::*;
use symbio_plugin_api::chat_node::MessageContent;
use symbio_plugin_api::principal::Principal as ChatPrincipal;
use symbio_plugin_api::{PluginInvokeResponse, PluginMeta, PluginSimpleRequest, VdfsAccess};

fn assistant(id: &str, status: NodeStatus, text: &str) -> ChatNode {
    ChatNode {
        id: id.into(),
        principal: Some(ChatPrincipal::from_legacy("session/main")),
        msg_type: Some(symbio_plugin_api::chat_node::NodeKind::Body),
        content: Some(MessageContent::Text(text.into())),
        status: Some(status),
        ..Default::default()
    }
}

fn delta(id: &str, status: NodeStatus, text: &str) -> ChatNode {
    ChatNode {
        id: id.into(),
        principal: Some(ChatPrincipal::from_legacy("session/main")),
        msg_type: Some(symbio_plugin_api::chat_node::NodeKind::Body),
        delta: Some(text.into()),
        status: Some(status),
        ..Default::default()
    }
}

fn tool(id: &str) -> ChatNode {
    ChatNode {
        id: id.into(),
        principal: Some(ChatPrincipal::tool_principal("vdfs/read")),
        msg_type: Some(symbio_plugin_api::chat_node::NodeKind::Body),
        content: Some(MessageContent::Text("工具输出".into())),
        status: Some(NodeStatus::Completed),
        ..Default::default()
    }
}

fn change(path: &str, data: Value) -> VdfsChange {
    VdfsChange::with_data(path, data)
}

#[test]
fn an_empty_round_has_no_reply() {
    assert_eq!(Accumulator::default().final_text(), "");
}

#[test]
fn deltas_append_and_a_full_frame_replaces_them_idempotently() {
    let mut accumulator = Accumulator::default();
    accumulator.apply(delta("m1", NodeStatus::Streaming, "你"));
    accumulator.apply(delta("m1", NodeStatus::Streaming, "好"));
    assert_eq!(accumulator.final_text(), "你好");
    accumulator.apply(assistant("m1", NodeStatus::Completed, "你好，世界"));
    accumulator.apply(assistant("m1", NodeStatus::Completed, "你好，世界"));
    assert_eq!(accumulator.final_text(), "你好，世界");
    assert_eq!(accumulator.order, ["m1"]);
}

#[test]
fn status_only_frames_preserve_accumulated_text() {
    let mut accumulator = Accumulator::default();
    accumulator.apply(assistant("m1", NodeStatus::Streaming, "完整答复"));
    accumulator.apply(ChatNode {
        id: "m1".into(),
        principal: Some(ChatPrincipal::from_legacy("session/main")),
        status: Some(NodeStatus::Completed),
        ..Default::default()
    });
    assert_eq!(accumulator.final_text(), "完整答复");
}

#[test]
fn assistant_nodes_without_a_kind_are_accepted() {
    let mut accumulator = Accumulator::default();
    accumulator.apply(ChatNode {
        id: "m1".into(),
        principal: Some(ChatPrincipal::from_legacy("session/main")),
        content: Some(MessageContent::Text("兼容旧消息".into())),
        status: Some(NodeStatus::Completed),
        ..Default::default()
    });
    assert_eq!(accumulator.final_text(), "兼容旧消息");
}

#[test]
fn tool_user_system_and_non_text_nodes_never_become_the_reply() {
    let mut accumulator = Accumulator::default();
    accumulator.apply(tool("tool-1"));
    for (id, principal) in [
        ("user-1", ChatPrincipal::from_legacy("user")),
        ("system-1", ChatPrincipal::from_legacy("system/local")),
    ] {
        accumulator.apply(ChatNode {
            id: id.into(),
            principal: Some(principal),
            msg_type: Some(symbio_plugin_api::chat_node::NodeKind::Body),
            content: Some(MessageContent::Text("不是助手答复".into())),
            status: Some(NodeStatus::Completed),
            ..Default::default()
        });
    }
    accumulator.apply(ChatNode {
        id: "notice-1".into(),
        principal: Some(ChatPrincipal::from_legacy("session/main")),
        msg_type: Some(symbio_plugin_api::chat_node::NodeKind::Notice),
        meta: Some(json!({ "style_tag": "reasoning" })),
        content: Some(MessageContent::Text("思考过程".into())),
        status: Some(NodeStatus::Completed),
        ..Default::default()
    });
    assert_eq!(accumulator.final_text(), "");
    assert!(accumulator.order.is_empty());
}

#[test]
fn the_latest_completed_assistant_wins_over_later_streaming_text() {
    let mut accumulator = Accumulator::default();
    accumulator.apply(assistant("m1", NodeStatus::Completed, "第一段答复"));
    accumulator.apply(assistant("m2", NodeStatus::Streaming, "第二段半截"));
    assert_eq!(accumulator.final_text(), "第一段答复");
    accumulator.apply(assistant("m2", NodeStatus::Completed, "第二段答复"));
    assert_eq!(accumulator.final_text(), "第二段答复");
}

#[test]
fn aborted_and_failed_terminal_text_is_still_available() {
    for status in [NodeStatus::Aborted, NodeStatus::Failed] {
        let mut accumulator = Accumulator::default();
        accumulator.apply(assistant("m1", status, "已产生的正文"));
        assert_eq!(accumulator.final_text(), "已产生的正文");
    }
}

#[test]
fn the_last_text_is_the_fallback_when_no_message_completed() {
    let mut accumulator = Accumulator::default();
    accumulator.apply(assistant("m1", NodeStatus::Streaming, "流式正文"));
    assert_eq!(accumulator.final_text(), "流式正文");
}

#[test]
fn no_reply_is_preserved_as_the_final_assistant_text() {
    let mut accumulator = Accumulator::default();
    accumulator.apply(assistant("m1", NodeStatus::Completed, "[NO_REPLY]"));
    let node = VdfsNode::dir("s1", "会话", VdfsAccess::READ);
    assert_eq!(finish(&node, accumulator).unwrap(), "[NO_REPLY]");
}

#[test]
fn removed_messages_drop_text_order_and_completion() {
    let mut accumulator = Accumulator::default();
    accumulator.apply(assistant("m1", NodeStatus::Completed, "被删除"));
    accumulator.apply(assistant("m2", NodeStatus::Completed, "保留"));
    accumulator.apply(ChatNode {
        id: "m1".into(),
        principal: Some(ChatPrincipal::from_legacy("session/main")),
        status: Some(NodeStatus::Removed),
        ..Default::default()
    });
    assert_eq!(accumulator.final_text(), "保留");
    assert_eq!(accumulator.order, ["m2"]);
    assert!(!accumulator.completed.contains("m1"));

    accumulator.apply(ChatNode {
        id: "m2".into(),
        status: Some(NodeStatus::Removed),
        ..Default::default()
    });
    assert!(accumulator.final_text().is_empty());
    assert!(accumulator.order.is_empty());
    assert!(accumulator.completed.is_empty());
    accumulator.apply(ChatNode {
        id: "unknown".into(),
        status: Some(NodeStatus::Removed),
        ..Default::default()
    });
    assert!(accumulator.final_text().is_empty());
}

#[test]
fn multipart_assistant_content_uses_text_parts_only() {
    let mut accumulator = Accumulator::default();
    accumulator.apply(ChatNode {
        id: "m1".into(),
        principal: Some(ChatPrincipal::from_legacy("session/main")),
        content: Some(MessageContent::Parts(vec![
            symbio_plugin_api::chat_node::ContentPart::Text {
                text: "正文".into(),
            },
            symbio_plugin_api::chat_node::ContentPart::ImageUrl {
                image_url: symbio_plugin_api::chat_node::ImageUrl {
                    url: "https://example.test/image.png".into(),
                    detail: None,
                },
            },
            symbio_plugin_api::chat_node::ContentPart::Text {
                text: "结尾".into(),
            },
        ])),
        status: Some(NodeStatus::Completed),
        ..Default::default()
    });
    assert_eq!(accumulator.final_text(), "正文 结尾");
}

#[test]
fn message_identity_comes_from_the_final_path_segment() {
    let change = change(
        &format!("root/session/s1/{SEG_MESSAGES}/m1"),
        json!({ "id": "stale", "principal": "session/main", "content": "正文", "status": "completed" }),
    );
    let message = message_at("root/session/s1", &change).unwrap();
    assert_eq!(message.id, "m1");
    assert_eq!(message.content.unwrap().to_text(), "正文");
}

#[test]
fn non_message_and_malformed_changes_are_ignored() {
    for path in [
        "root/session/s1".into(),
        format!("root/session/s1/{SEG_MESSAGES}"),
        format!("root/session/s1/{SEG_MESSAGES}/"),
        format!("root/session/s1/{SEG_MESSAGES}/m1/child"),
        format!("root/session/s1/{SEG_INBOX}/m1"),
        "root/session/s2/message/m1".into(),
    ] {
        assert!(
            message_at("root/session/s1", &change(&path, json!({}))).is_none(),
            "路径不该被认作消息：{path}"
        );
    }
    assert!(message_at(
        "root/session/s1",
        &VdfsChange::bare(format!("root/session/s1/{SEG_MESSAGES}/m1"))
    )
    .is_none());
    assert!(message_at(
        "root/session/s1",
        &change(
            &format!("root/session/s1/{SEG_MESSAGES}/m1"),
            json!({ "status": "unknown" })
        )
    )
    .is_none());
}

#[test]
fn finish_surfaces_session_errors_and_failed_status() {
    let mut node = VdfsNode::dir("s1", "会话", VdfsAccess::READ);
    node.attributes
        .insert("error".into(), json!("模型调用失败"));
    assert_eq!(
        finish(&node, Accumulator::default()).unwrap_err(),
        "模型调用失败"
    );

    let mut node = VdfsNode::dir("s1", "会话", VdfsAccess::READ);
    node.status = VDFS_STATUS_FAILED.to_string();
    assert_eq!(
        finish(&node, Accumulator::default()).unwrap_err(),
        "本轮以错误结束"
    );
}

struct TranscriptRouter;

#[async_trait::async_trait]
impl Plugin for TranscriptRouter {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("test-transcript", "测试消息清单")
    }

    async fn route(
        self: Arc<Self>,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let payload: Value = ctx.payload()?;
        match ctx.get(PATH).as_deref() {
            Some(ROUTE_VDFS_LIST) => {
                assert_eq!(payload["path"], "root/session/s1/message");
                let items = ["m0", "m1"].map(|name| {
                    json!({
                        "name": name,
                        "kind": "file",
                        "access": "r",
                        "status": "completed",
                        "type": null,
                        "principal": ChatPrincipal::from_legacy("session/main"),
                        "meta": null
                    })
                });
                Ok(PluginPayload::new(&json!({ "items": items })))
            }
            Some(ROUTE_VDFS_READ) => match payload["path"].as_str() {
                Some("root/session/s1/message/m0") => {
                    Ok(PluginPayload::new(&json!({ "text": "" })))
                }
                Some("root/session/s1/message/m1") => Ok(PluginPayload::new(&json!({
                    "text": "从权威消息清单恢复的正文"
                }))),
                _ => panic!("意外的消息地址：{:?}", payload["path"]),
            },
            _ => panic!("意外的路由：{:?}", ctx.get(PATH)),
        }
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Ok(PluginPayload::new(&json!([])))
    }
}

#[tokio::test]
async fn transcript_resync_recovers_text_and_skips_empty_placeholders() {
    let router: Arc<dyn Plugin> = Arc::new(TranscriptRouter);
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    let mut accumulator = Accumulator::default();

    resync_transcript(&router, &ctx, "s1", "root/session/s1", &mut accumulator)
        .await
        .unwrap();

    assert_eq!(accumulator.order, ["m1"]);
    assert_eq!(
        accumulator.text_by_id.get("m1").map(String::as_str),
        Some("从权威消息清单恢复的正文")
    );
    assert!(accumulator.completed.contains("m1"));
    assert_eq!(accumulator.final_text(), "从权威消息清单恢复的正文");
}
