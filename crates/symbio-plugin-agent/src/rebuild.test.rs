//! `rebuild` 的判据。
//!
//! 这个模块的失效形态是**静默的形状漂移**：重建出的树与落库树长得像但不一样
//! （父节点接错、`msg_type` 差一档、工具结果挂到 Round 根而不是 ToolCall 上）。
//! 它不报错、不告警，前端只是把工具卡片渲染成一条普通正文。所以这里逐条钉
//! **结构**而不是内容：
//!
//! 1. 每条事实落到**该落的位置**（id / parent_id / type / 身份 四件套）；
//! 2. 同一批调用在两个载荷里各记一次时**不重复建卡**；
//! 3. 同输入 ⇒ 逐字同输出（纯函数，N1）；
//! 4. 载荷没记身份的格子**合成 id 必须稳定**（否则每次重开都多一批新节点）。

use super::rebuild;
use crate::declarations::CHAT_VOCAB as CHAT;
use crate::declarations::MESSAGE_VOCAB as MESSAGE;
use crate::declarations::{EVENT_CHAT_ASSISTANT_REPORTED, EVENT_MESSAGE_EDITED};
use symbio_platform::kernel::chat::chat_node::{MessageContent, NodeKind, NodeRole, NodeStatus};
use symbio_platform::kernel::event::{Entity, Event, Verb};
use symbio_plugin_api::{events, PRINCIPAL_USER};

/// 身份写 `principal`夹具/载荷模仿的是**落库面**，而重建产物同样
/// 只带主体；`role` 只是反序列化落点，不是写侧的身份来源。
fn principal_for(role: NodeRole) -> symbio_platform::kernel::chat::principal::Principal {
    use symbio_platform::kernel::chat::principal::Principal;
    match role {
        NodeRole::User => Principal::from_adr(PRINCIPAL_USER),
        NodeRole::Assistant => Principal::from_adr(symbio_plugin_api::PRINCIPAL_MAIN),
        NodeRole::Tool => Principal::from_adr(symbio_plugin_api::join_addr(
            symbio_plugin_api::VAP_SCHEME,
            "legacy/unknown",
        )),
        NodeRole::System => Principal::from_adr(symbio_plugin_api::join_addr(
            symbio_plugin_api::VAP_SCHEME,
            "system/local",
        )),
    }
}

/// 一条事件的**可断言摘要**——`ChatNode` 没有 `PartialEq`（它是增量帧的形状，
/// 逐字段比较才有意义），所以判据比的是这四件套 + 正文 + 状态。
///
/// 类型这一格比的是**语义形状**（[`NodeForm`]），不是 `msg_type` 变体名：形状由
/// 「形态 + `meta.style_tag`」两半共同决定，只比变体名会把「骨架没带 tag」这种
/// 半截迁移判成通过。
#[derive(Debug, PartialEq)]
struct Shape {
    id: String,
    parent: Option<String>,
    ty: NodeForm,
    identity: Option<NodeRole>,
    text: String,
    status: Option<NodeStatus>,
}

/// 节点形状的可断言标签：判据全部走 [`ChatNode`] 谓词（两种 wire 形态都认）。
#[derive(Debug, PartialEq, Eq)]
enum NodeForm {
    /// 正文
    Body,
    /// 推理正文
    Reasoning,
    /// 骨架：一整轮响应
    Run,
    /// 骨架：一次工具调用
    Tool,
    /// 等待用户回应
    Interaction,
    /// 系统提示（压缩记录）
    Notice,
    /// 谓词都不命中（含未标类型）
    Other,
}

fn form_of(m: &symbio_platform::kernel::chat::chat_node::ChatNode) -> NodeForm {
    if m.is_reasoning() {
        NodeForm::Reasoning
    } else if m.is_text() {
        NodeForm::Body
    } else if m.is_run() {
        NodeForm::Run
    } else if m.is_tool_call() {
        NodeForm::Tool
    } else if m.is_interaction() {
        NodeForm::Interaction
    } else if m.is_compression() {
        NodeForm::Notice
    } else {
        NodeForm::Other
    }
}

fn shape(m: &symbio_platform::kernel::chat::chat_node::ChatNode) -> Shape {
    Shape {
        id: m.id.clone(),
        parent: m.parent_id.clone(),
        ty: form_of(m),
        identity: m.node_role(),
        text: m.content.as_ref().map(|c| c.to_text()).unwrap_or_default(),
        status: m.status.clone(),
    }
}

fn shapes(msgs: &[symbio_platform::kernel::chat::chat_node::ChatNode]) -> Vec<Shape> {
    msgs.iter().map(shape).collect()
}

