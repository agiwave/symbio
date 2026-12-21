use super::*;

const USER: &str = symbio_platform::vap_addr!("person/local");
const ASSISTANT: &str = symbio_platform::vap_addr!("agent/assistant");
const OTHER: &str = symbio_platform::vap_addr!("agent/other");
const WRITER: &str = symbio_platform::vap_addr!("agent/writer");

fn agent(instructions: &str) -> GroupAgent {
    GroupAgent {
        id: "assistant".into(),
        principal_adr: crate::identity::agent_adr("assistant"),
        name: "助手".into(),
        description: String::new(),
        instructions: instructions.into(),
        enabled: true,
        auto_reply: true,
        workdir: None,
        params: Default::default(),
    }
}

fn message(id: &str, seq: u64, principal: &str, title: &str, text: &str) -> RoomMessage {
    RoomMessage {
        id: id.into(),
        seq,
        principal: Principal {
            principal_adr: principal.into(),
            title: title.into(),
        },
        text: text.into(),
        quote: None,
        mentions: Vec::new(),
        images: Vec::new(),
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

fn member(adr: &str, title: &str) -> Value {
    serde_json::json!({ "principal": { "principal_adr": adr, "title": title } })
}

#[test]
fn group_message_is_delivered_as_the_user_input() {
    let user = message("m1", 1, USER, "用户", "在吗");
    let snapshot = RoomSnapshot {
        room: Room {
            title: "私聊".into(),
            last_seq: 1,
        },
        members: vec![member(USER, "用户"), member(ASSISTANT, "助手")],
        messages: vec![user],
    };
    let agent = agent("你是助手");

    let system = build_prompt(&agent, "room-1", &snapshot, 0);
    let delivery = build_delivery(&agent, "room-1", &snapshot, 0);

    // 系统提示只放房间背景：成员、规则、更早的历史。
    assert!(system.contains("你正在参与群聊「私聊」（房间 id：room-1）"));
    assert!(system.contains("本房间共有 2 位成员"));
    assert!(system.contains(symbio_platform::vap_addr!("agent/assistant（助手，你）")));
    // 本轮收到的消息作为用户输入投递，不重复出现在系统提示里。
    assert!(delivery.contains("你收到群聊「私聊」（房间 id：room-1）发给你的消息"));
    assert!(delivery.contains(&format!("[m1] 用户（{USER}）：在吗")));
    assert!(delivery.contains("调用 post_message 工具"));
    assert!(!system.contains(&format!("[m1] 用户（{USER}）：在吗")));
    // 不存在隐式的「唤醒/触发」说明。
    assert!(!delivery.contains("本轮触发"));
    assert!(!system.contains("本轮触发"));
    // 换行必须是真实换行，而不是字面量反斜杠 n。
    assert!(delivery.contains("\n\n"));
    assert!(!delivery.contains("\\n"));
}

#[test]
fn delivery_marks_messages_that_mention_this_member() {
    let mut ping = message("m1", 1, USER, "用户", "@你好 看一下");
    ping.mentions = vec![ASSISTANT.into()];
    let snapshot = snapshot(vec![ping]);
    let agent = agent("你是助手");

    let delivery = build_delivery(&agent, "room-1", &snapshot, 0);

    assert!(delivery.contains(&format!("[m1] 用户（{USER}）（点名了你）：@你好 看一下")));
}

#[test]
fn image_messages_are_delivered_with_a_marker_instead_of_empty_text() {
    // 只发图不发文：投递行必须带上图片标记，不能是一条空正文（模型会读成「没有消息」）。
    let mut only_image = message("m1", 1, USER, "用户", "");
    only_image.images = vec![RoomImage {
        path: "attachments/m1-0.png".into(),
        mime: "image/png".into(),
    }];
    let mut with_text = message("m2", 2, USER, "用户", "看看这张图");
    with_text.images = vec![
        RoomImage {
            path: "attachments/m2-0.png".into(),
            mime: "image/png".into(),
        },
        RoomImage {
            path: "attachments/m2-1.png".into(),
            mime: "image/jpeg".into(),
        },
    ];
    let snapshot = snapshot(vec![only_image, with_text]);
    let agent = agent("你是助手");

    let delivery = build_delivery(&agent, "room-1", &snapshot, 0);

    assert!(delivery.contains(&format!("[m1] 用户（{USER}）：[附图×1]")));
    assert!(delivery.contains(&format!("[m2] 用户（{USER}）：看看这张图 [附图×2]")));
    // 图片字节不在投递里：标记只给数量，不能泄漏成路径或 base64。
    assert!(!delivery.contains("attachments/"));
    assert!(!delivery.contains("image/png"));
    // 投递说明要告诉模型看不到图片内容，避免编造描述。
    assert!(delivery.contains("你当前看不到图片内容"));
}

#[test]
fn already_handled_messages_become_history() {
    let old = message("m1", 1, USER, "用户", "旧消息");
    let new = message("m2", 2, USER, "用户", "新消息");
    let snapshot = snapshot(vec![old, new]);
    let agent = agent("你是助手");

    let system = build_prompt(&agent, "room-1", &snapshot, 1);
    let delivery = build_delivery(&agent, "room-1", &snapshot, 1);

    assert!(delivery.contains(&format!("[m2] 用户（{USER}）：新消息")));
    assert!(!delivery.contains(&format!("[m1] 用户（{USER}）：旧消息")));
    assert!(system.contains(&format!("[m1] 用户（{USER}）：旧消息")));
    assert!(!system.contains(&format!("[m2] 用户（{USER}）：新消息")));
}

#[test]
fn delivery_decision_uses_structured_mentions_and_author_type() {
    let mut mentioned = message("m1", 1, USER, "用户", "请研究员处理");
    mentioned.mentions = vec![ASSISTANT.into()];
    let one = vec![mentioned];
    assert!(should_deliver(&one, 0, ASSISTANT, false));
    assert!(!should_deliver(&one, 0, OTHER, true));

    let mut both = message("m2", 2, USER, "用户", "两位一起看");
    both.mentions = vec![ASSISTANT.into(), OTHER.into()];
    let two = vec![both];
    assert!(should_deliver(&two, 0, ASSISTANT, false));
    assert!(should_deliver(&two, 0, OTHER, false));

    let agent_broadcast = vec![message("m3", 3, OTHER, "另一智能体", "我补充一句")];
    assert!(!should_deliver(&agent_broadcast, 0, ASSISTANT, true));
    assert!(!should_deliver(&agent_broadcast, 0, ASSISTANT, false));

    let person_broadcast = vec![message("m4", 4, USER, "用户", "大家看看")];
    assert!(should_deliver(&person_broadcast, 0, ASSISTANT, true));
    assert!(!should_deliver(&person_broadcast, 0, ASSISTANT, false));

    let own = vec![message("m5", 5, ASSISTANT, "助手", "我自己的发言")];
    assert!(!should_deliver(&own, 0, ASSISTANT, true));

    let other_channel = vec![message(
        "m6",
        6,
        symbio_platform::vap_addr!("telegram/123"),
        "Telegram",
        "收到",
    )];
    assert!(should_deliver(&other_channel, 0, ASSISTANT, true));
    assert!(!should_deliver(&other_channel, 0, ASSISTANT, false));
}

#[test]
fn handback_returns_each_dispatch_result_to_the_dispatcher_once() {
    // 主控把活派给写手：写手做完直接说一句（不点名），这句话作为回执送回主控。
    let mut dispatch = message("m2", 2, ASSISTANT, "主控", "写手，把结论写成一句话");
    dispatch.mentions = vec![WRITER.into()];
    let report = message("m3", 3, WRITER, "写手", "写好了：两侧同时向中间夹");
    let room = vec![
        message("m1", 1, USER, "用户", "整理一句结论"),
        dispatch,
        report,
    ];

    assert_eq!(
        handback_dispatcher(&room, 2),
        Some(ASSISTANT),
        "第一条发言回给派活人"
    );
    assert!(should_deliver(&room, 2, ASSISTANT, true));
    // 回执不是广播：其他智能体不会因此被叫醒。
    assert!(!should_deliver(&room, 2, OTHER, true));

    // 只回一次：派活后的后续发言不再回到派活人（否则一句「收到」就能锁进互相确认）。
    let follow_up = message("m4", 4, WRITER, "写手", "另外补一句");
    let mut room = room;
    room.push(follow_up);
    assert_eq!(handback_dispatcher(&room, 3), None);
    assert!(!should_deliver(&room, 3, ASSISTANT, true));
}

#[test]
fn handback_ignores_dispatch_that_came_from_a_person() {
    // 人自己点名的活，做完就留在房间里，不需要再回给某个人。
    let mut from_user = message("m1", 1, USER, "用户", "写手，写一句");
    from_user.mentions = vec![WRITER.into()];
    let report = message("m2", 2, WRITER, "写手", "写好了");
    let room = vec![from_user, report];

    assert_eq!(handback_dispatcher(&room, 1), None);
    assert!(!should_deliver(&room, 1, ASSISTANT, true));
    assert!(!should_deliver(&room, 1, USER, true), "人不因回执被唤醒");
}

#[test]
fn running_context_excludes_messages_addressed_to_other_agents() {
    let mut for_other = message("m1", 1, USER, "用户", "写手接手");
    for_other.mentions = vec![OTHER.into()];
    let agent_note = message("m2", 2, WRITER, "写手", "我继续");
    let mut for_me = message("m3", 3, USER, "用户", "你继续");
    for_me.mentions = vec![ASSISTANT.into()];

    let room = vec![for_other, agent_note, for_me];
    let fresh = (0..room.len())
        .filter(|index| should_deliver(&room, *index, ASSISTANT, true))
        .map(|index| &room[index])
        .collect::<Vec<_>>();

    assert_eq!(fresh.len(), 1);
    assert!(fresh[0].text.contains("你继续"));
}

#[test]
fn dispatch_cap_counts_only_agent_dispatches() {
    let human = || message("m1", 1, USER, "用户", "干活");
    let dispatch = || {
        let mut dispatched = message("m2", 2, ASSISTANT, "助手", "交给写手");
        dispatched.mentions = vec![WRITER.into()];
        dispatched
    };
    let report = || message("m3", 3, WRITER, "写手", "做完了");

    assert_eq!(
        agent_dispatches_since_human(&[human()]),
        0,
        "人之后一次派活都没有"
    );
    // 回执不消耗预算：一次派活 + 一次回执算一次派活。
    assert_eq!(
        agent_dispatches_since_human(&[human(), dispatch(), report()]),
        1
    );
    assert_eq!(
        agent_dispatches_since_human(&[human(), dispatch(), report(), human()]),
        0,
        "人一开口，连续计数归零"
    );
    assert_eq!(
        agent_dispatches_since_human(&[dispatch(), human(), dispatch()]),
        1,
        "只看末尾连续段"
    );
    // 封顶常量是行为面的一部分：改它必须同时改真实入口的判定与说明。
    // 8 次要装得下 设计→开发→测试 三步再加返工。
    assert_eq!(MAX_AGENT_DISPATCHES, 8);
}

#[test]
fn speech_budget_counts_every_agent_message_after_a_human() {
    let human = || message("m1", 1, USER, "用户", "干活");
    let dispatch = || {
        let mut dispatched = message("m2", 2, ASSISTANT, "助手", "交给写手");
        dispatched.mentions = vec![WRITER.into()];
        dispatched
    };
    let report = || message("m3", 3, WRITER, "写手", "做完了");
    let ack = || message("m4", 4, ASSISTANT, "助手", "收到");

    assert_eq!(agent_speech_since_human(&[human()]), 0);
    // 派活、回执、确认都算连续发言：硬闸看的是房间尾部的 agent 连续段。
    assert_eq!(
        agent_speech_since_human(&[human(), dispatch(), report(), ack()]),
        3
    );
    assert_eq!(
        agent_speech_since_human(&[human(), dispatch(), report(), human()]),
        0,
        "人一开口，计数归零"
    );
    // 上限要装得下 设计→开发→测试 三步的派活与回执，又不能大到任由模型刷屏。
    // 16 > 8：回执与汇报不消耗派活预算，所以发言上限必须更高（关系见 README）。
    assert_eq!(MAX_AGENT_SPEECH_PER_TURN, 16);
}

#[test]
fn prompt_explains_two_person_versus_group_rooms() {
    let user = message("m1", 1, USER, "用户", "大家好");
    let system = build_prompt(&agent("你是助手"), "room-1", &snapshot(vec![user]), 0);

    assert!(system.contains("只有你和对方两人时，对方的发言通常就是直接对你说的"));
    assert!(system.contains("多人房间里，没有点名你的消息可能是在对别人说话"));
}

#[test]
fn running_round_receives_new_messages_as_appendable_context() {
    let mut ping = message("m4", 4, USER, "用户", "顺便看下这个");
    ping.mentions = vec![ASSISTANT.into()];
    let other = message("m5", 5, OTHER, "另一个智能体", "我也补充一句");

    let text = format_incoming(&[(&ping, false), (&other, false)], ASSISTANT);

    assert!(text.contains("又来了 2 条新消息"));
    assert!(text.contains(&format!("[m4] 用户（{USER}）（点名了你）：顺便看下这个")));
    assert!(text.contains(&format!("[m5] 另一个智能体（{OTHER}）：我也补充一句")));
    assert!(text.contains("继续调用 post_message"));
}

#[test]
fn roster_carries_member_capabilities_and_multi_room_guidance() {
    let user = message("m1", 1, USER, "用户", "谁来接手");
    let mut snapshot = snapshot(vec![user]);
    snapshot.members = vec![
        member(USER, "用户"),
        serde_json::json!({
            "principal": { "principal_adr": ASSISTANT, "title": "助手" },
            "description": "负责代码审查"
        }),
        serde_json::json!({
            "principal": { "principal_adr": WRITER, "title": "写手" },
            "description": "负责撰写文档"
        }),
    ];
    let agent = agent("你是助手");

    let system = build_prompt(&agent, "room-1", &snapshot, 0);
    let delivery = build_delivery(&agent, "room-1", &snapshot, 0);

    // 成员简介让智能体知道「谁能做什么」，而不是只看到名字。
    assert!(system.contains(symbio_platform::vap_addr!(
        "agent/writer（写手，智能体：负责撰写文档）"
    )));
    // 多智能体协作判据：先看点名，再决定是否接手。
    assert!(system.contains("点名了别的智能体就让它接"));
    assert!(system.contains("交接工作时，必须在 post_message 的 mentions 中填写对方的完整主体地址"));
    // 多群聊语义：消息按房间独立送达到这一轮。
    assert!(system.contains("每个群聊的消息分成独立轮次送达"));
    assert!(delivery.contains("那些房间的消息会各自单独送达"));
}

#[test]
fn pure_acknowledgments_are_recognized_but_real_reports_are_not() {
    // 整条都是确认（含标点、语气、英文）——这些会在群里唤一轮却没有任何新信息。
    for text in [
        "收到",
        "收到。",
        "已收到，谢谢",
        "好的！",
        "明白了～",
        "了解，感谢 👍",
        "OK",
        "ok, thanks",
        "Thank you.",
        "辛苦了",
    ] {
        assert!(super::is_pure_acknowledgment(text), "应判为纯回执：{text}");
    }
    // 带任何实际内容（哪怕只有半句）都不算回执：判定过宽会吞掉真正的通报。
    for text in [
        "收到，页面已写入 site/index.html",
        "好的，我把栅格加回去了",
        "已完成，路径 site/index.html",
        "了解。验收项第 3 条还没做，我继续。",
        "收到文案后我会重写页面",
    ] {
        assert!(
            !super::is_pure_acknowledgment(text),
            "不应判为纯回执：{text}"
        );
    }
}

#[test]
fn member_description_does_not_swallow_chat_previews() {
    // description 流进成员/候选清单并写进房间成员条目，界面把它渲染成成员
    // 副标题：只认 metadata.description。`summary.summary` 是「聊到哪了」的
    // 预览（最新回复首行，归智能体列表），混进来会让成员看起来在说话，还把
    // 别的智能体的片段泄漏进群聊候选。
    use crate::types::{Agent, AgentSummary, ChatNode};
    use symbio_platform::kernel::chat::chat_node::{MessageContent, NodeStatus};
    let mut agent = Agent::new("a1");
    agent.metadata = serde_json::json!({ "title": "智能体 · a1" });
    agent.messages.push(ChatNode {
        id: "m1".into(),
        status: Some(NodeStatus::Completed),
        content: Some(MessageContent::Text("好的，马上处理。".into())),
        ..Default::default()
    });
    let bare_summary = AgentSummary::of(&agent);
    assert_eq!(
        bare_summary.summary.as_deref(),
        Some("好的，马上处理。"),
        "夹具应先产出智能体预览"
    );

    let bare = GroupAgent::from_summary(&bare_summary).expect("from_summary 应成功");
    assert_eq!(
        bare.description, "",
        "metadata 没写 description 就留空，不拿智能体预览顶替"
    );

    agent.metadata["description"] = serde_json::json!("一句话职责");
    let described =
        GroupAgent::from_summary(&AgentSummary::of(&agent)).expect("from_summary 应成功");
    assert_eq!(described.description, "一句话职责");
}

/// 群聊成员必须带上自己在单聊里选的模型：群聊轮是独立开轮，不经过单聊那条
/// runtime 注入 `MODEL_ADR` 的路径。漏带会让成员在群里回落到默认模型——
/// 默认模型故障时直接失声（实测 DeepSeek 单聊正常、进群却用宕机的 Strata）。
#[test]
fn group_agent_carries_its_own_model_adr_from_metadata() {
    use crate::types::{Agent, AgentSummary};

    let model_adr = symbio_platform::vap_addr!("model/DeepSeek-V4.1-Flash");
    let mut agent = Agent::new("a1");
    agent.metadata = serde_json::json!({ "model_adr": model_adr });
    let member = GroupAgent::from_summary(&AgentSummary::of(&agent)).expect("from_summary 应成功");
    assert_eq!(
        member.params.model_adr.as_deref(),
        Some(model_adr),
        "metadata.model_adr 必须带进群聊轮，否则成员用错模型"
    );

    // 空串 = 缺席：不覆盖默认，交给 model owner 选。
    agent.metadata = serde_json::json!({ "model_adr": "  " });
    let blank = GroupAgent::from_summary(&AgentSummary::of(&agent)).expect("from_summary 应成功");
    assert_eq!(
        blank.params.model_adr, None,
        "空白 model_adr 视为缺席，不 set 到 ctx"
    );

    // 没写 = 缺席。
    agent.metadata = serde_json::json!({});
    let bare = GroupAgent::from_summary(&AgentSummary::of(&agent)).expect("from_summary 应成功");
    assert_eq!(bare.params.model_adr, None, "没写 model_adr 时回落默认配置");
}

/// 群聊与单聊共用一套运行参数解析：mode / risk_level 有默认值，sandbox 可选。
/// 这些键此前在群聊 round 里全没装配，靠审批/sandbox owner 的缺省兜底才没出错；
/// 显式配置的智能体（如选定沙箱）在群里会被静默忽略。与单聊同一解析即消解分歧。
#[test]
fn group_agent_resolves_sandbox_mode_and_risk_like_single_chat() {
    use crate::types::{Agent, AgentSummary};

    let sandbox_adr = symbio_platform::vap_addr!("sandbox/strict");
    let mut agent = Agent::new("a1");
    agent.metadata = serde_json::json!({
        "sandbox_adr": sandbox_adr,
        "mode": "interactive",
        "risk_level": "high",
    });
    let member = GroupAgent::from_summary(&AgentSummary::of(&agent)).expect("from_summary 应成功");
    assert_eq!(member.params.sandbox_adr.as_deref(), Some(sandbox_adr));
    assert_eq!(member.params.mode, "interactive");
    assert_eq!(member.params.risk_level, "high");

    // 没写时与单聊 AgentParams::default 完全一致，不引入新默认。
    agent.metadata = serde_json::json!({});
    let bare = GroupAgent::from_summary(&AgentSummary::of(&agent)).expect("from_summary 应成功");
    assert_eq!(bare.params.sandbox_adr, None);
    assert_eq!(bare.params.mode, "auto");
    assert_eq!(bare.params.risk_level, "medium");
}

#[test]
fn member_projected_progress_is_read_without_a_second_tool_round_trip() {
    let state_ref = symbio_plugin_api::join_addr(
        symbio_plugin_api::VAP_SCHEME,
        "chat/r/participant_data/x/agent-state.json",
    );
    let snapshot = RoomSnapshot {
        room: Room {
            title: "产品群".into(),
            last_seq: 9,
        },
        members: vec![
            serde_json::json!({
                "principal": { "principal_adr": USER, "title": "用户" },
                "processed_seq": 4,
                "state_ref": state_ref
            }),
            member(ASSISTANT, "助手"),
        ],
        messages: Vec::new(),
    };
    assert_eq!(member_processed_seq(&snapshot, USER), 4);
    assert_eq!(member_processed_seq(&snapshot, ASSISTANT), 0);
    assert_eq!(member_processed_seq(&snapshot, OTHER), 0);
    assert_eq!(
        member_state_ref(&snapshot, USER).as_deref(),
        Some(state_ref.as_str())
    );
}

// ==================== 启动恢复就绪闸 ====================
// 恢复任务在插件树装配窗口期就被 spawn：模型插件尚未挂载时排恢复轮，会以
// 「模型端口未装配」硬失败并把一次装配时序竞态记成永久结论。闸门必须等到
// 端口可装配再放行；到期不可装配则照常放行，由轮的失败通报暴露真实缺失。

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use symbio_plugin_api::port::{
    PortExecContext, PortExecutor, PortInput, PortOutcome, PortProvider,
};
use symbio_plugin_api::{
    register_ports, PluginInvokeResponse, PluginMeta, PluginPayload, PluginSimpleRequest,
};

struct GateExecutor;

#[async_trait::async_trait]
impl PortExecutor for GateExecutor {
    async fn execute(&self, _ctx: PortExecContext, _input: PortInput) -> PortOutcome {
        PortOutcome::ok()
    }
}

struct GateProvider;

impl PortProvider for GateProvider {
    fn ports(&self) -> Vec<String> {
        vec![
            symbio_plugin_api::vocab::PORT_MODEL.to_string(),
            symbio_plugin_api::vocab::PORT_TOOL.to_string(),
        ]
    }

    fn provider_id(&self) -> &str {
        "gate-fixture"
    }

    fn executor(&self) -> Option<Arc<dyn PortExecutor>> {
        Some(Arc::new(GateExecutor))
    }
}

/// 伪路由容器：旗标置位时遍历登记模型 + 工具端口（模拟「模型插件已挂载」）。
struct GateRouter {
    ready: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl Plugin for GateRouter {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("gate-fixture", "Gate")
    }

    async fn route(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Err(PluginError::NotFound("gate-fixture".into()))
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        if self.ready.load(Ordering::SeqCst) {
            register_ports(&ctx, &GateProvider).await;
        }
        Ok(PluginPayload::Empty)
    }
}

fn gate_ctx() -> Arc<dyn PluginInvokeRequest> {
    Arc::new(PluginSimpleRequest::new(None, None))
}

#[tokio::test]
async fn gate_passes_immediately_when_ports_already_assembled() {
    let router: Arc<dyn Plugin> = Arc::new(GateRouter {
        ready: Arc::new(AtomicBool::new(true)),
    });
    let started = Instant::now();
    assert!(
        wait_group_ports_ready(
            &router,
            &gate_ctx(),
            Duration::from_secs(5),
            Duration::from_millis(10)
        )
        .await
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "已就绪时闸门不应等待"
    );
}

#[tokio::test]
async fn gate_waits_until_ports_become_assembled() {
    let ready = Arc::new(AtomicBool::new(false));
    let router: Arc<dyn Plugin> = Arc::new(GateRouter {
        ready: ready.clone(),
    });
    let flipper = {
        let ready = ready.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            ready.store(true, Ordering::SeqCst);
        })
    };
    assert!(
        wait_group_ports_ready(
            &router,
            &gate_ctx(),
            Duration::from_secs(5),
            Duration::from_millis(10)
        )
        .await,
        "端口迟到挂载时闸门应等到就绪再放行"
    );
    flipper.await.unwrap();
}

#[tokio::test]
async fn gate_gives_up_after_deadline_when_ports_never_assemble() {
    let router: Arc<dyn Plugin> = Arc::new(GateRouter {
        ready: Arc::new(AtomicBool::new(false)),
    });
    let started = Instant::now();
    assert!(
        !wait_group_ports_ready(
            &router,
            &gate_ctx(),
            Duration::from_millis(120),
            Duration::from_millis(10)
        )
        .await,
        "始终未就绪时闸门应到期放行（由轮的失败通报兜底）"
    );
    assert!(
        started.elapsed() >= Duration::from_millis(120),
        "闸门必须等满期限"
    );
}
