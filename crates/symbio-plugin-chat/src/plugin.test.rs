//! `plugin.rs` 与 `store.rs` 的单元测试：房间生命周期、消息序号、进度与路径边界。

use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use symbio_plugin_api::PluginSimpleRequest;
use tokio::sync::Notify;

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "symbio-chat-test-{}-{nonce}-{id}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn plugin_in(dir: &TestDir) -> ChatPlugin {
    ChatPlugin::new(PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID), None)
}

fn participant(id: &str, auto_join: bool, required: bool) -> ParticipantDescriptor {
    ParticipantDescriptor {
        principal: PrincipalRef {
            id: id.to_string(),
            title: Some(id.to_string()),
            avatar_ref: None,
        },
        source_plugin: format!("{id}-source"),
        description: String::new(),
        detail_ref: String::new(),
        membership: Membership {
            auto_join,
            required,
            removable: !required,
        },
    }
}

async fn seed_room(plugin: &ChatPlugin, id: &str, members: Vec<Member>) {
    plugin
        .store
        .create_room(
            id.to_string(),
            "测试房间".to_string(),
            "me".to_string(),
            members,
        )
        .await
        .unwrap();
}

fn vctx() -> VdfsContext {
    let host: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    vdfs_context(&host)
}

async fn action(plugin: &ChatPlugin, path: &str, action: &str, payload: Value) -> Value {
    plugin
        .dispatch(
            &vctx(),
            path,
            VdfsRequest::Action {
                action: action.to_string(),
                payload: Some(payload),
            },
        )
        .await
        .unwrap()
        .into_action()
        .unwrap()
        .data
        .unwrap()
}

struct FakeRouter {
    participants: Vec<ParticipantDescriptor>,
}

struct FakeRoot;

#[async_trait]
impl VdfsProvider for FakeRoot {
    async fn dispatch(
        &self,
        _ctx: &VdfsContext,
        _path: &str,
        req: VdfsRequest,
    ) -> VdfsResult<VdfsResponse> {
        match req {
            VdfsRequest::List {} => Ok(VdfsResponse::List(vec![
                VdfsItem::new(VdfsNode::dir(
                    "broken",
                    "故障来源",
                    VdfsAccess::LIST_TRAVERSE,
                )),
                VdfsItem::new(VdfsNode::dir("profile", "我的", VdfsAccess::LIST_TRAVERSE)),
            ])),
            _ => Err(VdfsError::not_found("容器未实现该操作")),
        }
    }
}

#[async_trait]
impl Plugin for FakeRouter {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("container", "测试容器")
    }

    fn get_vfs_provider(self: Arc<Self>) -> Option<Arc<dyn VdfsProvider>> {
        Some(Arc::new(FakeRoot))
    }

    async fn route(
        self: Arc<Self>,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        match ctx.get(PATH).unwrap_or_default().as_str() {
            "broken/participants/list" => Err(PluginError::InternalError("发现故障".into())),
            "profile/participants/list" => Ok(PluginPayload::new(&self.participants)),
            _ => Ok(PluginPayload::new(&json!({ "ok": true }))),
        }
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Ok(PluginPayload::new(&Vec::<Value>::new()))
    }
}

struct FormerSourceRoot;

#[async_trait]
impl VdfsProvider for FormerSourceRoot {
    async fn dispatch(
        &self,
        _ctx: &VdfsContext,
        _path: &str,
        req: VdfsRequest,
    ) -> VdfsResult<VdfsResponse> {
        match req {
            VdfsRequest::List {} => Ok(VdfsResponse::List(vec![VdfsItem::new(VdfsNode::dir(
                "former-source",
                "已离开来源",
                VdfsAccess::LIST_TRAVERSE,
            ))])),
            _ => Err(VdfsError::not_found("容器未实现该操作")),
        }
    }
}

struct FormerSourceRouter {
    deleted: std::sync::Mutex<Vec<String>>,
}

#[async_trait]
impl Plugin for FormerSourceRouter {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("container", "删除通知测试")
    }

    fn get_vfs_provider(self: Arc<Self>) -> Option<Arc<dyn VdfsProvider>> {
        Some(Arc::new(FormerSourceRoot))
    }

    async fn route(
        self: Arc<Self>,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let path = ctx.get(PATH).unwrap_or_default();
        if path == format!("former-source/{CHAT_ROOM_DELETED}") {
            self.deleted.lock().unwrap().push(path);
        }
        Ok(PluginPayload::new(&json!({ "ok": true })))
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Ok(PluginPayload::new(&Vec::<Value>::new()))
    }
}

struct BlockingNotifyRouter {
    started: AtomicUsize,
    release: Notify,
}

