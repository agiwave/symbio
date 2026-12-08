//! 变更索引的**收集**判据。
//!
//! 折叠的**语义**（编辑换正文 / 删除丢条目）由 `transcript.test.rs` 从投影那一侧钉；
//! 本文件只钉「收」这一半：载荷怎么读、坏载荷怎么办、同一节点被改多次谁说话。
//! 两半分开是因为它们是两种失效：**收错**（索引里没有那条）与**用错**（索引对了但
//! 投影没查）——合成一个文件时，第二种会被第一种的症状盖住。

use super::{mutations_latest_snapshot, MessageMutations};
use symbio_platform::kernel::event::{Entity, Event, Verb};
use symbio_platform::sdk::test_fixtures::{EVENT_MESSAGE_EDITED, EVENT_MESSAGE_REMOVED, MESSAGE};

/// 一条 `message.edited`（载荷 = 补丁应用后的整条消息）。
fn edited(node: &str, role: &str, text: &str) -> Event {
    Event::pending(
        format!("m-edit-{node}"),
        EVENT_MESSAGE_EDITED,
        Entity::Message,
        Verb::Asserted,
        "user",
    )
    .with_payload(serde_json::json!({
        "message": { "id": node, "role": role, "content": text }
    }))
}

/// 一条 `message.removed`（载荷 = 被删 id 列表）。
fn removed(ids: &[&str]) -> Event {
    Event::pending(
        "m-del-0",
        EVENT_MESSAGE_REMOVED,
        Entity::Message,
        Verb::Closed,
        "user",
    )
    .with_payload(serde_json::json!({ "ids": ids }))
}

/// 收得进来：编辑给出新读法，删除给出 id 集合。
#[test]
fn collect_reads_both_mutation_payloads() {
    let m = MessageMutations::collect(
        &[edited("u-0", "user", "改过的"), removed(&["f-0", "f-1"])],
        &MESSAGE,
    );

    let ed = m.edited("u-0").expect("编辑必须收得进来");
    assert_eq!(ed.role.as_deref(), Some("user"));
    assert_eq!(ed.text.as_deref(), Some("改过的"));
    assert!(m.edited("u-1").is_none(), "没编辑过的节点不该有读法");
    assert!(m.is_removed("f-0") && m.is_removed("f-1"), "两条 id 都要收");
    assert!(!m.is_removed("f-2"), "没删的不该被判死");
}

/// **最后一条说了算**：同一条消息被编辑两次，读法是后一次。
///
/// 这与 `patch_message` 的语义一致（每次编辑都写一份新的整条），也与重建一致
/// （重建按事件顺序逐条覆盖）。三者不一致时，「prompt 里是哪一版」就成了
/// 取决于谁先跑的问题——而那没有任何判据能看见。
#[test]
fn the_last_edit_wins() {
    let m = MessageMutations::collect(
        &[
            edited("u-0", "user", "第一版"),
            edited("u-0", "user", "第二版"),
        ],
        &MESSAGE,
    );
    assert_eq!(
        m.edited("u-0").and_then(|e| e.text.clone()).as_deref(),
        Some("第二版")
    );
}

/// 坏载荷**跳过**，不炸、也不误收：读侧必须对任意历史事件容错。
///
/// 三种坏法各一条：没有 `message` 键、`message` 不是对象、`id` 是空串。
/// 它们都由「手工改过的 WAL / 未来版本写的载荷」产生，而不是生产路径。
#[test]
fn malformed_payloads_are_skipped_not_fatal() {
    let no_key = Event::pending(
        "m-edit-x",
        EVENT_MESSAGE_EDITED,
        Entity::Message,
        Verb::Asserted,
        "user",
    )
    .with_payload(serde_json::json!({ "nope": 1 }));
    let not_object = Event::pending(
        "m-edit-y",
        EVENT_MESSAGE_EDITED,
        Entity::Message,
        Verb::Asserted,
        "user",
    )
    .with_payload(serde_json::json!({ "message": "我不是一条消息" }));
    let empty_id = Event::pending(
        "m-edit-z",
        EVENT_MESSAGE_EDITED,
        Entity::Message,
        Verb::Asserted,
        "user",
    )
    .with_payload(serde_json::json!({ "message": { "id": "", "role": "user" } }));

    let m = MessageMutations::collect(&[no_key, not_object, empty_id], &MESSAGE);
    assert!(m.edited("").is_none(), "空 id 不是一条可定位的消息");
    assert!(m.edited("m-edit-x").is_none(), "缺 message 键 ⇒ 不收");
}

/// 非变更格的事件一律不收（索引只认两个格子的坐标）。
#[test]
fn only_mutation_cells_are_collected() {
    let lookalike = Event::pending(
        "u-0",
        symbio_platform::sdk::test_fixtures::EVENT_USER_MESSAGE,
        Entity::Scope,
        Verb::Opened,
        "user",
    )
    .with_payload(
        serde_json::json!({ "message": { "id": "u-0", "role": "user", "content": "x" } }),
    );
    let m = MessageMutations::collect(&[lookalike], &MESSAGE);
    assert!(
        m.edited("u-0").is_none(),
        "坐标不对 ⇒ 不收（载荷长得像不算）"
    );
}

