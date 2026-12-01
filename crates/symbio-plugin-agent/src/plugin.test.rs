//! 智能体定义、存储、参与方发现与提示词的纯逻辑测试。

use super::*;
use crate::store::Store;
use async_trait::async_trait;
use std::sync::atomic::{AtomicU64, Ordering};
use symbio_plugin_api::{PluginSimpleRequest, VdfsProvider};

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

struct TestDir(std::path::PathBuf);

impl TestDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "symbio-agent-test-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn plugin(&self) -> Arc<AgentPlugin> {
        Arc::new(AgentPlugin::new(
            PluginDir::at(self.0.join(PLUGIN_ID), PLUGIN_ID),
            None,
        ))
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn agent(id: &str) -> AgentDefinition {
    AgentDefinition {
        id: id.into(),
        name: format!("智能体 {id}"),
        ..AgentDefinition::default()
    }
}

fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

async fn dispatch_async(
    plugin: &Arc<AgentPlugin>,
    path: &str,
    request: VdfsRequest,
) -> VdfsResult<VdfsResponse> {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    plugin
        .clone()
        .dispatch(&symbio_plugin_api::vdfs_context(&ctx), path, request)
        .await
}

struct RootRouter;

#[async_trait]
impl Plugin for RootRouter {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("test-root", "测试根")
    }

    async fn route(
        self: Arc<Self>,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        assert_eq!(ctx.get(PATH).as_deref(), Some(ROUTE_VDFS_ROOT));
        Ok(PluginPayload::new(&json!({ "path": "root" })))
    }
    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Ok(PluginPayload::new(&json!([])))
    }
}

fn room_message(seq: u64, title: &str, text: String) -> RoomMessage {
    RoomMessage {
        seq,
        principal: Principal {
            id: format!("agents/{title}"),
            title: title.into(),
            avatar_ref: None,
        },
        text,
    }
}

fn snapshot(messages: Vec<RoomMessage>) -> RoomSnapshot {
    RoomSnapshot {
        room: Room {
            title: "讨论群".into(),
            last_seq: 100,
        },
        members: vec![],
        messages,
    }
}

#[test]
fn agent_option_lists_definitions_and_allows_no_agent() {
    let field = agent_option_field(&[agent("reviewer"), agent("writer")]);
    assert_eq!(field.key, "agent_id");
    assert_eq!(field.widget, "select");
    let values: Vec<&str> = field.options.iter().map(|o| o.value.as_str()).collect();
    assert_eq!(values, ["", "reviewer", "writer"]);
    assert_eq!(field.options[0].label, "不使用智能体");
    assert_eq!(field.default, Some(serde_json::json!("")));
}

#[test]
fn default_assistant_is_created_once_and_preserved() {
    let dir = TestDir::new();
    let store = Store::new(dir.0.join("agents"));
    store.ensure_default_sync().unwrap();
    let path = dir.0.join("agents/assistant/agent.json");
    let mut saved = AgentDefinition::default_assistant();
    saved.name = "自定义默认助手".into();
    std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();

    store.ensure_default_sync().unwrap();
    let agents = block_on(store.list()).unwrap();
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0].name, saved.name);
    assert_eq!(agents[0].instructions, saved.instructions);
}

#[test]
fn listing_a_missing_store_returns_the_default_without_writing() {
    let dir = TestDir::new();
    let store = Store::new(dir.0.join("missing"));
    let agents = block_on(store.list()).unwrap();
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0].id, "assistant");
    assert!(!dir.0.join("missing").exists());
}

