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

struct MemorySink;

#[async_trait::async_trait]
impl NodeSink for MemorySink {
    async fn alloc(&self) -> Result<usize, String> {
        Ok(1)
    }
    async fn write(&self, _index: usize, _node: &ChatNode) -> Result<(), String> {
        Ok(())
    }
}

/// 轮内帧镜像到成员转写：智能体页面的实时流复用这条链路。
/// 镜像与落盘同节拍——首帧必镜像（节流窗为空），终态帧必镜像，窗口内的
/// 中间增量不单独镜像（下一帧合并后带出）。
#[tokio::test]
async fn work_writer_mirrors_merged_frames_to_member_transcript() {
    let active = Arc::new(crate::active::ActiveAgentManager::new());
    let writer = WorkWriter::new(
        Arc::new(MemorySink),
        symbio_platform::vap_addr!("agent/x").to_string(),
        Some(Arc::clone(&active)),
        "x".into(),
    );
    writer
        .apply(ChatNode {
            id: "n1".into(),
            content: Some(MessageContent::Text("a".into())),
            ..Default::default()
        })
        .await;
    // 窗口内的增量：不镜像也不落盘，留在内存图里等终态帧带出。
    writer
        .apply(ChatNode {
            id: "n1".into(),
            delta: Some("b".into()),
            ..Default::default()
        })
        .await;
    writer
        .apply(ChatNode {
            id: "n1".into(),
            delta: Some("c".into()),
            status: Some(NodeStatus::Completed),
            ..Default::default()
        })
        .await;
    let state = active.get_or_create("x").await;
    let nodes = state.transcript.lock().await.snapshot();
    let merged = nodes
        .iter()
        .find(|node| node.id == "n1")
        .expect("终态帧应已镜像进成员转写");
    assert_eq!(
        merged
            .content
            .as_ref()
            .map(MessageContent::to_text)
            .as_deref(),
        Some("abc"),
        "镜像的应是合并后的完整帧"
    );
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
