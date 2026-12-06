use super::*;

const A: &str = symbio_platform::vap_addr!("agent/a");
const B: &str = symbio_platform::vap_addr!("agent/b");
const LEAD: &str = symbio_platform::vap_addr!("agent/lead");
const DESIGNER: &str = symbio_platform::vap_addr!("agent/designer");
const PERSON: &str = symbio_platform::vap_addr!("person/local");

#[test]
fn create_rejects_reserved_fields_and_limits_text() {
    let args = json!({
        "action": "create_and_invite",
        "title": "测试",
        "description": "职责",
        "instructions": "完成测试",
        "workdir": "C:/outside",
    });
    assert!(reject_extra(&args, &["action", "title", "description", "instructions"]).is_err());
    assert!(required_text(&json!({"title": ""}), "title", 80).is_err());
    assert!(required_text(&json!({"title": "x".repeat(81)}), "title", 80).is_err());
}

#[test]
fn invite_requires_a_complete_agent_address() {
    let args = json!({"principal_adr": "designer"});
    assert!(required_address(&args).is_err());
    let args = json!({"principal_adr": PERSON});
    assert!(required_address(&args).is_err());
    let args = json!({"principal_adr": DESIGNER});
    assert_eq!(required_address(&args).unwrap(), DESIGNER.to_string());
}

#[test]
fn list_only_offers_agents_not_already_in_the_room_or_self() {
    let workspace: WorkspaceView = serde_json::from_value(json!({
        "members": [
            {"principal": {"principal_adr": A, "title": "甲"}},
            {"principal": {"principal_adr": LEAD, "title": "主控"}}
        ],
        "participants": [
            {"principal": {"principal_adr": A, "title": "甲"}},
            {"principal": {"principal_adr": B, "title": "乙"}},
            {"principal": {"principal_adr": LEAD, "title": "主控"}},
            {"principal": {"principal_adr": PERSON, "title": "我"}}
        ]
    }))
    .unwrap();
    let candidates = invitable_agents(&workspace, Some(LEAD));
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0]["principal_adr"], B);
}

#[test]
fn description_and_instructions_are_required() {
    assert!(required_text(&json!({}), "description", 80).is_err());
    assert!(required_text(&json!({"description": 42}), "description", 80).is_err());
    assert!(required_text(&json!({}), "instructions", 100).is_err());
}