/// 压缩失败格：只认 `failed` 格 + `stamp.failure = compression`。
fn compression_failed_event(id: &str, compression_id: &str, ts: i64) -> Event {
    Event::pending(
        id,
        "failed",
        Entity::Scope,
        Verb::Asserted,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_ts(ts)
    .with_payload(serde_json::json!({
        "port": "compact",
        "stamp": { "role": "internal", "failure": "compression" },
        "class": "non_retryable",
        "reason": "non_retryable_provider: boom",
        "root_id": "u-1",
        "final_id": "chat.assistant.final:u-1",
        "compression_id": compression_id,
        "failure_class": "non_retryable_provider",
        "detail": "boom",
        "text": "上下文压缩失败：boom（non_retryable_provider）。",
        "fingerprint": "u-0|1000|",
        "from": "u-0",
        "to": "chat.assistant.final:u-1",
        "truncate": {},
        "keep_from": null,
        "split": false
    }))
}

/// 压缩失败不再是「静默成功」：读面出现一个 `Failed` 压缩叶（重试入口的形状来源）。
#[test]
fn compression_failure_is_a_failed_notice_node() {
    let compression_id = "compression:chat.assistant.final:u-1";
    let nodes = rebuild(
        &[compression_failed_event("f-1", compression_id, 10)],
        &CHAT,
        &MESSAGE,
    );
    assert_eq!(nodes.len(), 1, "失败产物一条节点");
    let node = &nodes[0];
    assert_eq!(node.id, compression_id, "身份与成功快照的折叠叶同名");
    assert!(node.is_compression());
    assert_eq!(node.status, Some(NodeStatus::Failed));
    assert_eq!(
        node.content
            .as_ref()
            .map(|c| c.to_text())
            .unwrap_or_default(),
        "上下文压缩失败：boom（non_retryable_provider）。"
    );
    assert_eq!(
        node.meta.as_ref().and_then(|m| m.get("failure_kind")),
        Some(&serde_json::json!("non_retryable_provider")),
        "原因分类可读"
    );
}

/// 重试动作（`message.removed`）删得掉失败叶：读面不再出现它。
#[test]
fn removing_the_compression_failure_hides_the_node() {
    let compression_id = "compression:chat.assistant.final:u-1";
    let events = vec![
        compression_failed_event("f-1", compression_id, 10),
        Event::pending(
            "rm-1",
            "message.removed",
            Entity::Message,
            Verb::Closed,
            symbio_plugin_api::PRINCIPAL_MAIN,
        )
        .with_ts(11)
        .with_payload(serde_json::json!({ "ids": [compression_id] })),
    ];
    assert!(
        rebuild(&events, &CHAT, &MESSAGE).is_empty(),
        "失败叶被判死之后读面不再出现"
    );
}

/// 一条轮级事实的公共壳（用户格 / 收束格 / 补充格的形状都从它出发）。
fn frame_event(
    id: &str,
    kind: &str,
    verb: Verb,
    ts: i64,
    origin: &str,
    payload: serde_json::Value,
) -> Event {
    Event::pending(id, kind, Entity::Scope, verb, origin)
        .with_ts(ts)
        .with_payload(payload)
}

/// 用户格（载荷带节点 id）。
fn user_event(id: &str, text: &str) -> Event {
    frame_event(
        "u-1",
        events::EVENT_USER_MESSAGE,
        Verb::Opened,
        1_000,
        symbio_plugin_api::PRINCIPAL_USER,
        serde_json::json!({ "text": text, "tier": "full", "id": id }),
    )
}

/// 收束格（产出形状见 `turn_runner::produced_payload`）。
fn final_event(payload: serde_json::Value) -> Event {
    frame_event(
        "f-1",
        events::EVENT_CHAT_ASSISTANT_FINAL,
        Verb::Closed,
        2_000,
        symbio_plugin_api::PRINCIPAL_MAIN,
        payload,
    )
}

// ── ① 一轮对话的树 ────────────────────────────────────────────────────

#[test]
fn final_builds_scope_root_with_reasoning_and_text_children() {
    let events = vec![
        user_event("u-node", "问 A"),
        final_event(serde_json::json!({
            "text": "答 A",
            "model": "m",
            "root_id": "T1",
            "text_id": "T1-text",
            "reasoning_id": "T1-reason",
            "reasoning": "想了一下",
            "tool_calls": [],
            "rounds": [],
            "status": "completed",
        })),
    ];

    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    assert_eq!(
        got,
        vec![
            Shape {
                id: "u-node".into(),
                parent: None,
                ty: NodeForm::Body,
                identity: Some(NodeRole::User),
                text: "问 A".into(),
                // 落库的用户消息**没有** status（调用方 `..Default::default()`）——
                // 重建不得补（补了就是两个身份，前端按 status 参与合并键）。
                status: None,
            },
            Shape {
                id: "T1".into(),
                parent: None,
                ty: NodeForm::Run,
                identity: Some(NodeRole::Assistant),
                text: String::new(),
                status: Some(NodeStatus::Completed),
            },
            Shape {
                id: "T1-reason".into(),
                parent: Some("T1".into()),
                ty: NodeForm::Reasoning,
                identity: Some(NodeRole::Assistant),
                text: "想了一下".into(),
                status: Some(NodeStatus::Completed),
            },
            Shape {
                id: "T1-text".into(),
                parent: Some("T1".into()),
                ty: NodeForm::Body,
                identity: Some(NodeRole::Assistant),
                text: "答 A".into(),
                status: Some(NodeStatus::Completed),
            },
        ]
    );
}

/// 终答载荷的 `context` 复刻到 Round 骨架的 `meta.context`——智能体读数扫的就是这一格。
#[test]
fn final_payload_context_folds_into_the_turn_skeleton_meta() {
    let events = vec![
        user_event("u-node", "问 A"),
        final_event(serde_json::json!({
            "text": "答 A",
            "model": "m",
            "root_id": "T1",
            "text_id": "T1-text",
            "reasoning_id": null,
            "reasoning": null,
            "tool_calls": [],
            "rounds": [],
            "status": "completed",
            "context": {
                "request_tokens": 4096,
                "limit_tokens": 131_072,
                "section_fit": {
                    "budget_tokens": 1000,
                    "kept_sections": 1,
                    "dropped_sections": [{ "slot": "recall_context", "tokens": 800 }]
                }
            },
        })),
    ];

    let nodes = rebuild(&events, &CHAT, &MESSAGE);
    let root = nodes.iter().find(|n| n.id == "T1").expect("Round 骨架");
    assert_eq!(root.msg_type, Some(NodeKind::Skeleton));
    let meta = root.meta.as_ref().expect("水位随载荷入格");
    assert_eq!(meta["context"]["request_tokens"], 4096);
    assert_eq!(meta["context"]["limit_tokens"], 131_072);
    assert_eq!(meta["context"]["section_fit"]["kept_sections"], 1);
    assert_eq!(
        meta["context"]["section_fit"]["dropped_sections"][0]["slot"],
        "recall_context"
    );
}

/// 载荷没有 `context`（旧事实 / 无段且 provider 没回报用量）⇒ 骨架**不带** meta
/// ——「没记录过」与「水位是 0」是两件事。
#[test]
fn final_without_context_payload_leaves_the_skeleton_meta_empty() {
    let events = vec![
        user_event("u-node", "问 A"),
        final_event(serde_json::json!({
            "text": "答 A",
            "model": "m",
            "root_id": "T1",
            "text_id": "T1-text",
            "reasoning_id": null,
            "reasoning": null,
            "tool_calls": [],
            "rounds": [],
            "status": "completed",
        })),
    ];

    let nodes = rebuild(&events, &CHAT, &MESSAGE);
    let root = nodes.iter().find(|n| n.id == "T1").expect("Round 骨架");
    // 骨架的 `meta` 一定有 `style_tag`（那是节点的形状，不是水位）；
    // 「缺数不出行」判的是 `meta.context` 这一格不出现。
    assert!(
        root.meta
            .as_ref()
            .and_then(|meta| meta.get("context"))
            .is_none(),
        "缺数不出行，不补默认值：{:?}",
        root.meta
    );
}

/// 真实形状：`root_id` 就是发起这一轮的用户消息 id，Round 骨架因此与用户节点**同 id**
/// 被「同 id 只认首次」合并掉——水位必须补到存活的那个节点上，否则读数丢失。
#[test]
fn final_context_survives_when_the_scope_root_is_the_user_message() {
    let events = vec![
        user_event("T1", "问 A"),
        final_event(serde_json::json!({
            "text": "答 A",
            "model": "m",
            "root_id": "T1",
            "text_id": "T1-text",
            "reasoning_id": null,
            "reasoning": null,
            "tool_calls": [],
            "rounds": [],
            "status": "completed",
            "context": { "request_tokens": 64, "limit_tokens": 131_072 },
        })),
    ];

    let nodes = rebuild(&events, &CHAT, &MESSAGE);
    let root = nodes.iter().find(|n| n.id == "T1").expect("用户节点即轮根");
    assert_eq!(
        root.msg_type,
        Some(NodeKind::Body),
        "同 id 只认首次：留下的是先到的用户节点"
    );
    let meta = root.meta.as_ref().expect("水位随载荷折进轮根");
    assert_eq!(meta["context"]["request_tokens"], 64);
    assert_eq!(meta["context"]["limit_tokens"], 131_072);
}

/// reasoning-only：思考与正文同一段内容且无独立文本回复 ⇒ 只出一个 Text 子节点，
/// **不另立 Reasoning 子**（与落库侧 `llm_build_assistant_messages` 同一判据）。
#[test]
fn reasoning_only_does_not_duplicate_the_paragraph() {
    let events = vec![
        user_event("u-node", "问"),
        final_event(serde_json::json!({
            "text": "同一段",
            "root_id": "T1",
            "text_id": "T1-text",
            "reasoning_id": "T1-reason",
            "reasoning": "同一段",
            "status": "completed",
        })),
    ];
    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    assert_eq!(got.len(), 3, "user + Round + 一条 Text，实得 {got:?}");
    assert_eq!(got[2].id, "T1-reason", "reasoning-only 时复用推理子节点 id");
    assert_eq!(got[2].ty, NodeForm::Body);
}

/// 兜底格的 `why`（失败原因）必须折回 Round 节点的 `error`。
///
/// 存在的理由是一条实测事故：一轮跑了 18 个工具轮后模型吐了空正文，整轮落兜底格，
/// 重建把 `rounds[]` 的 18 段思考摊成子节点，却**没人把「为什么失败」带出来**——
/// 界面上是「一串连续思考，然后什么都没有」，与「模型什么也没说」无法区分。
/// 失败原因是网格里的事实（`payload.why`），它就该到界面（组级交代条读节点 `error`）。
#[test]
fn fallback_carries_the_failure_reason_onto_the_turn_node() {
    let events = vec![
        user_event("u-node", "问"),
        Event::pending(
            "fb-1",
            events::EVENT_CHAT_ASSISTANT_FALLBACK,
            Entity::Scope,
            Verb::Closed,
            symbio_plugin_api::PRINCIPAL_MAIN,
        )
        .with_ts(2_000)
        .with_payload(serde_json::json!({
            "text": "",
            "model": "m",
            "root_id": "u-node",
            "text_id": null,
            "reasoning_id": null,
            "reasoning": null,
            "tool_calls": [],
            "rounds": [
                { "text_id": null, "text": null, "reasoning_id": "R0", "reasoning": "第一轮在想" },
                { "text_id": null, "text": null, "reasoning_id": "R1", "reasoning": "第二轮在想" },
            ],
            "status": "failed",
            "reason": "fallback",
            "detail": "model returned empty text",
        })),
    ];

    let got = rebuild(&events, &CHAT, &MESSAGE);
    // 生产形状：`root_id` 就是用户消息事实 id，骨架被「同 id 只认首次」并进用户
    // 节点——失败状态与原因必须一并移交，否则读面看到的是一轮没有交代的失败。
    assert!(
        !got.iter()
            .any(|m| m.id == "u-node" && m.msg_type == Some(NodeKind::Skeleton)),
        "不存在独立的 Round 骨架：它就是用户节点"
    );
    let round = got
        .iter()
        .find(|m| m.id == "u-node")
        .expect("用户节点即轮节点");
    assert_eq!(round.status, Some(NodeStatus::Failed));
    assert_eq!(
        round.error.as_deref(),
        Some("model returned empty text"),
        "失败原因进轮节点的 error——否则交代条只有一句话都没有"
    );

    let shapes = shapes(&got);
    let reasoning: Vec<&Shape> = shapes
        .iter()
        .filter(|s| s.ty == NodeForm::Reasoning)
        .collect();
    assert_eq!(reasoning.len(), 2, "两轮中途思考各一个节点：{shapes:?}");
    assert!(
        !shapes
            .iter()
            .any(|s| s.ty == NodeForm::Body && s.id != "u-node"),
        "空正文不该长出正文节点：{shapes:?}"
    );
}

#[test]
fn final_completed_clears_the_previous_failure_on_the_same_user_root() {
    let final_payload = serde_json::json!({
        "text": "最终回答",
        "model": "m",
        "root_id": "u-node",
        "text_id": "u-node-text",
        "reasoning_id": null,
        "rounds": [],
        "status": "completed",
    });
    let normal = rebuild(
        &[
            user_event("u-node", "问"),
            final_event(final_payload.clone()),
        ],
        &CHAT,
        &MESSAGE,
    );
    let events = vec![
        user_event("u-node", "问"),
        Event::pending(
            "fb-old",
            events::EVENT_CHAT_ASSISTANT_FALLBACK,
            Entity::Scope,
            Verb::Closed,
            symbio_plugin_api::PRINCIPAL_MAIN,
        )
        .with_ts(2_000)
        .with_payload(serde_json::json!({
            "text": "",
            "model": "m",
            "root_id": "u-node",
            "text_id": null,
            "reasoning_id": null,
            "rounds": [],
            "status": "failed",
            "reason": "fallback",
            "detail": "model returned empty text",
        })),
        final_event(final_payload).with_ts(3_000),
    ];

    let got = rebuild(&events, &CHAT, &MESSAGE);
    assert_eq!(
        shapes(&got),
        shapes(&normal),
        "失败后最终成功应与正常成功轮同形，不能留下 Failed/error"
    );
    let root = got
        .iter()
        .find(|m| m.id == "u-node")
        .expect("用户节点即轮节点");
    assert_eq!(root.status, None, "正常用户根不补 Completed 状态");
    assert_eq!(root.error, None, "最终成功必须清除上一轮失败原因");
    let reply = got
        .iter()
        .find(|m| m.id == "u-node-text")
        .expect("最终回答子节点");
    assert_eq!(reply.status, Some(NodeStatus::Completed));
}

#[test]
fn final_completed_restores_a_failed_assistant_text_node() {
    let payload = |status: &str| {
        serde_json::json!({
            "text": "回答",
            "model": "m",
            "root_id": "u-node",
            "text_id": "u-node-text",
            "reasoning_id": null,
            "rounds": [],
            "status": status,
        })
    };
    let got = rebuild(
        &[
            user_event("u-node", "问"),
            final_event(payload("failed")).with_ts(2_000),
            final_event(payload("completed")).with_ts(3_000),
        ],
        &CHAT,
        &MESSAGE,
    );

    let root = got.iter().find(|m| m.id == "u-node").expect("轮根");
    assert_eq!(root.status, None);
    assert_eq!(root.error, None);
    let reply = got
        .iter()
        .find(|m| m.id == "u-node-text")
        .expect("同 id 最终回答");
    assert_eq!(reply.status, Some(NodeStatus::Completed));
    assert!(
        crate::types::has_first_exchange(&got),
        "成功正文必须计入首轮激活"
    );
}

#[test]
fn response_completed_restores_the_same_failed_text_node() {
    let failed = model_output_event(
        symbio_platform::kernel::event::EVENT_FAILED,
        "failed-model-1",
        1_500,
        serde_json::json!({
            "port": "model", "stamp": { "role": "reader" },
            "root_id": "u-node", "text_id": "u-node-text",
            "answer": "半截回答", "calls": [], "status": "failed",
        }),
    );
    let completed = model_output_event(
        symbio_platform::kernel::event::EVENT_RESPONSE,
        "response-model-2",
        2_500,
        serde_json::json!({
            "port": "model", "stamp": { "role": "reader" },
            "root_id": "u-node", "text_id": "u-node-text",
            "answer": "完整回答", "calls": [],
        }),
    );
    let got = rebuild(
        &[user_event("u-node", "问"), failed, completed],
        &CHAT,
        &MESSAGE,
    );

    let replies: Vec<_> = got.iter().filter(|node| node.id == "u-node-text").collect();
    assert_eq!(replies.len(), 1, "同 id 应答不得产出重复正文");
    assert_eq!(replies[0].status, Some(NodeStatus::Completed));
    assert_eq!(
        replies[0]
            .content
            .as_ref()
            .map(|content| content.to_text())
            .as_deref(),
        Some("完整回答"),
        "后到的成功应答必须覆盖同 id 失败正文"
    );
    assert!(
        crate::types::has_first_exchange(&got),
        "协议应答成功也必须计入首轮激活"
    );
}

/// 中止轮的终态落在**轮根**上。
///
/// 中止没有错误信息（它不是失败），所以「有没有 `error`」不能当移交的判据——中止轮
/// 若把它们一起跳过，读面看到的是一轮没有任何终态的对话：与「还在跑」同形，也与
/// 「正常结束」同形。旧形状靠一条**空正文节点**承这个状态，那正是 `dialog` 分支存在
/// 的理由；改成终态移交之后，那条空节点不必存在。
#[test]
fn aborted_status_lands_on_the_round_root() {
    let events = vec![
        user_event("u-node", "慢慢说"),
        Event::pending(
            "af-1",
            events::EVENT_CHAT_ASSISTANT_FINAL,
            Entity::Scope,
            Verb::Closed,
            symbio_plugin_api::PRINCIPAL_MAIN,
        )
        .with_ts(2_000)
        .with_payload(serde_json::json!({
            "root_id": "u-node",
            "status": "aborted",
            "reason": "interrupted",
            "text": "",
            "answer": "",
            "principal": symbio_plugin_api::PRINCIPAL_MAIN,
        })),
    ];

    let got = rebuild(&events, &CHAT, &MESSAGE);
    let root = got
        .iter()
        .find(|m| m.id == "u-node")
        .expect("用户节点即轮节点");
    assert_eq!(
        root.status,
        Some(NodeStatus::Aborted),
        "中止的终态必须写到轮根上，否则这一轮与「正常结束」同形"
    );
    assert_eq!(root.error, None, "中止不是失败，不带错误信息");
    assert_eq!(
        shapes(&got)
            .iter()
            .filter(|s| s.ty == NodeForm::Body && s.id != "u-node")
            .count(),
        0,
        "空正文不再造节点：终态由轮根承担"
    );
}

#[test]
fn later_aborted_round_clears_the_previous_failure_on_the_same_root() {
    let events = vec![
        user_event("u-node", "重试"),
        Event::pending(
            "fb-old",
            events::EVENT_CHAT_ASSISTANT_FALLBACK,
            Entity::Scope,
            Verb::Closed,
            symbio_plugin_api::PRINCIPAL_MAIN,
        )
        .with_ts(2_000)
        .with_payload(serde_json::json!({
            "text": "", "model": "m", "root_id": "u-node",
            "text_id": null, "reasoning_id": null, "rounds": [],
            "why": "old failure"
        })),
        Event::pending(
            "af-new",
            events::EVENT_CHAT_ASSISTANT_FINAL,
            Entity::Scope,
            Verb::Closed,
            symbio_plugin_api::PRINCIPAL_MAIN,
        )
        .with_ts(3_000)
        .with_payload(serde_json::json!({
            "root_id": "u-node", "status": "aborted", "text": "",
            "text_id": null, "reasoning_id": null, "model": "m", "rounds": []
        })),
    ];

    let got = rebuild(&events, &CHAT, &MESSAGE);
    let root = got
        .iter()
        .find(|m| m.id == "u-node")
        .expect("用户节点即轮节点");
    assert_eq!(root.status, Some(NodeStatus::Aborted));
    assert_eq!(root.error, None, "新一轮中止后不再显示上一轮的失败");
}

/// 发起一批工具调用的那条事实：载荷带 `root_id` 与 `calls[]`。
///
/// 产物不再复制轮号，重建按 `tool_call_id` 反查这里登记过的调用 id。
fn tool_requested(calls: &[&str]) -> Event {
    Event::pending(
        "tr-1",
        "tool.requested",
        Entity::Scope,
        Verb::Asserted,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_payload(serde_json::json!({
        "root_id": "T1",
        "calls": calls
            .iter()
            .map(|id| serde_json::json!({ "id": id }))
            .collect::<Vec<_>>(),
    }))
}

/// 一轮的中途产出**随该轮的产物格入格**，于是重建把它排在自己的工具卡片之前。
///
/// 判据是**位置**而不是存在：这些思考本来就记在收束格的 `rounds[]` 里，一个字段都不少。
/// 但重建的顺序锚是格的发射顺序，收束格排在全轮末尾 ⇒ 历史面上十几个思考块连排在
/// **所有工具卡片之后**（实测智能体 fixverify01：实时面是「思考→卡片→思考→卡片」，
/// 重开一次就变成用户报的「大模型连续的思考过程」）。同 id 只认首次出现的那一份 ⇒
/// 产物格先建，收束格 `rounds[]` 里的那份副本不再建第二张卡。
#[test]
fn round_output_rides_the_artifact_cell_and_lands_before_its_tool_card() {
    let round = serde_json::json!({
        "text_id": null, "text": null, "reasoning_id": "R0", "reasoning": "先读 a.md 再说",
    });
    let artifact = |no: u64, call: &str, path: &str, body: &str, round: _| {
        Event::pending(
            format!("a-1-{no}"),
            events::EVENT_ARTIFACT_ADDED,
            Entity::Artifact,
            Verb::Asserted,
            symbio_plugin_api::PRINCIPAL_MAIN,
        )
        .with_ts(1_500)
        .with_payload(serde_json::json!({
            "tool": "read", "text": body, "tool_call_id": call,
            "args": format!("{{\"path\":\"{path}\"}}"),
            "success": true, "round": round,
        }))
    };
    let events = vec![
        user_event("u-node", "读两个文件"),
        tool_requested(&["c0", "c1"]),
        artifact(0, "c0", "a.md", "a 的内容", round.clone()),
        artifact(1, "c1", "b.md", "b 的内容", serde_json::Value::Null),
        final_event(serde_json::json!({
            "text": "都读完了", "model": "m", "root_id": "T1", "text_id": "T1-text",
            "reasoning_id": null, "reasoning": null, "tool_calls": [],
            "rounds": [round], "status": "completed",
        })),
    ];

    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    let at = |id: &str| got.iter().position(|s| s.id == id);
    let reasoning = at("R0").expect("中途思考随产物格建出节点");
    let card = at("c0").expect("工具卡在");
    assert!(
        reasoning < card,
        "思考排在它那一轮的工具卡之前（实测它被收束格挪到全轮末尾）：{got:?}"
    );
    assert_eq!(
        got.iter().filter(|s| s.id == "R0").count(),
        1,
        "收束格 `rounds[]` 的同 id 副本不建第二份"
    );
    assert_eq!(got[reasoning].parent, Some("T1".into()));
    assert_eq!(got[reasoning].ty, NodeForm::Reasoning);
    // 第二格没有 `round`（同一轮只挂第一格）⇒ 一个节点都不多发。
    let c1 = at("c1").expect("第二张卡在");
    assert_eq!(
        at("c1-result").expect("第二条结果在"),
        c1 + 1,
        "第二格只建调用与结果两张卡"
    );
}

// ── ② 工具卡：调用与结果是两张卡，结果挂在调用下 ────────────────────────
#[test]
fn artifact_builds_call_and_result_under_the_call() {
    let events = vec![
        user_event("u-node", "读文件"),
        tool_requested(&["T-016"]),
        Event::pending(
            "a-1-0",
            events::EVENT_ARTIFACT_ADDED,
            Entity::Artifact,
            Verb::Asserted,
            symbio_plugin_api::PRINCIPAL_MAIN,
        )
        .with_ts(1_500)
        .with_payload(serde_json::json!({
            "tool": "read",
            "text": "文件内容",
            "tool_call_id": "T-016",
            "args": "{\"path\":\"a.md\"}",
            "success": true,
        })),
    ];

    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    assert_eq!(got.len(), 3);
    // 调用卡：ToolCall，挂在 Round 根下，正文是**已定稿的参数文本**
    assert_eq!(got[1].id, "T-016");
    assert_eq!(got[1].parent, Some("T1".into()));
    assert_eq!(got[1].ty, NodeForm::Tool);
    assert_eq!(got[1].identity, Some(NodeRole::Assistant));
    assert_eq!(got[1].text, "{\"path\":\"a.md\"}");
    // 结果卡：role=Tool，挂在**调用**下（不是 Round 根）
    assert_eq!(got[2].id, "T-016-result", "结果 id 由调用 id 派生");
    assert_eq!(got[2].parent, Some("T-016".into()));
    assert_eq!(got[2].identity, Some(NodeRole::Tool));
    assert_eq!(got[2].text, "文件内容");
    assert_eq!(got[2].status, Some(NodeStatus::Completed));
}

/// 收束载荷的 `tool_calls[]` 是**引用**（结果正文归 `artifact.added`）——
/// 同 id 不得重复建卡，否则前端会看到两张一样的工具卡。
#[test]
fn tool_calls_reference_does_not_duplicate_the_card() {
    let events = vec![
        tool_requested(&["T-016"]),
        Event::pending(
            "a-1-0",
            events::EVENT_ARTIFACT_ADDED,
            Entity::Artifact,
            Verb::Asserted,
            symbio_plugin_api::PRINCIPAL_MAIN,
        )
        .with_payload(serde_json::json!({
            "tool": "read", "text": "内容", "tool_call_id": "T-016",
            "args": "{}", "success": true,
        })),
        final_event(serde_json::json!({
            "text": "读完了",
            "root_id": "T1",
            "text_id": "T1-text",
            "tool_calls": [{ "id": "T-016", "name": "read", "args": "{}" }],
            "status": "completed",
        })),
    ];
    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    let calls = got.iter().filter(|s| s.id == "T-016").count();
    assert_eq!(calls, 1, "同一张工具卡只能有一份，实得 {calls}");
}

// ── ②b 卡的身份与存在性来自派发清单────────────────────────────

/// 派发清单（`tool.requested`）的**生产形状**：每条调用自带 `{ id, node_id, name, arguments }`。
///
/// 与 [`tool_requested`] 的差别只在载荷齐不齐：那条夹具模仿旧 WAL（只有 `id`），
/// 这条是模型端口今天的写法——`node_id` 就是实时面那张卡的节点身份。
fn dispatch_list(no: u64, root: &str, calls: &[(&str, &str)]) -> Event {
    Event::pending(
        format!("tr-{no}"),
        "tool.requested",
        Entity::Scope,
        Verb::Asserted,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_ts(1_000 + no as i64 * 100)
    .with_payload(serde_json::json!({
        "root_id": root,
        "calls": calls
            .iter()
            .map(|(wire, node)| serde_json::json!({
                "id": wire,
                "node_id": node,
                "name": "demo_prompt",
                "arguments": { "question": "还要继续吗" },
            }))
            .collect::<Vec<_>>(),
    }))
}

/// 一次提问的产物格（`artifact.added`）：等待用户动作的卡。
fn prompt_artifact(no: u64, call: &str) -> Event {
    Event::pending(
        format!("a-{no}"),
        events::EVENT_ARTIFACT_ADDED,
        Entity::Artifact,
        Verb::Asserted,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_ts(1_000 + no as i64 * 100 + 1)
    .with_payload(serde_json::json!({
        "tool": "demo_prompt",
        "text": "还要继续吗",
        "tool_call_id": call,
        "args": "{\"question\":\"还要继续吗\"}",
        "success": true,
        "needs_user_action": true,
        "prompt": { "question": "还要继续吗" },
    }))
}

/// 同一轮两次提问：第二次调用**没有**对应的助手往返（恢复后再次发问），
/// 只有派发清单与产物格——卡必须照样出生，身份取各自 `calls[].node_id`。
///
/// 这条判据在旧形状下会红两次：`node_of_call` 只认助手 `tool_calls[]` ⇒ 卡节点
/// id 退化成 wire id；待答结果的父节点因此指向一个不存在的节点（「一个没有来处
/// 的提问」）。e2e 复现不了它：真实装配里恢复后的再提问仍会经过一次模型往返，
/// 而 `tool.requested` 的 `calls[]` 与那次往返的 `tool_calls[]` 恰好同时在场，
/// 旧代码顺手就拿到了身份（读数见退役用例
/// `e2e/cases/_retired-t105-two-prompts-one-round.mjs`；触发它的结构化提问工具
/// 已退场，这条判据现由本测试独家钉住）。
#[test]
fn cards_are_born_one_by_one_from_the_dispatch_list() {
    let events = vec![
        user_event("T1", "帮我确认两件事"),
        dispatch_list(1, "T1", &[("call_ask_1", "node_ask_1")]),
        prompt_artifact(1, "call_ask_1"),
        dispatch_list(2, "T1", &[("call_ask_2", "node_ask_2")]),
        prompt_artifact(2, "call_ask_2"),
    ];

    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    let cards: Vec<&Shape> = got.iter().filter(|s| s.ty == NodeForm::Tool).collect();
    assert_eq!(
        cards.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        vec!["node_ask_1", "node_ask_2"],
        "每张卡的身份取自己的 `calls[].node_id`，顺序与 `call_id` 一致：{got:?}"
    );
    assert_eq!(cards[0].parent.as_deref(), Some("T1"));
    assert_eq!(cards[1].parent.as_deref(), Some("T1"));

    let prompts: Vec<&Shape> = got
        .iter()
        .filter(|s| s.ty == NodeForm::Interaction)
        .collect();
    assert_eq!(prompts.len(), 2, "两次提问各一张待答卡：{got:?}");
    assert_eq!(prompts[0].id, "call_ask_1-result");
    assert_eq!(prompts[0].parent.as_deref(), Some("node_ask_1"));
    assert_eq!(prompts[1].id, "call_ask_2-result");
    assert_eq!(
        prompts[1].parent.as_deref(),
        Some("node_ask_2"),
        "第二个提问挂在自己的卡下——不能退化成轮节点或 wire id：{got:?}"
    );
}

/// **退化红线**：卡只能由派发清单出生。
///
/// 助手往返的 `calls[]` / `tool_calls[]` 是这张卡的**增量内容**，不是出生事实。
/// 把「已经聚合好的响应」当成出生点，形状上看起来也能凑出一张卡，但那张卡没有
/// 来处：同一批调用若在恢复路径上没有往返，它就不存在；而且它会让产物格把
/// 「这一轮有过一次往返」误当成「这次调用发生过」。
#[test]
fn an_aggregated_response_alone_does_not_birth_a_card() {
    let events = vec![
        user_event("T1", "帮我确认一件事"),
        model_output_event(
            symbio_platform::kernel::event::EVENT_RESPONSE,
            "response-model-1",
            1_500,
            serde_json::json!({
                "port": "model", "stamp": { "role": "reader" },
                "id": "model-1", "attempt": 1,
                "root_id": "T1", "text": null, "answer": null,
                "calls": [{
                    "id": "call_ask_1", "node_id": "node_ask_1",
                    "name": "demo_prompt", "arguments": { "question": "还要继续吗" },
                }],
                "tool_calls": [{
                    "id": "node_ask_1", "wire_id": "call_ask_1",
                    "name": "demo_prompt", "args": "{}",
                }],
                "principal": symbio_plugin_api::PRINCIPAL_MAIN,
            }),
        ),
        prompt_artifact(1, "call_ask_1"),
    ];

    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    assert_eq!(
        got.iter().filter(|s| s.ty == NodeForm::Tool).count(),
        0,
        "没有 `tool.requested` 就没有卡：{got:?}"
    );
    assert_eq!(
        got.iter().filter(|s| s.ty == NodeForm::Interaction).count(),
        0,
        "没有卡就没有可挂的待答结果：{got:?}"
    );
}

// ── ③ 纯函数：同输入 ⇒ 同输出 ─────────────────────────────────────────

#[test]
fn rebuild_is_deterministic() {
    let events = vec![
        user_event("u-node", "问"),
        final_event(serde_json::json!({
            "text": "答", "root_id": "T1", "text_id": "t", "status": "completed",
        })),
    ];
    assert_eq!(
        shapes(&rebuild(&events, &CHAT, &MESSAGE)),
        shapes(&rebuild(&events, &CHAT, &MESSAGE))
    );
}

/// 答话轮收束格 + 思考事实：与 work 轮**同一条**折叠路径。
///
/// 生成产线（`from_context`）的模型推理经 `WordingReply` 带回、随收束格入格
/// ——重建必须复刻它，否则普通答话轮的 Reason 节点重启后消失（AMD MiMo
/// 实测 2026-10-13 的原始缺口）。
///
/// 拓扑判据：答话的正文是**轮根下的正文子节点**（与 work 轮的 `Text` 子同形），
/// 思考与它同级、同挂轮根——答话轮和工具轮的树因此是同一棵，不是两棵。
#[test]
fn answered_turn_folds_into_the_same_tree_as_a_work_turn() {
    let ev = final_event(serde_json::json!({
        "text": "我们刚才在聊 README 的事。",
        "answer": "我们刚才在聊 README 的事。",
        "answer_id": "T1-text",
        "model": "",
        "root_id": "T1",
        "text_id": null,
        "reasoning_id": "ans-reason",
        "reasoning": "想一想：直接从上下文总结。",
        "tool_calls": [],
        "rounds": [],
        "status": "completed",
        "meta": { "surface": "reply", "reason": "from_context" },
    }));

    let msgs = rebuild(std::slice::from_ref(&ev), &CHAT, &MESSAGE);
    assert_eq!(shapes(&msgs).len(), 3, "轮骨架 + 思考子 + 正文子");
    let reply = shape(&msgs[2]);
    assert_eq!(
        reply.id, "T1-text",
        "正文身份取载荷 `answer_id`（与写侧同源）"
    );
    assert_eq!(reply.ty, NodeForm::Body);
    assert_eq!(
        reply.parent.as_deref(),
        Some("T1"),
        "答话挂在轮根下（与工具轮的正文子同级）"
    );
    let reason = shape(&msgs[1]);
    assert_eq!(reason.id, "ans-reason", "id 由载荷给（与流式期同源）");
    assert_eq!(reason.parent.as_deref(), Some("T1"), "思考与正文同级");
    assert_eq!(reason.ty, NodeForm::Reasoning);
    assert_eq!(reason.text, "想一想：直接从上下文总结。");
    assert_eq!(reason.status, Some(NodeStatus::Completed));
    // 对话面标记随载荷复刻：e2e 与 CLI 按这两格认出「这是说给用户的那句话」。
    let meta = msgs[2].meta.as_ref().expect("正文子带对话面标记");
    assert_eq!(meta["surface"], "reply");
    assert_eq!(meta["reason"], "from_context");
}

/// 两个产出点交的两份载荷，折出的是**同一棵树**（出口判据）。
///
/// 左栏是模型端口的形状（`port.rs::outcome_payload`：带 `text_id` / `truncated` /
/// `calls[]`），右栏是答话行的形状（`answer.rs::answer_step`：没有 `text_id`，
/// 对话面标记走 `meta`）。两份载荷的键不能全等——它们掌握的信息不同——但**挂在
/// 哪、是什么节点、正文是什么、状态是什么**必须逐字段相等。终答的病正是这一层
/// 不相等（一条根级、一条轮下），而字段差异只是它的投影。
#[test]
fn the_two_final_writers_fold_into_one_tree() {
    let work_side = final_event(serde_json::json!({
        "root_id": "T1",
        "text": "答 A",
        "text_id": "T1-text",
        "reasoning": "想一想",
        "reasoning_id": "T1-reasoning",
        "answer": "答 A",
        "answer_id": "T1-text",
        "truncated": false,
        "principal": "main",
        "cost_ms": 7,
        "status": "completed",
        "rounds": [],
        "calls": [],
    }));
    let answer_side = final_event(serde_json::json!({
        "root_id": "T1",
        "text": "答 A",
        "answer": "答 A",
        // 答话行没有流式节点 ⇒ `event_output_text_node_id` 回退 `{root}-text`，
        // 与模型端口的 `text_id` 同值。写侧算，读侧不猜。
        "answer_id": "T1-text",
        "reasoning": "想一想",
        "reasoning_id": "T1-reasoning",
        "principal": "main",
        "cost_ms": 7,
        "reason": "completed",
        "meta": { "surface": "reply", "reason": "from_context" },
    }));

    let a = shapes(&rebuild(std::slice::from_ref(&work_side), &CHAT, &MESSAGE));
    let b = shapes(&rebuild(
        std::slice::from_ref(&answer_side),
        &CHAT,
        &MESSAGE,
    ));
    assert_eq!(
        a, b,
        "同一份终答在两条产出路径上必须是同一棵树（id / 父 / 型 / 正文 / 状态）"
    );

    // 反向：拓扑真的被断言覆盖了——把答话行的正文挪成根级，这条用例必须红。
    // （不是再折一遍，而是证明上一条不是「两边都空」的假绿。）
    assert_eq!(a.len(), 3, "轮骨架 + 思考子 + 正文子");
    assert_eq!(a[1].parent.as_deref(), Some("T1"));
    assert_eq!(a[2].parent.as_deref(), Some("T1"));
}

/// 无思考事实（模板产线 / 生成失败退模板）⇒ 轮骨架 + 正文子，**不多发**。
#[test]
fn answered_turn_without_reasoning_stays_one_body_node() {
    let ev = final_event(serde_json::json!({
        "text": "不客气。",
        "answer": "不客气。",
        "model": "",
        "root_id": "T1",
        "reasoning_id": null,
        "reasoning": null,
        "tool_calls": [],
        "rounds": [],
        "status": "completed",
        "meta": { "surface": "reply", "reason": "thanks" },
    }));

    let msgs = rebuild(std::slice::from_ref(&ev), &CHAT, &MESSAGE);
    assert_eq!(shapes(&msgs).len(), 2, "轮骨架 + 恰一条正文子");
    let reply = shape(&msgs[1]);
    assert_eq!(reply.ty, NodeForm::Body);
    assert_eq!(reply.parent.as_deref(), Some("T1"));
    assert_eq!(reply.text, "不客气。");
    assert_eq!(
        msgs[1].meta.as_ref().map(|m| m["reason"].clone()),
        Some(serde_json::json!("thanks"))
    );
}

/// 汇报格的形状复用写入侧的 `ReportDraft::to_message`（`dialog_node(text, "progress", true)`）
/// ——`surface` / `reason` / `exclude_from_context` 三键缺一不可，`exclude_from_context`
/// 更是轮次窗口「不进模型请求包」的判别位。
#[test]
fn reported_mirrors_the_persisted_shape() {
    let ev = Event::pending(
        "rp-1-0",
        EVENT_CHAT_ASSISTANT_REPORTED,
        Entity::Scope,
        Verb::Asserted,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_ts(3_000)
    .with_payload(serde_json::json!({
        "text": "还在跑", "tool_rounds": 2, "quiet_ms": 5_000,
    }));

    let msgs = rebuild(std::slice::from_ref(&ev), &CHAT, &MESSAGE);
    let m = &msgs[0];
    assert_eq!(m.id, "rp-1-0", "载荷缺 id ⇒ 合成 id 取事件 id");
    assert_eq!(m.node_role(), Some(NodeRole::Assistant));
    assert_eq!(form_of(m), NodeForm::Body);
    assert_eq!(m.status, Some(NodeStatus::Completed));
    assert_eq!(m.timestamp, Some(3_000), "时间戳覆写为事件自身的 ts");
    let meta = m.meta.as_ref().expect("汇报必须带 meta");
    assert_eq!(meta["surface"], serde_json::json!("reply"));
    assert_eq!(meta["reason"], serde_json::json!("progress"));
    assert_eq!(meta["exclude_from_context"], serde_json::json!(true));
}

/// 首响挂**轮根**：`parent_id` 取载荷 `root_id`，与工具卡 / 正文同级。
///
/// 根级会让结构轴递归把它排到整轮子树之后——开场白从「第一声」变成「轮末补的一句」。
#[test]
fn opening_hangs_under_the_scope_root() {
    let ev = Event::pending(
        "op-1",
        CHAT.opening,
        Entity::Scope,
        Verb::Asserted,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_ts(2_000)
    .with_payload(serde_json::json!({
        "root_id": "u-node",
        "id": "opening:u-node",
        "reason": "needs_work",
        "text": "我先看一下",
        "exclude_from_context": true,
    }));

    let msgs = rebuild(std::slice::from_ref(&ev), &CHAT, &MESSAGE);
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].parent_id.as_deref(), Some("u-node"));
    assert_eq!(msgs[0].timestamp, Some(2_000), "时间戳覆写为事件自身的 ts");
    let meta = msgs[0].meta.as_ref().expect("首响必须带 meta");
    assert_eq!(meta["surface"], serde_json::json!("reply"));
    assert_eq!(meta["reason"], serde_json::json!("needs_work"));
    assert_eq!(meta["exclude_from_context"], serde_json::json!(true));
}

/// 存量首响事实没有 `root_id`：按节点 id 前缀回填父，不把它永久留在根级。
#[test]
fn opening_without_root_id_backfills_parent_from_its_id() {
    let ev = Event::pending(
        "op-2",
        CHAT.opening,
        Entity::Scope,
        Verb::Asserted,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_ts(3_000)
    .with_payload(serde_json::json!({
        "id": "opening:u-node",
        "reason": "needs_work",
        "text": "我先看一下",
        "exclude_from_context": true,
    }));

    let msgs = rebuild(std::slice::from_ref(&ev), &CHAT, &MESSAGE);
    assert_eq!(msgs[0].parent_id.as_deref(), Some("u-node"));
}

// ── ⑤ 状态是产出事实的状态，落到根与正文上 ────────────────────────────

#[test]
fn aborted_status_lands_on_the_turn_and_its_text() {
    let events = vec![
        user_event("u-node", "问"),
        final_event(serde_json::json!({
            "text": "说到一半", "root_id": "T1", "text_id": "t",
            "status": "aborted",
        })),
    ];
    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    assert_eq!(got[1].status, Some(NodeStatus::Aborted));
    assert_eq!(got[2].status, Some(NodeStatus::Aborted));
    assert_eq!(got[2].text, "说到一半", "半截正文照入格");
}

// ── ④′ 一次模型往返的产出（`response` / `failed`）──────────────────────

/// 一条模型端口的协议事实（`response` / `failed` 走同一形状）。
fn model_output_event(kind: &str, id: &str, ts: i64, payload: serde_json::Value) -> Event {
    Event::pending(
        id,
        kind,
        Entity::Scope,
        Verb::Asserted,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_ts(ts)
    .with_produced_by(1)
    .with_payload(payload)
}

/// 应答格里**答复**那一次（无工具调用）的正文落在 `response` 的位置，节点身份
/// 取载荷 `text_id`（不是收束格的 `answer_id` 再造一份）。
#[test]
fn response_answer_lands_as_a_child_at_its_own_position() {
    let events = vec![
        user_event("u-node", "问"),
        model_output_event(
            symbio_platform::kernel::event::EVENT_RESPONSE,
            "response-model-m-1",
            1_500,
            serde_json::json!({
                "port": "model", "stamp": { "role": "reader" },
                "id": "model-1", "attempt": 1,
                "root_id": "T1", "text_id": "T1-text", "text": "答",
                "answer": "答", "answer_id": "T1-text", "calls": [],
                "principal": symbio_plugin_api::PRINCIPAL_MAIN,
            }),
        ),
    ];
    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    assert_eq!(got.len(), 2, "用户 + 正文（没有额外骨架）：{got:?}");
    assert_eq!(got[1].id, "T1-text");
    assert_eq!(got[1].parent.as_deref(), Some("T1"));
    assert_eq!(got[1].ty, NodeForm::Body);
    assert_eq!(got[1].text, "答");
}

/// **fail-closed 的呈现面**：发言被闸门拒绝的那一轮，答复（无工具调用的往返）
/// 不产节点；工具轮的中途产出照常（它属已经准许的循环）。
///
/// 正文仍在网格里（`response` 事实是模型产出的记录），但从未获准进入对话——
/// 少了这条判据，拒答的那句话会经应答格的重建重新出现在消息列表里。
#[test]
fn denied_speech_keeps_tool_rounds_but_drops_the_answer() {
    let denied = Event::pending(
        "deny-1-speech",
        "model.speech.denied",
        Entity::Scope,
        Verb::Asserted,
        symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/peer-b"),
    )
    .with_ts(3_000)
    .with_payload(serde_json::json!({
        "key": events::EVENT_CHAT_ASSISTANT_FINAL, "kind": "speech", "reason": "denied", "detail": "窄行",
        "root_id": "T1",
    }));
    let events = vec![
        user_event("u-node", "委托出去"),
        // 工具轮：有 `calls` ⇒ 中途正文照常产节点。
        model_output_event(
            symbio_platform::kernel::event::EVENT_RESPONSE,
            "response-model-1",
            1_500,
            serde_json::json!({
                "port": "model", "stamp": { "role": "reader" },
                "id": "model-1", "attempt": 1,
                "root_id": "T1", "text_id": "T1-t0", "text": "让我调用工具",
                "answer": "让我调用工具", "answer_id": "T1-t0",
                "calls": [{ "port": "tool", "id": "c-1", "name": "agent_run", "arguments": {} }],
                "principal": symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/peer-b"),
            }),
        ),
        // 答复轮：无 `calls` ⇒ 被拒后不产节点。
        model_output_event(
            symbio_platform::kernel::event::EVENT_RESPONSE,
            "response-model-2",
            2_000,
            serde_json::json!({
                "port": "model", "stamp": { "role": "reader" },
                "id": "model-2", "attempt": 1,
                "root_id": "T1", "text_id": "T1-t1", "text": "汇总正文",
                "answer": "汇总正文", "answer_id": "T1-t1", "calls": [],
                "principal": symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/peer-b"),
            }),
        ),
        denied,
    ];
    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    assert_eq!(got.len(), 2, "用户 + 工具轮中途正文：{got:?}");
    assert_eq!(got[1].id, "T1-t0");
    assert!(
        !got.iter().any(|s| s.text.contains("汇总正文")),
        "被拒的答复不得出现在重建面：{got:?}"
    );
}

/// 正文用 `MessageContent::Text` 承载（不是 `Parts`）——重建给的是纯文本形态，
/// 与落库侧一致。
#[test]
fn text_content_is_plain_text() {
    let events = vec![user_event("u-node", "问")];
    let msgs = rebuild(&events, &CHAT, &MESSAGE);
    assert!(matches!(msgs[0].content, Some(MessageContent::Text(_))));
}

// ── ⑥ 变更格：编辑 / 删除──────────────────────────

/// 一条 `message.edited`：载荷由**写侧同一条序列化路径**造出来
/// （`serde_json::to_value(&msg)` 再包一层 `{"message": …}`，见
/// `message_events::edited`）。手写 JSON 会让判据钉住我抄的那份，而不是写侧真的落的东西。
fn edited_event(msg: symbio_platform::kernel::chat::chat_node::ChatNode) -> Event {
    Event::pending(
        "m-edit-0",
        EVENT_MESSAGE_EDITED,
        Entity::Message,
        Verb::Asserted,
        symbio_plugin_api::PRINCIPAL_USER,
    )
    .with_payload(serde_json::json!({
        "message": serde_json::to_value(&msg).expect("ChatNode 必然可序列化"),
    }))
}

/// 一条 `message.removed`（载荷 = 被删 id 列表）。
fn removed_event(ids: &[&str]) -> Event {
    Event::pending(
        "m-del-0",
        symbio_plugin_api::events::EVENT_MESSAGE_REMOVED,
        Entity::Message,
        Verb::Closed,
        symbio_plugin_api::PRINCIPAL_USER,
    )
    .with_payload(serde_json::json!({ "ids": ids }))
}

/// 编辑：**换内容，不动位置**（`seq` 原样保留）。
///
/// 「不动位置」是硬要求：`seq` 是前端的排序键、轮次窗口按位置切片。换号等于把这条
/// 消息挪到别处——历史次序当场错乱，而错乱的表现是「模型把后说的话当成先说的」。
#[test]
fn an_edit_replaces_the_node_in_place() {
    let events = vec![
        user_event("u-node", "原始问题"),
        final_event(serde_json::json!({
            "text": "答", "root_id": "T1", "text_id": "T1-text", "status": "completed",
        })),
        edited_event(symbio_platform::kernel::chat::chat_node::ChatNode {
            id: "u-node".into(),
            principal: Some(principal_for(NodeRole::User)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("改过的问题".into())),
            timestamp: Some(1_500),
            ..Default::default()
        }),
    ];

    let msgs = rebuild(&events, &CHAT, &MESSAGE);
    let got = shapes(&msgs);
    assert_eq!(got.len(), 3, "编辑**不新增节点**：{got:?}");
    assert_eq!(got[0].id, "u-node", "位置不变（还是第一条）");
    assert_eq!(got[0].text, "改过的问题", "内容换成新的");
    assert_eq!(got[0].identity, Some(NodeRole::User));
    // 位置锚：编辑前后 `seq` 逐字相同（号不重发）。
    assert_eq!(
        msgs[0].seq,
        Some(1),
        "编辑保留原顺序锚——重发号会让这条在前后两次重建里换个位置"
    );
    assert_eq!(msgs[2].seq, Some(3), "它之后的节点号不受影响");
}

/// 删除：被删节点**消失**，其余保持原序；`seq` 留缺口（顺序锚不是条数）。
#[test]
fn a_removal_drops_the_nodes_and_leaves_seq_gaps() {
    let events = vec![
        user_event("u-node", "第一问"),
        final_event(serde_json::json!({
            "text": "第一答", "root_id": "T1", "text_id": "T1-text", "status": "completed",
        })),
        // 从 Round 根起截断（起点 + 其子节点，与 `truncate_messages` 的区间同形）
        removed_event(&["T1", "T1-text"]),
    ];

    let msgs = rebuild(&events, &CHAT, &MESSAGE);
    let got = shapes(&msgs);
    assert_eq!(got.len(), 1, "被删的两个节点都要没了：{got:?}");
    assert_eq!(got[0].id, "u-node");
    assert_eq!(
        msgs[0].seq,
        Some(1),
        "留下的那条号不变（不重编号——号是顺序锚，不是条数）"
    );
}

/// 整段截断：删掉**全部**节点 ⇒ 空列表（不是「删了但还剩几条」）。
#[test]
fn truncating_everything_yields_an_empty_list() {
    let events = vec![
        user_event("u-node", "问"),
        final_event(serde_json::json!({
            "text": "答", "root_id": "T1", "text_id": "T1-text", "status": "completed",
        })),
        removed_event(&["u-node", "T1", "T1-text"]),
    ];
    assert!(rebuild(&events, &CHAT, &MESSAGE).is_empty(), "全删 ⇒ 空");
}

/// 编辑一个**不在切片里**的节点是空操作——不硬插到末尾。
///
/// 「硬插」会让一段历史在错误的时刻冒出一句话，比不显示更糟。
#[test]
fn an_edit_for_an_unknown_node_adds_nothing() {
    let events = vec![
        user_event("u-node", "问"),
        edited_event(symbio_platform::kernel::chat::chat_node::ChatNode {
            id: "ghost".into(),
            principal: Some(principal_for(NodeRole::User)),
            content: Some(MessageContent::Text("谁都不是".into())),
            ..Default::default()
        }),
    ];
    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id, "u-node");
}

/// 折叠之后**仍是纯函数**（N1）：同输入 ⇒ 逐字同输出。
///
/// 这条不是形式：折叠引入了两张表（索引 / 判死集合），用 `HashMap` 的迭代顺序
/// 写实现就会让它变成**不确定**的——而表现是「同一份 WAL 两次重建次序不同」，
/// 前端按 id 合并时当场错乱。
#[test]
fn rebuild_with_mutations_is_deterministic() {
    let events = vec![
        user_event("u-node", "问"),
        final_event(serde_json::json!({
            "text": "答", "root_id": "T1", "text_id": "T1-text", "status": "completed",
        })),
        edited_event(symbio_platform::kernel::chat::chat_node::ChatNode {
            id: "u-node".into(),
            principal: Some(principal_for(NodeRole::User)),
            content: Some(MessageContent::Text("改过".into())),
            ..Default::default()
        }),
        removed_event(&["T1-text"]),
    ];
    assert_eq!(
        shapes(&rebuild(&events, &CHAT, &MESSAGE)),
        shapes(&rebuild(&events, &CHAT, &MESSAGE))
    );
}

/// 坏载荷（不是合法 `ChatNode`）**跳过**，不让整次重建失败。
///
/// 读侧必须对任意历史事件容错：手工改过的 WAL / 未来版本写的载荷都不该让智能体打不开。
#[test]
fn a_malformed_edit_payload_is_skipped() {
    let events = vec![
        user_event("u-node", "问"),
        Event::pending(
            "m-edit-9",
            EVENT_MESSAGE_EDITED,
            Entity::Message,
            Verb::Asserted,
            symbio_plugin_api::PRINCIPAL_USER,
        )
        .with_payload(serde_json::json!({ "message": "我不是一条消息" })),
    ];
    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].text, "问");
}

// ── ⑦ 压缩快照：**取代**前缀────────────────────────────────

/// 一条 `agent.consolidated`：载荷 = 压缩后的整份消息列表（写侧把
/// `context.messages` 逐条序列化进去，与落库那一份同源）。
fn snapshot_event(msgs: Vec<symbio_platform::kernel::chat::chat_node::ChatNode>) -> Event {
    Event::pending(
        "snap-0",
        symbio_plugin_api::events::EVENT_AGENT_CONSOLIDATED,
        Entity::Message,
        Verb::Progressed,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_ts(3_000)
    .with_payload(serde_json::json!({
        "messages": msgs
            .iter()
            .map(|m| serde_json::to_value(m).expect("ChatNode 必然可序列化"))
            .collect::<Vec<_>>(),
    }))
}

/// 带 `keep_from` 的 `agent.consolidated`只压最旧前缀。
fn snapshot_event_keeping(
    msgs: Vec<symbio_platform::kernel::chat::chat_node::ChatNode>,
    keep_from: &str,
) -> Event {
    let mut event = snapshot_event(msgs);
    event.payload["keep_from"] = serde_json::json!(keep_from);
    event
}

/// 快照列表里的一条普通文本节点。
fn text_msg(
    id: &str,
    role: NodeRole,
    text: &str,
) -> symbio_platform::kernel::chat::chat_node::ChatNode {
    symbio_platform::kernel::chat::chat_node::ChatNode {
        id: id.into(),
        principal: Some(principal_for(role)),
        msg_type: Some(NodeKind::Body),
        content: Some(MessageContent::Text(text.into())),
        ..Default::default()
    }
}

/// 快照**取代**前缀：它之前的事实一律不参与，重建从载荷那份列表开始。
///
/// 少了这一段，一次压缩在重建面上等于**没发生过**——被压掉的消息全部复活，
/// 而压缩的全部意义就是让它们不再进入上下文。
#[test]
fn a_snapshot_rebases_the_prefix() {
    let events = vec![
        user_event("u-old", "被压掉的问题"),
        final_event(serde_json::json!({
            "text": "被压掉的答复", "root_id": "T-old", "text_id": "T-old-text",
            "status": "completed",
        })),
        snapshot_event(vec![
            text_msg("snap-root", NodeRole::User, "[CONTEXT SNAPSHOT] 摘要"),
            text_msg("u-keep", NodeRole::User, "保留的近轮问题"),
            text_msg("T-keep-text", NodeRole::Assistant, "保留的近轮答复"),
        ]),
        user_event("u-new", "压缩之后的问题"),
    ];
    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    let ids: Vec<&str> = got.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["snap-root", "u-keep", "T-keep-text", "u-new"],
        "重建从快照载荷起，之前的事实不参与"
    );
    assert!(
        got.iter()
            .all(|s| s.text != "被压掉的问题" && s.text != "被压掉的答复"),
        "被压掉的不复活"
    );
}

/// 带 `keep_from` 的快照：只取代**最旧前缀**，后缀从该事实起接着折。
///
/// 这是「压一半」的读形状：若读面仍从快照下标之后折，被保留的后缀会整段消失——
/// 而快照只含一条摘要，没有任何东西会红。
#[test]
fn a_snapshot_with_keep_from_preserves_the_uncompressed_suffix() {
    let events = vec![
        frame_event(
            "u-old",
            events::EVENT_USER_MESSAGE,
            Verb::Opened,
            1_000,
            symbio_plugin_api::PRINCIPAL_USER,
            serde_json::json!({ "text": "被压掉的问题", "tier": "full", "id": "u-old" }),
        ),
        frame_event(
            "f-old",
            events::EVENT_CHAT_ASSISTANT_FINAL,
            Verb::Closed,
            1_100,
            symbio_plugin_api::PRINCIPAL_MAIN,
            serde_json::json!({
                "text": "被压掉的答复", "root_id": "T-old", "text_id": "T-old-text",
                "status": "completed",
            }),
        ),
        frame_event(
            "u-keep",
            events::EVENT_USER_MESSAGE,
            Verb::Opened,
            1_500,
            symbio_plugin_api::PRINCIPAL_USER,
            serde_json::json!({ "text": "保留的问题", "tier": "full", "id": "u-keep" }),
        ),
        frame_event(
            "f-keep",
            events::EVENT_CHAT_ASSISTANT_FINAL,
            Verb::Closed,
            1_600,
            symbio_plugin_api::PRINCIPAL_MAIN,
            serde_json::json!({
                "text": "保留的答复", "root_id": "T-keep", "text_id": "T-keep-text",
                "status": "completed",
            }),
        ),
        snapshot_event_keeping(
            vec![text_msg("snap-root", NodeRole::User, "前缀摘要")],
            "u-keep",
        ),
    ];
    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    let ids: Vec<&str> = got.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids[0], "snap-root", "摘要仍是折叠叶，位于最旧段的位置");
    assert!(
        got.iter().any(|s| s.text == "保留的问题"),
        "keep_from 之后的用户发言必须保留：{ids:?}"
    );
    assert!(
        got.iter().any(|s| s.text == "保留的答复"),
        "keep_from 之后的终答必须保留：{ids:?}"
    );
    assert!(
        got.iter()
            .all(|s| s.text != "被压掉的问题" && s.text != "被压掉的答复"),
        "前缀不再复活：{ids:?}"
    );
}

/// **只认最近一次**：更早的快照连它自己的列表都已被后来的快照取代。
#[test]
fn only_the_latest_snapshot_rebases() {
    let events = vec![
        user_event("u-old", "更早的问题"),
        snapshot_event(vec![text_msg("snap-a", NodeRole::User, "第一份摘要")]),
        user_event("u-mid", "中间的问题"),
        snapshot_event(vec![
            text_msg("snap-b", NodeRole::User, "第二份摘要"),
            text_msg("u-keep", NodeRole::User, "保留的近轮"),
        ]),
    ];
    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    let ids: Vec<&str> = got.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, vec!["snap-b", "u-keep"], "取最近一份快照的列表");
}

/// 载荷不是合法列表（`messages` 不是数组）⇒ **不是快照**，整段历史照常折。
///
/// 容错方向必须是「少折」而不是「多抹」：把一条坏载荷当快照，后果是**整段历史
/// 被抹掉**——而那是静默的（列表短了没人会红）。
#[test]
fn a_malformed_snapshot_payload_is_not_a_snapshot() {
    let broken = Event::pending(
        "snap-x",
        symbio_plugin_api::events::EVENT_AGENT_CONSOLIDATED,
        Entity::Message,
        Verb::Progressed,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_payload(serde_json::json!({ "messages": "我不是数组" }));
    let events = vec![user_event("u-node", "问"), broken];
    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id, "u-node");
}

/// 空列表同样**不是**快照：压缩恒产出「至少那条摘要消息」，空数组若被当成有效
/// 快照，整段历史当场消失。
#[test]
fn an_empty_snapshot_list_is_not_a_snapshot() {
    let events = vec![user_event("u-node", "问"), snapshot_event(Vec::new())];
    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    assert_eq!(got.len(), 1, "空列表不得抹掉历史");
}

/// 快照**之后**的变更格照常折叠：被删的从快照列表里剔除，被编辑的换成新读法。
///
/// 这条钉的是「换基不是终点」——快照之后还有一整段 live 事实要接着折。
#[test]
fn mutations_after_the_snapshot_still_fold() {
    let events = vec![
        user_event("u-old", "被压掉的问题"),
        snapshot_event(vec![
            text_msg("snap-root", NodeRole::User, "摘要"),
            text_msg("u-keep", NodeRole::User, "保留的问题"),
            text_msg("u-drop", NodeRole::User, "保留但随后被删"),
        ]),
        edited_event(symbio_platform::kernel::chat::chat_node::ChatNode {
            id: "u-keep".into(),
            principal: Some(principal_for(NodeRole::User)),
            content: Some(MessageContent::Text("保留的问题（改过）".into())),
            ..Default::default()
        }),
        removed_event(&["u-drop"]),
    ];
    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    let ids: Vec<&str> = got.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, vec!["snap-root", "u-keep"], "被删的从快照列表里剔除");
    assert_eq!(got[1].text, "保留的问题（改过）", "编辑照常生效");
}

