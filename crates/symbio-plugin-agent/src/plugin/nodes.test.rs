//! `plugin/nodes.rs` 的单元测试（VDFS 路径模型 / 节点构造 / 消息投影）。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）：测试跟着被测试的实现走。

use super::*;
use symbio_platform::kernel::vdfs::{VDFS_STATUS_ACTIVE, VDFS_STATUS_FAILED, VDFS_STATUS_WORKING};
// 目录树场景模块的区段常量（`SEG_SUB_AGENTS` / `SEG_WORKDIR`）
use crate::workdir;
use crate::PLUGIN_ID_AGENT;

/// 身份写 `principal`夹具模仿的是**落库/投递面**的消息，`role` 只是读侧残留格。
fn principal_for(role: cm::NodeRole) -> symbio_platform::kernel::chat::principal::Principal {
    use symbio_platform::kernel::chat::principal::Principal;
    match role {
        cm::NodeRole::User => Principal::from_adr(symbio_plugin_api::PRINCIPAL_USER),
        cm::NodeRole::Assistant => Principal::from_adr(symbio_plugin_api::PRINCIPAL_MAIN),
        cm::NodeRole::Tool => Principal::from_adr(symbio_plugin_api::join_addr(
            symbio_plugin_api::VAP_SCHEME,
            "legacy/unknown",
        )),
        cm::NodeRole::System => Principal::from_adr(symbio_plugin_api::join_addr(
            symbio_plugin_api::VAP_SCHEME,
            "system/local",
        )),
    }
}

/// 消息节点序列化后 `node.name` 必须仍是**节点 id**。
///
/// 钉住一次真实事故：attributes 的工具名原先用 `name` 作键，与 `VdfsNode`
/// 结构体自身的 `name` 字段（= 节点 id）在 `#[serde(flatten)]` 序列化下同名冲突
/// ——序列化产物出现两个 `"name"` 键，后者（attributes 的 `null`）覆盖前者，
/// 前端按 `node.name` 寻址的整条实时链路瘫痪（created / updated 全被丢弃，
/// 只剩 appended 增量撑起无类型的幽灵节点）。工具名改用 `tool_name` 后，
/// 这条测试保证「id 不被覆盖 + 工具名仍在」两个事实同时成立。
#[test]
fn message_node_serialized_name_is_node_id_not_tool_name() {
    let m = cm::ChatNode {
        id: "nodeid123".into(),
        principal: Some(principal_for(cm::NodeRole::Assistant)),
        msg_type: Some(cm::NodeKind::Body),
        status: Some(cm::NodeStatus::Streaming),
        content: Some(cm::MessageContent::Text("你好".into())),
        parent_id: Some("turn1".into()),
        // 文本节点没有工具名 → `m.name = None`（正是事故现场的节点形状）
        ..Default::default()
    };
    let v: serde_json::Value = serde_json::to_value(message_node(&m)).unwrap();

    // JSON 层（前端 / 任何 JSON 消费者的视角）：attributes 的 null 不得覆盖节点 id
    assert_eq!(
        v["name"],
        serde_json::json!("nodeid123"),
        "attributes 键与结构体字段同名会在 flatten 序列化时覆盖节点 id"
    );
    assert_eq!(v["parent_id"], serde_json::json!("turn1"));

    // 工具名单独走 `tool_name` 键：None 序列化为 null，不碰 `name`
    assert_eq!(v["tool_name"], serde_json::Value::Null);

    // 带 工具名 的节点（工具调用骨架）：tool_name 就位，id 仍是节点 id
    let tc = cm::ChatNode {
        id: "tc456".into(),
        msg_type: Some(cm::NodeKind::Skeleton),
        meta: Some(
            serde_json::json!({ "style_tag": cm::CHAT_STYLE_TAG_TOOL, "tool_name": "local/ls" }),
        ),
        ..Default::default()
    };
    let v = serde_json::to_value(message_node(&tc)).unwrap();
    assert_eq!(v["name"], serde_json::json!("tc456"));
    assert_eq!(v["tool_name"], serde_json::json!("local/ls"));
}

#[test]
fn message_node_carries_declared_recovery_actions() {
    let m = present_message(cm::ChatNode {
        id: "u1".into(),
        msg_type: Some(cm::NodeKind::Body),
        principal: Some(principal_for(cm::NodeRole::User)),
        status: Some(cm::NodeStatus::Failed),
        ..Default::default()
    });
    let node = message_node(&m);
    assert_eq!(
        node.attributes.get("actions"),
        Some(&json!(["retry_subtree"]))
    );
}