#[tokio::test]
async fn crud_round_trips_definitions_and_sorts_ids() {
    let dir = TestDir::new();
    let plugin = dir.plugin();
    assert!(plugin.store.upsert(&agent("zeta")).await.unwrap());
    assert!(plugin.store.upsert(&agent("alpha")).await.unwrap());
    let mut updated = agent("zeta");
    updated.name = "已更新".into();
    updated.enabled = false;
    assert!(!plugin.store.upsert(&updated).await.unwrap());
    let agents = plugin.store.list().await.unwrap();
    assert_eq!(
        agents.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        ["alpha", "assistant", "zeta"]
    );
    assert_eq!(agents[2].name, "已更新");
    assert!(!agents[2].enabled);

    let response = dispatch_async(&plugin, "alpha/agent.json", VdfsRequest::Read)
        .await
        .unwrap();
    let VdfsResponse::Read(content) = response else {
        panic!("应返回文件内容")
    };
    let read: AgentDefinition = serde_json::from_slice(content.text.unwrap().as_bytes()).unwrap();
    assert_eq!(read.id, "alpha");

    dispatch_async(&plugin, "alpha", VdfsRequest::Delete { recursive: false })
        .await
        .unwrap();
    assert!(plugin
        .store
        .list()
        .await
        .unwrap()
        .iter()
        .all(|a| a.id != "alpha"));
    let error = dispatch_async(&plugin, "alpha", VdfsRequest::Delete { recursive: false })
        .await
        .unwrap_err();
    assert!(matches!(error, VdfsError::Invalid(_)));
}

#[tokio::test]
async fn draft_write_at_mount_root_generates_an_id_from_the_name() {
    // 机制形态：点「新建」直接进详情页填，保存时**写到挂载点目录自身**
    // （`path = ""`、带 create）。此时使用方没有给 id——通用表单不提交 id，
    // id 必须由 provider 生成并在回执里交回，否则会落出一个 id 为空的条目。
    let dir = TestDir::new();
    let plugin = dir.plugin();
    let draft = json!({
        "name": "产品 经理",
        "description": "负责需求梳理",
        "instructions": "先给结论",
        "enabled": true,
        "auto_reply": false,
    });
    let response = dispatch_async(
        &plugin,
        "",
        VdfsRequest::Write {
            content: VdfsContent::text(draft.to_string()),
        },
    )
    .await
    .unwrap();
    let VdfsResponse::Write(written) = response else {
        panic!("应返回写入回执")
    };
    assert!(written.created);
    let id = written
        .name
        .expect("新建必须回执名字（前端据此定位新条目）");
    // 名字里的空格不进标识；中文保留（路径段允许非 ASCII）
    assert!(id.starts_with("产品经理-"), "标识应按名称派生：{id}");
    assert!(
        id.rsplit('-')
            .next()
            .unwrap()
            .chars()
            .all(|c| c.is_ascii_digit()),
        "尾数应是数字：{id}"
    );
    let saved = plugin
        .store
        .list()
        .await
        .unwrap()
        .into_iter()
        .find(|agent| agent.id == id)
        .expect("新建的条约应可回读");
    assert_eq!(saved.name, "产品 经理");
    assert!(!saved.auto_reply);
}

#[tokio::test]
async fn agent_entry_is_a_conversation_workspace_not_a_form() {
    // 点开一个智能体的默认结果是**跟它说话**：条目必须自述为工作区
    // （`ext = agent` + 读写位），而不是配置表单。表单退到动作里
    // （`configure` → 打开 `<id>/agent.json`）。
    let dir = TestDir::new();
    let plugin = dir.plugin();
    let node = match dispatch_async(&plugin, "assistant", VdfsRequest::Stat)
        .await
        .unwrap()
    {
        VdfsResponse::Stat(node) => node,
        _ => panic!("应返回节点自述"),
    };
    assert_eq!(node.ext.as_deref(), Some("agent"));
    assert!(node.access.read && node.access.write);
    // 运行态由对话状态给（停用优先），不再是「一律留空」
    assert_eq!(node.status, symbio_plugin_api::VDFS_STATUS_ACTIVE);
    // 没聊过：不显示一个凭空的时间，描述退回职责说明
    assert!(node.updated_at.is_none(), "没聊过不该有时间");
    assert_eq!(node.description.as_deref(), Some("默认协同智能体"));

    // 详情定义**没有字段**，只有一条 `configure`：这一页能做的只有「去配置」
    let schema = node.schema.expect("条目必须下发详情定义");
    assert!(
        schema["sections"].as_array().is_none_or(Vec::is_empty),
        "工作区不该带表单字段：{schema}"
    );
    let action = &schema["actions"][0];
    assert_eq!(action["id"], "configure");
    assert_eq!(action["style"], "icon");
    assert_eq!(action["icon"], "settings");
    assert!(schema["actions"][1].is_null(), "只该有一个动作");

    // 标签由后端定口径：一眼看出有没有聊过、会不会自动回复
    assert_eq!(
        node.attributes["meta_tags"],
        serde_json::json!(["还没聊过", "自动回复"])
    );
    assert_eq!(node.attributes["message_count"], json!(0));
}

