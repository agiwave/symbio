//! `plugin.rs` 与 `store.rs` 的单元测试：房间生命周期、消息序号与路径边界。

use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use symbio_plugin_api::{payload_as, IntoPayload, PluginSimpleRequest};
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

fn plugin_in(dir: &TestDir) -> Arc<ChatPlugin> {
    Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        None,
    ))
}

const PERSON_LOCAL: &str = symbio_platform::vap_addr!("person/local");
const AGENT_GUEST: &str = symbio_platform::vap_addr!("agent/guest");
const AGENT_AUTO: &str = symbio_platform::vap_addr!("agent/auto");
const AGENT_OPTIONAL: &str = symbio_platform::vap_addr!("agent/optional");
const AGENT_PEER: &str = symbio_platform::vap_addr!("agent/peer");
const AGENT_OUTSIDER: &str = symbio_platform::vap_addr!("agent/outsider");

/// 测试用参与方描述 → 来源插件集合里的节点（形状 owner 在契约层）。
fn participant_node(p: &ParticipantDescriptor) -> VdfsItem {
    VdfsItem::new(
        symbio_plugin_api::participant::Participant {
            name: p
                .principal
                .principal_adr
                .rsplit('/')
                .next()
                .unwrap_or("member")
                .to_string(),
            principal_adr: p.principal.principal_adr.clone(),
            title: p.principal.title.clone().unwrap_or_default(),
            description: p.description.clone(),
            avatar_ref: p.principal.avatar_ref.clone(),
            detail_ref: p.detail_ref.clone(),
            source_plugin: p.source_plugin.clone(),
            membership: symbio_plugin_api::participant::Membership {
                auto_join: p.membership.auto_join,
                required: p.membership.required,
                removable: p.membership.removable,
            },
        }
        .node(),
    )
}

fn participant(adr: &str, auto_join: bool, required: bool) -> ParticipantDescriptor {
    ParticipantDescriptor {
        principal: PrincipalRef {
            principal_adr: adr.to_string(),
            title: Some(adr.to_string()),
            avatar_ref: None,
        },
        source_plugin: format!("{}-source", adr.rsplit('/').next().unwrap_or(adr)),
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
            PERSON_LOCAL.to_string(),
            members,
        )
        .await
        .unwrap();
}

fn vctx() -> Arc<dyn PluginInvokeRequest> {
    Arc::new(PluginSimpleRequest::new(None, None))
}

/// 以「地址 + Action」发起一次 vdfs 子调用（与生产侧 `action_call` 助手同通道）。
async fn vdfs(
    plugin: &Arc<ChatPlugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    path: &str,
    payload: impl IntoPayload,
) -> PluginInvokeResponse<PluginPayload> {
    let plugin: Arc<dyn Plugin> = plugin.clone();
    action_call(&plugin, path, payload, ctx).await
}

/// 读回包的三个取面助手：读只有一个动作，回包是一个信封（`node` + 可选
/// `children` / `body`）。测试关心的是「哪一面」，不是信封形状，故在本地收口。
fn items_of(payload: PluginPayload) -> VdfsResult<Vec<VdfsItem>> {
    symbio_plugin_api::vdfs_list_items(payload)
}

fn node_of(payload: PluginPayload) -> VdfsResult<VdfsNode> {
    symbio_plugin_api::vdfs_node_of(payload)
}

fn body_of(payload: PluginPayload) -> VdfsResult<VdfsContent> {
    symbio_plugin_api::vdfs_body_of(payload)
}

async fn action(plugin: &Arc<ChatPlugin>, path: &str, action: &str, payload: Value) -> Value {
    let result = match action {
        "create" | "update" => vdfs(
            plugin,
            &vctx(),
            path,
            vdfs_write::Request {
                content: VdfsContent::text(payload.to_string()),
            },
        )
        .await
        .unwrap(),
        actions::MESSAGE_POST | "send" => vdfs(
            plugin,
            &vctx(),
            path,
            serde_json::from_value::<actions::PostRequest>(payload).unwrap(),
        )
        .await
        .unwrap(),
        // 加入 = 向成员集合写入主体地址；退出 = 删除成员地址（都是标准 VDFS 动作）。
        "join" => vdfs(
            plugin,
            &vctx(),
            &format!("{path}/members"),
            vdfs_write::Request {
                content: VdfsContent::text(payload.to_string()),
            },
        )
        .await
        .unwrap(),
        "leave" => {
            let principal_adr = payload["principal_adr"].as_str().unwrap();
            vdfs(
                plugin,
                &vctx(),
                &format!("{path}/members/{}", member_key(principal_adr)),
                vdfs_delete::ACTION_KEY,
            )
            .await
            .unwrap()
        }
        other => panic!("未知测试动作：{other}"),
    };
    payload_as::<Value>(result).unwrap_or(Value::Null)
}

async fn send_error(plugin: &Arc<ChatPlugin>, path: &str, payload: Value) -> String {
    vdfs(
        plugin,
        &vctx(),
        path,
        serde_json::from_value::<actions::PostRequest>(payload).unwrap(),
    )
    .await
    .expect_err("发送应被拒绝")
    .to_string()
}

struct FakeRouter {
    participants: Vec<ParticipantDescriptor>,
}