/// 智能体节点：`ext = agent`（前端据此选聊天工作区渲染器）、
/// 场景语义 / 状态 / 更新时间 / 摘要与 `agent_node` 的单点形状同源
#[test]
fn agent_node_carries_renderer_ext_and_presentation() {
    let mut s = Agent::new("abc");
    s.updated_at = 1_700_000_000_000;

    let idle = agent_node(&AgentSummary::of(&s), &AgentRuntime::idle());
    assert_eq!(idle.name, "abc");
    assert_eq!(idle.effective_ext().as_deref(), Some("agent"));
    assert_eq!(
        idle.seg(),
        Some(PLUGIN_ID_AGENT),
        "「这是智能体」挂 seg，不在 kind 上"
    );
    assert_eq!(idle.kind, "file", "kind 是形态位：智能体是文件");
    assert_eq!(idle.status, VDFS_STATUS_ACTIVE);
    assert_eq!(idle.updated_at, Some(1_700_000_000_000));
    assert_eq!(idle.access.flags(), "rw", "智能体可读可写");
    assert!(!idle.is_dir(), "智能体是文档而非目录");
    assert_eq!(
        idle.attributes.get("has_first_exchange"),
        Some(&json!(false))
    );
    assert_eq!(
        idle.attributes.get("agent_adr"),
        Some(&json!(crate::identity::agent_adr("abc"))),
        "owner 随节点给出完整地址，外来读者不再从 name 拼地址"
    );

    let busy = agent_node(&AgentSummary::of(&s), &AgentRuntime::working());
    assert_eq!(busy.status, VDFS_STATUS_WORKING);

    // 正文契约里讲清 seq 的两种来源：在途号只是排序锚点，不是异常数据。
    let contract = idle.schema_contract().expect("智能体节点自带正文契约");
    let body = contract["body"]["description"].as_str().unwrap_or_default();
    assert!(body.contains("1<<50"), "契约要点名在途号段：{body}");
    assert!(
        body.contains("落库后换成存储号"),
        "契约要说明在途号的去向：{body}"
    );
}

/// 智能体运行态投影：**三个状态**（运行中 / 空闲 / 失败），不是「状态 + `last_failed` 布尔」。
///
/// 这条断言钉住三件事：
/// 1. `failed` 是一个真实状态值（可重试性 = `status == 'failed'`，一处判定）；
/// 2. 「运行中」压过「上次失败」——否则重试期间会同时显示处理中与错误；
/// 3. 中止**不是**失败（状态回空闲，结局只记在 `outcome`，供提示音选音色）。
#[test]
fn agent_node_projects_runtime_state() {
    let mut s = Agent::new("abc");
    s.updated_at = 1_700_000_000;

    let failed = agent_node(
        &AgentSummary::of(&s),
        &AgentRuntime::finished(OUTCOME_FAILED, Some("上游 502".to_string())),
    );
    assert_eq!(failed.status, VDFS_STATUS_FAILED);
    assert_eq!(failed.attributes.get("outcome"), Some(&json!("failed")));
    assert_eq!(failed.attributes.get("error"), Some(&json!("上游 502")));

    let aborted = agent_node(
        &AgentSummary::of(&s),
        &AgentRuntime::finished(OUTCOME_ABORTED, None),
    );
    assert_eq!(aborted.status, VDFS_STATUS_ACTIVE, "中止不是失败");
    assert_eq!(aborted.attributes.get("outcome"), Some(&json!("aborted")));
    assert_eq!(aborted.attributes.get("error"), None, "中止不带错误文案");

    let idle = agent_node(&AgentSummary::of(&s), &AgentRuntime::idle());
    assert_eq!(idle.status, VDFS_STATUS_ACTIVE);
    assert_eq!(
        idle.attributes.get("outcome"),
        None,
        "「还不知道上一轮结局」不写成 null：与「上一轮正常结束」是两件事"
    );
}

/// 智能体节点的**上下文水位**属性：事实是骨架上的四个数，属性上是出口现排的读数。
///
/// 钉两条：
/// 1. 存的是数据（`AgentSummary::context` = 最近一轮骨架的 `meta.context`），
///    属性里出现的是**宿主方言的一格读数**（排好的行 + 已除好的 `bar` 几何）——
///    前端拿到就渲染，不认业务词也不再除第二次；
/// 2. 没跑过一轮 / 存量智能体没有水位 ⇒ 整条属性不出现（不是 0，也不是空对象）。
///
/// **本用例只钉读方**：骨架与 `meta.context` 都是手工构造的，证明「有数就能排、
/// 缺数就不出现」；它不覆盖生产写方（模型执行体 → 终答载荷 `context` → 重建）。
/// 写方的证据在 `symbio-plugin-model::port` 的 `a_final_answer_carries_*` 与
/// `symbio-plugin-agent::rebuild` 的 `final_payload_context_folds_*`。
#[test]
fn agent_node_publishes_the_context_watermark_reading() {
    let mut s = Agent::new("abc");
    // 一轮骨架（写方在 `symbio-plugin-model/src/port.rs`，见上面的说明）+ 它的子节点（不带水位）
    s.messages.push(cm::ChatNode {
        id: "turn1".into(),
        msg_type: Some(cm::NodeKind::Skeleton),
        meta: Some(json!({
            "round": 1,
            "context": {
                "content_tokens": 42_000,
                "request_tokens": 45_000,
                "limit_tokens": 128_000,
                "compress_tokens": 89_600,
            }
        })),
        ..Default::default()
    });
    s.messages.push(cm::ChatNode {
        id: "body1".into(),
        parent_id: Some("turn1".into()),
        msg_type: Some(cm::NodeKind::Body),
        content: Some(cm::MessageContent::Text("好的".into())),
        ..Default::default()
    });

    let node = agent_node(&AgentSummary::of(&s), &AgentRuntime::idle());
    let wm = node
        .attributes
        .get("context_watermark")
        .expect("带水位的智能体必须发布这一格属性");
    assert_eq!(wm["rows"][0]["label"], "已用");
    assert_eq!(wm["rows"][0]["value"], "45k / 128k");
    assert_eq!(wm["rows"][1]["value"], "89.6k");
    // 比率由出口除好，装在方言的 `bar` 格里：前端只把它当条形几何用。
    assert!(wm["bar"]["level"].as_f64().unwrap() < 0.36);
    assert!((wm["bar"]["marks"][0].as_f64().unwrap() - 0.7).abs() < 0.001);

    // 子节点不带 `meta.context` ⇒ 扫描取到的仍是骨架那一格（不是最后一个节点）
    assert_eq!(
        AgentSummary::of(&s).context,
        Some(json!({
            "content_tokens": 42_000,
            "request_tokens": 45_000,
            "limit_tokens": 128_000,
            "compress_tokens": 89_600,
        }))
    );

    // 没有水位的历史 ⇒ 属性整条不存在
    let empty = agent_node(&AgentSummary::of(&Agent::new("abc")), &AgentRuntime::idle());
    assert_eq!(empty.attributes.get("context_watermark"), None);
}