#[tokio::test]
async fn agent_entry_reads_back_the_whole_workspace_payload() {
    // 条目地址一次 `read` 交回整份工作面（智能体 + 对话 + 运行态）：面板因此只有
    // 一个加载态。定义正文留在 `<id>/agent.json`（配置页读它）。
    let dir = TestDir::new();
    let plugin = dir.plugin();
    let content = match dispatch_async(&plugin, "assistant", VdfsRequest::Read)
        .await
        .unwrap()
    {
        VdfsResponse::Read(content) => content,
        _ => panic!("应返回内容"),
    };
    let value: serde_json::Value = serde_json::from_str(content.text.as_deref().unwrap()).unwrap();
    assert_eq!(value["agent"]["id"], "assistant");
    assert_eq!(value["agent"]["name"], "助手");
    assert_eq!(value["self_id"], "user", "本机这一侧的主体");
    assert_eq!(value["messages"], json!([]));
    assert_eq!(value["status"], symbio_plugin_api::VDFS_STATUS_ACTIVE);
    // 指令不外发：面板不渲染它，也不该把「每轮注入的提示」塞进工作区载荷
    assert!(value["agent"].get("instructions").is_none());

    // 配置页读的是定义正文
    let content = match dispatch_async(&plugin, "assistant/agent.json", VdfsRequest::Read)
        .await
        .unwrap()
    {
        VdfsResponse::Read(content) => content,
        _ => panic!("应返回内容"),
    };
    let definition: serde_json::Value =
        serde_json::from_str(content.text.as_deref().unwrap()).unwrap();
    assert_eq!(definition["id"], "assistant");

    // 表单定义仍按段组织（身份 / 行为 / 元数据），与子智能体的概览页同一读法
    let node = match dispatch_async(&plugin, "assistant/agent.json", VdfsRequest::Stat)
        .await
        .unwrap()
    {
        VdfsResponse::Stat(node) => node,
        _ => panic!("应返回节点自述"),
    };
    assert_eq!(node.ext.as_deref(), Some("form"));
    let schema = node.schema.expect("配置页必须下发字段定义");
    let sections: Vec<(Option<&str>, Vec<&str>)> = schema["sections"]
        .as_array()
        .expect("定义必须有分区")
        .iter()
        .map(|section| {
            (
                section["title"].as_str(),
                section["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|f| f["key"].as_str())
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    assert_eq!(
        sections,
        vec![
            (Some("基本信息"), vec!["name", "description"]),
            (
                Some("参与行为"),
                vec!["instructions", "enabled", "auto_reply"]
            ),
            (Some("元数据"), vec!["id"]),
        ]
    );
    // 布尔字段是开关：`toggle` 承载「是 / 否」，不需要用户手打 true / false
    let behavior = schema["sections"][1]["fields"].as_array().unwrap();
    for key in ["enabled", "auto_reply"] {
        let field = behavior.iter().find(|f| f["key"] == key).unwrap();
        assert_eq!(field["widget"], "toggle", "{key} 应是开关");
    }
    // 元数据是只读展示（标识不是可编辑字段：它由 provider 按地址回填）
    assert_eq!(schema["sections"][2]["fields"][0]["widget"], "static");
}

#[tokio::test]
async fn disabling_the_agent_reads_as_disabled_before_anything_else() {
    // 停用的智能体哪怕上一次跑挂了，也不该显示成「失败」——用户第一件事是把它
    // 打开，而不是去查那次失败。标签同样先报停用。
    let dir = TestDir::new();
    let plugin = dir.plugin();
    let mut disabled = agent("off");
    disabled.enabled = false;
    plugin.store.upsert(&disabled).await.unwrap();
    plugin
        .store
        .update_state("off", |state| {
            state.status = "failed".into();
            state.activity = "模型未配置".into();
        })
        .await
        .unwrap();
    let node = match dispatch_async(&plugin, "off", VdfsRequest::Stat)
        .await
        .unwrap()
    {
        VdfsResponse::Stat(node) => node,
        _ => panic!("应返回节点自述"),
    };
    assert_eq!(node.status, symbio_plugin_api::VDFS_STATUS_DISABLED);
    // 最新动态照给：停用不影响「它上一次做了什么」
    assert_eq!(node.description.as_deref(), Some("模型未配置"));
    let tags = node.attributes["meta_tags"].as_array().unwrap().clone();
    assert!(tags.contains(&json!("已停用")), "标签应报停用：{tags:?}");
}

#[tokio::test]
async fn vdfs_create_uses_path_identity_and_rejects_bad_writes() {
    let dir = TestDir::new();
    let plugin = dir.plugin();
    let mut supplied = agent("body-id");
    supplied.name = "路径身份".into();
    let response = dispatch_async(
        &plugin,
        "path-id/agent.json",
        VdfsRequest::Write {
            content: VdfsContent::text(serde_json::to_string(&supplied).unwrap()),
        },
    )
    .await
    .unwrap();
    let VdfsResponse::Write(written) = response else {
        panic!("应返回写入回执")
    };
    assert!(written.created);
    assert_eq!(written.name, None);
    let saved = plugin.store.list().await.unwrap();
    assert_eq!(saved.len(), 2);
    assert!(saved
        .iter()
        .any(|a| a.id == "path-id" && a.name == "路径身份"));

    let bad = dispatch_async(
        &plugin,
        "broken/agent.json",
        VdfsRequest::Write {
            content: VdfsContent::text("not json"),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(bad, VdfsError::Invalid(_)));
    let forbidden = dispatch_async(
        &plugin,
        "agents.json",
        VdfsRequest::Write {
            content: VdfsContent::text("[]"),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(forbidden, VdfsError::Forbidden(_)));
    assert_eq!(plugin.store.list().await.unwrap().len(), 2);
}

#[tokio::test]
async fn send_lands_a_user_message_and_marks_the_round_pending() {
    // `send` 是对话唯一的写入口：消息落成 `<id>/conversation/<序号>.message`，
    // 待办序号推进、运行态变 `working`。执行体不在场（没有路由）也无所谓——
    // 消息与待办已经落盘，跑者起来后自会消费。
    let dir = TestDir::new();
    let plugin = dir.plugin();
    let response = dispatch_async(
        &plugin,
        "assistant",
        VdfsRequest::Action {
            action: "send".into(),
            payload: Some(json!({ "text": " 你好，介绍一下自己 " })),
        },
    )
    .await
    .unwrap();
    let VdfsResponse::Action(result) = response else {
        panic!("应返回动作结果")
    };
    assert!(result.ok);
    let seq = result.data.as_ref().unwrap()["seq"].as_u64().unwrap();
    assert_eq!(seq, 1, "第一条消息从 1 起（0 是「没有待办」的哨兵）");

    let state = plugin.store.read_state("assistant").await;
    assert_eq!(state.pending, 1);
    assert_eq!(state.answered, 0, "没人回应过");
    assert_eq!(state.status, "working");
    assert_eq!(state.last_message, "你好，介绍一下自己");

    // 消息按真实文件名可读：列表给的名字必须就是读的路径
    let nodes = plugin.store.read_nodes("assistant", 0).await.unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(
        nodes[0].node_role(),
        Some(symbio_plugin_api::chat_node::NodeRole::User)
    );
    let item = dispatch_async(&plugin, "assistant/conversation", VdfsRequest::List {})
        .await
        .unwrap();
    let VdfsResponse::List(items) = item else {
        panic!("应返回清单")
    };
    assert!(
        items
            .iter()
            .any(|item| item.node.name == "00000001.message"),
        "清单应给真实文件名：{:?}",
        items.iter().map(|i| &i.node.name).collect::<Vec<_>>()
    );

    // 空消息 / 停用智能体都不收
    let empty = dispatch_async(
        &plugin,
        "assistant",
        VdfsRequest::Action {
            action: "send".into(),
            payload: Some(json!({ "text": "   " })),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(empty, VdfsError::Invalid(_)));
    let mut off = agent("off");
    off.enabled = false;
    plugin.store.upsert(&off).await.unwrap();
    let disabled = dispatch_async(
        &plugin,
        "off",
        VdfsRequest::Action {
            action: "send".into(),
            payload: Some(json!({ "text": "在吗" })),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(disabled, VdfsError::Forbidden(_)));
}

#[tokio::test]
async fn conversation_entries_are_read_only_and_removed_with_the_agent() {
    // 对话目录对外只读：能写它的人就能伪造「智能体说过的话」。删除智能体时
    // 对话一起消失——没有主人的对话目录既没有入口，也不该留痕迹。
    let dir = TestDir::new();
    let plugin = dir.plugin();
    // 默认智能体不可删（undeletable），用普通条目验证「随删」
    plugin.store.upsert(&agent("guest")).await.unwrap();
    plugin
        .store
        .update_state("guest", |state| state.pending = 1)
        .await
        .unwrap();

    // 造一条对话文件再走 VDFS 读 / 列，确认只读与随删
    let node = ChatNode {
        id: "user-1".into(),
        msg_type: Some(NodeKind::Body),
        content: Some(MessageContent::Text("你好".into())),
        ..Default::default()
    };
    plugin.store.put_node("guest", 1, &node).await.unwrap();
    let write = dispatch_async(
        &plugin,
        "guest/conversation/00000001.message",
        VdfsRequest::Write {
            content: VdfsContent::text("{}"),
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(write, VdfsError::Forbidden(_)),
        "直接写对话必须被拒绝：{write:?}"
    );

    dispatch_async(&plugin, "guest", VdfsRequest::Delete { recursive: false })
        .await
        .unwrap();
    assert!(!plugin.store.agent_dir("guest").exists());
}

#[test]
fn validation_enforces_identity_name_description_and_instruction_limits() {
    let valid = agent("valid");
    assert!(valid.validate().is_ok());
    for id in ["", ".", "..", "a/b", "a\\b", "a\0b", &"x".repeat(81)] {
        let mut bad = valid.clone();
        bad.id = id.into();
        assert!(bad.validate().is_err(), "标识应被拒绝：{id:?}");
    }
    assert!(AgentDefinition {
        id: "x".repeat(80),
        ..valid.clone()
    }
    .validate()
    .is_ok());

    for name in ["", " \n\t", &"名".repeat(61)] {
        let mut bad = valid.clone();
        bad.name = name.into();
        assert!(bad.validate().is_err(), "名称应被拒绝：{name:?}");
    }
    assert!(AgentDefinition {
        name: "名".repeat(60),
        ..valid.clone()
    }
    .validate()
    .is_ok());
    assert!(AgentDefinition {
        description: "绍".repeat(300),
        ..valid.clone()
    }
    .validate()
    .is_ok());
    assert!(AgentDefinition {
        description: "绍".repeat(301),
        ..valid.clone()
    }
    .validate()
    .is_err());
    assert!(AgentDefinition {
        instructions: "i".repeat(32 * 1024),
        ..valid.clone()
    }
    .validate()
    .is_ok());
    assert!(AgentDefinition {
        instructions: "i".repeat(32 * 1024 + 1),
        ..valid
    }
    .validate()
    .is_err());
}

#[tokio::test]
async fn default_assistant_cannot_be_deleted_and_nested_entries_are_forbidden() {
    let dir = TestDir::new();
    let plugin = dir.plugin();
    let error = plugin.store.delete("assistant").await.unwrap_err();
    assert_eq!(error, "默认智能体不可删除");
    let error = dispatch_async(
        &plugin,
        "assistant",
        VdfsRequest::Delete { recursive: false },
    )
    .await
    .unwrap_err();
    assert!(matches!(error, VdfsError::Invalid(_)));
    let error = dispatch_async(
        &plugin,
        "assistant/agent.json",
        VdfsRequest::Delete { recursive: false },
    )
    .await
    .unwrap_err();
    assert!(matches!(error, VdfsError::Forbidden(_)));
    assert_eq!(plugin.store.list().await.unwrap()[0].id, "assistant");
}

#[tokio::test]
async fn participants_filter_disabled_agents_and_serialize_without_kind() {
    let dir = TestDir::new();
    let router = Arc::new(RootRouter);
    let plugin = Arc::new(AgentPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    let mut visible = agent("visible");
    visible.description = "可见职责".into();
    plugin.store.upsert(&visible).await.unwrap();
    let mut hidden = agent("hidden");
    hidden.enabled = false;
    plugin.store.upsert(&hidden).await.unwrap();

    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
        None,
    ));
    let participants = plugin.participants(&ctx).await.unwrap();
    assert_eq!(
        participants
            .iter()
            .map(|p| p.principal.id.as_str())
            .collect::<Vec<_>>(),
        ["agents/assistant", "agents/visible"]
    );
    let participant = &participants[1];
    assert_eq!(participant.principal.title, visible.name);
    assert_eq!(participant.description, "可见职责");
    assert_eq!(participant.detail_ref, "root/agent/visible/agent.json");
    assert_eq!(participant.source_plugin, PLUGIN_ID);
    let membership = &participant.membership;
    assert!(!membership.auto_join && !membership.required && membership.removable);
    let value = serde_json::to_value(participant).unwrap();
    assert_eq!(
        value["principal"],
        json!({ "id": "agents/visible", "title": visible.name })
    );
    assert!(value["principal"].get("kind").is_none());
}

#[test]
fn work_streams_are_stable_room_scoped_and_principal_scoped() {
    let one = work_path("root", "room-1", "agents/assistant");
    assert_eq!(one, work_path("root", "room-1", "agents/assistant"));
    assert_ne!(one, work_path("root", "room-2", "agents/assistant"));
    assert_ne!(one, work_path("root", "room-1", "agents/other"));
    assert!(one.ends_with("/participant_data/6167656e74732f617373697374616e74/work.stream"));
    assert!(!one.contains("/session/"));
}

#[test]
fn prompt_contains_instructions_room_history_and_no_reply_rule() {
    let definition = AgentDefinition {
        instructions: "只负责代码审查。".into(),
        ..AgentDefinition::default()
    };
    let room = snapshot(vec![
        room_message(1, "用户", "请审查这段代码".into()),
        room_message(2, "助手", "我会先看 diff".into()),
    ]);
    let prompt = build_prompt(&definition, &room);
    assert!(prompt.starts_with("只负责代码审查。"));
    assert!(prompt.contains("群聊「讨论群」"));
    assert!(prompt.contains("1. 用户：请审查这段代码"));
    assert!(prompt.contains("2. 助手：我会先看 diff"));
    assert!(prompt.find("1. 用户").unwrap() < prompt.find("2. 助手").unwrap());
    assert!(prompt.contains("[NO_REPLY]"));
    assert!(prompt.contains("不要重复工具调用过程"));
}

#[test]
fn prompt_truncates_each_message_and_drops_old_history_to_bound_size() {
    let definition = AgentDefinition::default();
    let room = snapshot(
        (1..=200)
            .map(|seq| room_message(seq, "用户", format!("{seq}-{}", "历".repeat(5000))))
            .collect(),
    );
    let prompt = build_prompt(&definition, &room);
    let history = prompt
        .split("以下是最近历史：\n")
        .nth(1)
        .unwrap()
        .split("\n\n请自行判断")
        .next()
        .unwrap();
    assert!(history.contains("200. 用户：200-"));
    assert!(!history.contains("1. 用户：1-"));
    assert!(
        history.len() <= 32 * 1024 + 4000 * 4,
        "历史不能无限增长：{}",
        history.len()
    );
    assert!(!history.contains(&"史".repeat(4001)));
    assert!(prompt.starts_with(&definition.instructions));
}

#[test]
fn prompt_keeps_the_latest_message_even_when_it_exceeds_the_history_budget() {
    let room = snapshot(vec![room_message(1, "用户", "x".repeat(20_000))]);
    let prompt = build_prompt(&AgentDefinition::default(), &room);
    assert!(prompt.contains(&format!("1. 用户：{}", "x".repeat(4000))));
    assert!(!prompt.contains(&"x".repeat(4001)));
}

#[tokio::test]
async fn failed_rounds_retry_a_bounded_number_of_times() {
    let dir = TestDir::new();
    let plugin = dir.plugin();
    let key = ("room".into(), "agents/assistant".into());
    plugin.states.lock().await.insert(
        key.clone(),
        RoomAgentState {
            running: true,
            ..Default::default()
        },
    );

    for attempt in 1..=MAX_ROUND_ATTEMPTS {
        plugin.complete_round(&key, false, 10).await;
        let mut states = plugin.states.lock().await;
        let state = states.get_mut(&key).unwrap();
        assert!(!state.running);
        assert_eq!(state.last_seq, 0);
        assert_eq!(state.failures, attempt);
        assert_eq!(state.dirty, attempt < MAX_ROUND_ATTEMPTS);
        drop(states);
    }
    let mut states = plugin.states.lock().await;
    let state = states.get_mut(&key).unwrap();
    state.observed_seq = 12;
    state.running_seq = 10;
    state.dirty = true;
    drop(states);
    plugin.complete_round(&key, true, 10).await;
    let mut states = plugin.states.lock().await;
    let state = states.get_mut(&key).unwrap();
    assert_eq!(state.last_seq, 10);
    assert_eq!(state.observed_seq, 12);
    assert_eq!(state.failures, 0);
    assert!(state.dirty);
}

#[tokio::test]
async fn deleting_a_room_aborts_in_flight_tasks_and_blocks_rescheduling() {
    let dir = TestDir::new();
    let plugin = dir.plugin();
    let key = ("room".into(), "agents/assistant".into());
    let task = tokio::spawn(async { std::future::pending::<()>().await });
    plugin.tasks.lock().await.insert(key, task);

    assert_eq!(plugin.cancel_room("room").await, 1);
    assert!(plugin.deleted.lock().await.contains("room"));
    assert!(plugin.tasks.lock().await.is_empty());
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    plugin.schedule_inner(&ctx, "room", false).await.unwrap();
}

#[tokio::test]
async fn deleting_a_room_needs_no_router_and_clears_only_its_state() {
    let dir = TestDir::new();
    let plugin = dir.plugin();
    for room in ["room", "other"] {
        plugin.states.lock().await.insert(
            (room.into(), "agents/assistant".into()),
            RoomAgentState::default(),
        );
    }
    plugin.delete_room_work("room").await;
    assert_eq!(plugin.states.lock().await.len(), 1);
    assert!(plugin
        .states
        .lock()
        .await
        .contains_key(&("other".into(), "agents/assistant".into())));
}

#[tokio::test]
async fn concurrent_agent_writes_preserve_every_definition() {
    let dir = TestDir::new();
    let store = Arc::new(Store::new(dir.0.join("agents")));
    store.ensure_default_sync().unwrap();
    let mut tasks = Vec::new();
    for index in 0..16 {
        let store = store.clone();
        tasks.push(tokio::spawn(async move {
            store.upsert(&agent(&format!("agent-{index:02}"))).await
        }));
    }
    for task in tasks {
        assert!(task.await.unwrap().unwrap());
    }
    let agents = store.list().await.unwrap();
    assert_eq!(agents.len(), 17);
    for index in 0..16 {
        assert!(agents
            .iter()
            .any(|item| item.id == format!("agent-{index:02}")));
    }
}