/// 删除也只认 `(Message, Closed)` 这一格：同 kind 落在别的格子上不算删除。
///
/// 「哪条事实算删除」的扫描住在 kernel（`event::branch::removed_ids` 下沉），
/// 而消费方是本模块，所以从收集这一侧钉它——与 `only_mutation_cells_are_collected`
/// 同一把尺子。
#[test]
fn a_removal_fact_outside_message_closed_is_not_a_removal() {
    let asserted = Event::pending(
        "del-a",
        EVENT_MESSAGE_REMOVED,
        Entity::Message,
        Verb::Asserted,
        "user",
    )
    .with_payload(serde_json::json!({ "ids": ["n-ignored"] }));
    let other_entity = Event::pending(
        "del-b",
        EVENT_MESSAGE_REMOVED,
        Entity::Scope,
        Verb::Closed,
        "user",
    )
    .with_payload(serde_json::json!({ "ids": ["n-ignored"] }));

    let m = MessageMutations::collect(
        &[removed(&["n-1", "n-2"]), asserted, other_entity],
        &MESSAGE,
    );
    assert!(m.is_removed("n-1") && m.is_removed("n-2"));
    assert!(!m.is_removed("n-ignored"), "格位不对 ⇒ 不是删除");
}

// ── 压缩快照（取代格）──────────────────────────────────────

use symbio_platform::sdk::test_fixtures::EVENT_AGENT_CONSOLIDATED;

/// 一条 `agent.consolidated`：载荷 `messages` = 压缩后的整份列表。
fn snapshot(tag: &str, msgs: &[(&str, &str, &str)]) -> Event {
    let messages: Vec<serde_json::Value> = msgs
        .iter()
        .map(|(id, role, text)| {
            let (kind, adr) = match *role {
                "user" => ("person", symbio_plugin_api::PRINCIPAL_USER.to_string()),
                "assistant" => ("agent", symbio_plugin_api::PRINCIPAL_MAIN.to_string()),
                "tool" => ("tool", symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "legacy/unknown")),
                _ => ("agent", symbio_plugin_api::PRINCIPAL_MAIN.to_string()),
            };
            serde_json::json!({ "id": id, "principal": { "kind": kind, "principal_adr": adr }, "type": "body", "content": text })
        })
        .collect();
    Event::pending(
        format!("snap-{tag}"),
        EVENT_AGENT_CONSOLIDATED,
        Entity::Message,
        Verb::Progressed,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_payload(serde_json::json!({ "messages": messages }))
}

/// 取**最近**一条，并原样收下它那份列表。
#[test]
fn latest_snapshot_picks_the_most_recent_one() {
    let evs = vec![
        snapshot("a", &[("s-0", "user", "摘要一")]),
        snapshot(
            "b",
            &[("s-1", "user", "摘要二"), ("k-0", "assistant", "近轮")],
        ),
    ];
    let (i, msgs, keep_from) = mutations_latest_snapshot(&evs, &MESSAGE).expect("有快照");
    assert_eq!(i, 1, "取最近一条的**下标**（折方要的是「从哪接着折」）");
    let ids: Vec<&str> = msgs.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec!["s-1", "k-0"], "载荷里的列表按序收下");
    assert_eq!(
        keep_from, None,
        "旧式快照没有 keep_from ⇒ 读面回落快照下标 + 1"
    );
}

/// `keep_from`切片只压最旧前缀时，载荷给出首条未压事实；读面从它起折。
#[test]
fn snapshot_carries_the_first_uncompressed_fact() {
    let ev = Event::pending(
        "snap-keep",
        EVENT_AGENT_CONSOLIDATED,
        Entity::Message,
        Verb::Progressed,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_payload(serde_json::json!({
        "messages": [{ "id": "s-0", "role": "user", "content": "摘要" }],
        "keep_from": "user.message:u-3",
    }));
    let (_, msgs, keep_from) = mutations_latest_snapshot(&[ev], &MESSAGE).expect("有快照");
    assert_eq!(msgs.len(), 1);
    assert_eq!(keep_from.as_deref(), Some("user.message:u-3"));
}

/// 平凡值：没有快照事件 ⇒ `None`（整段历史照常折，与接线前逐字一致）。
#[test]
fn without_a_snapshot_event_there_is_nothing_to_rebase() {
    assert!(mutations_latest_snapshot(&[edited("u-0", "user", "改过")], &MESSAGE).is_none());
}

/// **空列表不是一份快照**：压缩恒产出「至少那条摘要消息」，而空数组若被当成有效
/// 快照，后果是**整段历史被抹掉**——容错方向必须是「少折」而不是「多抹」。
#[test]
fn an_empty_snapshot_list_is_not_a_snapshot() {
    assert!(mutations_latest_snapshot(&[snapshot("a", &[])], &MESSAGE).is_none());
}

/// 坏载荷跳过、**继续往前找**：一条坏快照不该把此前有效的那一份一起吃掉。
#[test]
fn a_malformed_snapshot_does_not_eat_the_valid_one() {
    let broken = Event::pending(
        "snap-x",
        EVENT_AGENT_CONSOLIDATED,
        Entity::Message,
        Verb::Progressed,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_payload(serde_json::json!({ "messages": "我不是数组" }));
    let evs = vec![snapshot("a", &[("s-0", "user", "摘要一")]), broken];
    let (i, msgs, _) = mutations_latest_snapshot(&evs, &MESSAGE).expect("前面那份仍然有效");
    assert_eq!(i, 0);
    assert_eq!(msgs.len(), 1);
}

/// 格子是 `(entity, verb)` 的**坐标**，不是 `kind` 一个词：同 kind 落在别的格子上
/// 不是快照（否则「谁在什么位置说话」就没有判据了）。
#[test]
fn the_cell_must_be_message_progressed() {
    let wrong_cell = Event::pending(
        "snap-y",
        EVENT_AGENT_CONSOLIDATED,
        Entity::System,
        Verb::Progressed,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_payload(serde_json::json!({
        "messages": [{ "id": "s", "role": "user", "content": "x" }]
    }));
    assert!(mutations_latest_snapshot(&[wrong_cell], &MESSAGE).is_none());
}
