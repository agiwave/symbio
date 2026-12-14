//! `crates/symbio-plugin-model/src/message_builder.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。
//!
//! ## 落库树在这里是**本地 fixture**
//!
//! 真正的构造器（`llm_build_assistant_messages` / `RoundStreamChildIds` /
//! `RoundOutput::into_messages`）生产上只有 agent 一个消费方，已 从
//! `symbio_plugin_api::llm::turn` 下沉到 `crates/symbio-plugin-model/src/message_builder.rs`；
//! 插件之间禁止互引（`plugin-entry-audit` E-009），本文件不能再调它。
//!
//! 于是两侧**各锁一半**，形状靠注释互指：
//! - 形状（构造器产出什么）→ `crates/symbio-plugin-model/src/message_builder.test.rs` 的
//!   用例 A / A2 / B / C / D 与流式 id 复用回归；
//! - 视图（给定同形状的树怎么扁平化）→ 本文件的用例 E / F 及其余 flatten 用例。

use super::*;

use symbio_plugin_api::chat_node::{NodeKind, NodeStatus};

const ROUND_ID: &str = "round-0001";

/// 身份写 `principal`本文件的树模仿**落库面**（见文件头），
/// `role` 只是反序列化落点，不是写侧的身份来源。
fn principal_for(role: NodeRole) -> symbio_plugin_api::principal::Principal {
    use symbio_plugin_api::principal::Principal;
    match role {
        NodeRole::User => Principal::from_adr(symbio_plugin_api::PRINCIPAL_USER),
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

/// 本地构造一棵落库树（Round 根 + 传入的子节点），形状同
/// `llm_build_assistant_messages` 的产物——形状契约见文件头说明。
fn round_tree(children: Vec<ChatNode>) -> Vec<ChatNode> {
    let mut msgs = vec![ChatNode {
        id: ROUND_ID.to_string(),
        parent_id: None,
        principal: Some(principal_for(NodeRole::Assistant)),
        msg_type: Some(NodeKind::Skeleton),
        meta: Some(serde_json::json!({"style_tag": "run"})),
        content: None,
        status: Some(NodeStatus::Completed),
        timestamp: Some(1),
        ..Default::default()
    }];
    msgs.extend(children);
    msgs
}

/// 落库树的一个子节点（`parent_id` 指向 [`ROUND_ID`]）。
fn child(id: &str, ty: NodeKind, text: &str) -> ChatNode {
    ChatNode {
        id: id.to_string(),
        parent_id: Some(ROUND_ID.to_string()),
        principal: Some(principal_for(NodeRole::Assistant)),
        msg_type: Some(ty),
        content: Some(MessageContent::Text(text.into())),
        status: Some(NodeStatus::Completed),
        timestamp: Some(1),
        ..Default::default()
    }
}

/// 用例（评审 §3.2）：ToolCall 节点 content 已是规范化 JSON 文本（落库时
/// `tc.arguments.to_string()` 产出），flatten 必须**以字符串原样透传**，
/// 让下游 types.rs 走 `is_string()` 快路径、省一次 re-serialize。
/// 同时钉死「不会把合法参数静默改成 `{}`」——这是改动前的行为保真要求。
#[test]
fn tool_call_args_passthrough_as_string_without_reserialize() {
    // ToolCall 必须挂在根级 Round（assistant）之下才会被聚合成 tool_calls。
    let round = ChatNode {
        id: ROUND_ID.to_string(),
        parent_id: None,
        principal: Some(principal_for(NodeRole::Assistant)),
        msg_type: Some(NodeKind::Skeleton),
        meta: Some(serde_json::json!({"style_tag": "run"})),
        status: Some(NodeStatus::Completed),
        ..Default::default()
    };

    let tc = ChatNode {
        id: "tc-1".to_string(),
        parent_id: Some(ROUND_ID.to_string()),
        principal: Some(principal_for(NodeRole::Assistant)),
        msg_type: Some(NodeKind::Skeleton),
        meta: Some(serde_json::json!({"style_tag": "tool", "tool_name": "echo"})),
        content: Some(MessageContent::Text(
            r#"{"text":"mock 回显内容"}"#.to_string(),
        )),
        status: Some(NodeStatus::Completed),
        ..Default::default()
    };

    let native = flatten_chat_messages(&[round, tc]);
    let tool_calls = native
        .iter()
        .find_map(|m| m.tool_calls.as_ref())
        .expect("应聚合出 tool_calls");
    let call = tool_calls.first().expect("应有一个 tool_call");

    assert!(
        call.arguments.is_string(),
        "arguments 应为字符串透传（评审 §3.2），而非重新物化的 Value 对象"
    );
    assert_eq!(
        call.arguments.as_str().unwrap(),
        r#"{"text":"mock 回显内容"}"#,
        "落库文本应原样透传给 LLM 请求，不得被 re-serialize 改动"
    );
}

/// 用例 E：reasoning-only 落库结果扁平化后，LLM 请求里内容只出现一次
/// （防止重复内容顺着 request 包再放大一次）
///
/// 输入是本地 fixture：reasoning-only 的落库形状 = run 骨架 + 单个正文 `Body` 子节点。
/// 「构造器不生成带 reasoning tag 的子节点」这半边锁在
/// `crates/symbio-plugin-model/src/message_builder.test.rs` 的用例 A（见文件头说明）。
#[test]
fn reasoning_only_flattens_to_single_assistant_message() {
    let reasoning = "只有思考";
    let msgs = round_tree(vec![child("round-0001-reason", NodeKind::Body, reasoning)]);

    let natives = flatten_chat_messages(&msgs);
    assert_eq!(natives.len(), 1, "应只产生一条 assistant native message");
    assert_eq!(natives[0].role, NodeRole::Assistant);
    assert_eq!(
        natives[0].content.as_ref().map(|c| c.to_text()),
        Some(reasoning.to_string())
    );
    assert!(
        natives[0].reasoning_content.is_none(),
        "reasoning-only 场景不应再额外携带 reasoning_content（内容已在 content 中）"
    );
}

/// 用例 F：普通 reasoning + 文本 扁平化后 content 与 reasoning_content 各归其位
///
/// 输入是本地 fixture（run 骨架 + 推理 Body + 正文 Body 三节点）；三节点的产出形状锁在
/// `crates/symbio-plugin-model/src/message_builder.test.rs` 的用例 B（见文件头说明）。
#[test]
fn reasoning_with_reply_flattens_into_content_and_reasoning_content() {
    let msgs = round_tree(vec![
        child("round-0001-reason", NodeKind::Notice, "思考过程")
            .with_style_tag(symbio_plugin_api::chat_node::CHAT_STYLE_TAG_REASONING),
        child("round-0001-text", NodeKind::Body, "正常回复"),
    ]);

    let natives = flatten_chat_messages(&msgs);
    assert_eq!(natives.len(), 1);
    assert_eq!(
        natives[0].content.as_ref().map(|c| c.to_text()),
        Some("正常回复".to_string())
    );
    assert_eq!(natives[0].reasoning_content.as_deref(), Some("思考过程"));
}

/// 请求视图只保留最近 RETAINED_RECENT_REASONING 条思考。
///
/// 3 个携带 Reasoning 子节点的 Round 依序出现时，最早 1 条的 reasoning_content
/// 必须被剥离（但正文保留、消息不得整条消失），最近 2 条完整回传——
/// 防止上下文完全没有思考时模型重复思考，同时避免全量回传浪费 token。
#[test]
fn flatten_keeps_only_recent_reasoning_in_request_view() {
    let mk_round = |round_id: &str, reasoning: &str, reply: &str| -> Vec<ChatNode> {
        vec![
            ChatNode {
                id: round_id.into(),
                parent_id: None,
                principal: Some(principal_for(NodeRole::Assistant)),
                msg_type: Some(NodeKind::Skeleton),
                meta: Some(serde_json::json!({"style_tag": "run"})),
                content: None,
                status: Some(NodeStatus::Completed),
                timestamp: Some(1),
                ..Default::default()
            },
            ChatNode {
                id: format!("{round_id}-reason"),
                parent_id: Some(round_id.into()),
                principal: Some(principal_for(NodeRole::Assistant)),
                msg_type: Some(NodeKind::Notice),
                meta: Some(serde_json::json!({"style_tag": "reasoning"})),
                content: Some(MessageContent::Text(reasoning.into())),
                status: Some(NodeStatus::Completed),
                timestamp: Some(1),
                ..Default::default()
            },
            ChatNode {
                id: format!("{round_id}-text"),
                parent_id: Some(round_id.into()),
                principal: Some(principal_for(NodeRole::Assistant)),
                msg_type: Some(NodeKind::Body),
                content: Some(MessageContent::Text(reply.into())),
                status: Some(NodeStatus::Completed),
                timestamp: Some(1),
                ..Default::default()
            },
        ]
    };

    let mut msgs = vec![ChatNode {
        id: "u1".into(),
        parent_id: None,
        principal: Some(principal_for(NodeRole::User)),
        msg_type: Some(NodeKind::Body),
        content: Some(MessageContent::Text("开始".into())),
        status: Some(NodeStatus::Completed),
        timestamp: Some(0),
        ..Default::default()
    }];
    msgs.extend(mk_round("round-1", "思考一", "回复一"));
    msgs.extend(mk_round("round-2", "思考二", "回复二"));
    msgs.extend(mk_round("round-3", "思考三", "回复三"));

    let natives = flatten_chat_messages(&msgs);

    let assistant: Vec<&NativeMessage> = natives
        .iter()
        .filter(|n| n.role == NodeRole::Assistant)
        .collect();
    assert_eq!(assistant.len(), 3, "三个 Round 都应聚合为 assistant 消息");

    let by_content = |reply: &str| -> &NativeMessage {
        assistant
            .iter()
            .copied()
            .find(|n| n.content.as_ref().map(|c| c.to_text()) == Some(reply.to_string()))
            .unwrap_or_else(|| panic!("应存在正文为 {reply} 的 assistant 消息"))
    };

    let first = by_content("回复一");
    assert!(
        first.reasoning_content.is_none(),
        "最早一条思考应被裁剪出请求视图"
    );
    assert_eq!(
        by_content("回复二").reasoning_content.as_deref(),
        Some("思考二")
    );
    assert_eq!(
        by_content("回复三").reasoning_content.as_deref(),
        Some("思考三")
    );
}

/// 孤儿 tool 结果（parent 指向已被 get_context_messages 过滤掉的 tool_call）不得进入
/// LLM 请求包。复现 Bug：父 ToolCall 被过滤后，其 role=Tool 结果子节点若仍被保留，
/// 会携带非法 tool_call_id → provider 报 400 "messages[N]: data did not match any variant"。
#[test]
fn orphan_tool_result_is_dropped() {
    let round_id = "round-orphan";
    let dead_tc_id = "tc-already-filtered"; // 该 tool_call 已被上下文过滤，列表中不存在

    let msgs = vec![
        ChatNode {
            id: "u1".into(),
            parent_id: None,
            principal: Some(principal_for(NodeRole::User)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("hello".into())),
            status: Some(NodeStatus::Completed),
            timestamp: Some(1),
            ..Default::default()
        },
        ChatNode {
            id: round_id.into(),
            parent_id: None,
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Skeleton),
            meta: Some(serde_json::json!({"style_tag": "run"})),
            content: None,
            status: Some(NodeStatus::Completed),
            timestamp: Some(2),
            ..Default::default()
        },
        ChatNode {
            id: "r1".into(),
            parent_id: Some(round_id.into()),
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("ok".into())),
            status: Some(NodeStatus::Completed),
            timestamp: Some(2),
            ..Default::default()
        },
        // 孤儿工具结果：parent_id 指向已不存在的 tool_call
        ChatNode {
            id: "orphan-tool".into(),
            parent_id: Some(dead_tc_id.into()),
            principal: Some(principal_for(NodeRole::Tool)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("stale result".into())),
            status: Some(NodeStatus::Completed),
            timestamp: Some(3),
            ..Default::default()
        },
    ];

    let natives = flatten_chat_messages(&msgs);
    assert!(
        natives.iter().all(|n| n.role != NodeRole::Tool),
        "孤儿 tool 结果不得进入 LLM 请求包"
    );
}