/// 智能体内部寻址：`<id>` / `<id>/message[/<mid>]` /
/// `<id>/subagent[/<sub>]` / `<id>/workdir[/<rel>]`。
/// 未知区段与越界层级一律 NotFound——不给半通不通的路径留口子。
#[test]
fn vdfs_internal_path_parsing() {
    use VdfsAgentPath::*;
    assert!(matches!(parse_agent_path("").unwrap(), Root));
    assert!(matches!(parse_agent_path("/").unwrap(), Root));
    assert!(matches!(parse_agent_path("abc").unwrap(), Agent("abc")));
    // 智能体记忆已 归 memory 插件（<根>/memory/AGENT.md），
    // agent 地址面不再解析这个集合段
    assert!(parse_agent_path("abc/MEMORY.md").is_err());
    // 转写列表：目录本身与列表项两级
    assert!(matches!(
        parse_agent_path("abc/message").unwrap(),
        Messages {
            id: "abc",
            mid: None
        }
    ));
    assert!(matches!(
        parse_agent_path("abc/message/m1").unwrap(),
        Messages {
            id: "abc",
            mid: Some("m1")
        }
    ));
    // 收件箱：目录本身与列表项两级，与智能体内部其它集合同构
    assert!(matches!(
        parse_agent_path("abc/inbox").unwrap(),
        Inbox {
            id: "abc",
            iid: None
        }
    ));
    assert!(matches!(
        parse_agent_path("abc/inbox/i1").unwrap(),
        Inbox {
            id: "abc",
            iid: Some("i1")
        }
    ));
    assert!(matches!(
        parse_agent_path("abc/subagent").unwrap(),
        SubAgents("abc")
    ));
    assert!(matches!(
        parse_agent_path("abc/subagent/s1").unwrap(),
        SubAgent {
            id: "abc",
            sub: "s1"
        }
    ));
    assert!(matches!(
        parse_agent_path("abc/workdir").unwrap(),
        Workdir { id: "abc", rel: "" }
    ));
    assert!(matches!(
        parse_agent_path("abc/workdir/src/lib.rs").unwrap(),
        Workdir {
            id: "abc",
            rel: "src/lib.rs"
        }
    ));
    // 定义页 / 状态页：智能体自己的两个叶子，不带子路径。
    assert!(matches!(
        parse_agent_path("abc/definition").unwrap(),
        Definition("abc")
    ));
    assert!(matches!(
        parse_agent_path("abc/status").unwrap(),
        Status("abc")
    ));
    assert!(parse_agent_path("abc/definition/deeper").is_err());
    assert!(parse_agent_path("abc/status/deeper").is_err());
    // 未知区段、列表项越界层级 → NotFound
    assert!(parse_agent_path("abc/nope").is_err());
    assert!(parse_agent_path("abc/message/m1/deeper").is_err());
    assert!(parse_agent_path("abc/inbox/i1/deeper").is_err());
    assert!(parse_agent_path("abc/subagent/s1/deeper").is_err());
}

/// 收件箱条目：节点形状与消息节点同源，只靠 `kind` 与摘要前缀区分"待发 / 已发生"。
#[test]
fn inbox_item_node_reuses_message_shape() {
    let item = crate::active::InboxItem {
        id: "i1".into(),
        message: cm::ChatNode {
            id: "i1".into(),
            principal: Some(principal_for(cm::NodeRole::User)),
            msg_type: Some(cm::NodeKind::Body),
            content: Some(cm::MessageContent::Text("待发的这句话".into())),
            status: Some(cm::NodeStatus::Completed),
            timestamp: Some(1_700_000_000_000),
            ..Default::default()
        },
        params: Default::default(),
        workdir: None,
    };
    let n = inbox_item_node(&item);
    assert_eq!(n.name, "i1", "条目 id 就是地址末段");
    assert_eq!(n.seg(), Some(KIND_INBOX));
    assert_eq!(
        n.effective_ext().as_deref(),
        Some("message"),
        "它就是一条消息"
    );
    assert_eq!(n.title, "用户");
    assert_eq!(n.description.as_deref(), Some("待消费 · 待发的这句话"));
    assert_eq!(n.updated_at, Some(1_700_000_000_000));
}

