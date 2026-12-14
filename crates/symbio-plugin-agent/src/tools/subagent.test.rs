//! `crates/symbio-plugin-agent/src/tools/subagent.rs` 的单元测试。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。
//!
//! 转播桥的循环体本身要 provider / sink / abort 信号才跑得动，端到端覆盖在
//! `e2e/cases/t30-multi-principal.mjs`；这里钉的是**编排之外的四组判据**——
//! 「本轮是否结束」（[`round_end_of`]：两个读数来源共用一份判据）、地址形状（[`is_message_item_addr`]）、
//! 冒泡识别（[`pending_bubble_of`]）、消息过滤（[`message_fate`]）与节点改写
//! （[`relabel_for_parent`]，含「主体改写排在角色改写之后」那条顺序依赖）。
//! 拆出来才有单测可言：判据住在 238 行的循环体里时，「审批冒泡的判据是什么」无处引用。

use super::*;

use symbio_platform::sdk::keys::SOURCE_PRINCIPAL;
use symbio_plugin_api::chat_node::{MessageContent, NodeKind};
use symbio_plugin_api::principal::{Principal, PrincipalKind};
use symbio_plugin_api::{
    PluginSimpleRequest, SymbioKey, VdfsAccess, VDFS_STATUS_ACTIVE, VDFS_STATUS_FAILED,
};

fn agent_node(status: &str, error: Option<&str>) -> VdfsNode {
    let mut n = VdfsNode::dir("aid", "子智能体", VdfsAccess::READ);
    n.status = status.to_string();
    if let Some(e) = error {
        n.attributes.insert("error".to_string(), json!(e));
    }
    n
}

/// 投递来源行：谁在调用、答复去哪，必须与正文一起出现在**同一条消息**里。
///
/// 少了它，收件方会把这次调用当成人的发言，把结果留在自己的转写里——调用方
/// 等一个永远不来的返回值。
#[test]
fn a_call_carries_its_sender_and_reply_route() {
    let adr = symbio_platform::vap_addr!("agent/researcher");
    let text = call_delivery("研究员", adr, "入口在哪？");
    assert_eq!(
        text,
        format!(
            "来自智能体「研究员」（{adr}）的一次调用：你的本轮答复会作为结果返回给它，\
             不需要回信。\n\n入口在哪？"
        )
    );
    assert!(text.ends_with("入口在哪？"), "正文原样保留在来源行之后");
}

/// 忙的目标不接新投递：本工具返回的是「目标这一轮的终答」，排队会拿到别人那一轮的答案。
#[test]
fn a_working_target_is_refused_instead_of_queued() {
    let error = ensure_idle(&agent_node(VDFS_STATUS_WORKING, None), "目标智能体")
        .expect_err("正在处理一轮的目标不能接新投递");
    assert!(error.to_string().contains("正在处理一轮"), "{error}");

    ensure_idle(&agent_node(VDFS_STATUS_ACTIVE, None), "目标智能体").expect("空闲目标可以投递");
    ensure_idle(&agent_node(VDFS_STATUS_FAILED, None), "目标智能体")
        .expect("上一轮失败 ≠ 正在处理：可以再派一次");
}

/// 归属判据读 `metadata.parent_agent_adr`；空串与自引用都按「无归属」处理。
#[test]
fn ownership_is_read_from_metadata_and_self_reference_is_not_a_parent() {
    let mut node = agent_node(VDFS_STATUS_ACTIVE, None);
    node.name = "child-1".to_string();
    assert_eq!(parent_of(&node), None, "没有归属格 ⇒ 平级");

    node.attributes.insert(
        "metadata".to_string(),
        json!({ "parent_agent_adr": crate::identity::agent_adr("parent-1") }),
    );
    assert_eq!(
        parent_of(&node).as_deref(),
        Some(crate::identity::agent_adr("parent-1").as_str())
    );

    node.attributes.insert(
        "metadata".to_string(),
        json!({ "parent_agent_adr": crate::identity::agent_adr("child-1") }),
    );
    assert_eq!(parent_of(&node), None, "自引用不是父智能体");

    node.attributes
        .insert("metadata".to_string(), json!({ "parent_agent_adr": " " }));
    assert_eq!(parent_of(&node), None, "空归属不是父智能体");
}

