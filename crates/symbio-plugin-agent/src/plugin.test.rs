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

struct SessionListRouter {
    deleted: std::sync::Mutex<Vec<String>>,
}

#[async_trait]
impl Plugin for SessionListRouter {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("test-sessions", "测试会话")
    }

    async fn route(
        self: Arc<Self>,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        match ctx.get(PATH).as_deref() {
            Some(ROUTE_VDFS_ROOT) => Ok(PluginPayload::new(&json!({ "path": "root" }))),
            Some(ROUTE_VDFS_LIST) => {
                let target = session_id("room", "assistant");
                let other_room = session_id("other", "assistant");
                Ok(PluginPayload::new(&json!({
                    "items": [
                        { "name": target },
                        { "name": other_room },
                        { "name": "ordinary-session" }
                    ]
                })))
            }
            Some(ROUTE_VDFS_DELETE) => {
                let payload: Value = ctx.payload()?;
                self.deleted
                    .lock()
                    .unwrap()
                    .push(payload["path"].as_str().unwrap_or_default().to_string());
                Ok(PluginPayload::new(&json!({})))
            }
            _ => Err(PluginError::NotFound("unexpected route".into())),
        }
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
            id: format!("agent:{title}"),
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
fn default_assistant_is_created_once_and_preserved() {
    let dir = TestDir::new();
    let store = Store::new(dir.0.join("agents"));
    store.ensure_default_sync().unwrap();
    let path = dir.0.join("agents/agents.json");
    let mut saved = AgentDefinition::default_assistant();
    saved.name = "自定义默认助手".into();
    std::fs::write(&path, serde_json::to_vec(&vec![saved.clone()]).unwrap()).unwrap();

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
        ["agent:assistant", "agent:visible"]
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
        json!({ "id": "agent:visible", "title": visible.name })
    );
    assert!(value["principal"].get("kind").is_none());
}

#[test]
fn session_ids_are_stable_fixed_width_and_separate_rooms_and_agents() {
    let id = session_id("room-1", "assistant");
    assert_eq!(id, session_id("room-1", "assistant"));
    assert_ne!(id, session_id("room-2", "assistant"));
    assert_ne!(id, session_id("room-1", "other"));
    assert!(id.starts_with("chat-"));
    assert_eq!(id.len(), "chat-".len() + 32);
    assert!(id["chat-".len()..].bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(stable_hash("ab"), stable_hash("a"));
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
    let key = ("room".into(), "agent:assistant".into());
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
    let key = ("room".into(), "agent:assistant".into());
    let task = tokio::spawn(async { std::future::pending::<()>().await });
    plugin.tasks.lock().await.insert(key, task);

    assert_eq!(plugin.cancel_room("room").await, 1);
    assert!(plugin.deleted.lock().await.contains("room"));
    assert!(plugin.tasks.lock().await.is_empty());
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    plugin.schedule_inner(&ctx, "room", false).await.unwrap();
}

#[tokio::test]
async fn deleting_a_room_cleans_persisted_sessions_without_memory_state() {
    let dir = TestDir::new();
    let router = Arc::new(SessionListRouter {
        deleted: std::sync::Mutex::new(Vec::new()),
    });
    let plugin = Arc::new(AgentPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));

    plugin.delete_room_sessions(&ctx, "room").await;

    assert_eq!(
        router.deleted.lock().unwrap().as_slice(),
        &[format!("root/session/{}", session_id("room", "assistant"))]
    );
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