/// 转写目录的 `children` 契约走**引用**，地址指向同目录下的 `_schema` 节点。
///
/// 判据是「模型照这个地址能不能读到契约」：`$ref` 必须是**完整 VDFS 地址**
/// （含挂载根），而不是子树相对路径——模型拿相对路径无法自己拼出可读地址。
#[test]
fn messages_dir_points_its_children_contract_at_the_schema_node() {
    let node = messages_dir_node("abc");
    let contract = node
        .schema_contract()
        .expect("转写目录要带契约 schema.contract");
    let face = contract.get("children").expect("要有子节点面");
    let r = face.as_object().unwrap();
    let at = r.get("$ref").unwrap().as_str().unwrap();
    assert_eq!(
        at,
        format!(
            "{}/{SEG_MESSAGES}/{SEG_MESSAGE_SCHEMA}",
            crate::identity::agent_adr("abc")
        ),
        "引用必须是完整地址：模型拿相对路径拼不出可读的目标"
    );
    assert_eq!(
        r.get("bytes").unwrap().as_u64(),
        Some(MESSAGE_SCHEMA_DOC.len() as u64)
    );
    assert!(
        contract.get("body").is_some(),
        "正文面要给：模型要知道 vdfs_read 拿回来的是纯文本还是 JSON 视图"
    );
    // 目录自述（list 的一行说明来源）必须同时给出：光有契约，模型不知道该不该进。
    assert!(node.description.is_some_and(|d| !d.is_empty()));
}

/// 契约文档是合法 JSON 对象，且字段集合与 `message_node` 实际写出的键一一对应。
#[test]
fn message_schema_doc_matches_message_node_fields() {
    let doc: serde_json::Value =
        serde_json::from_str(MESSAGE_SCHEMA_DOC).expect("契约文档必须是合法 JSON");
    let props = doc
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .expect("契约文档必须给出 properties 对象");

    let m = cm::ChatNode {
        id: "m1".into(),
        msg_type: Some(cm::NodeKind::Body),
        content: Some(cm::MessageContent::Text("正文".into())),
        status: Some(cm::NodeStatus::Completed),
        seq: Some(1),
        timestamp: Some(1_700_000_000_000),
        meta: Some(serde_json::json!({})),
        ..Default::default()
    };
    let actual: serde_json::Value = serde_json::to_value(message_node(&m)).unwrap();
    let actual_keys = actual
        .as_object()
        .expect("节点序列化为对象")
        .keys()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    let doc_keys = props
        .keys()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        doc_keys, actual_keys,
        "契约文档字段与实际消息节点必须一一对应"
    );
}

/// 契约文档节点：只读、hidden（文档不是消息），但按地址可达。
#[test]
fn message_schema_node_is_readonly_and_hidden() {
    let n = message_schema_node();
    assert_eq!(n.name, SEG_MESSAGE_SCHEMA);
    assert!(n.access.read && !n.access.write, "契约是只读叶子");
    assert!(n.hidden, "它不进转写列表——那是消息的清单");
    assert!(!n.is_dir(), "是文档，不是目录");
}

/// 智能体内部的虚拟子目录：转写列表、收件箱、定义 / 状态页、子智能体恒在，
/// 工作目录按智能体是否声明 workdir 出现；记忆已迁到 memory 插件。
#[test]
fn vdfs_internal_dirs_conditional() {
    let without = internal_dirs("abc", false);
    assert_eq!(without.len(), 5);
    assert_eq!(
        without[0].name, SEG_MESSAGES,
        "转写列表恒在（智能体的本体）"
    );
    assert_eq!(
        without[0].name, "message",
        "路径段一律 ASCII（地址要能安全地进 URL / 命令行 / 日志）"
    );
    assert_eq!(without[0].title, TITLE_MESSAGES, "展示名才是中文");
    assert_eq!(
        without[0].seg(),
        Some(KIND_MESSAGES),
        "转写列表的 seg 是稳定协议词，不随段名 / 展示名变化"
    );
    assert_eq!(without[1].name, SEG_INBOX, "收件箱恒在（消息的入队面）");
    assert_eq!(without[1].title, TITLE_INBOX, "展示名才是中文");
    assert_eq!(
        without[1].seg(),
        Some(KIND_INBOX),
        "收件箱的 seg 是稳定协议词（与智能体转写消息区分开）"
    );
    // 左栏只列**用户要浏览的资源**：转写已在智能体正文显示，收件箱是内部机制，
    // 两者都不该在导航里再出现一次。`hidden` 只挡清单，寻址与 seg 发现照常。
    assert!(
        without[0].hidden && without[1].hidden,
        "转写 / 收件箱不进导航（hidden 只影响清单）"
    );
    // 定义页与状态页是「进入下一级」后可见的两个叶子：一个通用表单、一个
    // 通用读数面板。前端按 ext 选渲染器，不按场景名分支。
    assert_eq!(without[2].name, SEG_DEFINITION);
    assert_eq!(without[2].ext.as_deref(), Some("form"));
    assert_eq!(without[3].name, SEG_STATUS);
    assert_eq!(without[3].ext.as_deref(), Some("reading"));
    assert!(!without[2].hidden && !without[3].hidden, "两面都进导航");
    assert!(!without[4].hidden, "子智能体仍是导航里的资源，不得跟着隐藏");
    assert_eq!(without[4].name, workdir::SEG_SUB_AGENTS);
    assert_eq!(without[4].title, "子智能体", "展示名才是中文");
    assert_eq!(
        without[4].seg(),
        Some(workdir::KIND_SUB_AGENTS),
        "子智能体区段的 seg 是稳定协议词，不随段名变化"
    );
    assert!(
        without
            .iter()
            .filter(|n| n.is_dir())
            .all(|n| !n.access.write),
        "所有集合目录都是只读目录"
    );

    let with = internal_dirs("abc", true);
    assert_eq!(with.len(), 6);
    // 工作目录排在集合之前：进入下一级默认落在目录树，而不是空集合。
    assert_eq!(with[4].name, workdir::SEG_WORKDIR);
    assert_eq!(with[5].name, workdir::SEG_SUB_AGENTS);
    assert_eq!(
        with[4].seg(),
        Some(workdir::KIND_WORKDIR),
        "工作目录区段的 seg 自报「这一段是工作目录」"
    );
    assert!(
        with[4].is_dir() && !with[4].access.write,
        "工作目录是只读目录（不提供新建）"
    );
    assert!(with[4].access.traverse, "工作目录按树呈现");
    assert!(!with[4].hidden, "工作目录要出现在导航里");
}