#[async_trait]
impl Plugin for FakeRouter {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("container", "测试容器")
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // 参与方是来源插件的只读子集合：一次标准 `vdfs.read`（子项面）。
        if ctx.payload_key().as_deref() == Some(vdfs_read::ACTION_KEY) {
            let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
            if let Some(source) = path.strip_suffix("/participants") {
                let source = source.trim_start_matches(symbio_plugin_api::VAP_SCHEME);
                return match source {
                    "broken" => Err(PluginError::InternalError("发现故障".into())),
                    // 没这个子集合：NotFound / NotImplemented 都是「没有候选」，静默跳过
                    "silent" => Err(PluginError::NotImplemented),
                    _ => {
                        let items = self
                            .participants
                            .iter()
                            .map(participant_node)
                            .collect::<Vec<_>>();
                        let node = VdfsNode::dir(source, source, VdfsAccess::LIST_TRAVERSE);
                        let out = vdfs_read::Response::at(path.clone(), node)
                            .with_children(&req, || async { Ok::<_, VdfsError>(items) })
                            .await?;
                        respond(&out)
                    }
                };
            }
            // 容器根的读（`source_names` 经 `action_call` 发起）：回答资源清单
            let roots = vec![
                VdfsItem::new(VdfsNode::dir(
                    "broken",
                    "故障来源",
                    VdfsAccess::LIST_TRAVERSE,
                )),
                VdfsItem::new(VdfsNode::dir(
                    "silent",
                    "未实现来源",
                    VdfsAccess::LIST_TRAVERSE,
                )),
                VdfsItem::new(VdfsNode::dir("profile", "我的", VdfsAccess::LIST_TRAVERSE)),
            ];
            let node = VdfsNode::dir("", "测试容器", VdfsAccess::LIST_TRAVERSE);
            let out = vdfs_read::Response::at(path, node)
                .with_children(&req, || async { Ok::<_, VdfsError>(roots) })
                .await?;
            return respond(&out);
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
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // 通知是动作调用：地址是来源插件，动词在动作标识上。
        assert_eq!(path, "local-source");
        assert_eq!(
            ctx.payload_key().as_deref(),
            Some(symbio_plugin_api::chat_notify::ACTION_KEY)
        );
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
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;

    // 预算不是判据：通知路由在 `release` 之前**永远阻塞**，所以「发送等不等它」只有
    // 超时这一种读法，等了的后果是无界挂起而不是慢一点。给足预算是为了让这条判据
    // 在 debug 构建与并行门禁的负载下不靠墙钟抖动判红——200ms 时它就红过一次，
    // 而那时的发送路径与昨天逐字相同。
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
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
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;
    let member_key = member_key(PERSON_LOCAL);
    let path = format!("room/participant_data/{member_key}/state.json");

    for (content, created) in [("第一次", true), ("第二次", false)] {
        let response = payload_as::<vdfs_write::Response>(
            vdfs(
                &plugin,
                &vctx(),
                &path,
                vdfs_write::Request {
                    content: VdfsContent::text(content),
                },
            )
            .await
            .unwrap(),
        )
        .unwrap();
        assert_eq!(response.created, created);
        let stored = body_of(
            vdfs(&plugin, &vctx(), &path, vdfs_read::ACTION_KEY)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(stored.text.as_deref(), Some(content));
    }
}

#[tokio::test]
async fn direct_create_accepts_an_empty_payload_and_generates_a_title() {
    // 前端「新建」直接落成时提交的就是 `{}`（群聊没有必须先填的字段）。
    // `title` 若仍是必填，serde 会在这里先拒绝，按钮看起来像没反应。
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![participant(PERSON_LOCAL, true, true)],
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));

    let result = action(&plugin, "", "create", json!({})).await;
    let room_adr = result["adr"].as_str().unwrap();
    let id = room_adr.rsplit('/').next().unwrap();
    let file = plugin.store.load_room(id).await.unwrap();
    assert_eq!(file.room.title, "群聊 1");
}

#[tokio::test]
async fn auto_title_uses_max_existing_number_not_room_count() {
    // 撞名实测：删掉中间的房间、或把「群聊 2」改名后，房间数与最大序号脱钩。
    // 旧实现按 `len()+1` 命名，列表里就会出现两个「群聊 3」。
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![participant(PERSON_LOCAL, true, true)],
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));

    seed_room(
        &plugin,
        "r1",
        vec![participant(PERSON_LOCAL, true, true).into()],
    )
    .await;
    let mut renamed = plugin.store.load_room("r1").await.unwrap();
    renamed.room.title = "群聊 3".to_string();
    plugin.store.save_room(&renamed).await.unwrap();
    seed_room(
        &plugin,
        "r2",
        vec![participant(PERSON_LOCAL, true, true).into()],
    )
    .await;

    let result = action(&plugin, "", "create", json!({})).await;
    let room_adr = result["adr"].as_str().unwrap();
    let id = room_adr.rsplit('/').next().unwrap();
    let file = plugin.store.load_room(id).await.unwrap();
    assert_eq!(file.room.title, "群聊 4");

    let titles: Vec<String> = plugin
        .store
        .list_rooms()
        .await
        .unwrap()
        .into_iter()
        .map(|f| f.room.title)
        .collect();
    assert_eq!(titles.iter().filter(|t| *t == "群聊 4").count(), 1);
}

#[tokio::test]
async fn auto_title_ignores_user_named_rooms() {
    // 用户自己起的名不占自动序号：「ccc」不该让下一个自动标题变成「群聊 2」。
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![participant(PERSON_LOCAL, true, true)],
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    seed_room(
        &plugin,
        "r1",
        vec![participant(PERSON_LOCAL, true, true).into()],
    )
    .await;

    let result = action(&plugin, "", "create", json!({})).await;
    let room_adr = result["adr"].as_str().unwrap();
    let id = room_adr.rsplit('/').next().unwrap();
    let file = plugin.store.load_room(id).await.unwrap();
    assert_eq!(file.room.title, "群聊 1");
}

