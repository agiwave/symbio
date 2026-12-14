//! 通讯录渲染与可见性判据的用例。
//!
//! 只钉**纯函数**（可见性 / 渲染）：`entries` 的另一半是清单读取，已在 `store` 的
//! 用例里钉过；在这里再搭一份磁盘夹具只会测到「同一个读取路径的第二份副本」。

use super::*;
use serde_json::json;

fn summary(id: &str, title: &str, metadata: serde_json::Value) -> AgentSummary {
    let mut agent = crate::types::Agent::new(id);
    agent.metadata = metadata;
    agent.metadata["title"] = json!(title);
    AgentSummary::of(&agent)
}

#[test]
fn a_peer_is_a_top_level_agent_that_is_not_me_and_not_packed() {
    let peer = summary("p1", "研究员", json!({}));
    assert!(is_peer(&peer, "me"));

    assert!(!is_peer(&peer, "p1"), "自己不进自己的通讯录");

    let mut archived = peer.clone();
    archived.metadata["packed"] = json!(true);
    assert!(!is_peer(&archived, "me"), "归档备份不可续谈");

    let child = summary(
        "c1",
        "子",
        json!({ "parent_agent_adr": symbio_platform::vap_addr!("agent/me") }),
    );
    assert!(!is_peer(&child, "me"), "别人的子智能体不是公共资源");
}

#[test]
fn an_empty_roster_renders_nothing_at_all() {
    assert_eq!(render(&[]), "");
}

#[test]
fn peers_come_first_then_my_children_with_descriptions() {
    let entries = vec![
        RosterEntry {
            adr: symbio_platform::vap_addr!("agent/c1").into(),
            title: "↳ 子智能体".into(),
            description: String::new(),
            child: true,
        },
        RosterEntry {
            adr: symbio_platform::vap_addr!("agent/p1").into(),
            title: "研究员".into(),
            description: "查资料".into(),
            child: false,
        },
    ];
    assert_eq!(
        render(&entries),
        format!(
            "可对话的智能体（`child_agent_adr` 填地址即向它投递；`persona_id` 填它的 id 以它的人格新开私有子智能体）：\n\
             - 「研究员」{}：查资料\n\
             你自己的子智能体（只有你能调用，随本智能体归档）：\n\
             - 「↳ 子智能体」{}",
            symbio_platform::vap_addr!("agent/p1"),
            symbio_platform::vap_addr!("agent/c1")
        )
    );
}

#[test]
fn a_missing_description_does_not_leak_the_conversation_summary() {
    use symbio_plugin_api::chat_node::{ChatNode, MessageContent, NodeKind, NodeStatus};
    let mut agent = crate::types::Agent::new("p1");
    agent.metadata = json!({ "title": "研究员" });
    agent.messages.push(ChatNode {
        principal: Some(symbio_plugin_api::principal::Principal::from_adr(
            symbio_platform::vap_addr!("agent/p1"),
        )),
        msg_type: Some(NodeKind::Body),
        content: Some(MessageContent::Text("子智能体的独立回答。".into())),
        status: Some(NodeStatus::Completed),
        ..Default::default()
    });
    let entries = [entry(&AgentSummary::of(&agent), false)];
    assert_eq!(
        entries[0].description, "",
        "转写里的一句话不是职责描述；把它塞进工具描述就是跨智能体泄漏"
    );
}
