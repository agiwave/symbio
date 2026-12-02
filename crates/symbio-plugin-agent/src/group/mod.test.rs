use super::*;

fn agent(instructions: &str) -> GroupAgent {
    GroupAgent {
        id: "assistant".into(),
        name: "助手".into(),
        description: String::new(),
        instructions: instructions.into(),
        enabled: true,
        auto_reply: true,
    }
}

fn message(id: &str, seq: u64, principal: &str, title: &str, text: &str) -> RoomMessage {
    RoomMessage {
        id: id.into(),
        seq,
        principal: Principal {
            id: principal.into(),
            title: title.into(),
        },
        text: text.into(),
        quote: None,
        mentions: Vec::new(),
    }
}

fn snapshot(messages: Vec<RoomMessage>) -> RoomSnapshot {
    let last_seq = messages.last().map(|message| message.seq).unwrap_or(0);
    RoomSnapshot {
        room: Room {
            title: "产品群".into(),
            last_seq,
        },
        members: Vec::new(),
        messages,
    }
}

#[test]
fn prompt_marks_mention_trigger_and_new_messages() {
    let mut ping = message("m3", 3, "users/me", "用户", "@你好 看一下");
    ping.mentions = vec!["agents/assistant".into()];
    let snapshot = snapshot(vec![
        message("m1", 1, "users/me", "用户", "旧消息"),
        message("m2", 2, "agents/assistant", "助手", "我上一轮的回复"),
        ping,
    ]);

    let prompt = build_prompt(
        &agent("你是助手"),
        "room-1",
        &snapshot,
        &WakeReason::Mentioned {
            message_ids: vec!["m3".into()],
            new_messages: 1,
        },
        1,
    );

    assert!(prompt.contains("本轮触发：你被点名"));
    assert!(prompt.contains("m3"));
    // 只有上次水位之后、且非自己发的消息才是「新」。
    assert!(prompt.contains("★新 [m3] 3. 用户"));
    assert!(!prompt.contains("★新 [m1]"));
    assert!(!prompt.contains("★新 [m2]"));
    // 换行必须是真实换行，而不是字面量反斜杠 n。
    assert!(prompt.contains("\n\n"));
    assert!(!prompt.contains("\\n"));
}

#[test]
fn prompt_marks_new_message_trigger_without_mentions() {
    let snapshot = snapshot(vec![
        message("m1", 1, "users/me", "用户", "旧消息"),
        message("m2", 2, "users/me", "用户", "有人吗"),
    ]);
    let prompt = build_prompt(
        &agent("你是助手"),
        "room-1",
        &snapshot,
        &WakeReason::NewMessages { new_messages: 1 },
        1,
    );

    assert!(prompt.contains("没有人点你"));
    assert!(prompt.contains("★新 [m2] 2. 用户"));
    assert!(!prompt.contains("★新 [m1]"));
    assert!(prompt.contains("没有要说的就直接结束本轮"));
}

#[test]
fn prompt_scopes_the_turn_to_this_room() {
    let snapshot = snapshot(vec![message("m1", 1, "users/me", "用户", "你好")]);
    let prompt = build_prompt(
        &agent("你是助手"),
        "room-1",
        &snapshot,
        &WakeReason::Retry,
        0,
    );

    assert!(prompt.contains("上一轮没有完成"));
    assert!(prompt.contains("你只依据本房间的内容判断和回复；其它群聊与本轮无关"));
}

fn member(id: &str, title: &str) -> Value {
    serde_json::json!({ "principal": { "id": id, "title": title } })
}

#[test]
fn two_person_room_treats_message_as_direct() {
    let user = message("m1", 1, "users/me", "用户", "在吗");
    let trigger = wake_reason(&[], &[&user], 2, true).expect("两人房间应启动");
    assert!(matches!(trigger, WakeReason::Direct { new_messages: 1 }));

    let snapshot = RoomSnapshot {
        room: Room {
            title: "私聊".into(),
            last_seq: 1,
        },
        members: vec![
            member("users/me", "用户"),
            member("agents/assistant", "助手"),
        ],
        messages: vec![user],
    };
    let prompt = build_prompt(&agent("你是助手"), "room-1", &snapshot, &trigger, 0);

    assert!(prompt.contains("本房间共有 2 位成员"));
    assert!(prompt.contains("users/me（用户）"));
    assert!(prompt.contains("agents/assistant（助手，你）"));
    assert!(prompt.contains("只有你和对方两位成员"));
}

#[test]
fn multi_person_room_without_mention_is_ambient() {
    let user = message("m1", 1, "users/me", "用户", "大家好");
    let trigger = wake_reason(&[], &[&user], 3, true).expect("多人房间可自行判断");
    assert!(matches!(
        trigger,
        WakeReason::NewMessages { new_messages: 1 }
    ));
}

#[test]
fn agent_only_messages_do_not_auto_start() {
    let other = message("m1", 1, "agents/other", "另一个智能体", "我来补充一下");
    assert!(
        wake_reason(&[], &[&other], 2, true).is_none(),
        "智能体之间不应自动接力"
    );
    // 被点名时例外。
    let mentioned = vec!["m1".to_string()];
    assert!(matches!(
        wake_reason(&mentioned, &[&other], 2, true),
        Some(WakeReason::Mentioned { .. })
    ));
}

#[test]
fn disabled_auto_reply_only_wakes_on_mention() {
    let user = message("m1", 1, "users/me", "用户", "随便聊聊");
    assert!(wake_reason(&[], &[&user], 3, false).is_none());
    assert!(matches!(
        wake_reason(&["m1".to_string()], &[&user], 3, false),
        Some(WakeReason::Mentioned { .. })
    ));
}

fn dirty_state(failures: u8) -> RoomAgentState {
    RoomAgentState {
        dirty: true,
        failures,
        ..Default::default()
    }
}

#[test]
fn followup_message_during_round_is_treated_as_new_message() {
    // 上一轮还在跑时对方又发言：补一轮应作为新消息判断，而不是「重试」。
    let user = message("m2", 2, "users/me", "用户", "还有一件事");
    let trigger =
        followup_wake(&dirty_state(0), &[], &[&user], 2, true).expect("两人房间的新消息应补一轮");
    assert!(matches!(trigger, WakeReason::Direct { new_messages: 1 }));
}

#[test]
fn followup_mention_during_round_keeps_mention_priority() {
    let mut ping = message("m2", 2, "users/me", "用户", "@助手 看下");
    ping.mentions = vec!["agents/assistant".into()];
    let trigger = followup_wake(&dirty_state(1), &["m2".to_string()], &[&ping], 3, true)
        .expect("被点名应补一轮");
    assert!(matches!(trigger, WakeReason::Mentioned { .. }));
}

#[test]
fn followup_without_pending_messages_is_a_retry() {
    let trigger = followup_wake(&dirty_state(1), &[], &[], 3, true).expect("失败后应重试");
    assert!(matches!(trigger, WakeReason::Retry));
}

#[test]
fn followup_is_ignored_when_nothing_is_pending() {
    let user = message("m2", 2, "users/me", "用户", "你好");
    let mut state = dirty_state(0);
    state.dirty = false;
    assert!(followup_wake(&state, &[], &[&user], 2, true).is_none());
}