#[async_trait]
impl Plugin for BlockingNotifyRouter {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("blocking-notify", "阻塞通知测试")
    }

    async fn route(
        self: Arc<Self>,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        assert_eq!(ctx.get(PATH).as_deref(), Some("me-source/notify"));
        self.started.fetch_add(1, Ordering::SeqCst);
        self.release.notified().await;
        Ok(PluginPayload::new(&json!({ "ok": true })))
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Ok(PluginPayload::new(&Vec::<Value>::new()))
    }
}

#[tokio::test]
async fn send_does_not_wait_for_source_notifications() {
    let dir = TestDir::new();
    let router = Arc::new(BlockingNotifyRouter {
        started: AtomicUsize::new(0),
        release: Notify::new(),
    });
    let plugin = ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    );
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant("me", true, true))],
    )
    .await;

    tokio::time::timeout(
        std::time::Duration::from_millis(200),
        action(&plugin, "room", "send", json!({ "text": "hello" })),
    )
    .await
    .expect("发送不应等待来源通知");
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while router.started.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("通知应已异步开始");
    router.release.notify_one();
}

#[tokio::test]
async fn extension_write_reports_creation_and_overwrite() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant("me", true, true))],
    )
    .await;
    let path = "room/participant_data/6d65/state.json";

    for (content, created) in [("第一次", true), ("第二次", false)] {
        let response = plugin
            .dispatch(
                &VdfsContext::empty(),
                path,
                VdfsRequest::Write {
                    content: VdfsContent::text(content),
                },
            )
            .await
            .unwrap()
            .into_write()
            .unwrap();
        assert_eq!(response.created, created);
        let stored = plugin
            .dispatch(&VdfsContext::empty(), path, VdfsRequest::Read)
            .await
            .unwrap()
            .into_read()
            .unwrap();
        assert_eq!(stored.text.as_deref(), Some(content));
    }
}

#[tokio::test]
async fn deleting_room_notifies_sources_that_are_no_longer_members() {
    let dir = TestDir::new();
    let router = Arc::new(FormerSourceRouter {
        deleted: std::sync::Mutex::new(Vec::new()),
    });
    let plugin = ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    );
    seed_room(
        &plugin,
        "room",
        vec![
            Member::from(participant("me", true, true)),
            Member::from(participant("former", false, false)),
        ],
    )
    .await;
    let mut file = plugin.store.load_room("room").await.unwrap();
    file.members
        .retain(|member| member.principal.id != "former");
    plugin.store.save_room(&file).await.unwrap();

    plugin
        .dispatch(&vctx(), "room", VdfsRequest::Delete { recursive: true })
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while router.deleted.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("已离开的来源仍应收到删房通知");
    assert_eq!(
        router.deleted.lock().unwrap().as_slice(),
        &[format!("former-source/{CHAT_ROOM_DELETED}")]
    );
}

#[tokio::test]
async fn create_room_selects_auto_join_and_requested_members() {
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![
            participant("optional", false, false),
            participant("me", true, true),
            participant("auto", true, false),
        ],
    });
    let plugin = ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    );

    let result = action(
        &plugin,
        "",
        "create",
        json!({ "title": "  项目讨论  ", "members": ["optional"] }),
    )
    .await;
    let id = result["id"].as_str().unwrap();
    assert!(result["created"].as_bool().unwrap());
    let file = plugin.store.load_room(id).await.unwrap();
    assert_eq!(file.room.title, "项目讨论");
    assert_eq!(file.room.created_by, "me");
    assert_eq!(file.room.last_seq, 0);
    assert_eq!(file.room.message_count, 0);
    assert_eq!(file.room.last_message, None);
    assert_eq!(
        file.members
            .iter()
            .map(|member| member.principal.id.as_str())
            .collect::<Vec<_>>(),
        vec!["me", "auto", "optional"]
    );
    assert!(file.members[0].required && !file.members[0].removable);
    assert!(!file.members[1].required && file.members[1].removable);

    let listed = plugin
        .dispatch(&VdfsContext::empty(), "", VdfsRequest::List {})
        .await
        .unwrap()
        .into_list()
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].node.name, id);

    let written = plugin
        .dispatch(
            &vctx(),
            "written-room",
            VdfsRequest::Write {
                content: VdfsContent::text(
                    json!({ "title": "写入创建", "members": [] }).to_string(),
                ),
            },
        )
        .await
        .unwrap()
        .into_write()
        .unwrap();
    assert!(written.created);
    assert_eq!(
        plugin
            .store
            .load_room("written-room")
            .await
            .unwrap()
            .room
            .title,
        "写入创建"
    );

    let error = plugin
        .create_room(
            &vctx(),
            id.to_string(),
            CreateRoomRequest {
                title: "重复".into(),
                members: vec![],
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(error, VdfsError::Invalid(_)));
}