/// 转写列表项：`ext = message`、只读、正文进内容、结构进 `attributes`
#[test]
fn vdfs_message_node_splits_text_and_structure() {
    let mut m = cm::ChatNode {
        id: "m1".into(),
        principal: Some(principal_for(cm::NodeRole::Assistant)),
        msg_type: Some(cm::NodeKind::Body),
        content: Some(cm::MessageContent::Text("你好，世界".into())),
        status: Some(cm::NodeStatus::Completed),
        seq: Some(7),
        timestamp: Some(1_700_000_000_000),
        ..Default::default()
    };
    let n = message_node(&m);
    assert_eq!(n.name, "m1");
    assert_eq!(n.effective_ext().as_deref(), Some("message"));
    assert_eq!(n.title, "助手");
    assert_eq!(n.description.as_deref(), Some("你好，世界"));
    assert_eq!(n.access.flags(), "r", "消息是只读列表项");
    assert_eq!(n.updated_at, Some(1_700_000_000_000));
    assert_eq!(
        n.status, "completed",
        "消息状态**直通**，不再坍缩成智能体态 active——\
         坍缩会把 completed / failed 两种结局压成同一个值，消费端再也猜不回来"
    );
    // 没写 status 的历史消息（老数据）默认已结束：缺省不等于「未开始」
    m.status = None;
    assert_eq!(message_node(&m).status, "completed");
    m.status = Some(cm::NodeStatus::Completed);
    // 结构字段全在 attributes 里（VDFS 只透传）
    assert_eq!(n.attributes.get("seq"), Some(&json!(7)));
    assert_eq!(
        n.attributes.get("role"),
        None,
        "`role` 已退出 wire：身份只在 `principal` 上"
    );
    assert_eq!(
        n.attributes
            .get("principal")
            .and_then(|p| p.get("principal_adr"))
            .and_then(|id| id.as_str()),
        Some(symbio_plugin_api::PRINCIPAL_MAIN)
    );
    assert_eq!(n.attributes.get("type"), Some(&json!("body")));

    // 正文即内容；流式追加的正是它
    assert_eq!(message_text(&m), "你好，世界");

    // 工具调用骨架（`Skeleton` + tag `tool`）：标题补工具名、状态词直通、正文退化为 JSON 视图
    m.msg_type = Some(cm::NodeKind::Skeleton);
    m.meta = Some(serde_json::json!({ "style_tag": cm::CHAT_STYLE_TAG_TOOL }));
    m = m.with_tool_name(Some("vdfs_list".into()));
    m.status = Some(cm::NodeStatus::Streaming);
    assert_eq!(message_node(&m).title, "助手 · vdfs_list");
    assert_eq!(message_node(&m).status, "streaming");
    assert!(message_text(&m).contains("vdfs_list"));

    // 失败态：错误原因也在 attributes 里（前端按 ext 自行取用）
    m.status = Some(cm::NodeStatus::Failed);
    m.error = Some("模型超时".into());
    assert_eq!(message_node(&m).status, "failed");
    assert_eq!(
        message_node(&m).attributes.get("error"),
        Some(&json!("模型超时"))
    );
}

fn msg(id: &str, seq: Option<i64>) -> cm::ChatNode {
    cm::ChatNode {
        id: id.into(),
        seq,
        ..Default::default()
    }
}

/// 带父指针的消息（一个 Round = 根 + 它的全部后代）
fn child(id: &str, seq: Option<i64>, parent: &str) -> cm::ChatNode {
    cm::ChatNode {
        id: id.into(),
        seq,
        parent_id: Some(parent.into()),
        ..Default::default()
    }
}

fn ids(v: &[cm::ChatNode]) -> Vec<&str> {
    v.iter().map(|m| m.id.as_str()).collect()
}

/// 没给窗口参数 = 全量：流式期间前端要的就是完整列表，行为必须与从前一致
#[test]
fn transcript_window_without_params_is_the_whole_list() {
    let msgs = vec![msg("t1", Some(1)), child("r1", Some(2), "t1")];
    assert_eq!(ids(&transcript_window(&msgs, None, None)), vec!["t1", "r1"]);
}

