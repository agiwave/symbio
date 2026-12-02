use super::*;
use symbio_plugin_api::chat_node::NodeRole;

fn text_node(id: &str, text: &str) -> ChatNode {
    ChatNode {
        id: id.into(),
        principal: Some(symbio_plugin_api::principal::Principal::from_legacy(
            "agents/main",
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
        symbio_plugin_api::principal::Principal::from_legacy("agents/main"),
    );
    assert_eq!(node.node_role(), Some(NodeRole::Assistant));
    let wire = serde_json::to_value(node).unwrap();
    assert!(wire.get("principal").is_some());
    assert!(wire.get("role").is_none());
}