#[tokio::test]
async fn messages_use_monotonic_seq_even_when_room_metadata_regresses() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(
        &plugin,
        "room",
        vec![
            Member::from(participant("me", true, true)),
            Member::from(participant("guest", false, false)),
        ],
    )
    .await;

    let first = action(
        &plugin,
        "room",
        "send",
        json!({ "text": "  第一条  ", "principal_id": "guest" }),
    )
    .await;
    assert_eq!(first["seq"], 1);
    assert_eq!(first["id"], "00000000000000000001");
    let mut file = plugin.store.load_room("room").await.unwrap();
    // 元数据回退不能导致消息文件序号重复。
    file.room.last_seq = 0;
    file.room.message_count = 0;
    plugin.store.save_room(&file).await.unwrap();
    let second = action(&plugin, "room", "send", json!({ "text": "第二条" })).await;
    assert_eq!(second["seq"], 2);
    let third = action(&plugin, "room", "send", json!({ "text": "第三条" })).await;
    assert_eq!(third["seq"], 3);

    let snapshot = plugin.store.snapshot("room").await.unwrap();
    assert_eq!(snapshot.room.last_seq, 3);
    // 计数器从回退后的元数据继续递增，不根据消息文件重算。
    assert_eq!(snapshot.room.message_count, 2);
    assert_eq!(snapshot.room.last_message.as_deref(), Some("第三条"));
    assert_eq!(
        snapshot
            .messages
            .iter()
            .map(|message| message.seq)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(snapshot.messages[0].text, "第一条");
    assert_eq!(snapshot.messages[0].principal.id, "guest");
    assert_eq!(snapshot.messages[1].principal.id, "me");
}

#[tokio::test]
async fn progress_round_trips_and_rejects_non_members() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant("me", true, true))],
    )
    .await;

    action(
        &plugin,
        "room",
        "progress",
        json!({
            "principal_id": "me",
            "status": "working",
            "text": "正在整理",
            "detail_ref": "profile/me/profile.json"
        }),
    )
    .await;
    let snapshot = plugin.store.snapshot("room").await.unwrap();
    let progress = snapshot.members[0].progress.as_ref().unwrap();
    assert_eq!(progress.status, "working");
    assert_eq!(progress.text, "正在整理");
    assert_eq!(progress.detail_ref, "profile/me/profile.json");
    assert!(progress.updated_at > 0);

    action(
        &plugin,
        "room",
        "progress",
        json!({ "principal_id": "me", "status": "idle", "text": "完成" }),
    )
    .await;
    let updated = plugin
        .store
        .load_progress("room", "me")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated.status, "idle");
    assert_eq!(updated.text, "完成");
    assert!(updated.detail_ref.is_empty());

    let error = plugin
        .dispatch(
            &VdfsContext::empty(),
            "room",
            VdfsRequest::Action {
                action: "progress".to_string(),
                payload: Some(json!({ "principal_id": "outsider", "status": "idle" })),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(error, VdfsError::Forbidden(_)));
    assert!(plugin
        .store
        .load_progress("room", "outsider")
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn delete_room_removes_messages_progress_and_listing() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant("me", true, true))],
    )
    .await;
    action(&plugin, "room", "send", json!({ "text": "保留到删除前" })).await;
    action(
        &plugin,
        "room",
        "progress",
        json!({ "principal_id": "me", "status": "done" }),
    )
    .await;

    let error = plugin
        .dispatch(
            &VdfsContext::empty(),
            "room",
            VdfsRequest::Delete { recursive: false },
        )
        .await
        .unwrap_err();
    assert!(matches!(error, VdfsError::Invalid(_)));
    let error = plugin
        .dispatch(
            &VdfsContext::empty(),
            "room/messages",
            VdfsRequest::Delete { recursive: true },
        )
        .await
        .unwrap_err();
    assert!(matches!(error, VdfsError::Forbidden(_)));
    for path in [".", ".."] {
        let error = plugin
            .dispatch(
                &VdfsContext::empty(),
                path,
                VdfsRequest::Delete { recursive: true },
            )
            .await
            .unwrap_err();
        assert!(matches!(error, VdfsError::Forbidden(_)));
    }

    plugin
        .dispatch(
            &VdfsContext::empty(),
            "room",
            VdfsRequest::Delete { recursive: true },
        )
        .await
        .unwrap();
    assert!(!plugin.store.root().join("room").exists());
    assert!(plugin
        .dispatch(&VdfsContext::empty(), "", VdfsRequest::List {})
        .await
        .unwrap()
        .into_list()
        .unwrap()
        .is_empty());
    assert!(plugin
        .dispatch(&VdfsContext::empty(), "room/room.json", VdfsRequest::Read)
        .await
        .is_err());
    assert!(plugin
        .dispatch(
            &VdfsContext::empty(),
            "room/participant_data/6d65/progress.json",
            VdfsRequest::Write {
                content: VdfsContent::text("{}"),
            },
        )
        .await
        .is_err());
    assert!(plugin
        .dispatch(
            &VdfsContext::empty(),
            "room",
            VdfsRequest::Write {
                content: VdfsContent::text(json!({ "title": "重建", "members": [] }).to_string(),),
            },
        )
        .await
        .is_err());
    assert!(plugin
        .dispatch(
            &VdfsContext::empty(),
            "room/participant_data/6d65",
            VdfsRequest::Mkdir,
        )
        .await
        .is_err());
    assert!(!plugin.store.root().join("room").exists());
}