/// 快照列表的号由**重建自己的发号器**重发，且与后继事件**同一套**（单调）。
///
/// 载荷里那份号是**存储层**的槽位号，与重建的号不是同一套。混用会让
/// 「快照列表内部单调、与后继事件不单调」——而前端的排序键只有一个。
#[test]
fn seq_is_renumbered_monotonically_across_the_snapshot_boundary() {
    let mut snap_msg = text_msg("snap-root", NodeRole::User, "摘要");
    snap_msg.seq = Some(9_999); // 存储层的号：重建必须无视它
    let events = vec![
        user_event("u-old", "被压掉的问题"),
        snapshot_event(vec![snap_msg, text_msg("u-keep", NodeRole::User, "保留")]),
        user_event("u-new", "压缩之后"),
    ];
    let got = rebuild(&events, &CHAT, &MESSAGE);
    let seqs: Vec<i64> = got.iter().filter_map(|m| m.seq).collect();
    assert_eq!(seqs.len(), got.len(), "每条都有号");
    assert_eq!(seqs, vec![1, 2, 3], "从 1 起重发，跨快照边界仍单调");
}

// ── ⑦ 诞生格：`message.added`─────────────────

/// 一条 `message.added`：载荷 = 完整 `ChatNode` 列表（写侧 `message_events::added`
/// 直给，同一条序列化路径——手写 JSON 会钉住我抄的那份）。
fn added_event(msgs: Vec<symbio_platform::kernel::chat::chat_node::ChatNode>) -> Event {
    Event::pending(
        "m-add-0",
        symbio_plugin_api::events::EVENT_MESSAGE_ADDED,
        Entity::Message,
        Verb::Opened,
        symbio_plugin_api::PRINCIPAL_USER,
    )
    .with_payload(serde_json::json!({
        "messages": msgs
            .iter()
            .map(|m| serde_json::to_value(m).expect("ChatNode 必然可序列化"))
            .collect::<Vec<_>>(),
    }))
}