/// 反向控制：合法关联（Round → ToolCall → Tool 结果）的 tool 结果必须保留，
/// 防止清洗逻辑误伤正常链路。
#[test]
fn linked_tool_result_is_retained() {
    let round_id = "round-linked";
    let tc_id = "tc-linked";

    let msgs = vec![
        ChatNode {
            id: "u1".into(),
            parent_id: None,
            principal: Some(principal_for(NodeRole::User)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("read?".into())),
            status: Some(NodeStatus::Completed),
            timestamp: Some(1),
            ..Default::default()
        },
        ChatNode {
            id: round_id.into(),
            parent_id: None,
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Skeleton),
            meta: Some(serde_json::json!({"style_tag": "run"})),
            content: None,
            status: Some(NodeStatus::Completed),
            timestamp: Some(2),
            ..Default::default()
        },
        ChatNode {
            id: "r1".into(),
            parent_id: Some(round_id.into()),
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("let me read".into())),
            status: Some(NodeStatus::Completed),
            timestamp: Some(2),
            ..Default::default()
        },
        ChatNode {
            id: tc_id.into(),
            parent_id: Some(round_id.into()),
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Skeleton),
            meta: Some(serde_json::json!({"style_tag": "tool", "tool_name": "read_file"})),
            content: Some(MessageContent::Text("{}".into())),
            status: Some(NodeStatus::Completed),
            timestamp: Some(2),
            ..Default::default()
        },
        ChatNode {
            id: "res1".into(),
            parent_id: Some(tc_id.into()),
            principal: Some(principal_for(NodeRole::Tool)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("file content".into())),
            status: Some(NodeStatus::Completed),
            timestamp: Some(3),
            ..Default::default()
        },
    ];

    let natives = flatten_chat_messages(&msgs);
    let tool_native = natives.iter().find(|n| n.role == NodeRole::Tool);
    assert!(tool_native.is_some(), "合法 tool 结果必须保留");
    assert_eq!(tool_native.unwrap().tool_call_id.as_deref(), Some(tc_id));
}

