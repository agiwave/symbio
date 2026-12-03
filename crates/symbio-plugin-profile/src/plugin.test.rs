//! `plugin.rs` 的单元测试：默认资料、表单校验、固定成员与头像上传边界。

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use symbio_plugin_api::{
    payload_as, vdfs_call, IntoPayload, PluginInvokeResponse, PluginPayload, PluginSimpleRequest,
};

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
            "symbio-profile-test-{}-{nonce}-{id}",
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

fn plugin_with(dir: &TestDir, router: Option<Weak<dyn Plugin>>) -> Arc<ProfilePlugin> {
    let plugin = ProfilePlugin {
        dir: PluginDir::at(dir.0.join(PLUGIN_ID), PLUGIN_ID),
        router,
        mutation: Mutex::new(()),
    };
    plugin.ensure_default_sync().unwrap();
    Arc::new(plugin)
}

fn plugin_in(dir: &TestDir) -> Arc<ProfilePlugin> {
    plugin_with(dir, None)
}

fn vctx() -> Arc<dyn PluginInvokeRequest> {
    Arc::new(PluginSimpleRequest::new(None, None))
}

/// 以「地址 + Action」发起一次 vdfs 子调用（与生产侧 `vdfs_call` 助手同通道）。
async fn vdfs(
    plugin: &Arc<ProfilePlugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    path: &str,
    payload: impl IntoPayload,
) -> PluginInvokeResponse<PluginPayload> {
    let plugin: Arc<dyn Plugin> = plugin.clone();
    vdfs_call(&plugin, path, payload, ctx).await
}

async fn write_profile(
    plugin: &Arc<ProfilePlugin>,
    profile: Value,
) -> PluginInvokeResponse<PluginPayload> {
    vdfs(
        plugin,
        &vctx(),
        "me/profile.json",
        vdfs_write::Request {
            content: VdfsContent::text(profile.to_string()),
        },
    )
    .await
}