/// 诞生格：载荷里每条消息**逐条出生**、形状逐字保留（不补 `status`、不改内容），
/// 按发射顺序排在已有节点之后。
#[test]
fn an_added_event_births_the_payload_nodes_verbatim() {
    let record = symbio_platform::kernel::chat::chat_node::ChatNode {
        id: "compact-record".into(),
        principal: Some(principal_for(NodeRole::Assistant)),
        msg_type: Some(NodeKind::Body),
        content: Some(MessageContent::Text("〔本轮已压缩〕".into())),
        // 故意**不带** status：重建不得替它补（补了就是两个身份）。
        ..Default::default()
    };
    let events = vec![user_event("u-node", "问"), added_event(vec![record])];

    let msgs = rebuild(&events, &CHAT, &MESSAGE);
    let got = shapes(&msgs);
    assert_eq!(got.len(), 2, "诞生格产节点（与变更格相反）：{got:?}");
    assert_eq!(got[1].id, "compact-record");
    assert_eq!(got[1].text, "〔本轮已压缩〕");
    assert_eq!(got[1].status, None, "载荷没有的状态不得由重建补");
    assert_eq!(msgs[1].seq, Some(2), "按发射顺序排在既有节点之后");
}

/// 同一 id 二次诞生 ⇒ **只认首次**（`Carrier` 文档声称的那一半无害：
/// 该 `Runner` 写成 `Here` 只是多一条被去重的事实，不是多一个节点）。
#[test]
fn a_second_birth_for_a_known_id_does_not_duplicate() {
    let record = symbio_platform::kernel::chat::chat_node::ChatNode {
        id: "u-node".into(),
        principal: Some(principal_for(NodeRole::User)),
        msg_type: Some(NodeKind::Body),
        content: Some(MessageContent::Text("重复出生".into())),
        ..Default::default()
    };
    let events = vec![user_event("u-node", "首次出生"), added_event(vec![record])];

    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    assert_eq!(got.len(), 1, "同 id 只认首次：{got:?}");
    assert_eq!(got[0].text, "首次出生", "留下的是先到的那条");
}