/// 空 assistant 回合（无文本/推理/工具调用）不得进入 LLM 请求包，
/// 否则触发 provider 校验错误。
#[test]
fn empty_assistant_turn_is_dropped() {
    let msgs = vec![
        ChatNode {
            id: "u1".into(),
            parent_id: None,
            principal: Some(principal_for(NodeRole::User)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("hi".into())),
            status: Some(NodeStatus::Completed),
            timestamp: Some(1),
            ..Default::default()
        },
        ChatNode {
            id: "round-empty".into(),
            parent_id: None,
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Skeleton),
            meta: Some(serde_json::json!({"style_tag": "run"})),
            content: None,
            status: Some(NodeStatus::Completed),
            timestamp: Some(2),
            ..Default::default()
        },
    ];

    let natives = flatten_chat_messages(&msgs);
    assert_eq!(natives.len(), 1, "空 assistant 回合不应进入 LLM 请求");
    assert_eq!(natives[0].role, NodeRole::User);
}

/// `to_api_value` 对缺失 content 的消息兜底为空串而非 null：
/// User 与「无工具调用的 assistant」都不能发 `null` 到 provider（否则 400 反序列化失败）。
#[test]
fn to_api_value_uses_empty_string_for_missing_content() {
    let user = NativeMessage {
        role: NodeRole::User,
        content: None,
        ..Default::default()
    };
    assert_eq!(
        user.to_api_value()["content"],
        serde_json::json!(""),
        "User 缺 content 应兜底为空串而非 null"
    );

    let assistant_no_tc = NativeMessage {
        role: NodeRole::Assistant,
        content: None,
        ..Default::default()
    };
    assert_eq!(
        assistant_no_tc.to_api_value()["content"],
        serde_json::json!(""),
        "无工具调用的 assistant 缺 content 应兜底为空串而非 null"
    );
}