#[tokio::test]
async fn agent_run_facts_include_target_agent_and_effective_workdir() {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    symbio_providers::attach_agent_identity(
        ctx.as_ref(),
        &crate::identity::agent_adr("current-agent"),
    );
    ctx.set(WORKDIR, "/workspace/current".to_string());

    let facts = AgentRunCapability::intent_facts(
        &json!({
            "persona_id": "child-agent",
            "working_dir": "/workspace\\child",
            "prompt": "读取 /etc/passwd",
        }),
        &ctx,
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        facts,
        vec![
            SandboxFact::new("principal_adr", crate::identity::agent_adr("child-agent"),),
            SandboxFact::new("vdfs_path", "/workspace/child"),
        ]
    );

    let inherited = AgentRunCapability::intent_facts(&json!({}), &ctx, None)
        .await
        .unwrap();
    assert_eq!(
        inherited,
        vec![
            SandboxFact::new("principal_adr", crate::identity::agent_adr("current-agent"),),
            SandboxFact::new("vdfs_path", "/workspace/current"),
        ]
    );
}

#[test]
fn worker_request_metadata_preserves_source_principal_across_the_wire() {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set(SOURCE_PRINCIPAL, "agent:requester".to_string());

    // 两族信封各取一条真实 route 路径（地址进路径、动作在 metadata）。
    for route in ["vdfs/agent/child-1/inbox", "vdfs/agent/child-1/messages/m1"] {
        let wire = PluginMessageWire {
            metadata: worker_request_metadata(&ctx, route, "child-1", &None),
            payload: json!({}),
        };
        let decoded: PluginMessageWire =
            serde_json::from_str(&serde_json::to_string(&wire).expect("serialize request"))
                .expect("deserialize request");
        let rebuilt =
            PluginSimpleRequest::from_parts(decoded.payload, decoded.metadata.as_object());
        assert_eq!(
            rebuilt.get(SOURCE_PRINCIPAL).as_deref(),
            Some("agent:requester")
        );
    }

    let local: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    let metadata = worker_request_metadata(&local, "vdfs/agent/child-1/inbox", "child-1", &None);
    assert!(metadata.get("source_principal").is_none());
}

#[tokio::test]
async fn continuation_facts_fail_closed_without_authoritative_agent_view() {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    let error = AgentRunCapability::intent_facts(
        &json!({ "child_agent_adr": crate::identity::agent_adr("child-1"), "working_dir": "/allowed" }),
        &ctx,
        None,
    )
    .await
    .unwrap_err();
    assert!(error.contains("路由入口"), "{error}");
}

#[test]
fn continuation_cannot_replace_the_stored_workdir() {
    assert!(ensure_continuation_workdir(None, Some("/workspace/child")).is_ok());
    assert!(
        ensure_continuation_workdir(Some("/workspace\\child"), Some("/workspace/child")).is_ok()
    );
    assert!(ensure_continuation_workdir(Some("/other"), Some("/workspace/child")).is_err());
    assert!(ensure_continuation_workdir(Some("/other"), None).is_err());
}

#[test]
fn continuation_cannot_replace_the_stored_agent() {
    let stored = crate::identity::agent_adr("stored-agent");
    let other = crate::identity::agent_adr("other-agent");
    assert!(ensure_continuation_agent(None, Some(&stored)).is_ok());
    assert!(ensure_continuation_agent(Some(&stored), Some(&stored)).is_ok());
    assert!(ensure_continuation_agent(Some(&other), Some(&stored)).is_err());
    assert!(ensure_continuation_agent(Some(&other), None).is_err());
}

/// 容器替身的可观测状态：stat 收到的地址留在 `seen_path` 上供测试断言。
struct StoredWorkdirFixture {
    node: VdfsNode,
    seen_path: std::sync::Mutex<Option<String>>,
}

struct StoredWorkdirParent {
    fixture: Arc<StoredWorkdirFixture>,
}