// ── ⑧ 未执行调用：由事实投影，不由写侧补节点（P1c-4 前置）────────────

/// 一条工具端口的协议事实（`request` / `failed` 形状相同，合一个 helper）：
/// 调用事实自带名称与参数（与 `open_one` 同形状），失败事实自带 `why`（与执行体词表同源）。
fn tool_fact_event(kind: &str, id: &str, payload: serde_json::Value) -> Event {
    Event::pending(
        format!("{kind}-{id}-1"),
        kind,
        Entity::Scope,
        Verb::Asserted,
        symbio_plugin_api::PRINCIPAL_MAIN,
    )
    .with_ts(1_500)
    .with_payload(payload)
}

/// 一笔债只有 `failed{not_executed}` 事实时，投影器按事实渲染调用卡与「未执行」
/// 结果子项——写侧不再写节点。父节点的终态由子事实齐备给出。
#[test]
fn a_not_executed_call_is_projected_from_its_failure_fact() {
    let events = vec![
        user_event("u-node", "读文件"),
        model_output_event(
            symbio_platform::kernel::event::EVENT_RESPONSE,
            "response-model-1",
            1_500,
            serde_json::json!({
                "port": "model", "stamp": { "role": "reader" },
                "id": "model-1", "attempt": 1,
                "calls": [{ "port": "tool", "id": "c-1", "name": "read", "arguments": {} }],
            }),
        ),
        tool_fact_event(
            symbio_platform::kernel::event::EVENT_REQUEST,
            "c-1",
            serde_json::json!({
                "port": "tool", "id": "c-1", "attempt": 1,
                "name": "read", "args": { "path": "a.md" },
            }),
        ),
        tool_fact_event(
            symbio_platform::kernel::event::EVENT_FAILED,
            "c-1",
            serde_json::json!({
                "port": "tool", "stamp": { "failure": "tool_call" },
                "id": "c-1", "attempt": 1, "why": "not_executed",
            }),
        ),
    ];

    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    let at = |id: &str| got.iter().position(|s| s.id == id);
    let call = at("c-1").expect("调用卡由 request 事实投影");
    assert_eq!(got[call].ty, NodeForm::Tool);
    assert_eq!(
        got[call].status,
        Some(NodeStatus::Completed),
        "父项终态由子事实给出"
    );
    assert!(got[call].text.contains("a.md"), "参数取 request 事实");

    let result = at("c-1-result").expect("「未执行」结果子项按 failed 事实渲染");
    assert_eq!(got[result].parent.as_deref(), Some("c-1"));
    assert_eq!(got[result].ty, NodeForm::Body);
    assert_eq!(
        got[result].status,
        Some(NodeStatus::Completed),
        "没跑到不是跑失败"
    );
    assert!(got[result].text.contains("未执行"), "{}", got[result].text);
}