/// 父节点闭合：只要根被选中，它的**全部**后代都在窗口里；窗口里也不会出现
/// 父节点在窗口外的孤儿（那样前端拼不成树）
#[test]
fn transcript_window_is_parent_closed() {
    let msgs = vec![
        msg("t1", Some(1)),
        child("r1", Some(2), "t1"),
        msg("t2", Some(3)),
        child("r2", Some(4), "t2"),
    ];
    // limit=1 → 只取最后一个根（t2），但带上它的后代 r2
    assert_eq!(
        ids(&transcript_window(&msgs, Some(1), None)),
        vec!["t2", "r2"]
    );
    // limit=2 → 两个根 + 两个后代
    assert_eq!(
        ids(&transcript_window(&msgs, Some(2), None)),
        vec!["t1", "r1", "t2", "r2"]
    );
    // parent 指向不存在 / 空 ⇒ 自己即根（孤儿不被丢弃）
    let orphan = vec![msg("t1", Some(1)), child("o1", Some(2), "nope")];
    assert_eq!(ids(&transcript_window(&orphan, Some(1), None)), vec!["o1"]);
}

/// 游标往前翻页：从游标所在根**之前**再取 `limit` 个根
#[test]
fn transcript_window_pages_before_cursor() {
    let msgs = vec![msg("t1", Some(1)), msg("t2", Some(2)), msg("t3", Some(3))];
    assert_eq!(
        ids(&transcript_window(&msgs, Some(2), Some("t3"))),
        vec!["t1", "t2"]
    );
    assert_eq!(
        ids(&transcript_window(&msgs, Some(1), Some("t2"))),
        vec!["t1"]
    );
    // 游标可以写成地址形式（`<…>/<id>`），不只是裸 id
    assert_eq!(
        ids(&transcript_window(&msgs, Some(2), Some("x/s/message/t3"))),
        vec!["t1", "t2"]
    );
    // 游标在第一页之前 ⇒ 空页（自然收敛，不报错）
    assert!(transcript_window(&msgs, Some(2), Some("t1")).is_empty());
}

/// **Round 永不被劈开**：`limit` 是名义值，实际条数恒 ≥ limit
///
/// 这是「计量单位是根、不是条」的锁死测试——按条数截断会把一轮 reason /
/// tool_call 与它的根分开，前端树就拼不起来。
#[test]
fn transcript_window_keeps_turns_whole() {
    let msgs = vec![
        msg("t2", Some(1)),
        child("r2", Some(2), "t2"),
        child("c2", Some(3), "t2"),
        msg("t3", Some(4)),
    ];
    // 无游标 ⇒ 取最新的根：t3（只有它自己）
    assert_eq!(ids(&transcript_window(&msgs, Some(1), None)), vec!["t3"]);
    // 游标 t3 ⇒ 前一个根 t2，**连同它的两个后代**一起回来
    assert_eq!(
        ids(&transcript_window(&msgs, Some(1), Some("t3"))),
        vec!["t2", "r2", "c2"],
        "limit=1 却返回 3 条 —— 一个 Round 不能拆"
    );
}

/// 列表顺序以 `seq` 为准（唯一权威顺序锚点）：缺 `seq` 的排最后且不打乱相对顺序
#[test]
fn vdfs_messages_are_ordered_by_seq() {
    let msgs = vec![
        msg("c", Some(30)),
        msg("x", None),
        msg("a", Some(10)),
        msg("y", None),
        msg("b", Some(20)),
    ];
    let ids: Vec<String> = ordered(msgs).into_iter().map(|m| m.id).collect();
    assert_eq!(ids, vec!["a", "b", "c", "x", "y"]);
}

/// 在途消息叠加在落库转写之上：同 id 时**在途胜出，但继承落库的 `seq`**。
///
/// 继承 `seq` 是关键：不继承的话同一条消息会以「有 seq / 无 seq」两种形态
/// 被排到列表的两个位置（一份在历史里、一份在末尾）。
#[test]
fn overlay_live_keeps_seq_from_stored() {
    let mut stored = msg("m1", Some(5));
    stored.content = Some(cm::MessageContent::Text("落库正文".into()));
    stored.status = Some(cm::NodeStatus::Completed);
    let mut live = msg("m1", None);
    live.content = Some(cm::MessageContent::Text("落库正文 + 流式追加".into()));
    live.status = Some(cm::NodeStatus::Streaming);

    let merged = overlay_live(vec![stored], vec![live, msg("m2", None)]);
    let ids: Vec<String> = ordered(merged).into_iter().map(|m| m.id).collect();
    assert_eq!(ids, vec!["m1", "m2"], "m1 继承 seq=5 仍在 m2（无 seq）之前");

    // 在途版本的内容与状态胜出
    let merged = overlay_live(
        vec![msg("m1", Some(5))],
        vec![{
            let mut l = msg("m1", None);
            l.content = Some(cm::MessageContent::Text("增量".into()));
            l
        }],
    );
    assert_eq!(merged.len(), 1, "同 id 不得出现两条");
    assert_eq!(merged[0].seq, Some(5), "顺序锚点由落库版本继承");
    assert_eq!(message_text(&merged[0]), "增量");
}

/// 地址的「拼」与「解」互逆——改地址方案时漏改一边会被这条挡住
#[test]
fn message_path_round_trips_through_parser() {
    let p = message_path("abc", "m1");
    assert_eq!(p, "abc/message/m1");
    assert!(matches!(
        parse_agent_path(&p).unwrap(),
        VdfsAgentPath::Messages {
            id: "abc",
            mid: Some("m1")
        }
    ));
}