/// `to_api_value` 对「带工具调用的 assistant」保留 content=null（OpenAI 约定），
/// 不得误改为空串，否则 provider 会拒绝。
#[test]
fn to_api_value_keeps_null_for_assistant_with_tool_calls() {
    let tool_calls = vec![ToolCall {
        id: Some("call_1".into()),
        kind: Some("function".into()),
        name: "read_file".into(),
        arguments: serde_json::json!({}),
    }];
    let m = NativeMessage {
        role: NodeRole::Assistant,
        content: None,
        tool_calls: Some(tool_calls),
        ..Default::default()
    };
    let v = m.to_api_value();
    assert_eq!(
        v["content"],
        serde_json::Value::Null,
        "带工具调用的 assistant 允许 content=null（OpenAI 约定）"
    );
    assert!(v.get("tool_calls").is_some(), "tool_calls 必须保留");
}

// ── "继续智能体"中断可见性 ─────────────────────────────────────────────

/// 失败 Round 的半截输出必须进入 LLM 请求包，并附加中断说明：
/// 模型应看到「上次输出 → 中断说明 → 用户新消息」的连贯序列
/// （等价于用户打断了模型说话，然后继续）。
#[test]
fn failed_turn_visible_with_interrupt_note() {
    let msgs = vec![
        ChatNode {
            id: "u1".into(),
            parent_id: None,
            principal: Some(principal_for(NodeRole::User)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("讲讲并发".into())),
            status: Some(NodeStatus::Completed),
            timestamp: Some(1),
            ..Default::default()
        },
        ChatNode {
            id: "round-x".into(),
            parent_id: None,
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Skeleton),
            meta: Some(serde_json::json!({"style_tag": "run"})),
            content: None,
            status: Some(NodeStatus::Failed),
            error: Some("用户中止".into()),
            timestamp: Some(2),
            ..Default::default()
        },
        ChatNode {
            id: "round-x-text".into(),
            parent_id: Some("round-x".into()),
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("Go 的 channel 是…".into())),
            status: Some(NodeStatus::Completed),
            timestamp: Some(2),
            ..Default::default()
        },
        ChatNode {
            id: "u2".into(),
            parent_id: None,
            principal: Some(principal_for(NodeRole::User)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("换个思路".into())),
            status: Some(NodeStatus::Completed),
            timestamp: Some(3),
            ..Default::default()
        },
    ];

    let natives = flatten_chat_messages(&msgs);
    assert_eq!(natives.len(), 3, "user1 + 失败 assistant + user2");
    assert_eq!(natives[0].role, NodeRole::User);
    assert_eq!(natives[1].role, NodeRole::Assistant);
    assert_eq!(natives[2].role, NodeRole::User);

    let text = natives[1].content.as_ref().map(|c| c.to_text()).unwrap();
    assert!(
        text.starts_with("Go 的 channel 是…"),
        "半截输出必须保留在正文开头"
    );
    assert!(text.contains("本轮回复被中断"), "应附加中断说明");
    assert!(text.contains("用户中止"), "中断说明应包含失败原因");
}