async fn read_profile(plugin: &Arc<ProfilePlugin>) -> Value {
    let content = payload_as::<VdfsContent>(
        vdfs(plugin, &vctx(), "me/profile.json", vdfs_read::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap();
    serde_json::from_str(content.text.as_deref().unwrap()).unwrap()
}

async fn upload(
    plugin: &Arc<ProfilePlugin>,
    mime: &str,
    bytes: &[u8],
) -> PluginInvokeResponse<PluginPayload> {
    vdfs(
        plugin,
        &vctx(),
        "me/avatar",
        vdfs_action::Request {
            action: "upload".to_string(),
            payload: Some(json!({ "mime": mime, "b64": BASE64.encode(bytes) })),
        },
    )
    .await
}

struct FakeRoot;

#[async_trait]
impl Plugin for FakeRoot {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("root", "测试根")
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // `root_addr` 对容器根发的纯路由调用（`vdfs.root` 动作标识只写标记桶）；
        // 响应必须能按 `vdfs_list::Response` 解（lib 只取 `path`，但形状要完整）
        assert_eq!(path, "vdfs");
        respond(&vdfs_list::Response {
            path: "test://root/".into(),
            node: VdfsNode::dir("", "测试根", VdfsAccess::LIST_TRAVERSE),
            items: Vec::new(),
        })
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Ok(PluginPayload::new(&Vec::<Value>::new()))
    }
}

fn participant_ctx() -> (Arc<dyn PluginInvokeRequest>, Arc<dyn Plugin>) {
    let root: Arc<dyn Plugin> = Arc::new(FakeRoot);
    let ctx = PluginSimpleRequest::new(Some(Arc::downgrade(&root)), None);
    (Arc::new(ctx), root)
}

#[tokio::test]
async fn default_profile_is_created_once_and_preserves_existing_values() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    let profile = read_profile(&plugin).await;
    assert_eq!(
        profile,
        json!({ "name": "我", "bio": "", "avatar_ext": "" })
    );
    assert!(plugin.profile_path().exists());
    assert!(matches!(
        vdfs(&plugin, &vctx(), "me/avatar", vdfs_read::ACTION_KEY).await,
        Err(PluginError::NotFound(_))
    ));

    write_profile(
        &plugin,
        json!({ "name": "保留我", "bio": "已有介绍", "avatar_ext": "" }),
    )
    .await
    .unwrap();
    plugin.ensure_default_sync().unwrap();
    assert_eq!(read_profile(&plugin).await["name"], "保留我");
    assert_eq!(read_profile(&plugin).await["bio"], "已有介绍");

    let listed = payload_as::<Vec<VdfsItem>>(
        vdfs(&plugin, &vctx(), "me", vdfs_list::Request::default())
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(listed.len(), 2);
    let stat = payload_as::<VdfsNode>(
        vdfs(&plugin, &vctx(), "me/profile.json", vdfs_stat::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(stat.schema.unwrap().is_object());
}

#[tokio::test]
async fn profile_write_validates_and_normalizes_without_losing_old_value() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    let original = read_profile(&plugin).await;

    for invalid in [
        json!({ "name": "   " }),
        json!({ "name": "合法", "bio": "介".repeat(301) }),
    ] {
        let error = write_profile(&plugin, invalid).await.unwrap_err();
        assert!(matches!(error, PluginError::ValidationError(_)));
        assert_eq!(read_profile(&plugin).await, original);
    }
    let error = vdfs(
        &plugin,
        &vctx(),
        "me/profile.json",
        vdfs_write::Request {
            content: VdfsContent::text("not json"),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(error, PluginError::ValidationError(_)));

    write_profile(
        &plugin,
        json!({ "name": format!("   {}   ", "名".repeat(45)), "bio": "  新介绍  " }),
    )
    .await
    .unwrap();
    let saved = read_profile(&plugin).await;
    assert_eq!(saved["name"], "名".repeat(40));
    assert_eq!(saved["bio"], "  新介绍  ");
    assert_eq!(saved["avatar_ext"], "");
    assert!(!plugin.profile_path().with_extension("tmp").exists());
}

#[tokio::test]
async fn participant_is_a_fixed_required_member_with_live_profile_data() {
    let dir = TestDir::new();
    let (ctx, root) = participant_ctx();
    let plugin = plugin_with(&dir, Some(Arc::downgrade(&root)));
    write_profile(
        &plugin,
        json!({ "name": "  开发者  ", "bio": "写测试", "avatar_ext": "" }),
    )
    .await
    .unwrap();

    let payload = plugin
        .clone()
        .route("participants/list".to_string(), ctx)
        .await
        .unwrap();
    let participants: Vec<Participant> = payload.get().unwrap();
    assert_eq!(participants.len(), 1);
    let participant = &participants[0];
    assert_eq!(participant.principal.id, "me");
    assert_eq!(participant.principal.title, "开发者");
    assert_eq!(
        participant.principal.avatar_ref, None,
        "没设置头像就不该给地址：前端拿到地址就会去读，那是一次必然失败的请求"
    );
    assert_eq!(participant.source_plugin, "profile");
    assert_eq!(participant.description, "写测试");
    // 资料条目自己就是表单资源（`ext = form`），详情地址就是 `me`。
    assert_eq!(participant.detail_ref, "test://root/profile/me");
    assert!(participant.membership.auto_join);
    assert!(participant.membership.required);
    assert!(!participant.membership.removable);
}

/// 头像地址是**有条件**的：只有真的上传过头像，参与者才报 `avatar_ref`。
///
/// 无条件给地址会让前端每次渲染成员都去读一个必然 404 的地址（控制台里全是
/// 400），「有没有头像」只有 provider 知道，所以判据在这里。
#[tokio::test]
async fn participant_reports_avatar_ref_only_after_an_avatar_exists() {
    let dir = TestDir::new();
    let (ctx, root) = participant_ctx();
    let plugin = plugin_with(&dir, Some(Arc::downgrade(&root)));

    let before: Vec<Participant> = plugin
        .clone()
        .route("participants/list".to_string(), ctx.clone())
        .await
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(before[0].principal.avatar_ref, None);

    let b64 = BASE64.encode(b"\x89PNG\r\n\x1a\nrest");
    vdfs(
        &plugin,
        &vctx(),
        "me/avatar",
        vdfs_action::Request {
            action: "upload".to_string(),
            payload: Some(json!({ "b64": b64, "mime": "image/png" })),
        },
    )
    .await
    .unwrap();

    let after: Vec<Participant> = plugin
        .route("participants/list".to_string(), ctx)
        .await
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(
        after[0].principal.avatar_ref.as_deref(),
        Some("test://root/profile/me/avatar")
    );
}

#[tokio::test]
async fn avatar_upload_checks_mime_magic_and_round_trips_supported_formats() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    let cases = [
        (
            "image/png",
            &b"\x89PNG\r\n\x1a\nrest"[..],
            "png",
            "image/png",
        ),
        (
            "image/jpeg",
            &b"\xff\xd8\xff\xe0rest"[..],
            "jpg",
            "image/jpeg",
        ),
        ("image/gif", &b"GIF89arest"[..], "gif", "image/gif"),
        (
            "image/webp",
            &b"RIFF\x04\x00\x00\x00WEBPrest"[..],
            "webp",
            "image/webp",
        ),
    ];
    for (index, (mime, bytes, ext, read_mime)) in cases.iter().enumerate() {
        upload(&plugin, mime, bytes).await.unwrap();
        assert_eq!(read_profile(&plugin).await["avatar_ext"], *ext);
        let content = payload_as::<VdfsContent>(
            vdfs(&plugin, &vctx(), "me/avatar", vdfs_read::ACTION_KEY)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(content.mime.as_deref(), Some(*read_mime));
        assert_eq!(BASE64.decode(content.b64.unwrap()).unwrap(), *bytes);
        if index > 0 {
            let previous_ext = cases[index - 1].2;
            assert!(!plugin
                .dir
                .dir()
                .join("me")
                .join(format!("avatar.{previous_ext}"))
                .exists());
        }
    }

    let error = vdfs(
        &plugin,
        &vctx(),
        "me/avatar",
        vdfs_write::Request {
            content: VdfsContent::text("forbidden"),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(error, PluginError::Forbidden(_)));
}

#[tokio::test]
async fn avatar_upload_rejects_invalid_content_without_changing_current_avatar() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    let original = read_profile(&plugin).await;
    for (mime, bytes) in [
        ("image/png", Vec::new()),
        ("image/png", b"not a png".to_vec()),
        ("image/jpeg", b"\x89PNG\r\n\x1a\n".to_vec()),
        ("image/gif", b"GIF7".to_vec()),
        ("image/webp", b"RIFF\x04\x00\x00\x00NOPE".to_vec()),
        ("image/svg+xml", b"<svg/>".to_vec()),
        ("image/png", vec![0; MAX_AVATAR_BYTES + 1]),
    ] {
        let error = upload(&plugin, mime, &bytes).await.unwrap_err();
        assert!(
            matches!(error, PluginError::ValidationError(_)),
            "实际为 {error:?}"
        );
        assert_eq!(read_profile(&plugin).await, original);
    }
    let error = vdfs(
        &plugin,
        &vctx(),
        "me/avatar",
        vdfs_action::Request {
            action: "upload".into(),
            payload: Some(json!({ "mime": "image/png", "b64": "%%%" })),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(error, PluginError::ValidationError(_)));
    assert_eq!(read_profile(&plugin).await, original);
}

#[tokio::test]
async fn profile_write_cannot_replace_avatar_extension_and_exact_size_limit_is_allowed() {
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(MAX_AVATAR_BYTES, 0);
    upload(&plugin, "image/png", &bytes).await.unwrap();
    write_profile(
        &plugin,
        json!({ "name": "有头像", "bio": "", "avatar_ext": "gif" }),
    )
    .await
    .unwrap();
    assert_eq!(read_profile(&plugin).await["avatar_ext"], "png");
    let content = payload_as::<VdfsContent>(
        vdfs(&plugin, &vctx(), "me/avatar", vdfs_read::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(content.size, MAX_AVATAR_BYTES as u64);
    assert_eq!(content.mime.as_deref(), Some("image/png"));
    assert_eq!(BASE64.decode(content.b64.unwrap()).unwrap(), bytes);
}

#[tokio::test]
async fn root_lists_the_profile_as_a_ready_to_edit_form() {
    // 「我的」不该是「目录 → 目录 → 文件」三层：根下唯一的一项**就是**资料表，
    // 点一下即可编辑（`ext = form` + 后端定义），而不是再钻两层。
    let dir = TestDir::new();
    let plugin = plugin_in(&dir);

    let items = payload_as::<Vec<VdfsItem>>(
        vdfs(&plugin, &vctx(), "", vdfs_list::Request::default())
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(items.len(), 1);
    let node = &items[0].node;
    assert_eq!(node.name, "me");
    assert_eq!(node.ext.as_deref(), Some("form"));
    assert!(node.access.read && node.access.write);
    assert!(!node.access.list, "资料表是条目，不是可钻入的目录");
    assert!(
        !node.deletable,
        "单例资料必须自述不可删：它的 Delete 恒被拒绝，机制不该补那个按钮"
    );
    let schema = node.schema.as_ref().expect("条目必须带详情定义");
    let fields: Vec<&str> = schema["sections"][0]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["key"].as_str())
        .collect();
    assert_eq!(fields, ["name", "bio"]);

    // 同一份形状在 stat 上也成立（选中项与详情页不能各说各话）
    let stat = payload_as::<VdfsNode>(
        vdfs(&plugin, &vctx(), "me", vdfs_stat::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(stat.ext.as_deref(), Some("form"));
    assert_eq!(stat.schema, node.schema);

    // 旧地址仍可读写（老客户端与 `detail_ref` 的兼容形态）
    write_profile(&plugin, json!({ "name": "旧地址", "bio": "仍可用" }))
        .await
        .unwrap();
    assert_eq!(read_profile(&plugin).await["name"], "旧地址");

    // 表单保存 = 写条目地址自身
    vdfs(
        &plugin,
        &vctx(),
        "me",
        vdfs_write::Request {
            content: VdfsContent::text(json!({ "name": "新名字", "bio": "新介绍" }).to_string()),
        },
    )
    .await
    .unwrap();
    let profile = read_profile(&plugin).await;
    assert_eq!(profile["name"], "新名字");
    assert_eq!(profile["bio"], "新介绍");
}