/// 真正跑过的调用已有结果子节点：一条同 id 的 `failed` 不得再画第二张结果卡。
#[test]
fn an_executed_call_does_not_get_a_projected_placeholder() {
    // 结果子节点由既有节点表达；投影器只判「这通调用有没有子节点」，与它由谁落格无关。
    let child = symbio_platform::kernel::chat::chat_node::ChatNode {
        id: "res-1".into(),
        parent_id: Some("c-1".into()),
        principal: Some(principal_for(NodeRole::Assistant)),
        msg_type: Some(NodeKind::Body),
        content: Some(MessageContent::Text("内容".into())),
        ..Default::default()
    };
    let events = vec![
        user_event("u-node", "读文件"),
        model_output_event(
            symbio_platform::kernel::event::EVENT_RESPONSE,
            "response-model-1",
            1_500,
            serde_json::json!({
                "port": "model", "stamp": { "role": "reader" },
                "id": "model-1", "attempt": 1,
                "calls": [{ "port": "tool", "id": "c-1", "name": "read", "arguments": {} }],
            }),
        ),
        tool_fact_event(
            symbio_platform::kernel::event::EVENT_REQUEST,
            "c-1",
            serde_json::json!({
                "port": "tool", "id": "c-1", "attempt": 1,
                "name": "read", "args": { "path": "a.md" },
            }),
        ),
        added_event(vec![child]),
        tool_fact_event(
            symbio_platform::kernel::event::EVENT_FAILED,
            "c-1",
            serde_json::json!({
                "port": "tool", "id": "c-1", "attempt": 1, "why": "lease_expired",
            }),
        ),
    ];

    let got = shapes(&rebuild(&events, &CHAT, &MESSAGE));
    assert_eq!(
        got.iter()
            .filter(|s| s.parent.as_deref() == Some("c-1"))
            .count(),
        1,
        "已执行调用只有一张结果卡：{got:?}"
    );
    assert!(
        got.iter().all(|s| s.id != "c-1-result"),
        "不得补第二张「未执行」卡"
    );
}

/// `call_identity` 是**只对旧数据生效的兼容解析**：新数据里 `calls[].id` 就是
/// provider 的 wire id，必须原样返回、不经任何剥键逻辑。
#[test]
fn call_identity_leaves_wire_ids_untouched() {
    assert_eq!(super::call_identity("call_w1"), "call_w1");
    assert_eq!(super::call_identity("call_abc-123"), "call_abc-123");
    // 旧式合成键仍可还原（历史 WAL 的债键形状）。
    assert_eq!(super::call_identity("call-root-c000-model-7"), "model-7");
}