/// 中断发生在任何输出之前（失败 Round 无子节点）：Round 因中断说明非空而保留，
/// 不得被「空 assistant 回合」清洗误删——否则模型不知道上一轮发生过中断。
#[test]
fn failed_turn_without_children_survives_with_note() {
    let msgs = vec![
        ChatNode {
            id: "u1".into(),
            parent_id: None,
            principal: Some(principal_for(NodeRole::User)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("hi".into())),
            status: Some(NodeStatus::Completed),
            timestamp: Some(1),
            ..Default::default()
        },
        ChatNode {
            id: "round-empty".into(),
            parent_id: None,
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Skeleton),
            meta: Some(serde_json::json!({"style_tag": "run"})),
            content: None,
            status: Some(NodeStatus::Failed),
            timestamp: Some(2),
            ..Default::default()
        },
    ];

    let natives = flatten_chat_messages(&msgs);
    assert_eq!(natives.len(), 2, "失败 Round 携带中断说明，不得被清洗丢弃");
    assert_eq!(natives[1].role, NodeRole::Assistant);
    let text = natives[1].content.as_ref().map(|c| c.to_text()).unwrap();
    assert!(text.contains("本轮回复被中断"));
}

/// 中止打断工具执行（ToolCall 已持久化、结果未产生）：flatten 合成占位
/// tool 结果，避免请求包出现「有 tool_call 无 tool_result」触发 provider 400。
#[test]
fn interrupted_tool_call_gets_placeholder_result() {
    let msgs = vec![
        ChatNode {
            id: "u1".into(),
            parent_id: None,
            principal: Some(principal_for(NodeRole::User)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("跑下测试".into())),
            status: Some(NodeStatus::Completed),
            timestamp: Some(1),
            ..Default::default()
        },
        ChatNode {
            id: "round-tc".into(),
            parent_id: None,
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Skeleton),
            meta: Some(serde_json::json!({"style_tag": "run"})),
            content: None,
            status: Some(NodeStatus::Failed),
            error: Some("用户中止".into()),
            timestamp: Some(2),
            ..Default::default()
        },
        ChatNode {
            id: "tc-x".into(),
            parent_id: Some("round-tc".into()),
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Skeleton),
            meta: Some(serde_json::json!({"style_tag": "tool", "tool_name": "run_tests"})),
            content: Some(MessageContent::Text("{}".into())),
            status: Some(NodeStatus::Completed),
            timestamp: Some(2),
            ..Default::default()
        },
    ];

    let natives = flatten_chat_messages(&msgs);
    let tool = natives
        .iter()
        .find(|n| n.role == NodeRole::Tool)
        .expect("无结果的 ToolCall 必须合成占位 tool 结果");
    assert_eq!(tool.tool_call_id.as_deref(), Some("tc-x"));
    let text = tool.content.as_ref().map(|c| c.to_text()).unwrap();
    assert!(text.contains("run_tests"), "占位结果应指明工具名");
    assert!(text.contains("被中断"), "占位结果应说明执行被中断");

    let assistant = natives
        .iter()
        .find(|n| n.role == NodeRole::Assistant)
        .expect("失败 Round 仍应聚合为 assistant");
    assert_eq!(
        assistant.tool_calls.as_ref().map(|c| c.len()),
        Some(1),
        "tool_call 本身必须保留"
    );
}