#[async_trait::async_trait]
impl Plugin for StoredWorkdirParent {
    fn meta(&self) -> symbio_platform::kernel::plugin::PluginMeta {
        symbio_platform::kernel::plugin::PluginMeta::new(
            "stored-workdir-test",
            "stored-workdir-test",
        )
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> symbio_plugin_api::PluginInvokeResponse<PluginPayload> {
        // 续智能体判据只走 stat（vdfs.read 动作标记）；其余一律 NotFound
        if ctx.payload_key().as_deref() == Some(vdfs_read::ACTION_KEY) {
            *self.fixture.seen_path.lock().unwrap() = Some(path.clone());
            return symbio_plugin_api::respond(&vdfs_read::Response::at(
                path,
                self.fixture.node.clone(),
            ));
        }
        Err(PluginError::NotFound("stored-workdir-test".into()))
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> symbio_plugin_api::PluginInvokeResponse<PluginPayload> {
        Ok(PluginPayload::new(&Vec::<Value>::new()))
    }
}

#[tokio::test]
async fn continuation_facts_read_the_target_agents_stored_workdir() {
    let mut node = VdfsNode::dir("child-1", "子智能体", VdfsAccess::READ);
    node.attributes.insert("message_count".into(), json!(2));
    node.attributes.insert(
        "metadata".into(),
        json!({
            "parent_agent_adr": crate::identity::agent_adr("parent-1"),
            "principal_adr": crate::identity::agent_adr("stored-agent"),
            "workdir": "/workspace\\stored-child"
        }),
    );
    let fixture = Arc::new(StoredWorkdirFixture {
        node,
        seen_path: std::sync::Mutex::new(None),
    });
    let parent: Arc<dyn Plugin> = Arc::new(StoredWorkdirParent {
        fixture: Arc::clone(&fixture),
    });
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    symbio_providers::attach_agent_identity(ctx.as_ref(), &crate::identity::agent_adr("parent-1"));
    ctx.set(WORKDIR, "/workspace/parent".to_string());

    let facts = AgentRunCapability::intent_facts(
        &json!({ "child_agent_adr": crate::identity::agent_adr("child-1"), "working_dir": "/wrong" }),
        &ctx,
        Some(&Arc::downgrade(&parent)),
    )
    .await
    .unwrap();

    assert_eq!(
        facts,
        vec![
            SandboxFact::new("principal_adr", crate::identity::agent_adr("stored-agent"),),
            SandboxFact::new("vdfs_path", "/workspace/stored-child"),
            SandboxFact::new("child_agent_adr", crate::identity::agent_adr("child-1"),),
        ]
    );
    assert_eq!(
        fixture.seen_path.lock().unwrap().as_deref(),
        Some("agent/child-1")
    );
}

#[tokio::test]
async fn continuation_rejects_an_explicit_agent_that_differs_from_storage() {
    let mut node = VdfsNode::dir("child-1", "子智能体", VdfsAccess::READ);
    node.attributes.insert("message_count".into(), json!(2));
    node.attributes.insert(
        "metadata".into(),
        json!({
            "parent_agent_adr": crate::identity::agent_adr("parent-1"),
            "principal_adr": crate::identity::agent_adr("restricted-agent"),
            "workdir": "/workspace/child"
        }),
    );
    let fixture = Arc::new(StoredWorkdirFixture {
        node,
        seen_path: std::sync::Mutex::new(None),
    });
    let parent: Arc<dyn Plugin> = Arc::new(StoredWorkdirParent {
        fixture: Arc::clone(&fixture),
    });
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    symbio_providers::attach_agent_identity(ctx.as_ref(), &crate::identity::agent_adr("parent-1"));

    let error = AgentRunCapability::intent_facts(
        &json!({
            "child_agent_adr": crate::identity::agent_adr("child-1"),
            "persona_id": "allowed-agent"
        }),
        &ctx,
        Some(&Arc::downgrade(&parent)),
    )
    .await
    .unwrap_err();

    assert!(error.contains("不能更改 persona_id"), "{error}");
}

#[tokio::test]
async fn continuation_rejects_a_agent_owned_by_another_parent() {
    let mut node = VdfsNode::dir("child-1", "子智能体", VdfsAccess::READ);
    node.attributes.insert("message_count".into(), json!(2));
    node.attributes.insert(
        "metadata".into(),
        json!({ "parent_agent_adr": crate::identity::agent_adr("other-parent"), "workdir": "/workspace/child" }),
    );
    let fixture = Arc::new(StoredWorkdirFixture {
        node,
        seen_path: std::sync::Mutex::new(None),
    });
    let parent: Arc<dyn Plugin> = Arc::new(StoredWorkdirParent {
        fixture: Arc::clone(&fixture),
    });
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    symbio_providers::attach_agent_identity(ctx.as_ref(), &crate::identity::agent_adr("parent-1"));

    let error = AgentRunCapability::intent_facts(
        &json!({ "child_agent_adr": crate::identity::agent_adr("child-1") }),
        &ctx,
        Some(&Arc::downgrade(&parent)),
    )
    .await
    .unwrap_err();

    assert!(error.contains("的子智能体，不能由当前智能体"), "{error}");
}

/// 平级（无 `parent_agent_adr`）可续谈：它是独立智能体，谁都能向它投递。
///
/// 与上一条用例是同一条判据的两半——只测「拒绝」会让「谁都不能谈」也全绿。
#[tokio::test]
async fn continuation_accepts_a_peer_agent_without_owner() {
    let mut node = VdfsNode::dir("peer-1", "研究员", VdfsAccess::READ);
    node.attributes.insert("message_count".into(), json!(3));
    node.attributes.insert(
        "metadata".into(),
        json!({ "workdir": "/workspace/peer", "principal_adr": crate::identity::agent_adr("peer-1") }),
    );
    let fixture = Arc::new(StoredWorkdirFixture {
        node,
        seen_path: std::sync::Mutex::new(None),
    });
    let parent: Arc<dyn Plugin> = Arc::new(StoredWorkdirParent {
        fixture: Arc::clone(&fixture),
    });
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    symbio_providers::attach_agent_identity(ctx.as_ref(), &crate::identity::agent_adr("parent-1"));

    let stored = validate_subagent_exists(parent.clone(), &ctx, "peer-1")
        .await
        .expect("平级智能体应可续谈");
    assert_eq!(stored.workdir.as_deref(), Some("/workspace/peer"));
    assert_eq!(
        stored.principal_adr.as_deref(),
        Some(crate::identity::agent_adr("peer-1").as_str())
    );
}

/// 存在但**还没说过话**的智能体同样可投递：投给它就是给它第一轮。
///
/// 空历史的地址照样可投递：通讯录里列出来的地址不该一调就报
/// 「不存在或无消息记录」，模型只能改走「新建子智能体」——同一个角色于是在系统里
/// 长出第二个地址。判据只该问「地址在不在」。
#[tokio::test]
async fn an_existing_agent_with_no_history_is_still_deliverable() {
    let mut node = VdfsNode::dir("fresh-1", "新同事", VdfsAccess::READ);
    node.attributes.insert("message_count".into(), json!(0));
    node.attributes.insert(
        "metadata".into(),
        json!({ "description": "刚建好，还没聊过" }),
    );
    let fixture = Arc::new(StoredWorkdirFixture {
        node,
        seen_path: std::sync::Mutex::new(None),
    });
    let parent: Arc<dyn Plugin> = Arc::new(StoredWorkdirParent {
        fixture: Arc::clone(&fixture),
    });
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    symbio_providers::attach_agent_identity(ctx.as_ref(), &crate::identity::agent_adr("parent-1"));

    let stored = validate_subagent_exists(parent, &ctx, "fresh-1")
        .await
        .expect("零消息的已存在智能体应可投递");
    assert_eq!(stored.workdir, None);
    assert_eq!(stored.principal_adr, None);
}

/// 仍在 `working` ⇒ `None`（继续等）。这一格判错会表现为「子智能体没跑完就收尾」。
#[test]
fn working_agent_is_not_an_end() {
    assert_eq!(round_end_of(&agent_node(VDFS_STATUS_WORKING, None)), None);
}

/// 离开 `working` ⇒ `Some(_)`；无 `error` 属性时是正常收尾 `Some(None)`。
#[test]
fn finished_agent_ends_without_error() {
    assert_eq!(
        round_end_of(&agent_node(VDFS_STATUS_ACTIVE, None)),
        Some(None),
        "智能体节点离开 working 就是本轮结束的唯一判据（与 telegram / cli 同一条）"
    );
}

/// 带 `error` 属性收尾 ⇒ 错误随判据一起带出（本桥的结局优先级：错误 > 待审批 > 文本）。
#[test]
fn failed_agent_carries_its_error() {
    assert_eq!(
        round_end_of(&agent_node(VDFS_STATUS_FAILED, Some("模型不可用"))),
        Some(Some("模型不可用".to_string())),
    );
}

// ── 帧构造：两种身份形状各一个入口 ──────────────────────────────────

/// 测试夹具：按角色构造一帧，身份走 `principal`（兼容壳已删）。
fn role_frame(id: &str, role: NodeRole) -> ChatNode {
    use symbio_platform::kernel::chat::principal::Principal;
    let principal = match role {
        NodeRole::User => Some(Principal::from_adr(symbio_plugin_api::PRINCIPAL_USER)),
        NodeRole::Assistant => Some(Principal::from_adr(symbio_plugin_api::PRINCIPAL_MAIN)),
        // Tool / System：保持无主体，测「非助手不伪造主体」路径。
        _ => None,
    };
    ChatNode {
        id: id.into(),
        principal,
        ..Default::default()
    }
}

/// **新形状**的帧：`role` 格为空，族只由 `principal.kind` 承载（`node_role()` 折出来）。
fn principal_frame(id: &str, kind: PrincipalKind, who: &str) -> ChatNode {
    ChatNode {
        id: id.into(),
        principal: Some(Principal::new(kind, who)),
        ..Default::default()
    }
}

// ── 地址形状：变更落点是不是「某条消息自身」 ──────────────────────────

/// 只认 `<前缀>/<项 id>`：集合目录本身、更深一层、别的集合段、别的智能体一律不认。
///
/// 这条判据错一格的代价不对称：多认 ⇒ 别人的节点（记忆 / 工作目录 / 子智能体）被当消息
/// 转播进父视图；少认 ⇒ 流式正文收不到。所以四个反例都要钉住。
#[test]
fn only_message_item_addresses_are_relayed() {
    let prefix = "agent/child-1/message/";
    assert!(is_message_item_addr(prefix, "agent/child-1/message/m-9"));
    assert!(
        !is_message_item_addr(prefix, "agent/child-1/message"),
        "集合目录本身不是消息"
    );
    assert!(
        !is_message_item_addr(prefix, "agent/child-1/message/m-9/attachments/a"),
        "更深一层不是消息"
    );
    assert!(
        !is_message_item_addr(prefix, "agent/child-1/memory/m-9"),
        "别的集合段不是消息"
    );
    assert!(
        !is_message_item_addr(prefix, "agent/child-2/message/m-9"),
        "别的智能体的消息与本桥无关"
    );
    assert!(
        !is_message_item_addr(prefix, "agent/child-1/inbox"),
        "输入面不是转播面"
    );
}

// ── 冒泡识别：审批与提问 ────────────────────────────────────────────

/// `Interaction` + `WaitingUserAction` 才算冒泡：缺一条都不弹卡。
///
/// 前者缺 ⇒ 普通正文被当成待回应；后者缺 ⇒ **过去**的交互被重新弹一次，
/// 用户会看到一张回答过的卡。
#[test]
fn waiting_interaction_bubbles_as_a_resume_payload() {
    let mut card = principal_frame(
        "m-7",
        PrincipalKind::Tool,
        symbio_platform::vap_addr!("legacy/shell"),
    );
    card.msg_type = Some(NodeKind::Interaction);
    card.status = Some(NodeStatus::WaitingUserAction);
    card.meta = Some(json!({ "failure_kind": "needs_interaction" }));
    let bubble = pending_bubble_of(&card, "要把这个文件删掉吗？", Some("researcher"), "child-1")
        .expect("等待用户动作的交互必须冒泡");
    let RelayOutcome::Pending {
        text,
        prompt,
        failure_kind,
    } = bubble
    else {
        panic!("冒泡只能是 Pending 变体")
    };
    assert_eq!(text, "要把这个文件删掉吗？", "卡片正文是冒泡前累积的正文");
    assert_eq!(
        failure_kind,
        symbio_plugin_api::failure_kind::NEEDS_INTERACTION,
        "子智能体给的 kind 原样带上（前端按它分审批 UI 与提问 UI）"
    );
    // 续跑参数是**本工具**的：persona_id / child_agent_adr / target_id。
    assert_eq!(prompt["tool_name"], json!("agent_run"));
    assert_eq!(prompt["args"]["persona_id"], json!("researcher"));
    assert_eq!(
        prompt["args"]["child_agent_adr"],
        json!(crate::identity::agent_adr("child-1"))
    );
    assert_eq!(prompt["args"]["target_id"], json!("m-7"));
}

/// 非冒泡帧一律 `None`：正正文（同状态）、已完成的历史交互、以及 kind 缺失时不越权猜。
#[test]
fn ordinary_frames_do_not_bubble() {
    let body = ChatNode {
        id: "m-1".into(),
        msg_type: Some(NodeKind::Body),
        status: Some(NodeStatus::WaitingUserAction),
        ..Default::default()
    };
    assert!(pending_bubble_of(&body, "", None, "child-1").is_none());

    let settled = ChatNode {
        id: "m-2".into(),
        msg_type: Some(NodeKind::Interaction),
        status: Some(NodeStatus::Completed),
        ..Default::default()
    };
    assert!(pending_bubble_of(&settled, "", None, "child-1").is_none());

    // `meta` 里没有 kind ⇒ 兜底成审批（保守：宁可让用户批一次，不能默默放行）。
    let untyped = ChatNode {
        id: "m-3".into(),
        msg_type: Some(NodeKind::Interaction),
        status: Some(NodeStatus::WaitingUserAction),
        ..Default::default()
    };
    let bubble = pending_bubble_of(&untyped, "", None, "child-1").expect("仍是待用户动作");
    let RelayOutcome::Pending {
        failure_kind,
        prompt,
        text,
    } = bubble
    else {
        panic!()
    };
    assert_eq!(
        failure_kind,
        symbio_plugin_api::failure_kind::NEEDS_APPROVAL
    );
    assert_eq!(
        prompt["args"]["persona_id"],
        Value::Null,
        "委托时可无 persona_id"
    );
    assert_eq!(text, "", "没有累积正文就是空串，不是 null");
}

// ── 消息过滤：这一帧落成父视图里的什么 ──────────────────────────────

/// 删除语义优先于角色：已删的节点不再落节点，也不该被读成「不透传」。
///
/// 两个反例各自对应一种漂法：user 节点漏进父视图 ⇒ 前端拿到一张编辑必败的卡；
/// 删除被折成不透传 ⇒ 父视图里那条节点永远删不掉。
#[test]
fn removal_and_user_frames_take_their_own_paths() {
    let mut deleted = role_frame("m-1", NodeRole::User);
    deleted.status = Some(NodeStatus::Removed);
    assert!(
        matches!(message_fate(&deleted), MessageFate::Removal),
        "删除判据不看角色"
    );
    assert!(
        matches!(
            message_fate(&role_frame("m-2", NodeRole::User)),
            MessageFate::Withheld
        ),
        "委托 prompt 不透传"
    );
    for role in [NodeRole::Assistant, NodeRole::Tool, NodeRole::System] {
        assert!(
            matches!(
                message_fate(&role_frame("m-3", role.clone())),
                MessageFate::Relay
            ),
            "{role:?} 的节点要转播进父视图"
        );
    }
    // 窄增量帧没有身份格 ⇒ 按帧只能判 Relay（真正的过滤由调用点拿**已知身份**再判一次）。
    let mut delta = ChatNode {
        id: "m-4".into(),
        ..Default::default()
    };
    delta.delta = Some("片段".into());
    assert!(matches!(message_fate(&delta), MessageFate::Relay));
    // 旧格为空、族由主体承载 ⇒ 折出来的 `User` 同样不透传（漏这一条等于按 `role` 格过滤）。
    assert!(
        matches!(
            message_fate(&principal_frame(
                "m-5",
                PrincipalKind::Person,
                symbio_platform::vap_addr!("person/dynote365")
            )),
            MessageFate::Withheld
        ),
        "过滤走 node_role() 这条唯一读入口，不走残留的 role 格"
    );
}

// ── 转播锚的选值：优先工具卡的节点地址 ──────────────────────────────

/// 父智能体恢复动作只认 collectors 发布的 ctx 标记；历史 `args.approved` 不构成授权。
#[test]
fn resume_action_ignores_model_approved_and_requires_collector_marker() {
    let ctx = PluginSimpleRequest::from_parts(
        json!({"child_agent_adr": crate::identity::agent_adr("child-1"), "target_id": "card-1", "approved": true}),
        None,
    );
    assert!(
        matches!(resume_action(&ctx), ResumeAction::Retry),
        "模型参数 approved 不能把恢复动作提升为 Approve"
    );

    ctx.set_raw("approved", Arc::new("true".to_string()));
    assert!(
        matches!(resume_action(&ctx), ResumeAction::Approve),
        "collector 消费 grant 后的可信标记才可提升为 Approve"
    );
}

/// 有 `TOOL_NODE_ID` ⇒ 锚到工具卡的**真实节点 id**。锚错一格（锚到 wire id）的
/// 表现：卡的 id 格是节点 id、wire id 只存在 `meta.tool_call_id`，前端按
/// `parent_id` 建树时找不到父节点，子智能体内容全体升根（孤儿升根）。
#[test]
fn relay_anchor_prefers_tool_node_id() {
    let mut meta = serde_json::Map::new();
    meta.insert(TOOL_NODE_ID.name().to_string(), json!("card-1"));
    meta.insert(TOOL_CALL_ID.name().to_string(), json!("call_0"));
    let ctx = PluginSimpleRequest::from_parts(json!({}), Some(&meta));
    assert_eq!(
        relay_anchor_of(&ctx),
        "card-1",
        "转播锚 = 工具卡在转写里的节点地址（节点 id），不是 provider 的 wire id"
    );
}

/// 审批续跑等旧路径没有 `TOOL_NODE_ID` ⇒ 退回 wire id（旧形状行为不变）。
#[test]
fn relay_anchor_falls_back_to_wire_id() {
    let mut meta = serde_json::Map::new();
    meta.insert(TOOL_CALL_ID.name().to_string(), json!("call_0"));
    let ctx = PluginSimpleRequest::from_parts(json!({}), Some(&meta));
    assert_eq!(relay_anchor_of(&ctx), "call_0");
}

// ── 节点改写：锚定 / 角色 / 主体，以及它们之间的顺序 ──────────────────

/// 顶层助手正文 = 本工具的响应：锚到 ToolCall 之下、族改成 `Tool`、主体跟着改。
#[test]
fn relabel_anchors_top_level_assistant_as_tool_response() {
    let mut node = role_frame("m-1", NodeRole::Assistant);
    node.principal = Some(Principal::new(
        PrincipalKind::Agent,
        symbio_platform::vap_addr!("agent/sub-agent"),
    ));
    node.content = Some(MessageContent::Text("跑完了".into()));
    relabel_for_parent(&mut node, "call-9", &HashSet::new());
    assert_eq!(
        node.parent_id.as_deref(),
        Some("call-9"),
        "顶层挂到本工具调用之下"
    );
    assert_eq!(
        node.node_role(),
        Some(NodeRole::Tool),
        "分型结构 ToolCall(Assistant) → Round(Tool)，且 flatten 的 find_tool_result 认的是折叠后的族"
    );
    let principal = node.principal.expect("主体就是身份的那一份写");
    assert_eq!(principal.kind, PrincipalKind::Tool);
    assert_eq!(
        principal.principal_adr,
        symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/run"),
        "族归工具自己（`agent_run` 的合成地址），否则读侧可见域判据当它是子 agent 的第三方私有"
    );
    assert_eq!(
        node.content.as_ref().map(|c| c.to_text()),
        Some("跑完了".to_string()),
        "改写只动身份三格，正文原样"
    );
}

/// **身份只有一份写**：改写主体后折叠当场读回 `Tool`，不再往 `role` 格补
/// 第二份——旧版本两格都写、且**顺序写反就会让 `role` 格永远补不上**（折叠读的是
/// 残留格，先写主体的话第二次读已是 `Tool`，改写分支当场跳过）。
///
/// 这条用例钉住的是「顺序不再是判据」：起始节点只有主体（族靠主体折出）、
/// 改写后 `role` 格仍是空，而折叠结果已经是 `Tool`。
#[test]
fn relabel_writes_only_the_principal_and_folds_to_tool() {
    let mut folded = principal_frame(
        "m-2",
        PrincipalKind::Agent,
        symbio_platform::vap_addr!("agent/sub-agent"),
    );
    assert_eq!(
        folded.node_role(),
        Some(NodeRole::Assistant),
        "前置条件：这一格的 Assistant 是折出来的（role 为空、族靠主体）"
    );
    relabel_for_parent(&mut folded, "call-9", &HashSet::new());
    assert_eq!(
        folded.node_role(),
        Some(NodeRole::Tool),
        "折叠以主体为先：改完主体就当场是 Tool，与写入顺序无关"
    );
    assert_eq!(
        folded.principal.as_ref().map(|p| p.kind),
        Some(PrincipalKind::Tool)
    );
}

/// 已带**有效**父锚点的节点（子智能体内部真实父子结构）**整格不动**；非助手节点只补锚点。
///
/// 反例代价：改写子智能体内部的层级会把子智能体自己的结构拍平到工具调用之下；
/// 而给 `Tool` / `System` 节点盖 `agent_run` 主体等于伪造来源。
#[test]
fn relabel_leaves_nested_and_non_assistant_nodes_alone() {
    let mut nested = role_frame("m-3", NodeRole::Assistant);
    nested.parent_id = Some("m-2".into());
    // m-2 会被一并转播（不在 withheld 集合）⇒ 内部层级原样保留。
    relabel_for_parent(&mut nested, "call-9", &HashSet::new());
    assert_eq!(
        nested.parent_id.as_deref(),
        Some("m-2"),
        "嵌套结构原样带过来"
    );

    let mut tool = role_frame("m-4", NodeRole::Tool);
    relabel_for_parent(&mut tool, "call-9", &HashSet::new());
    assert_eq!(
        tool.parent_id.as_deref(),
        Some("call-9"),
        "工具响应也要挂到本调用之下"
    );
    assert!(tool.principal.is_none(), "不是助手正文就不伪造主体");
}

/// 全量帧的真实形状：`stream.rs` 给正文 / 思考 / 工具卡盖的 `parent_id` 不是空，
/// 而是指向子智能体轮根（user 委托 prompt）。轮根被 `message_fate` 判 Withheld、
/// 不进父视图 —— 若因「已有 parent_id」早退，父 id 在父智能体里不存在，前端建树
/// 判为孤儿、全部升到智能体根（本轮修复的核心场景）。这类必须改锚到工具卡。
#[test]
fn relabel_reanchors_children_of_withheld_round_root() {
    let mut child = role_frame("m-5", NodeRole::Assistant);
    child.parent_id = Some("round-root-user".into());
    child.content = Some(MessageContent::Text("看完了项目架构".into()));
    let withheld = HashSet::from(["round-root-user".to_string()]);
    relabel_for_parent(&mut child, "card-9", &withheld);
    assert_eq!(
        child.parent_id.as_deref(),
        Some("card-9"),
        "父是被 Withheld 的轮根 ⇒ 改锚到工具卡，不升根"
    );
    assert_eq!(
        child.node_role(),
        Some(NodeRole::Tool),
        "助手正文仍是本工具的响应，族归 Tool"
    );
}

/// 通讯录地址填进人格位必须**当场报错**，不能退回去新建一个 UUID 子智能体：
/// 那会把「另一个智能体的答复」伪装成目标智能体的答复，且过程无痕。
#[tokio::test]
async fn a_full_address_in_persona_id_is_rejected_with_a_pointer_to_child_agent_adr() {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    symbio_providers::attach_agent_identity(
        ctx.as_ref(),
        &crate::identity::agent_adr("current-agent"),
    );

    let error = AgentRunCapability::intent_facts(
        &json!({
            "persona_id": crate::identity::agent_adr("assistant"),
            "prompt": "你负责什么？",
        }),
        &ctx,
        None,
    )
    .await
    .unwrap_err();

    assert!(error.contains("persona_id 只能是人格 id"), "{error}");
    assert!(error.contains("child_agent_adr"), "{error}");
}