#[tokio::test]
async fn list_rooms_skips_unreadable_room_files() {
    // 一个残留 / 损坏的 room.json 不得让整个群聊清单失败：其它房间仍要列得出来。
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(
        &plugin,
        "ok",
        vec![participant(PERSON_LOCAL, true, true).into()],
    )
    .await;
    let broken = dir.0.join(PLUGIN_ID).join("broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("room.json"), r#"{"room":{"id":"broken"}}"#).unwrap();

    let rooms = plugin.store.list_rooms().await.unwrap();
    assert_eq!(rooms.len(), 1);
    assert_eq!(rooms[0].storage_key, "ok");
}

#[tokio::test]
async fn send_validates_reply_target_and_mentions_against_the_room() {
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![
            participant(PERSON_LOCAL, true, true),
            participant(AGENT_AUTO, true, false),
        ],
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    let created = action(&plugin, "", "create", json!({})).await;
    let room_adr = created["adr"].as_str().unwrap();
    let id = room_adr.rsplit('/').next().unwrap();

    let error = send_error(&plugin, id, json!({ "text": "hi", "quote": "missing" })).await;
    assert!(error.contains("目标消息不存在"), "{error}");

    let error = send_error(
        &plugin,
        id,
        json!({ "text": "hi", "mentions": [AGENT_OUTSIDER] }),
    )
    .await;
    assert!(error.contains("非房间成员"), "{error}");

    // 空点名不能当「没有点名」静默吃掉：那正好是一次没接上手的交接。
    let error = send_error(&plugin, id, json!({ "text": "hi", "mentions": ["  "] })).await;
    assert!(error.contains("空的主体地址"), "{error}");

    let first = action(&plugin, id, "send", json!({ "text": "第一条" })).await;
    let first_id = first["id"].as_str().unwrap().to_string();
    let sent = action(
        &plugin,
        id,
        "send",
        json!({
            "text": "回复你",
            "author_adr": AGENT_AUTO,
            "quote": first_id,
            "mentions": [PERSON_LOCAL]
        }),
    )
    .await;
    let message = plugin
        .store
        .list_messages(id)
        .await
        .unwrap()
        .into_iter()
        .find(|message| message.id == sent["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(message.quote.as_deref(), Some(first_id.as_str()));
    assert_eq!(message.mentions, vec![PERSON_LOCAL.to_string()]);
}

#[tokio::test]
async fn send_rejects_recent_duplicates_from_the_same_member() {
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![
            participant(PERSON_LOCAL, true, true),
            participant(AGENT_AUTO, true, false),
        ],
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    let created = action(&plugin, "", "create", json!({})).await;
    let room_adr = created["adr"].as_str().unwrap();
    let id = room_adr.rsplit('/').next().unwrap();

    let first = action(&plugin, id, "send", json!({ "text": "同一句" })).await;
    assert_eq!(first["seq"], 1);

    // 紧邻的完全重复（模型重复调用 / 通道重试 / 界面双击）：显式拒绝，不落第二条。
    let error = send_error(&plugin, id, json!({ "text": "同一句" })).await;
    assert!(error.contains("重复"), "{error}");
    assert_eq!(plugin.store.list_messages(id).await.unwrap().len(), 1);

    // 换成另一个成员说同一句不是重复：判据是「同发送者」。
    let other = action(
        &plugin,
        id,
        "send",
        json!({ "text": "同一句", "author_adr": AGENT_AUTO }),
    )
    .await;
    assert_eq!(other["seq"], 2);

    // 中间夹了别人的消息也算复读：真实模型上见过隔着几条把同一段派活又发一遍。
    let error = send_error(&plugin, id, json!({ "text": "同一句" })).await;
    assert!(error.contains("重复"), "{error}");
    assert_eq!(plugin.store.list_messages(id).await.unwrap().len(), 2);

    // 换了内容的发言正常放行。
    let next = action(&plugin, id, "send", json!({ "text": "换一句" })).await;
    assert_eq!(next["seq"], 3);

    // 连续两张图不是重复：图片字节不在载荷里，无从确认「同一张图」；
    // 纯图消息正文同为空串，旧判据会把第二张误判成第一条的复读。
    let img1 = action(
        &plugin,
        id,
        "send",
        json!({
            "text": "",
            "images": [{ "mime": "image/png", "b64": PNG_B64, "name": "甲.png" }],
        }),
    )
    .await;
    assert_eq!(img1["seq"], 4);
    let img2 = action(
        &plugin,
        id,
        "send",
        json!({
            "text": "",
            "images": [{ "mime": "image/png", "b64": PNG_B64, "name": "乙.png" }],
        }),
    )
    .await;
    assert_eq!(img2["seq"], 5);

    // 同文但一边带图一边不带：内容不同，不算重复。
    let cap = action(
        &plugin,
        id,
        "send",
        json!({
            "text": "看图",
            "images": [{ "mime": "image/png", "b64": PNG_B64, "name": "丙.png" }],
        }),
    )
    .await;
    assert_eq!(cap["seq"], 6);
    let plain = action(&plugin, id, "send", json!({ "text": "看图" })).await;
    assert_eq!(plain["seq"], 7);
}

#[tokio::test]
async fn send_strips_a_members_mention_of_itself() {
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![
            participant(PERSON_LOCAL, true, true),
            participant(AGENT_AUTO, true, false),
        ],
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    let created = action(&plugin, "", "create", json!({})).await;
    let room_adr = created["adr"].as_str().unwrap();
    let id = room_adr.rsplit('/').next().unwrap();

    // 自己点名自己没有意义，还会把它伪装成一次派活（真实模型上见过接手者这么干）。
    let sent = action(
        &plugin,
        id,
        "send",
        json!({ "text": "结果如下", "author_adr": AGENT_AUTO, "mentions": [AGENT_AUTO] }),
    )
    .await;
    let message = plugin
        .store
        .list_messages(id)
        .await
        .unwrap()
        .into_iter()
        .find(|message| message.id == sent["id"].as_str().unwrap())
        .unwrap();
    assert!(message.mentions.is_empty(), "{:?}", message.mentions);
    // 点别人不受影响。
    let sent = action(
        &plugin,
        id,
        "send",
        json!({
            "text": "请看结果",
            "author_adr": AGENT_AUTO,
            "mentions": [AGENT_AUTO, PERSON_LOCAL]
        }),
    )
    .await;
    let message = plugin
        .store
        .list_messages(id)
        .await
        .unwrap()
        .into_iter()
        .find(|message| message.id == sent["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(message.mentions, vec![PERSON_LOCAL.to_string()]);
}

#[tokio::test]
async fn join_starts_at_the_current_seq_and_rejoin_rebuilds_the_boundary() {
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![
            participant(PERSON_LOCAL, true, true),
            participant(AGENT_GUEST, false, false),
        ],
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    let created = action(&plugin, "", "create", json!({})).await;
    let room_adr = created["adr"].as_str().unwrap();
    let id = room_adr.rsplit('/').next().unwrap();
    action(&plugin, id, "send", json!({ "text": "旧消息一" })).await;
    action(&plugin, id, "send", json!({ "text": "旧消息二" })).await;

    action(&plugin, id, "join", json!({ "principal_adr": AGENT_GUEST })).await;
    assert_eq!(
        plugin.store.read_progress(id, AGENT_GUEST).await.unwrap(),
        2
    );

    // 已处理到更后面时重复邀请不能把处理进度拉回房间末条之前。
    plugin
        .store
        .write_progress(id, AGENT_GUEST, 3)
        .await
        .unwrap();
    action(&plugin, id, "join", json!({ "principal_adr": AGENT_GUEST })).await;
    assert_eq!(
        plugin.store.read_progress(id, AGENT_GUEST).await.unwrap(),
        3
    );

    action(
        &plugin,
        id,
        "leave",
        json!({ "principal_adr": AGENT_GUEST }),
    )
    .await;
    action(&plugin, id, "send", json!({ "text": "离开期间的新消息一" })).await;
    action(&plugin, id, "send", json!({ "text": "离开期间的新消息二" })).await;
    action(&plugin, id, "join", json!({ "principal_adr": AGENT_GUEST })).await;
    assert_eq!(
        plugin.store.read_progress(id, AGENT_GUEST).await.unwrap(),
        4
    );
}

#[tokio::test]
async fn members_are_resources_added_by_collection_write_and_removed_by_address() {
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![
            participant(PERSON_LOCAL, true, true),
            participant(AGENT_GUEST, false, false),
        ],
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;

    // 加入 = 向成员集合写入主体地址；回执给出成员资源地址（调用方不自己拼）。
    let added = payload_as::<vdfs_write::Response>(
        vdfs(
            &plugin,
            &vctx(),
            "room/members",
            vdfs_write::Request {
                content: VdfsContent::text(json!({ "principal_adr": AGENT_GUEST }).to_string()),
            },
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let member_adr = added.adr.expect("加入应给出成员地址");
    assert!(added.created);
    let key = member_key(AGENT_GUEST);
    assert!(member_adr.ends_with(&format!("/members/{key}")));

    // 成员是资源：按地址读到的就是成员本身。
    let content = body_of(
        vdfs(
            &plugin,
            &vctx(),
            &format!("room/members/{key}"),
            vdfs_read::ACTION_KEY,
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let member: Value = serde_json::from_str(content.text.as_deref().unwrap()).unwrap();
    assert_eq!(member["principal"]["principal_adr"], AGENT_GUEST);
    assert_eq!(member["adr"], member_adr);
    // 资源读与快照是同一份投影：三个地址一起给，调用方不拼任何内部路径。
    assert!(member["work_ref"]
        .as_str()
        .unwrap()
        .ends_with("/work.stream"));
    assert!(member["state_ref"].as_str().unwrap().ends_with(&format!(
        "/{}/{}",
        key,
        crate::store::STATE_FILE
    )));
    // 当前处理进度也直接投影在成员上，调度方不用再读一次状态正文。
    assert_eq!(member["processed_seq"], 0);

    // 重复加入不重复落成员。
    let again = payload_as::<vdfs_write::Response>(
        vdfs(
            &plugin,
            &vctx(),
            "room/members",
            vdfs_write::Request {
                content: VdfsContent::text(json!({ "principal_adr": AGENT_GUEST }).to_string()),
            },
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert!(!again.created);

    // 退出 = 删除成员地址。
    vdfs(
        &plugin,
        &vctx(),
        &format!("room/members/{key}"),
        vdfs_delete::ACTION_KEY,
    )
    .await
    .unwrap();
    let file = plugin.store.load_room("room").await.unwrap();
    assert!(!file
        .members
        .iter()
        .any(|member| member.principal.principal_adr == AGENT_GUEST));

    // 不可移除的成员（房间创建者）删除被拒。
    let error = vdfs(
        &plugin,
        &vctx(),
        &format!("room/members/{}", member_key(PERSON_LOCAL)),
        vdfs_delete::ACTION_KEY,
    )
    .await
    .expect_err("固定成员不可移除")
    .to_string();
    assert!(error.contains("不可移除"), "{error}");
}

#[tokio::test]
async fn state_resource_is_readable_writable_and_only_moves_forward() {
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![participant(PERSON_LOCAL, true, true)],
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;
    let key = member_key(PERSON_LOCAL);
    let state_path = format!("room/participant_data/{key}/{}", crate::store::STATE_FILE);

    // 游标就是一份普通 JSON 资源：地址可读可写，缺文件即「还没读过」。
    vdfs(
        &plugin,
        &vctx(),
        &state_path,
        vdfs_write::Request {
            content: VdfsContent::text(json!({ "last_seq": 5 }).to_string()),
        },
    )
    .await
    .unwrap();
    let content = body_of(
        vdfs(&plugin, &vctx(), &state_path, vdfs_read::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap();
    let value: Value = serde_json::from_str(content.text.as_deref().unwrap()).unwrap();
    assert_eq!(value["last_seq"], 5);

    // 回退写入不生效：地址可写，但处理进度只能前进。
    vdfs(
        &plugin,
        &vctx(),
        &state_path,
        vdfs_write::Request {
            content: VdfsContent::text(json!({ "last_seq": 2 }).to_string()),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        plugin
            .store
            .read_progress("room", PERSON_LOCAL)
            .await
            .unwrap(),
        5
    );

    // 节点自述字段契约与当前进度，路径自解释而不是裸 JSON 文件。
    let node = node_of(
        vdfs(
            &plugin,
            &vctx(),
            &state_path,
            vdfs_read::Request::node_only(),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(node.attributes.get("last_seq"), Some(&json!(5)));
    let contract = node.schema_contract().expect("状态资源应声明写入契约");
    assert_eq!(
        contract["body"]["properties"]["last_seq"]["type"],
        "integer"
    );

    // 快照成员直接给出状态地址与当前进度，调用方不自己拼目录或再读正文。
    let snapshot = plugin.store.snapshot("room").await.unwrap();
    assert!(snapshot.members[0].state_ref.ends_with(&state_path));
    assert_eq!(snapshot.members[0].processed_seq, Some(5));

    // 非成员的键没有状态：地址属于成员，不是任意路径。
    let error = vdfs(
        &plugin,
        &vctx(),
        &format!(
            "room/participant_data/{}/{}",
            member_key(AGENT_GUEST),
            crate::store::STATE_FILE
        ),
        vdfs_write::Request {
            content: VdfsContent::text(json!({ "last_seq": 1 }).to_string()),
        },
    )
    .await
    .expect_err("非成员没有状态资源")
    .to_string();
    assert!(error.contains("成员不存在"), "{error}");
}

#[tokio::test]
async fn create_room_selects_auto_join_and_requested_members() {
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![
            participant(AGENT_OPTIONAL, false, false),
            participant(PERSON_LOCAL, true, true),
            participant(AGENT_AUTO, true, false),
        ],
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));

    let result = action(
        &plugin,
        "",
        "create",
        json!({ "title": "  项目讨论  ", "members": [AGENT_OPTIONAL] }),
    )
    .await;
    let room_adr = result["adr"].as_str().unwrap();
    let id = room_adr.rsplit('/').next().unwrap();
    assert!(result["created"].as_bool().unwrap());
    let file = plugin.store.load_room(id).await.unwrap();
    assert_eq!(file.room.title, "项目讨论");
    assert_eq!(file.room.created_by_principal_adr, PERSON_LOCAL);
    assert_eq!(file.room.last_seq, 0);
    assert_eq!(file.room.message_count, 0);
    assert_eq!(file.room.last_message, None);
    assert_eq!(
        file.members
            .iter()
            .map(|member| member.principal.principal_adr.as_str())
            .collect::<Vec<_>>(),
        vec![PERSON_LOCAL, AGENT_AUTO, AGENT_OPTIONAL]
    );
    assert!(file.members[0].required && !file.members[0].removable);
    assert!(!file.members[1].required && file.members[1].removable);

    let listed = items_of(
        vdfs(&plugin, &vctx(), "", vdfs_read::Request::children_only())
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].node.name, id);

    let written = payload_as::<vdfs_write::Response>(
        vdfs(
            &plugin,
            &vctx(),
            "",
            vdfs_write::Request {
                content: VdfsContent::text(
                    json!({ "title": "写入创建", "members": [] }).to_string(),
                ),
            },
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert!(written.created);
    let written_key = written.name.as_deref().unwrap();
    assert_eq!(
        plugin
            .store
            .load_room(written_key)
            .await
            .unwrap()
            .room
            .title,
        "写入创建"
    );

    let second = plugin
        .create_room(
            &vctx(),
            actions::CreateRequest {
                title: "项目讨论".into(),
                members: Some(vec![]),
            },
        )
        .await
        .unwrap();
    assert_ne!(second.storage_key, id);
}

#[tokio::test]
async fn messages_use_monotonic_seq_even_when_room_metadata_regresses() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(
        &plugin,
        "room",
        vec![
            Member::from(participant(PERSON_LOCAL, true, true)),
            Member::from(participant(AGENT_GUEST, false, false)),
        ],
    )
    .await;

    let first = action(
        &plugin,
        "room",
        "send",
        json!({ "text": "  第一条  ", "author_adr": AGENT_GUEST }),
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
    assert_eq!(
        snapshot.room.room_adr,
        symbio_platform::vap_addr!("chat/room")
    );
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
    assert_eq!(snapshot.messages[0].principal.principal_adr, AGENT_GUEST);
    assert_eq!(snapshot.messages[1].principal.principal_adr, PERSON_LOCAL);
}

#[tokio::test]
async fn member_progress_only_moves_forward() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant(AGENT_AUTO, true, false))],
    )
    .await;

    plugin
        .store
        .write_progress("room", AGENT_AUTO, 7)
        .await
        .unwrap();
    plugin
        .store
        .write_progress("room", AGENT_AUTO, 4)
        .await
        .unwrap();

    assert_eq!(
        plugin
            .store
            .read_progress("room", AGENT_AUTO)
            .await
            .unwrap(),
        7
    );
}

/// 未落盘的进度资源是**懒创建**常态，不是故障：读它得到一句业务语义
/// 「… 尚未创建」，而不是把底层 OS 原文（os error 3）漏给读者。
#[tokio::test]
async fn missing_state_resource_says_not_created_not_os_error() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;

    let state_path = format!(
        "room/participant_data/{}/{}",
        member_key(PERSON_LOCAL),
        crate::store::STATE_FILE
    );
    let error = vdfs(&plugin, &vctx(), &state_path, vdfs_read::ACTION_KEY)
        .await
        .unwrap_err();
    let PluginError::NotFound(text) = error else {
        panic!("未落盘应是 NotFound，实际：{error:?}");
    };
    assert!(
        text.contains("尚未创建"),
        "文案应说明尚未创建，实际：{text}"
    );
    assert!(
        !text.contains("os error") && !text.contains("找不到指定的路径"),
        "不得泄漏底层 OS 原文，实际：{text}"
    );
}

#[tokio::test]
async fn room_locks_are_scoped_per_room() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    let a = plugin.room_lock("room-a").await;
    let a_again = plugin.room_lock("room-a").await;
    let b = plugin.room_lock("room-b").await;
    assert!(Arc::ptr_eq(&a, &a_again), "同一房间必须复用同一把锁");
    assert!(!Arc::ptr_eq(&a, &b), "不同房间必须互不影响");

    let guard = a.lock().await;
    let second = tokio::time::timeout(std::time::Duration::from_millis(200), b.lock()).await;
    assert!(second.is_ok(), "一个房间持锁不应阻塞另一个房间");
    drop(guard);
}

#[tokio::test]
async fn delete_room_removes_messages_and_listing() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;
    action(&plugin, "room", "send", json!({ "text": "保留到删除前" })).await;

    // 守卫按路径判定：子树与根占位都不给删。
    let error = vdfs(&plugin, &vctx(), "room/messages", vdfs_delete::ACTION_KEY)
        .await
        .unwrap_err();
    assert!(matches!(error, PluginError::Forbidden(_)));
    for path in [".", ".."] {
        let error = vdfs(&plugin, &vctx(), path, vdfs_delete::ACTION_KEY)
            .await
            .unwrap_err();
        assert!(matches!(error, PluginError::Forbidden(_)));
    }

    // 标准动作通道注入的删除不带载荷：整房删除就是一次普通删除。
    vdfs(&plugin, &vctx(), "room", vdfs_delete::ACTION_KEY)
        .await
        .unwrap();
    assert!(!plugin.store.root().join("room").exists());
    assert!(items_of(
        vdfs(&plugin, &vctx(), "", vdfs_read::Request::children_only())
            .await
            .unwrap()
    )
    .unwrap()
    .is_empty());
    assert!(
        vdfs(&plugin, &vctx(), "room/room.json", vdfs_read::ACTION_KEY)
            .await
            .is_err()
    );
    assert!(vdfs(
        &plugin,
        &vctx(),
        &format!(
            "room/participant_data/{}/state.json",
            member_key(PERSON_LOCAL)
        ),
        vdfs_write::Request {
            content: VdfsContent::text("{}"),
        },
    )
    .await
    .is_err());
    assert!(vdfs(
        &plugin,
        &vctx(),
        "room",
        vdfs_write::Request {
            content: VdfsContent::text(json!({ "title": "重建", "members": [] }).to_string(),),
        },
    )
    .await
    .is_err());
    assert!(vdfs(
        &plugin,
        &vctx(),
        &format!("room/participant_data/{}", member_key(PERSON_LOCAL)),
        vdfs_write::Request {
            content: VdfsContent::dir()
        },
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
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;

    for id in ["", ".", "..", "../outside", "..\\outside", "a/b", "a\0b"] {
        assert!(!safe_segment(id));
    }
    let outside_title = "../outside";
    let generated = room_id_of(outside_title);
    assert!(!safe_segment(outside_title));
    assert!(safe_segment(&generated));
    assert!(generated.starts_with("outside-"));
    assert!(!dir.0.join("outside").exists());
    for path in [
        "room/participant_data/../outside.txt",
        "room/participant_data/..\\outside.txt",
    ] {
        let error = vdfs(
            &plugin,
            &vctx(),
            path,
            vdfs_write::Request {
                content: VdfsContent::text("overwrite"),
            },
        )
        .await
        .unwrap_err();
        assert!(
            matches!(
                error,
                PluginError::ValidationError(_) | PluginError::Forbidden(_)
            ),
            "路径 {path:?} 必须被拒绝，实际为 {error:?}"
        );
    }
    for path in ["room/participant_data/../outside.txt"] {
        let error = vdfs(&plugin, &vctx(), path, vdfs_read::ACTION_KEY)
            .await
            .unwrap_err();
        assert!(
            matches!(
                error,
                PluginError::ValidationError(_) | PluginError::Forbidden(_)
            ),
            "路径 {path:?} 必须被拒绝，实际为 {error:?}"
        );
    }
    for path in ["room/participant_data/../outside.txt"] {
        let error = vdfs(&plugin, &vctx(), path, vdfs_read::ACTION_KEY)
            .await
            .unwrap_err();
        assert!(
            matches!(
                error,
                PluginError::ValidationError(_) | PluginError::Forbidden(_)
            ),
            "路径 {path:?} 必须被拒绝，实际为 {error:?}"
        );
    }
    for path in ["room/participant_data/.."] {
        let error = vdfs(
            &plugin,
            &vctx(),
            path,
            vdfs_write::Request {
                content: VdfsContent::dir(),
            },
        )
        .await
        .unwrap_err();
        assert!(
            matches!(
                error,
                PluginError::ValidationError(_) | PluginError::Forbidden(_)
            ),
            "路径 {path:?} 必须被拒绝，实际为 {error:?}"
        );
    }
    for path in ["../outside.txt"] {
        let error = vdfs(&plugin, &vctx(), path, vdfs_delete::ACTION_KEY)
            .await
            .unwrap_err();
        assert!(
            matches!(
                error,
                PluginError::ValidationError(_) | PluginError::Forbidden(_)
            ),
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
        "title": "工具回执",
        "principal": { "kind": "agent", "principal_adr": symbio_plugin_api::PRINCIPAL_MAIN, "title": "助手" },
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
    // `title` 是展示名，`name` 必须保持真实文件名（路径段）：覆盖 name 会让列表里
    // 的名字再也寻址不回这条地址。
    assert_eq!(items[0].name, "00000001.message");
    assert_eq!(items[0].title, "工具回执");
    assert_eq!(
        items[0].attributes["principal"]["principal_adr"],
        symbio_plugin_api::PRINCIPAL_MAIN
    );
    assert_eq!(items[0].attributes["tool_call_id"], "call-1");
    let stream = stat_file(&root, &["work.stream"]).await.unwrap();
    assert_eq!(stream.ext.as_deref(), Some("stream"));
    assert_eq!(
        stream.kind, "file",
        "工作流必须以文件形态进入右栏（`ext` 分派）"
    );
    assert!(
        stream.access.list,
        "工作流的条目要能被列出：`AdrStreamDetail` 拿这条地址走 `list`，\
         访问位不声明就等于把子项面收走，右栏永远空着"
    );
    assert!(
        !stream.access.read,
        "工作流自身没有正文（盘上是一个目录），声明 `r` 会让不带 `parts` 的读去取正文并失败"
    );
    let parent = list_files(&root, &[]).await.unwrap();
    assert_eq!(
        parent
            .iter()
            .find(|node| node.name == "work.stream")
            .map(|node| (node.kind.as_str(), node.access.list)),
        Some(("file", true))
    );
    let content = read_file(&root, &["work.stream", "00000001.message"])
        .await
        .unwrap();
    assert_eq!(content.text.as_deref(), Some("工具执行完毕"));
}

#[tokio::test]
async fn listed_message_nodes_are_readable_and_carry_renderer_wire() {
    // 回归：房间树下的消息项在 `list` 里声明 READ，`read` 却没有对应分支——
    // 钻取点开必报「该路径不是可读文件」。身份 wire 同时由渲染器钉住：
    // `principal.kind` 决定角色小标（chat 的 PrincipalRef 没有 kind，要从地址
    // 回填），`status` 必须是消息状态词（缺省 `active` 不在词表里，机制词会
    // 被原样摆给用户看）。
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;
    action(&plugin, "room", "send", json!({ "text": "第一条" })).await;

    let listed = items_of(
        vdfs(
            &plugin,
            &vctx(),
            "room/messages",
            vdfs_read::Request::children_only(),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(listed.len(), 1);
    let node = &listed[0].node;
    assert!(node.access.read, "声明可读的节点必须真的读得到");
    assert_eq!(node.status, "completed");
    assert_eq!(node.attributes["principal"]["kind"], "person");
    assert_eq!(node.attributes["seq"], 1);

    let content = body_of(
        vdfs(
            &plugin,
            &vctx(),
            &format!("room/messages/{}", node.name),
            vdfs_read::ACTION_KEY,
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(content.text.as_deref(), Some("第一条"));

    // 不存在的消息报「不存在」，不是「不是可读文件」——错误文案要指对修法
    let err = vdfs(
        &plugin,
        &vctx(),
        "room/messages/00000000000000000099.json",
        vdfs_read::ACTION_KEY,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, PluginError::NotFound(_)));
}

#[tokio::test]
async fn root_stat_never_discovers_participants() {
    // 回归：根自述会在**容器合成根清单**时被取（`composite::dir_node_full` 对每个
    // 子 provider 发一次 `Stat(\"\")`），而「发现参与方」要先列父容器根——那会转回
    // 来再问一次本插件的根自述，形成无限递归（嵌套复合视图下表现为栈溢出）。
    // 这条用例把插件造成**没有路由**的形状：根 `Stat` 一旦去发现参与方就会
    // `Err(内部错误)`，而不是悄悄把合成路径拖进递归。
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    let node = node_of(
        vdfs(&plugin, &vctx(), "", vdfs_read::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap();
    let new_type = node.new_type.expect("根必须声明可新建类型");
    // **点「新建」直接落成**：群聊没有要先填的东西，标题由 provider 自动生成，
    // 之后随时能在头部重命名。摆一张只问名字的草稿页，只是把「起名」挡在使用之前。
    assert!(new_type.direct, "群聊新建应直接落成，不打开草稿页");
    assert!(new_type.schema.is_none(), "没有草稿页就没有草稿定义可下发");
}

#[tokio::test]
async fn creating_without_a_title_generates_one_and_new_rooms_are_plain_resources() {
    // 新建不问名字：空载荷 `create` 也要能建出来，标题由 provider 起，
    // 而且能认出来是第几个（用户随后在头部就地改名）。
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![participant(PERSON_LOCAL, true, true)],
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;

    action(&plugin, "", "create", json!({ "title": "" })).await;

    let rooms = items_of(
        vdfs(&plugin, &vctx(), "", vdfs_read::Request::children_only())
            .await
            .unwrap(),
    )
    .unwrap();
    let titles: Vec<&str> = rooms.iter().map(|item| item.node.title.as_str()).collect();
    assert_eq!(
        titles.len(),
        2,
        "空标题不该被拒，provider 自己起名：{titles:?}"
    );
    assert!(
        titles.iter().any(|t| t.starts_with("群聊 ")),
        "自动标题要能看出是自动起的：{titles:?}"
    );
}

#[tokio::test]
async fn the_room_is_a_workspace_resource_without_a_save_action() {
    // 房间不是表单：消息流 + 成员 + 输入面 → 工作区渲染器（`ext = room`），与智能体
    // 同构。反例：声明成表单，点开就只剩一张表——没有消息、也没有输入面。
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);

    let root = node_of(
        vdfs(&plugin, &vctx(), "", vdfs_read::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap();
    let new_type = root.new_type.expect("根必须声明可新建类型");
    // 「点一下即落成」是新建的**形态**判据：群聊没有要先填的东西，摆草稿页只是把
    // 起名挡在使用之前。`direct` 与 `schema` 各问各的——这里两样都要成立（不挂定义、
    // 直接落成），才叫「新建菜单上点一下就得到一间能聊的房间」。
    assert_eq!(new_type.ext, "chat-room");
    assert!(new_type.direct, "群聊应点即落成，不开草稿页");
    assert!(
        new_type.schema.is_none(),
        "群聊没有配置可问，新建类型不该挂定义"
    );
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;
    let node = node_of(
        vdfs(&plugin, &vctx(), "room", vdfs_read::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(node.ext.as_deref(), Some("room"), "房间是工作区资源");
    assert!(node.access.read && node.access.write, "房间条目应可读写");

    // 房间的定义只有动作、没有字段：界面由工作区渲染器铺，字段表单在这里没有位置。
    let existing = node.schema.expect("房间条目必须带定义（动作区来自它）");
    assert!(
        existing["sections"].as_array().is_none_or(|s| s
            .iter()
            .all(|sec| sec["fields"].as_array().is_none_or(|f| f.is_empty()))),
        "房间定义不该再声明字段：{existing}"
    );
    let actions = existing["actions"].as_array().unwrap();
    let open = actions
        .iter()
        .find(|a| a["id"] == "open-container")
        .expect("房间应能进入下一级（消息 / 成员 / 扩展数据）");
    assert_eq!(open["when"]["key"], "is_existing");
    // **没有「保存配置」**：这一页没有可保存的东西（标题由头部重命名改）。
    // 「保存」只属于字段表单——零字段的 `form` 会渲染出一个没有输入框的保存按钮。
    assert!(
        !actions.iter().any(|a| a["id"] == "save"),
        "房间详情不该有保存动作：{existing}"
    );

    // 房间没有运行态：列表上不画状态点（空串 = 该资源没有运行态）
    assert_eq!(node.status, "");
}

#[tokio::test]
async fn room_read_returns_the_whole_workspace_in_one_round_trip() {
    // 面板要一次铺出消息流 / 成员 / 可邀请候选：三个来源合成一份载荷，
    // 「房间读不到」才是一件事（一个加载态、一个重试）。
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![
            participant(PERSON_LOCAL, true, true),
            participant(AGENT_OPTIONAL, false, false),
        ],
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;
    action(
        &plugin,
        "room",
        "send",
        json!({ "text": "第一条", "author_adr": PERSON_LOCAL }),
    )
    .await;

    let content = body_of(
        vdfs(&plugin, &vctx(), "room", vdfs_read::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap();
    let value: Value = serde_json::from_str(content.text.as_deref().unwrap()).unwrap();
    assert_eq!(value["room"]["title"], "测试房间");
    assert_eq!(value["messages"][0]["text"], "第一条");
    assert_eq!(
        value["members"][0]["principal"]["principal_adr"],
        PERSON_LOCAL
    );
    let candidates: Vec<&str> = value["participants"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["principal"]["principal_adr"].as_str())
        .collect();
    assert_eq!(
        candidates,
        [AGENT_OPTIONAL],
        "候选只给**可加入的**：已是成员的 me 由后端排除，前端不再做差集"
    );
}

#[tokio::test]
async fn room_read_survives_a_broken_participant_source() {
    // 候选只是「邀请谁」的输入：某个来源故障时房间仍要打得开（候选空、错误进日志），
    // 否则一个外挂参与的插件会把整个房间变成「读不到」。
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: Vec::new(),
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    seed_room(&plugin, "room", Vec::new()).await;
    let content = body_of(
        vdfs(&plugin, &vctx(), "room", vdfs_read::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap();
    let value: Value = serde_json::from_str(content.text.as_deref().unwrap()).unwrap();
    assert_eq!(value["room"]["title"], "测试房间");
    assert!(value["participants"].as_array().is_some(), "降级为空候选");
}

/// 没有 `participants` 子集合的来源（NotImplemented）静默跳过：发现不因此整条
/// 失败，其它来源的参与方照常给出——「没这个集合」不是「收集故障」。
#[tokio::test]
async fn discovery_skips_sources_that_dont_implement_the_action() {
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![participant(PERSON_LOCAL, true, true)],
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    seed_room(&plugin, "room", Vec::new()).await;

    let content = body_of(
        vdfs(&plugin, &vctx(), "room", vdfs_read::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap();
    let value: Value = serde_json::from_str(content.text.as_deref().unwrap()).unwrap();
    let candidates: Vec<&str> = value["participants"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["principal"]["principal_adr"].as_str())
        .collect();
    assert_eq!(
        candidates,
        [PERSON_LOCAL],
        "silent（NotImplemented）与 broken（故障）被跳过，profile 的参与方照常"
    );
}

#[tokio::test]
async fn room_address_write_updates_title_and_members() {
    let dir = TestDir::new();
    let router = Arc::new(FakeRouter {
        participants: vec![
            participant(PERSON_LOCAL, true, true),
            participant(AGENT_OPTIONAL, false, false),
        ],
    });
    let plugin = Arc::new(ChatPlugin::new(
        PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        Some(Arc::downgrade(&router) as Weak<dyn Plugin>),
    ));
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;

    let written = payload_as::<vdfs_write::Response>(
        vdfs(
            &plugin,
            &vctx(),
            "room",
            vdfs_write::Request {
                content: VdfsContent::text(
                    json!({ "title": "改过的房间", "members": [PERSON_LOCAL, AGENT_OPTIONAL] })
                        .to_string(),
                ),
            },
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert!(!written.created);
    let file = plugin.store.load_room("room").await.unwrap();
    assert_eq!(file.room.title, "改过的房间");
    assert_eq!(
        file.members
            .iter()
            .map(|m| m.principal.principal_adr.as_str())
            .collect::<Vec<_>>(),
        [PERSON_LOCAL, AGENT_OPTIONAL]
    );
    assert_eq!(
        plugin
            .store
            .read_progress("room", AGENT_OPTIONAL)
            .await
            .unwrap(),
        0
    );

    // 与成员集合写入相同：写面新增成员从当前末条开始，不回放加入前的广播；
    // 重复保存成员关系不能把已推进的处理进度拉回末条。
    action(&plugin, "room", "send", json!({ "text": "加入后的消息" })).await;
    plugin
        .store
        .write_progress("room", AGENT_OPTIONAL, 2)
        .await
        .unwrap();
    // 故意高于当前末条，验证重复保存不会把它改回 1。
    vdfs(
        &plugin,
        &vctx(),
        "room",
        vdfs_write::Request {
            content: VdfsContent::text(
                json!({ "title": "改过的房间", "members": [PERSON_LOCAL, AGENT_OPTIONAL] })
                    .to_string(),
            ),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        plugin
            .store
            .read_progress("room", AGENT_OPTIONAL)
            .await
            .unwrap(),
        2
    );
    action(
        &plugin,
        "room",
        "leave",
        json!({ "principal_adr": AGENT_OPTIONAL }),
    )
    .await;
    action(&plugin, "room", "send", json!({ "text": "离开期间的消息" })).await;
    vdfs(
        &plugin,
        &vctx(),
        "room",
        vdfs_write::Request {
            content: VdfsContent::text(
                json!({ "title": "改过的房间", "members": [PERSON_LOCAL, AGENT_OPTIONAL] })
                    .to_string(),
            ),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        plugin
            .store
            .read_progress("room", AGENT_OPTIONAL)
            .await
            .unwrap(),
        2
    );

    // 重命名走房间地址上的标准写面（工作区头部就地改名走它）。
    let data = action(&plugin, "room", "update", json!({ "title": "再改一次" })).await;
    assert!(data["adr"].as_str().unwrap().ends_with("/room"));
    assert_eq!(
        plugin.store.load_room("room").await.unwrap().room.title,
        "再改一次"
    );
}

/// 一张 1×1 PNG 的 base64：内容不重要，重要的是「原样去、原样回」。
const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

async fn read_workspace(plugin: &Arc<ChatPlugin>, room: &str) -> Value {
    let content = body_of(
        vdfs(plugin, &vctx(), room, vdfs_read::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap();
    serde_json::from_str(content.text.as_deref().unwrap()).unwrap()
}

#[tokio::test]
async fn sending_images_stores_bytes_as_room_files_and_the_message_keeps_only_refs() {
    // 群聊与单人智能体一样能发图。字节不进消息文件：房间是目录，图片就是目录里的
    // 文件——否则「一次读全」的工作区载荷会被图片撑大，每个成员都要搬一遍。
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;

    action(
        &plugin,
        "room",
        "send",
        json!({
            "text": "",
            "images": [{ "mime": "image/png", "b64": PNG_B64, "name": "点.png" }],
        }),
    )
    .await;

    let workspace = read_workspace(&plugin, "room").await;
    let message = &workspace["messages"][0];
    // 一张图不配字也是合法消息
    assert_eq!(message["text"], "");
    let image = &message["images"][0];
    assert_eq!(image["path"], "attachments/00000000000000000001-0.png");
    assert_eq!(image["mime"], "image/png");
    assert_eq!(image["name"], "点.png");
    assert!(image["size"].as_u64().unwrap() > 0);

    // 按引用读回来的是同一份字节：二进制通道原样交回，不猜类型
    let content = body_of(
        vdfs(
            &plugin,
            &vctx(),
            "room/attachments/00000000000000000001-0.png",
            vdfs_read::ACTION_KEY,
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert!(content.binary);
    assert_eq!(content.b64.as_deref(), Some(PNG_B64));

    // 图片目录列得出来（房间是目录，藏在里面的文件不该是黑洞），但不可写
    let listed = items_of(
        vdfs(
            &plugin,
            &vctx(),
            &format!("room/{}", crate::store::ATTACHMENTS_DIR),
            vdfs_read::Request::children_only(),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].node.name, "00000000000000000001-0.png");
}

#[tokio::test]
async fn room_post_rejects_a_caller_supplied_id() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;

    // 房间消息的身份由 `seq` 分配：客户端 id 没有落点，静默忽略会让人以为
    // "按 id 幂等"，所以显式拒绝（DE-063 §3.2）。
    let err = vdfs(
        &plugin,
        &vctx(),
        "/room",
        serde_json::from_value::<actions::PostRequest>(json!({
            "text": "带 id 的消息",
            "id": "client-minted",
        }))
        .unwrap(),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, PluginError::ValidationError(_)));
}

#[tokio::test]
async fn text_only_messages_keep_their_shape_and_image_limits_are_enforced() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(
        &plugin,
        "room",
        vec![Member::from(participant(PERSON_LOCAL, true, true))],
    )
    .await;
    action(&plugin, "room", "send", json!({ "text": "纯文本" })).await;

    // 没有图片时消息里不出现 `images` 键：既有消息文件的形状不变
    let workspace = read_workspace(&plugin, "room").await;
    assert!(workspace["messages"][0].get("images").is_none());

    let reject = |payload: Value| {
        let plugin = &plugin;
        async move {
            vdfs(
                plugin,
                &vctx(),
                "/room",
                serde_json::from_value::<actions::PostRequest>(payload).unwrap(),
            )
            .await
            .unwrap_err()
        }
    };

    // 空消息（既没字也没图）不是消息
    assert!(matches!(
        reject(json!({ "text": "  " })).await,
        PluginError::ValidationError(_)
    ));
    // 只收图片：其它 MIME 一律拒
    assert!(matches!(
        reject(json!({
            "text": "",
            "images": [{ "mime": "text/plain", "b64": PNG_B64 }],
        }))
        .await,
        PluginError::ValidationError(_)
    ));
    // 超过条数上限
    let too_many: Vec<Value> = (0..MAX_IMAGES + 1)
        .map(|_| json!({ "mime": "image/png", "b64": PNG_B64 }))
        .collect();
    assert!(matches!(
        reject(json!({ "text": "", "images": too_many })).await,
        PluginError::ValidationError(_)
    ));
}

/// 「能否移出」只有**一个**结论：`Member.removable`。
///
/// 来源把「必留」和「可移除」同时声明成 `true` 时，归并发生在建 `Member` 的地方
/// （`From<ParticipantDescriptor>`），于是 `leave` 的判据与界面上的「退出」按钮读
/// 的是同一个布尔。若让前端再拿 `required` 否决一次，就是同一条规则的第二份实现
/// ——两边一旦漂移，界面会给出一个点了必然失败的按钮。
#[test]
fn required_members_are_never_reported_as_removable() {
    // 来源声明「必留」**且**「可移除」（两个字段各说各的）
    let mut source = participant("owner", false, true);
    source.membership.removable = true;
    let member = Member::from(source);
    assert!(member.required, "必留的标记照原样保留（它是描述性的）");
    assert!(!member.removable, "但「可移出」的结论只有 false 一种");

    // 非必留成员的可移除性照来源走
    assert!(Member::from(participant(AGENT_GUEST, false, false)).removable);
    assert!(!Member::from(participant("auditor", false, false)).required);
}

/// 群聊列表必须和**智能体列表同一种东西**：平铺卡片，不是一棵可展开的树。
///
/// 判据只有根节点的访问位——声明了 `t`（traverse）中栏就换成树形态。房间是叶子，
/// 它的内部目录从详情的「进入下一级」进，不该让「群聊列表」长成另一种界面。
#[tokio::test]
async fn the_room_list_is_a_flat_list_not_a_tree() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    let node = node_of(
        vdfs(&plugin, &vctx(), "", vdfs_read::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(node.access.list, "要能列房间");
    assert!(node.access.write, "要能新建房间");
    assert!(!node.access.traverse, "房间是叶子：中栏不该铺成目录树");
    assert!(!ChatPlugin::metadata().root_access.traverse, "挂载点同理");
}

/// 列表卡片的信息密度对齐智能体：**最近活动时间**跟最后一条消息、
/// 标签说出「几人在场、聊了多少」，载荷里带上「我是谁」。
#[tokio::test]
async fn room_cards_carry_member_count_last_activity_and_the_viewers_identity() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    seed_room(
        &plugin,
        "room",
        vec![
            Member::from(participant(PERSON_LOCAL, true, true)),
            Member::from(participant(AGENT_PEER, false, false)),
        ],
    )
    .await;
    let before = plugin.store.load_room("room").await.unwrap().room;

    action(&plugin, "room", "send", json!({ "text": "开会了" })).await;

    let node = node_of(
        vdfs(&plugin, &vctx(), "room", vdfs_read::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap();
    // 老房间文件没有 `updated_at` 时退回创建时间；发过消息就必须是那条消息的时间
    assert!(
        node.updated_at.unwrap() >= before.created_at,
        "最近活动时间不该早于创建时间"
    );
    let file = plugin.store.load_room("room").await.unwrap();
    assert_eq!(file.room.updated_at, node.updated_at.unwrap());
    assert!(
        node.updated_at.unwrap() > before.updated_at,
        "最后一条消息推动了它"
    );

    let tags: Vec<String> = serde_json::from_value(node.attributes["meta_tags"].clone()).unwrap();
    assert_eq!(tags, ["2 位成员".to_string(), "1 条消息".to_string()]);

    // 「我」由后端指明，界面据此把消息分到左右两侧
    let workspace = read_workspace(&plugin, "room").await;
    assert_eq!(workspace["self_principal_adr"], PERSON_LOCAL);
}