#[tokio::test]
async fn unsafe_paths_are_rejected_without_escaping_the_plugin_root() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    let outside = dir.0.join("outside.txt");
    std::fs::write(&outside, "keep").unwrap();
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant("me", true, true))],
    )
    .await;

    for id in ["", ".", "..", "../outside", "..\\outside", "a/b", "a\0b"] {
        assert!(!safe_segment(id));
        let error = plugin
            .create_room(
                &VdfsContext::empty(),
                id.to_string(),
                CreateRoomRequest {
                    title: "非法".into(),
                    members: vec![],
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(error, VdfsError::Invalid(_)),
            "标识 {id:?} 必须被拒绝"
        );
    }
    for (path, request) in [
        (
            "room/participant_data/../outside.txt",
            VdfsRequest::Write {
                content: VdfsContent::text("overwrite"),
            },
        ),
        (
            "room/participant_data/..\\outside.txt",
            VdfsRequest::Write {
                content: VdfsContent::text("overwrite"),
            },
        ),
        ("room/participant_data/../outside.txt", VdfsRequest::Read),
        ("room/participant_data/../outside.txt", VdfsRequest::Stat),
        ("room/participant_data/..", VdfsRequest::Mkdir),
        ("../outside.txt", VdfsRequest::Delete { recursive: true }),
    ] {
        let error = plugin
            .dispatch(&VdfsContext::empty(), path, request)
            .await
            .unwrap_err();
        assert!(
            matches!(error, VdfsError::Invalid(_) | VdfsError::Forbidden(_)),
            "路径 {path:?} 必须被拒绝，实际为 {error:?}"
        );
    }
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "keep");
}

#[cfg(windows)]
#[tokio::test]
async fn windows_atomic_json_write_replaces_existing_room() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(&plugin, "room", Vec::new()).await;
    for title in ["第一次覆盖", "第二次覆盖"] {
        let mut file = plugin.store.load_room("room").await.unwrap();
        file.room.title = title.to_string();
        plugin.store.save_room(&file).await.unwrap();
        assert_eq!(
            plugin.store.load_room("room").await.unwrap().room.title,
            title
        );
    }
    let leftovers = std::fs::read_dir(plugin.store.root().join("room"))
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name();
            name.to_string_lossy().contains(".tmp-").then_some(name)
        })
        .collect::<Vec<_>>();
    assert!(
        leftovers.is_empty(),
        "原子替换后不应残留临时文件：{leftovers:?}"
    );
}

#[tokio::test]
async fn extension_streams_and_messages_use_generic_vdfs_projection() {
    let dir = TestDir::new();
    let root = dir.0.join("extensions");
    tokio::fs::create_dir_all(root.join("work.stream"))
        .await
        .unwrap();
    let message = json!({
        "id": "m1",
        "principal": { "id": "agent/main", "title": "助手" },
        "type": "body",
        "status": "completed",
        "meta": { "tool_call_id": "call-1" },
        "content": "工具执行完毕"
    });
    write_file(
        &root,
        &["work.stream", "00000001.message"],
        &VdfsContent::text(message.to_string()),
    )
    .await
    .unwrap();

    let items = list_files(&root, &["work.stream"]).await.unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].ext.as_deref(), Some("message"));
    assert_eq!(items[0].attributes["principal"]["id"], "agent/main");
    assert_eq!(items[0].attributes["tool_call_id"], "call-1");
    let stream = stat_file(&root, &["work.stream"]).await.unwrap();
    assert_eq!(stream.ext.as_deref(), Some("stream"));
    assert!(
        !stream.access.list,
        "工作流必须以文件形态进入右栏，而不是被当作目录钻入"
    );
    let parent = list_files(&root, &[]).await.unwrap();
    assert_eq!(
        parent
            .iter()
            .find(|node| node.name == "work.stream")
            .map(|node| (node.kind.as_str(), node.access.list)),
        Some(("file", false))
    );
    let content = read_file(&root, &["work.stream", "00000001.message"])
        .await
        .unwrap();
    assert_eq!(content.text.as_deref(), Some("工具执行完毕"));
}