// 工作目录节点的形状由 `workdir::tree_node` 单点保证（见其单测）：
// 目录 `l`、文件 `rw`——本文件不再另设一份转换逻辑，因此无需重复断言。

/// 智能体节点自带清单字段：`message_count` / `metadata` / `meta_tags`
/// 挂在 flatten 的 attributes 上，使智能体清单无需再走一次额外的列接口
#[test]
fn vdfs_agent_node_carries_list_fields() {
    let mut s = Agent::new("abc");
    s.updated_at = 1_700_000_000;
    s.metadata = json!({ "workdir": "/tmp/proj/demo", "title": "T" });

    let n = agent_node(&AgentSummary::of(&s), &AgentRuntime::idle());
    assert_eq!(n.attributes.get("message_count"), Some(&json!(0)));
    assert_eq!(
        n.attributes.get("metadata").and_then(|v| v.get("workdir")),
        Some(&json!("/tmp/proj/demo"))
    );
    let tags = n
        .attributes
        .get("meta_tags")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    assert_eq!(tags.len(), 2, "工作目录名 + 消息数");
    assert_eq!(tags[0], json!("demo"), "标签取工作目录 basename");
    assert_eq!(tags[1], json!("0 条"));

    // 运行态由 status 承载（机制口径，不另设 is_working 字段）：
    // 空闲 / 运行中 / 上次失败是三个**并列的状态值**，不是布尔 + 标志位
    assert_eq!(n.status, VDFS_STATUS_ACTIVE);
    assert_eq!(
        agent_node(&AgentSummary::of(&s), &AgentRuntime::working()).status,
        VDFS_STATUS_WORKING
    );
    assert_eq!(
        agent_node(
            &AgentSummary::of(&s),
            &AgentRuntime::finished(OUTCOME_FAILED, Some("boom".into()))
        )
        .status,
        VDFS_STATUS_FAILED,
        "以错误结束是一个独立状态：空闲但上次失败"
    );
    // 正常收尾 → 回到空闲（不是第三个「已完成」态：智能体是长驻容器，不是一次性任务）
    assert_eq!(
        agent_node(
            &AgentSummary::of(&s),
            &AgentRuntime::finished(OUTCOME_COMPLETED, None)
        )
        .status,
        VDFS_STATUS_ACTIVE
    );
}

/// 智能体内容（VDFS `read`）：转写全文 + 元数据，JSON
#[test]
fn vdfs_agent_content_is_json() {
    let mut s = Agent::new("abc");
    s.updated_at = 1_700_000_000_000;
    let c = agent_content(
        &s,
        Vec::new(),
        &[],
        "s",
        crate::config::PresentationTree::Grouped,
    )
    .unwrap();
    let text = c.text.as_deref().unwrap_or("");
    let v: Value = serde_json::from_str(text).unwrap();
    assert_eq!(v["id"], "abc");
    assert!(v.get("messages").is_some(), "聊天转写随内容下发");
}

