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
