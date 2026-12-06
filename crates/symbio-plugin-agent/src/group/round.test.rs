use super::*;
use crate::group::tool::END_TURN_AFTER_SUCCESS;
use symbio_plugin_api::chat_node::NodeRole;
use symbio_plugin_api::{CapabilityMeta, CapabilityRiskLevel};

#[test]
fn end_round_boundary_is_carried_by_tool_metadata() {
    let meta = CapabilityMeta {
        name: "example_round_end".into(),
        description: String::new(),
        input_schema: serde_json::json!({}),
        risk: Some(CapabilityRiskLevel::Low),
        behaviors: &[END_TURN_AFTER_SUCCESS],
        ..Default::default()
    };
    assert!(meta.declares(END_TURN_AFTER_SUCCESS));
    assert!(!CapabilityMeta::default().declares(END_TURN_AFTER_SUCCESS));
}

fn text_node(id: &str, text: &str) -> ChatNode {
    ChatNode {
        id: id.into(),
        principal: Some(symbio_plugin_api::principal::Principal::from_adr(
            symbio_platform::vap_addr!("agent/main"),
        )),
        content: Some(MessageContent::Text(text.into())),
        status: Some(NodeStatus::Completed),
        ..Default::default()
    }
}

#[test]
fn work_message_descriptions_prefer_backend_text() {
    assert_eq!(
        message_description(&text_node("m1", "正在搜索")).as_deref(),
        Some("正在搜索")
    );
    let mut node = text_node("m1", "");
    node.meta = Some(json!({ "description": "工具参数流" }));
    assert_eq!(message_description(&node).as_deref(), Some("工具参数流"));
}

#[test]
fn principal_is_the_wire_identity() {
    let node = attributed(
        text_node("m1", "正文"),
        symbio_plugin_api::principal::Principal::from_adr(symbio_platform::vap_addr!("agent/main")),
    );
    assert_eq!(node.node_role(), Some(NodeRole::Assistant));
    let wire = serde_json::to_value(node).unwrap();
    assert!(wire.get("principal").is_some());
    assert!(wire.get("role").is_none());
}

struct NullSink;

#[async_trait]
impl NodeSink for NullSink {
    async fn alloc(&self) -> Result<usize, String> {
        Ok(0)
    }

    async fn write(&self, _index: usize, _node: &ChatNode) -> Result<(), String> {
        Ok(())
    }
}

fn streaming_node(id: &str) -> ChatNode {
    ChatNode {
        id: id.into(),
        content: Some(MessageContent::Text("增量".into())),
        status: Some(NodeStatus::Streaming),
        ..Default::default()
    }
}

#[tokio::test]
async fn streaming_progress_is_throttled() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let writer = WorkWriter::new(
        Arc::new(NullSink),
        symbio_platform::vap_addr!("agent/main").into(),
        tx,
    );
    for index in 0..10 {
        writer.apply(streaming_node(&format!("n{index}"))).await;
    }
    assert_eq!(rx.try_recv().expect("首块应立即上报").status, "streaming");
    assert!(
        rx.try_recv().is_err(),
        "间隔内的流式增量不应重复触发跨插件写"
    );
}

#[tokio::test]
async fn terminal_progress_is_never_throttled() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let writer = WorkWriter::new(
        Arc::new(NullSink),
        symbio_platform::vap_addr!("agent/main").into(),
        tx,
    );
    writer.apply(streaming_node("n1")).await;
    writer
        .apply(ChatNode {
            id: "n1".into(),
            content: Some(MessageContent::Text("完成".into())),
            status: Some(NodeStatus::Completed),
            ..Default::default()
        })
        .await;
    assert_eq!(rx.try_recv().expect("流式首块").status, "streaming");
    assert_eq!(
        rx.try_recv().expect("终态必须上报").status,
        NodeStatus::Completed.as_str()
    );
}