/// 失败的工具结果（status=Failed，工具执行出错）推导 success=Some(false)：
/// 触发 Anthropic tool_result 的 is_error=true；成功的工具结果保持 None。
#[test]
fn failed_tool_result_sets_success_false() {
    let mk_turn_with_tool = |round_id: &str, tc_id: &str, res_id: &str, failed: bool| {
        vec![
            ChatNode {
                id: round_id.into(),
                parent_id: None,
                principal: Some(principal_for(NodeRole::Assistant)),
                msg_type: Some(NodeKind::Skeleton),
                meta: Some(serde_json::json!({"style_tag": "run"})),
                content: None,
                status: Some(NodeStatus::Completed),
                timestamp: Some(1),
                ..Default::default()
            },
            ChatNode {
                id: tc_id.into(),
                parent_id: Some(round_id.into()),
                principal: Some(principal_for(NodeRole::Assistant)),
                msg_type: Some(NodeKind::Skeleton),
                meta: Some(serde_json::json!({"style_tag": "tool", "tool_name": "read_file"})),
                content: Some(MessageContent::Text("{}".into())),
                status: Some(NodeStatus::Completed),
                timestamp: Some(1),
                ..Default::default()
            },
            ChatNode {
                id: res_id.into(),
                parent_id: Some(tc_id.into()),
                principal: Some(principal_for(NodeRole::Tool)),
                msg_type: Some(NodeKind::Body),
                content: Some(MessageContent::Text("result".into())),
                status: Some(if failed {
                    NodeStatus::Failed
                } else {
                    NodeStatus::Completed
                }),
                timestamp: Some(2),
                ..Default::default()
            },
        ]
    };

    let mut msgs = mk_turn_with_tool("round-f", "tc-f", "res-f", true);
    msgs.extend(mk_turn_with_tool("round-s", "tc-s", "res-s", false));

    let natives = flatten_chat_messages(&msgs);
    let failed_tool = natives
        .iter()
        .find(|n| n.tool_call_id.as_deref() == Some("tc-f"))
        .expect("失败工具结果应保留");
    assert_eq!(failed_tool.role, NodeRole::Tool);
    assert_eq!(
        failed_tool.success,
        Some(false),
        "失败工具结果必须推导 success=false（Anthropic is_error）"
    );

    let ok_tool = natives
        .iter()
        .find(|n| n.tool_call_id.as_deref() == Some("tc-s"))
        .expect("成功工具结果应保留");
    assert_eq!(ok_tool.success, None, "成功工具结果保持 None");
}

/// 压缩节点**不是对话内容**，不得进入请求包。
///
/// 它是系统对历史的一次整理动作，只服务于前端呈现与事后审计。发进请求包
/// 既白占上下文，又会让模型把"系统整理过上下文"当成一条事实陈述读进去。
#[test]
fn compression_nodes_are_excluded_from_request_view() {
    let msgs = vec![
        ChatNode {
            id: "u1".into(),
            principal: Some(principal_for(NodeRole::User)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("问题".into())),
            ..Default::default()
        },
        ChatNode {
            id: "c1".into(),
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Notice),
            meta: Some(serde_json::json!({"style_tag": "compression"})),
            content: Some(MessageContent::Text("已压缩上下文（12 → 4 条）".into())),
            status: Some(NodeStatus::Completed),
            ..Default::default()
        },
    ];
    let natives = flatten_chat_messages(&msgs);
    assert_eq!(natives.len(), 1, "压缩节点必须被剔除出请求包");
    assert_eq!(natives[0].role, NodeRole::User);
}