/// 智能体内容必须**叠加在途消息**，与转写列表同源。
///
/// 前端 `loadMessages` 读的是叶子（`fetchTranscript` → `readAdr(<agent adr>)`），
/// 不是专用读协议（`agent/get_messages` 已于 2026-09-23 退役）。若叶子只序列化存储，
/// Round 运行中切走再切回就会
/// 看不到正在跑的那一轮——它在 `persist_messages` 落库之前只存在于在途缓冲里。
#[test]
fn vdfs_agent_content_overlays_live_messages() {
    let mut s = Agent::new("abc");
    s.messages = vec![msg("stored-1", None)];

    let c = agent_content(
        &s,
        vec![msg("live-1", None)],
        &[],
        "s",
        crate::config::PresentationTree::Grouped,
    )
    .unwrap();
    let v: Value = serde_json::from_str(c.text.as_deref().unwrap_or("")).unwrap();
    let ids: Vec<&str> = v["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["stored-1", "live-1"], "落库在前，在途在后");

    // 同 id：在途版本胜出（它更新），但 `seq` 从落库版本继承——否则同一条消息
    // 会以「有 seq / 无 seq」两种形态排到列表的两个位置。
    let mut stored = msg("same", Some(7));
    stored.content = Some(cm::MessageContent::Text("旧".into()));
    let mut live = msg("same", None);
    live.content = Some(cm::MessageContent::Text("新".into()));
    let mut s2 = Agent::new("abc");
    s2.messages = vec![stored];
    let c = agent_content(
        &s2,
        vec![live],
        &[],
        "s2",
        crate::config::PresentationTree::Grouped,
    )
    .unwrap();
    let v: Value = serde_json::from_str(c.text.as_deref().unwrap_or("")).unwrap();
    let only = &v["messages"].as_array().unwrap()[0];
    assert_eq!(only["content"], "新");
    assert_eq!(only["seq"], 7, "顺序锚点只由存储分配，在途副本必须继承");
}

// ==================== subtree_nodes（expand_skeleton 读侧） ====================

/// `depth` 缺省 / `all` ⇒ 整棵后代子树（**不含 root 本身**——它已在本地）。
#[test]
fn subtree_nodes_all_returns_full_descendant_subtree() {
    let msgs = vec![
        msg("s", Some(1)),
        child("a", Some(2), "s"),
        child("b", Some(3), "s"),
        child("c", Some(4), "b"), // 孙：b 之下
    ];
    // BFS 逐层：先 s 的直接子（a,b），再下一层（c）
    assert_eq!(
        ids(&subtree_nodes(&msgs, "s", None, None)),
        vec!["a", "b", "c"]
    );
    assert_eq!(
        ids(&subtree_nodes(&msgs, "s", Some("all"), None)),
        vec!["a", "b", "c"],
        "\"all\" 与缺省同义"
    );
}

/// `depth = "1"` ⇒ 只给直接子节点，不下探。
#[test]
fn subtree_nodes_depth_one_returns_only_direct_children() {
    let msgs = vec![
        msg("s", Some(1)),
        child("a", Some(2), "s"),
        child("b", Some(3), "s"),
        child("c", Some(4), "b"),
    ];
    assert_eq!(
        ids(&subtree_nodes(&msgs, "s", Some("1"), None)),
        vec!["a", "b"],
        "深度 1：孙节点 c 不返回"
    );
}

/// `since_seq` ⇒ 只回 seq 更大的后代（增量补齐）；seq 缺失一律给。
#[test]
fn subtree_nodes_since_seq_filters_lower_seqs() {
    let msgs = vec![
        msg("s", Some(1)),
        child("a", Some(2), "s"),
        child("b", Some(5), "s"),
        child("c", Some(6), "b"),
    ];
    assert_eq!(
        ids(&subtree_nodes(&msgs, "s", Some("all"), Some(3))),
        vec!["b", "c"],
        "a(seq2) 被过滤；b/c 在其之后"
    );
    // 无 seq 的后代 ⇒ 视为「未知 ⇒ 一律给」
    let noseq = vec![msg("s", Some(1)), child("a", None, "s")];
    assert_eq!(
        ids(&subtree_nodes(&noseq, "s", Some("all"), Some(9))),
        vec!["a"]
    );
}

/// root 不在列表里 ⇒ 空（无从定位子树）。
#[test]
fn subtree_nodes_missing_root_is_empty() {
    let msgs = vec![msg("s", Some(1)), child("a", Some(2), "s")];
    assert!(subtree_nodes(&msgs, "ghost", None, None).is_empty());
}

/// 往返判据「释放 → 重取 → 树一致」：把骨架的整棵后代本地释放（只留骨架），
/// 再经 `subtree_nodes(all)` 拉回——重取集 ∪ {骨架} 必须与原树的该子树**逐 id 相等**。
#[test]
fn subtree_nodes_refetch_reproduces_released_subtree() {
    let tree = vec![
        msg("s", Some(1)),
        child("a", Some(2), "s"),
        child("b", Some(3), "s"),
        child("c", Some(4), "b"),
        msg("other", Some(5)), // 兄弟轮，不该被牵进来
    ];
    // 释放：丢弃 s 的全部后代，只留 s 与无关节点
    let descendants = subtree_nodes(&tree, "s", None, None);
    let released: Vec<&str> = descendants.iter().map(|m| m.id.as_str()).collect();
    let kept: Vec<&str> = tree
        .iter()
        .map(|m| m.id.as_str())
        .filter(|id| !released.contains(id))
        .collect();
    assert_eq!(kept, vec!["s", "other"], "释放只摘掉 s 的后代");
    // 重取：拉回的子树应与释放掉的完全一致（顺序同为 BFS）
    let refetched = subtree_nodes(&tree, "s", None, None);
    assert_eq!(
        ids(&refetched),
        released,
        "重取的子树与释放前逐节点一致（树形状不回改）"
    );
    // 且重取的每个后代父闭合：父要么在结果里、要么就是 s
    let mut have: std::collections::HashSet<&str> = std::collections::HashSet::new();
    have.insert("s");
    for m in &refetched {
        let p = m.parent_id.as_deref().unwrap();
        assert!(have.contains(p), "重取帧父闭合：{p} 应已在本地或已先取");
        have.insert(m.id.as_str());
    }
}

/// **触发声明只判成员资格**（DE-025 ）：登记表里的每个 kind 都放行，
/// 表外的一律拒——写路径不再等值于某一个 kind（那会把别人的部署事实抄进 agent）。
///
/// 反向用例是这条判据的重点：「拼错的 kind 被当普通用户消息」不会让任何东西变红，
/// 只会让那一轮不再是自主的（事实源里少那四格）。
#[test]
fn a_trigger_declaration_is_judged_by_membership_not_equality() {
    let with_kind = |kind: &str| cm::ChatNode {
        meta: Some(serde_json::json!({
            symbio_platform::kernel::event::EVENT_TRIGGER_META_KEY: { "kind": kind, "idle_ms": 4_321_i64 }
        })),
        ..Default::default()
    };

    assert!(
        !symbio_platform::kernel::event::EVENT_TRIGGER_KINDS.is_empty(),
        "登记表读空了——空表会让所有触发声明被拒（fail-closed，但功能会静默消失）"
    );
    for kind in symbio_platform::kernel::event::EVENT_TRIGGER_KINDS {
        assert_eq!(
            trigger_declaration(&with_kind(kind)).expect("登记过的 kind 必须放行"),
            Some(4_321),
            "登记过的 kind {kind:?} 必须放行，并带回 idle_ms"
        );
    }
    for kind in ["scheduled_now", "Scheduled", ""] {
        assert!(
            trigger_declaration(&with_kind(kind)).is_err(),
            "表外的 kind {kind:?} 必须拒——静默降级成普通用户消息不会让任何东西变红"
        );
    }
}