/// **C-D3**：带 `meta.exclude_from_context` 的节点不进请求包。
///
/// 这是**唯一**一条能挡住"界面文本污染模型上下文"的约束，而且它违反时
/// **不会产生任何错误信号**（C-D3 属于 J3 那一类）——因此必须在这里被钉住。
///
/// 场景取自真实形态：判决说「要干活」时，`agent` 会先落一条面向用户的首响
/// （「好的，我去看看」）再进工具循环。那条首响是**根级 `role = assistant`**，
/// 若不剔除，同一轮的请求包会变成 `user → assistant(首响) → assistant(tool_calls)`——
/// 连续两条 `assistant`，部分协议直接 400。
#[test]
fn nodes_marked_exclude_from_context_are_dropped() {
    let msgs = vec![
        ChatNode {
            id: "u1".into(),
            principal: Some(principal_for(NodeRole::User)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("读一下 README".into())),
            ..Default::default()
        },
        ChatNode {
            id: "f1".into(),
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("好的，我去看看。".into())),
            status: Some(NodeStatus::Completed),
            meta: Some(serde_json::json!({ "surface": "reply", "exclude_from_context": true })),
            ..Default::default()
        },
    ];
    let natives = flatten_chat_messages(&msgs);
    assert_eq!(natives.len(), 1, "标记节点必须被剔除出请求包");
    assert_eq!(natives[0].role, NodeRole::User);
}

/// 标记的**取值**是判据，不是"有没有 `meta`"：
/// 同一条节点去掉标记后必须照常进包（否则就是把"有没有 meta"当成了判据，
/// 而工具结果节点本来就带 `meta.success`——那会把工具结果全丢掉）。
#[test]
fn unmarked_meta_nodes_still_enter_the_request_view() {
    let msgs = vec![
        ChatNode {
            id: "u1".into(),
            principal: Some(principal_for(NodeRole::User)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("读一下 README".into())),
            ..Default::default()
        },
        ChatNode {
            id: "f1".into(),
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("好的，我去看看。".into())),
            status: Some(NodeStatus::Completed),
            meta: Some(serde_json::json!({ "surface": "reply" })),
            ..Default::default()
        },
        ChatNode {
            id: "f2".into(),
            principal: Some(principal_for(NodeRole::Assistant)),
            msg_type: Some(NodeKind::Body),
            content: Some(MessageContent::Text("显式 false 也不剔除".into())),
            status: Some(NodeStatus::Completed),
            meta: Some(serde_json::json!({ "exclude_from_context": false })),
            ..Default::default()
        },
    ];
    let natives = flatten_chat_messages(&msgs);
    assert_eq!(natives.len(), 3, "只有显式 true 才剔除");
}

// ==================== 事故知识的具名判据====================
//
// 这两条历史上只活在注释里，出事两次：树形路径拼错（结果配给了别的调用 / 包装形式
// 认不出来）、降级后恢复轮丢失（回传了 provider 不认识的 id）。e2e
// `_retired-t27-ask-user-resume` 与 `t38-transcript-tool-projection` 各端到端证了一次，
// 但端到端红了只知道「请求包不对」，指不出是哪一格——下面三条把它钉在换算面上。

/// 夹具的一个节点。`role` 格的直写**集中在这一处**，其余夹具都经它。
fn cell(
    id: &str,
    parent: Option<&str>,
    role: NodeRole,
    style: &str,
    kind: NodeKind,
    text: &str,
) -> ChatNode {
    ChatNode {
        id: id.to_string(),
        parent_id: parent.map(str::to_string),
        principal: Some(principal_for(role)),
        msg_type: Some(kind),
        meta: (!style.is_empty()).then(|| serde_json::json!({ "style_tag": style })),
        content: (!text.is_empty()).then(|| MessageContent::Text(text.to_string())),
        status: Some(NodeStatus::Completed),
        timestamp: Some(1),
        ..Default::default()
    }
}

/// 一个 ToolCall 节点（`meta.tool_name` 是工具名来源，`wire` 是 provider 签发的 call_id）
fn tool_call(id: &str, parent: &str, name: &str, wire: Option<&str>) -> ChatNode {
    let mut node = cell(
        id,
        Some(parent),
        NodeRole::Assistant,
        "tool",
        NodeKind::Skeleton,
        "{}",
    );
    if let Some(obj) = node.meta.as_mut().and_then(|m| m.as_object_mut()) {
        obj.insert("tool_name".to_string(), serde_json::json!(name));
    }
    node.tool_call_id = wire.map(str::to_string);
    node
}

/// **t27 那半**：恢复轮里的 `tool_call_id` 必须是 provider 认识的 **wire id**，
/// 不是智能体内的节点 id。两者分离后（节点 id 智能体内唯一、wire id 可能被网关跨轮复用），
/// 回传错的那一个 ⇒ 部分协议（OpenAI Responses 的 call_id 链）直接 400，
/// 整轮恢复不回来。占位结果同样要配这个 id——「有请求无响应」的形状必须自洽。
#[test]
fn resumed_request_view_pairs_everything_with_the_providers_wire_id() {
    let mut tc = tool_call("tc-node", "round-r", "run_tests", Some("call-77"));
    tc.timestamp = Some(2);
    let msgs = vec![
        cell("u1", None, NodeRole::User, "", NodeKind::Body, "跑下测试"),
        cell(
            "round-r",
            None,
            NodeRole::Assistant,
            "run",
            NodeKind::Skeleton,
            "",
        ),
        tc,
    ];

    let natives = flatten_chat_messages(&msgs);
    let assistant = natives
        .iter()
        .find(|n| n.role == NodeRole::Assistant && n.tool_calls.is_some())
        .expect("ToolCall 必须聚合进 assistant.tool_calls");
    assert_eq!(
        assistant.tool_calls.as_ref().unwrap()[0].id.as_deref(),
        Some("call-77"),
        "回传给 provider 的 tool_call id 是 wire id"
    );

    let placeholder = natives
        .iter()
        .find(|n| n.role == NodeRole::Tool)
        .expect("无结果的 ToolCall 必须合成占位 tool 结果");
    assert_eq!(
        placeholder.tool_call_id.as_deref(),
        Some("call-77"),
        "占位结果要配同一个 wire id，否则它自己就是孤儿（会被 clean_request 扔掉）"
    );

    assert!(
        !natives
            .iter()
            .any(|n| n.tool_call_id.as_deref() == Some("tc-node")
                || n.tool_calls
                    .as_ref()
                    .map(|calls| calls.iter().any(|c| c.id.as_deref() == Some("tc-node")))
                    .unwrap_or(false)),
        "节点 id 不得冒充 wire id 出现在请求包里"
    );
}

/// **t38 那半**：工具结果被一个 `Round`(role=Tool) 包着（子 agent 智能体整包回写的形状）
/// 时也要配得上——`find_tool_result` 的第 2 条路径。认不出来就等于「跨轮看不见
/// 上一轮的工具结果」，模型会重跑同一个工具。
#[test]
fn tool_result_wrapped_by_a_subagent_turn_is_still_paired() {
    let msgs = vec![
        cell(
            "u1",
            None,
            NodeRole::User,
            "",
            NodeKind::Body,
            "问一下子 agent",
        ),
        cell(
            "round-a",
            None,
            NodeRole::Assistant,
            "run",
            NodeKind::Skeleton,
            "",
        ),
        tool_call("tc-a", "round-a", "agent_run", Some("call-a")),
        cell(
            "wrap",
            Some("tc-a"),
            NodeRole::Tool,
            "run",
            NodeKind::Skeleton,
            "",
        ),
        cell(
            "inner",
            Some("wrap"),
            NodeRole::Tool,
            "",
            NodeKind::Body,
            "子 agent 的正文",
        ),
    ];

    let natives = flatten_chat_messages(&msgs);
    let tool = natives
        .iter()
        .find(|n| n.role == NodeRole::Tool)
        .expect("包装形状下的工具结果必须被认出来");
    assert_eq!(tool.tool_call_id.as_deref(), Some("call-a"));
    assert_eq!(
        tool.content.as_ref().map(|c| c.to_text()).as_deref(),
        Some("子 agent 的正文"),
        "取的是包装节点里那条 Text，不是包装节点本身"
    );
}

/// 兜底那条（第 3 条路径）与「没有结果」是两件事：ToolCall 下挂着一条**空内容**的
/// `Text`(Tool) 时，发空结果而不是发占位——前者是「工具确实返回了空」，
/// 后者是「工具没跑完」。混了以后模型读到的是两种不同的事实。
#[test]
fn empty_direct_tool_result_is_kept_instead_of_becoming_a_placeholder() {
    let msgs = vec![
        cell(
            "round-e",
            None,
            NodeRole::Assistant,
            "run",
            NodeKind::Skeleton,
            "",
        ),
        tool_call("tc-e", "round-e", "write_file", Some("call-e")),
        ChatNode {
            content: None,
            ..cell(
                "res-e",
                Some("tc-e"),
                NodeRole::Tool,
                "",
                NodeKind::Body,
                "",
            )
        },
    ];

    let natives = flatten_chat_messages(&msgs);
    let tool = natives
        .iter()
        .find(|n| n.role == NodeRole::Tool)
        .expect("空内容的工具结果仍是结果，不得被当成缺件");
    assert!(
        !tool
            .content
            .as_ref()
            .map(|c| c.to_text())
            .unwrap_or_default()
            .contains("被中断"),
        "占位文案只能出现在真的没有结果的那条上"
    );
}
