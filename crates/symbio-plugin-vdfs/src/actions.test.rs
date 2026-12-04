//! `actions.rs` 的单元测试：动作分发、组合操作与事件投递。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。
//!
//! ## 迁移说明（「地址 + 动作」）
//!
//! 旧 `VdfsProvider::dispatch(VdfsContext, path, VdfsRequest)` 已整条下线：动作标识
//! 现在住 ctx 的 `payload_key()`，载荷住对应契约桶，地址是 `route` 的 `path` 参数。
//! 测试替身因此改实现 `Plugin::route`，按 `payload_key()` 分发并以 `respond` /
//! `respond_empty` 回答；所有断言改走统一入口 `actions::handle`。
//!
//! 两条按新机制**重写**（原用例的行为结论都保留，没有删除用例）：
//!
//! - `dispatch_ignores_non_vdfs_path` → `missing_action_is_rejected`：地址路由时代
//!   的「非 vdfs 路径不接管」已不存在；现在没有动作标记就是未知动作，按 `NotFound` 拒绝。
//! - `resolve_fs_fetches_root_via_trait_method` → `resolve_fs_uses_parent_plugin_as_root`：
//!   `Plugin::get_vfs_provider` 已删除，前端链路改为「父插件本身就是虚拟层根」。

use super::*;

use super::super::physical::PhysicalFs;
use async_trait::async_trait;
use serde_json::json;
use std::sync::Mutex;
use symbio_plugin_api::collectors::DefaultToolVisitor;
use symbio_plugin_api::testkit::VDFS_KIND_DIR;
use symbio_plugin_api::{
    respond_empty, CapabilityRow, IntoPayload, PluginError, PluginMeta, PluginSimpleRequest,
    Registry, VdfsNewType, VdfsValidationError, WORKDIR,
};

fn ctx_with(payload: impl IntoPayload) -> Arc<dyn PluginInvokeRequest> {
    let ctx = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set_payload(payload).unwrap();
    ctx
}

fn ctx_empty() -> Arc<dyn PluginInvokeRequest> {
    Arc::new(PluginSimpleRequest::new(None, None))
}

/// 工作目录经 ctx 键注入（`WORKDIR`）
fn ctx_in(dir: &std::path::Path) -> Arc<dyn PluginInvokeRequest> {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set(WORKDIR, dir.to_string_lossy().into_owned());
    ctx
}

/// 统一分发入口：动作在 ctx 上，地址是参数。
async fn dispatch(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    handle(fs, addr, ctx).await
}

/// 内存子树（**自身不含挂载名**）：记录收到的相对路径，便于断言转发语义。
///
/// `""`    → a.txt (file, rw) / sub (dir, lt)
/// `"sub"` → b.md (file, r)
struct Rec {
    seen: Mutex<Vec<String>>,
}

impl Rec {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            seen: Mutex::new(Vec::new()),
        })
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }

    fn note(&self, p: &str) {
        self.seen.lock().unwrap().push(p.to_string());
    }
}

#[async_trait]
impl Plugin for Rec {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("rec", "rec")
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // 替身按树内相对路径作答：VAP 方案前缀由容器消费，不是子树自己的事。
        let path = symbio_plugin_api::strip_vap_scheme(&path).to_string();
        match ctx.payload_key().as_deref() {
            Some(vdfs_list::Request::ACTION_KEY) => {
                self.note(&path);
                let nodes: Vec<VdfsNode> = match path.as_str() {
                    "" => vec![
                        // 可写 + 带 schema：访问层据此补机制动作（见删除注入用例）
                        VdfsNode::file("a.txt", "A", VdfsAccess::READ_WRITE)
                            .with_schema(json!({ "binding": "option" })),
                        VdfsNode::dir("sub", "子目录", VdfsAccess::LIST_TRAVERSE),
                    ],
                    "sub" => vec![VdfsNode::file("b.md", "B", VdfsAccess::READ)],
                    _ => return Err(VdfsError::not_found(format!("无此目录：{path}")).into()),
                };
                respond(&nodes.into_iter().map(VdfsItem::new).collect::<Vec<_>>())
            }
            Some(vdfs_stat::ACTION_KEY) => {
                let node = match path.as_str() {
                    "a.txt" => VdfsNode::file("a.txt", "A", VdfsAccess::READ_WRITE)
                        .with_schema(json!({ "binding": "option" })),
                    "sub" => VdfsNode::dir("sub", "子目录", VdfsAccess::LIST_TRAVERSE),
                    "sub/b.md" => VdfsNode::file("b.md", "B", VdfsAccess::READ),
                    _ => return Err(VdfsError::not_found(path.clone()).into()),
                };
                respond(&node)
            }
            Some(vdfs_read::ACTION_KEY) => {
                self.note(&path);
                match path.as_str() {
                    "a.txt" => respond(&VdfsContent::text("hello")),
                    "sub/b.md" => respond(&VdfsContent::text("# b")),
                    _ => Err(VdfsError::Forbidden("目录不可读".into()).into()),
                }
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                let req: vdfs_write::Request = ctx.payload().unwrap_or_default();
                // 演示「provider 自持校验 + 字段级错误」
                if req.content.text.as_deref() == Some("bad") {
                    return Err(VdfsError::Invalid(
                        VdfsValidationError::new("内容不合法").with_field("text", "不允许 bad"),
                    )
                    .into());
                }
                respond(&vdfs_write::Response {
                    name: None,
                    created: path == "new.txt",
                })
            }
            Some(vdfs_delete::Request::ACTION_KEY) => {
                if path == "sub" || path == "a.txt" {
                    respond_empty()
                } else {
                    Err(VdfsError::Forbidden(format!("不允许删除 {path}")).into())
                }
            }
            Some(vdfs_action::Request::ACTION_KEY) => {
                let req: vdfs_action::Request = ctx.payload().unwrap_or_default();
                self.note(&format!("action:{}", req.action));
                respond(&vdfs_action::Response {
                    action: req.action.clone(),
                    ok: true,
                    message: format!("{path} 已执行 {}", req.action),
                    data: None,
                })
            }
            Some(vdfs_watch::ACTION_KEY) => {
                self.note(&path);
                respond_empty()
            }
            Some(vdfs_unwatch::ACTION_KEY) => {
                self.note(&path);
                respond_empty()
            }
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}

/// 极简 provider：验证「什么都不实现」也能被访问层容错（见
/// `unimplemented_ops_surface_as_not_implemented`）
struct Bare;

#[async_trait]
impl Plugin for Bare {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("bare", "bare")
    }

    async fn route(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Err(VdfsError::NotImplemented.into())
    }
}

/// 测试用 root 级 provider：首段 = 子目录名，委派给对应 provider（模拟 composite）
struct TestRoot {
    dirs: Vec<(&'static str, Arc<dyn Plugin>)>,
}

fn split_dir(path: &str) -> Option<(&str, &str)> {
    match path.find('/') {
        Some(i) => Some((&path[..i], &path[i + 1..])),
        None if path.is_empty() => None,
        None => Some((path, "")),
    }
}

impl TestRoot {
    fn resolve(&self, path: &str) -> VdfsResult<(&Arc<dyn Plugin>, String)> {
        let (d, rel) = split_dir(path).ok_or_else(|| VdfsError::invalid("根目录不是可操作节点"))?;
        let p = self
            .dirs
            .iter()
            .find(|(n, _)| *n == d)
            .map(|(_, p)| p)
            .ok_or_else(|| {
                let hint = self
                    .dirs
                    .iter()
                    .map(|(n, _)| *n)
                    .collect::<Vec<_>>()
                    .join(", ");
                VdfsError::not_found(format!("目录不存在：{d}（现有：{hint}）"))
            })?;
        Ok((p, rel.to_string()))
    }
}

#[async_trait]
impl Plugin for TestRoot {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("root", "root")
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // 生产容器消费 VAP 方案前缀；替身同构。
        let path = symbio_plugin_api::strip_vap_scheme(&path).to_string();
        // 根目录：可列 / 可 stat，其余拒绝
        let Some((d, _rel)) = split_dir(&path) else {
            return match ctx.payload_key().as_deref() {
                Some(vdfs_list::Request::ACTION_KEY) => respond(
                    &self
                        .dirs
                        .iter()
                        .map(|(n, _p)| {
                            VdfsItem::new(VdfsNode::dir(*n, "内存子树", VdfsAccess::LIST_TRAVERSE))
                        })
                        .collect::<Vec<VdfsItem>>(),
                ),
                Some(vdfs_stat::ACTION_KEY) => {
                    respond(&VdfsNode::dir("", "系统", VdfsAccess::LIST_TRAVERSE))
                }
                _ => Err(VdfsError::invalid("根目录不是可操作节点").into()),
            };
        };
        let (p, rel) = self.resolve(&path)?;
        match ctx.payload_key().as_deref() {
            // 与生产容器同构：**不填条目地址**（它不知道自己挂在哪），
            // 地址由访问层按请求地址回填（`actions::fill_paths`）
            Some(vdfs_list::Request::ACTION_KEY) => Arc::clone(p).route(rel, ctx).await,
            Some(vdfs_stat::ACTION_KEY) => {
                if rel.is_empty() {
                    return respond(&VdfsNode::dir(
                        d.to_string(),
                        "内存子树",
                        VdfsAccess::LIST_TRAVERSE,
                    ));
                }
                Arc::clone(p).route(rel, ctx).await
            }
            Some(vdfs_read::ACTION_KEY) => {
                if rel.is_empty() {
                    return Err(VdfsError::Forbidden(
                        "目录不是可读文件；请读取其子节点".to_string(),
                    )
                    .into());
                }
                Arc::clone(p).route(rel, ctx).await
            }
            // 与生产容器同构：`rel` 为空 = 写在**挂载点目录自身**上（「新建」的
            // 机制形态），原样转发。回执里的名字也不加工——地址由调用方用
            // 自己的请求地址拼（`vdfs_write::Response::name`）。
            Some(vdfs_write::Request::ACTION_KEY) => Arc::clone(p).route(rel, ctx).await,
            Some(vdfs_delete::Request::ACTION_KEY) => {
                if rel.is_empty() {
                    return Err(VdfsError::Forbidden("目录不可删除".to_string()).into());
                }
                Arc::clone(p).route(rel, ctx).await
            }
            Some(vdfs_mkdir::ACTION_KEY) => {
                if rel.is_empty() {
                    return Err(VdfsError::invalid("目录已存在，无需创建").into());
                }
                Arc::clone(p).route(rel, ctx).await
            }
            Some(vdfs_action::Request::ACTION_KEY) => Arc::clone(p).route(rel, ctx).await,
            // 非 vdfs 动作（VAP）原样交给地址所属实现——访问层不拥有全部动作名。
            Some("chat.send") => respond(&json!({ "ok": true })),
            Some(vdfs_watch::ACTION_KEY) => Arc::clone(p).route(rel, ctx).await,
            Some(vdfs_unwatch::ACTION_KEY) => Arc::clone(p).route(rel, ctx).await,
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}

/// 以 `rec` 为唯一子目录（mem）的虚拟层根（模拟 composite）
fn root_with(rec: &Arc<Rec>) -> Arc<dyn Plugin> {
    Arc::new(TestRoot {
        dirs: vec![("mem", Arc::clone(rec) as Arc<dyn Plugin>)],
    })
}

/// 被测的统一文件系统：虚拟层 = mem 子目录，物理层 = 磁盘
fn fs_roots() -> (UnifiedFs, Arc<Rec>) {
    let rec = Rec::new();
    (
        UnifiedFs::with_physical(Some(root_with(&rec)), Arc::new(PhysicalFs::new())),
        rec,
    )
}

#[tokio::test]
async fn missing_action_is_rejected() {
    let (fs, _) = fs_roots();
    // 没有动作标记 = 不是 vdfs 调用（路由误入），按未知动作拒绝
    let err = dispatch(&fs, "chat/send", &ctx_empty()).await.unwrap_err();
    assert!(matches!(err, PluginError::NotFound(_)));
    let err = dispatch(&fs, "", &ctx_empty()).await.unwrap_err();
    assert!(matches!(err, PluginError::NotFound(_)));
}

/// `vdfs.action`：动作标识与展示地址原样转发，本层不解释语义
#[tokio::test]
async fn action_forwards_verb_and_relative_path() {
    let (fs, rec) = fs_roots();
    let ctx = ctx_with(vdfs_action::Request {
        action: "ping".into(),
        payload: None,
    });
    let resp = dispatch(&fs, "vap://mem/a.txt", &ctx).await.unwrap();
    let data = resp.get::<vdfs_action::Response>().unwrap();
    assert_eq!(data.action, "ping");
    assert!(data.ok);
    assert_eq!(rec.seen(), vec!["action:ping"], "provider 只收到动作标识");

    // 空动作标识 → 拒绝（不打扰 provider）
    let bad = ctx_with(vdfs_action::Request {
        action: "  ".into(),
        payload: None,
    });
    assert!(dispatch(&fs, "vap://mem/a.txt", &bad).await.is_err());
}

/// 类别根列表：门面把内部口径回填成 `vap://...` 展示地址 + `ext` 推导
#[tokio::test]
async fn list_category_root_fills_paths_and_ext() {
    let (fs, rec) = fs_roots();
    let ctx = ctx_with(vdfs_list::Request::default());
    let resp = dispatch(&fs, "vap://mem", &ctx).await.unwrap();
    let data = resp.get::<vdfs_list::Response>().unwrap();
    assert_eq!(rec.seen(), vec![""], "provider 收到的是相对路径 \"\"");
    assert_eq!(data.path, "vap://mem");
    assert_eq!(data.node.name, "mem", "目录自身节点 = 类别根");
    assert_eq!(data.items.len(), 2);
    assert_eq!(data.items[0].path, "vap://mem/a.txt");
    assert_eq!(data.items[0].node.ext.as_deref(), Some("txt"));
    assert_eq!(data.items[1].path, "vap://mem/sub");
    assert!(data.items[1].node.is_dir());
    assert!(data.items[1].node.ext.is_none());
}

/// 可写节点**带 schema** 时自述动作里必有「删除」：它由访问层按访问位注入一次，
/// provider 不必在每个定义里重复声明；没有 schema 的节点不补（访问层不凭空造定义，
/// `stat` 是热路径、按设计不带 schema）。
#[tokio::test]
async fn list_injects_delete_action_for_writable_nodes_only() {
    let (fs, _) = fs_roots();
    let ctx = ctx_with(vdfs_list::Request::default());
    let resp = dispatch(&fs, "vap://mem", &ctx).await.unwrap();
    let data = resp.get::<vdfs_list::Response>().unwrap();

    // a.txt = READ_WRITE + 带 schema（注入）；sub = LIST_TRAVERSE + 无 schema（不注入）
    assert!(has_action(&data.items[0].node, "delete"));
    assert!(!has_action(&data.items[1].node, "delete"));
    assert!(
        data.items[1].node.schema.is_none(),
        "访问层不得凭空造 schema"
    );

    let ctx = ctx_with(vdfs_stat::ACTION_KEY);
    let resp = dispatch(&fs, "vap://mem/sub/b.md", &ctx).await.unwrap();
    let node = resp.get::<VdfsNode>().unwrap();
    assert!(!has_action(&node, "delete"));
    assert!(node.schema.is_none(), "stat 不带定义，访问层也不得补");
}

/// 单例资源（`undeletable`）即使可写、即使带 schema，也**不补**删除动作：
/// provider 的 `Delete` 恒被它自己拒绝，补一个入口等于在界面上摆一个死路。
#[test]
fn undeletable_nodes_get_no_delete_action() {
    let mut singleton = VdfsNode::file("me", "个人资料", VdfsAccess::READ_WRITE)
        .with_schema(json!({ "sections": [] }))
        .undeletable();
    inject_actions(&mut singleton);
    assert!(
        !has_action(&singleton, "delete"),
        "不可删节点不得被补上删除动作"
    );

    // 同一形状但可删：对照，证明差别只来自 provider 的声明
    let mut ordinary =
        VdfsNode::file("a", "a", VdfsAccess::READ_WRITE).with_schema(json!({ "sections": [] }));
    inject_actions(&mut ordinary);
    assert!(has_action(&ordinary, "delete"));
}

/// 定义被两处投递（条目 schema + `new_type.schema`）时，执行侧必须同时补上，
/// 否则同一份定义在两个载体上不再一致。
#[test]
fn open_container_effects_reach_both_deliveries() {
    let actions = json!([
        { "id": "reset", "label": "重置" },
        { "id": "open-container", "label": "进入下一级" }
    ]);
    let mut item = VdfsNode::file("x", "X", VdfsAccess::READ_WRITE)
        .with_schema(json!({ "actions": actions.clone() }));
    let mut draft = VdfsNode::dir("agent", "会话", VdfsAccess::dir(true, true)).with_new_type(
        Some(VdfsNewType::new("agent", "会话").with_schema(json!({ "actions": actions }))),
    );

    inject_actions(&mut item);
    inject_actions(&mut draft);

    let effects = json!({ "open-container": [{ "kind": "open" }] });
    assert_eq!(
        item.schema.as_ref().unwrap()["client_action_effects"],
        effects
    );
    assert_eq!(
        draft.new_type.as_ref().unwrap().schema.as_ref().unwrap()["client_action_effects"],
        effects
    );
    // 草稿定义不补删除（它代表尚未创建的元素）
    let draft_actions = draft.new_type.as_ref().unwrap().schema.as_ref().unwrap()["actions"]
        .as_array()
        .unwrap();
    assert!(!draft_actions
        .iter()
        .any(|a| a.get("id").and_then(|v| v.as_str()) == Some("delete")));
}

fn has_action(node: &VdfsNode, id: &str) -> bool {
    node.schema
        .as_ref()
        .and_then(|s| s.get("actions"))
        .and_then(|a| a.as_array())
        .is_some_and(|a| {
            a.iter()
                .any(|x| x.get("id").and_then(|v| v.as_str()) == Some(id))
        })
}

/// `vdfs/action delete`：由访问层收口成一次 `Delete`，回执里给出后续效果
/// （刷新列表 + 清空选中）。前端不再为删除写一条业务分支。
#[tokio::test]
async fn delete_action_dispatches_delete_and_returns_effects() {
    let (fs, rec) = fs_roots();
    let ctx = ctx_with(vdfs_action::Request {
        action: "delete".into(),
        payload: None,
    });
    let resp = dispatch(&fs, "vap://mem/a.txt", &ctx).await.unwrap();
    let data = resp.get::<vdfs_action::Response>().unwrap();
    assert!(data.ok);
    assert_eq!(data.action, "delete");
    let effects: Vec<_> = data
        .data
        .as_ref()
        .and_then(|d| d.get("effects"))
        .and_then(|e| e.as_array())
        .expect("effects")
        .iter()
        .filter_map(|e| e.get("kind").and_then(|v| v.as_str()))
        .collect();
    assert_eq!(effects, vec!["refresh-list", "clear-selection"]);
    // provider 没有收到 `Action: delete`——它只收到真正的删除请求
    assert!(!rec.seen().iter().any(|s| s == "action:delete"));
}

#[tokio::test]
async fn delete_action_rejects_resource_root() {
    let (fs, _) = fs_roots();
    let ctx = ctx_with(vdfs_action::Request {
        action: "delete".into(),
        payload: None,
    });
    assert!(dispatch(&fs, "vap://mem", &ctx).await.is_err());
}

/// `with_hidden` 从**请求载荷**进子调用：清单的「发现」读法靠它。
///
/// 只在中继层丢失它就等于开关没接上：容器照旧把隐藏节点滤掉，而按 `kind` 认段名的
/// 消费方拿到的是「不存在这一段」——这里判的就是那条转发（导航那次不带、发现那次带）。
#[tokio::test]
async fn list_payload_with_hidden_reaches_provider_params() {
    struct Probe(Arc<Mutex<Vec<bool>>>);

    #[async_trait]
    impl Plugin for Probe {
        fn meta(&self) -> PluginMeta {
            PluginMeta::new("probe", "probe")
        }

        async fn route(
            self: Arc<Self>,
            _path: String,
            ctx: Arc<dyn PluginInvokeRequest>,
        ) -> PluginInvokeResponse<PluginPayload> {
            match ctx.payload_key().as_deref() {
                Some(vdfs_list::Request::ACTION_KEY) => {
                    let req: vdfs_list::Request = ctx.payload().unwrap_or_default();
                    self.0.lock().unwrap().push(req.with_hidden);
                    respond(&Vec::<VdfsItem>::new())
                }
                Some(vdfs_stat::ACTION_KEY) => {
                    respond(&VdfsNode::dir("mem", "mem", VdfsAccess::LIST))
                }
                _ => respond_empty(),
            }
        }
    }

    let seen = Arc::new(Mutex::new(Vec::new()));
    let fs = UnifiedFs::with_physical(
        Some(Arc::new(Probe(seen.clone()))),
        Arc::new(PhysicalFs::new()),
    );

    // 导航：缺省不带开关
    let nav = ctx_with(vdfs_list::Request::default());
    dispatch(&fs, "vap://mem", &nav).await.unwrap();
    // 发现：显式要隐藏节点
    let discovering = ctx_with(vdfs_list::Request {
        with_hidden: true,
        ..Default::default()
    });
    dispatch(&fs, "vap://mem", &discovering).await.unwrap();

    assert_eq!(seen.lock().unwrap().clone(), vec![false, true]);
}

/// 深层地址：门面在进出两处各做一次口径映射，provider 始终只见相对路径
#[tokio::test]
async fn deep_virtual_paths_pass_through_relative() {
    let (fs, rec) = fs_roots();
    let ctx = ctx_with(vdfs_list::Request::default());
    let resp = dispatch(&fs, "vap://mem/sub", &ctx).await.unwrap();
    let data = resp.get::<vdfs_list::Response>().unwrap();
    assert_eq!(
        rec.seen(),
        vec!["sub"],
        "门面把 vap://mem/sub 拆成相对路径 sub"
    );
    assert_eq!(data.items[0].node.name, "b.md");
    assert_eq!(data.items[0].path, "vap://mem/sub/b.md");
    assert_eq!(data.node.name, "sub");
}

#[tokio::test]
async fn list_unknown_dir_is_not_found_with_hint() {
    let (fs, _) = fs_roots();
    let ctx = ctx_with(vdfs_list::Request::default());
    let err = dispatch(&fs, "vap://nope", &ctx).await.unwrap_err();
    assert!(matches!(err, PluginError::NotFound(_)));
    assert!(err.to_string().contains("mem"), "提示现有子目录");
}

/// 路径穿越在访问层被拦截，根与 provider 永远拿到安全路径
/// 非 vdfs 动作不归访问层解释：原样下发给地址的实现方。
#[tokio::test]
async fn non_vdfs_action_is_forwarded_to_the_address_provider() {
    let (fs, _) = fs_roots();
    let ctx = ctx_with("chat.send");
    let resp = dispatch(&fs, "vap://mem/a.txt", &ctx).await.unwrap();
    assert_eq!(
        resp.get::<serde_json::Value>().unwrap()["ok"],
        true,
        "提供方应收到并回答 chat.send"
    );
}

#[tokio::test]
async fn traversal_path_rejected() {
    let (fs, _) = fs_roots();
    let ctx = ctx_with(vdfs_list::Request::default());
    let err = dispatch(&fs, "vap://mem/../../etc", &ctx)
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::ValidationError(_)));
}

#[tokio::test]
async fn stat_read_and_backfill() {
    let (fs, _) = fs_roots();

    let ctx = ctx_with(vdfs_read::ACTION_KEY);
    let resp = dispatch(&fs, "vap://mem/a.txt", &ctx).await.unwrap();
    let c = resp.get::<VdfsContent>().unwrap();
    assert_eq!(c.text.as_deref(), Some("hello"));
    // 内容**不带地址**：地址在请求里已经有了，回显没有信息量

    let ctx = ctx_with(vdfs_stat::ACTION_KEY);
    let n = dispatch(&fs, "vap://mem/sub/b.md", &ctx)
        .await
        .unwrap()
        .get::<VdfsNode>()
        .unwrap();
    assert_eq!(n.effective_ext().as_deref(), Some("md"));
    assert_eq!(n.access.flags(), "r");

    // 类别根节点由组合视图合成（provider 不知道自己的类别名）
    let ctx = ctx_with(vdfs_stat::ACTION_KEY);
    let n = dispatch(&fs, "vap://mem", &ctx)
        .await
        .unwrap()
        .get::<VdfsNode>()
        .unwrap();
    assert_eq!(n.kind, VDFS_KIND_DIR);
    assert_eq!(n.name, "mem");
    assert_eq!(n.title, "内存子树");
}

/// 机器级守卫：内容缺失即拒绝，provider 不会被调用
#[tokio::test]
async fn write_requires_content_and_maps_validation_fields() {
    let (fs, _) = fs_roots();

    let ctx = ctx_with(vdfs_write::Request::default());
    assert!(matches!(
        dispatch(&fs, "vap://mem/a.txt", &ctx).await,
        Err(PluginError::ValidationError(_))
    ));

    let ctx = ctx_with(vdfs_write::Request {
        content: VdfsContent::text("x"),
    });
    let w = dispatch(&fs, "vap://mem/a.txt", &ctx)
        .await
        .unwrap()
        .get::<vdfs_write::Response>()
        .unwrap();
    assert!(w.name.is_none(), "具名写没有名字可交回");

    // 字段级校验错误：载荷序列化为 JSON 置于错误文案位，可解析还原
    let ctx = ctx_with(vdfs_write::Request {
        content: VdfsContent::text("bad"),
    });
    let err = dispatch(&fs, "vap://mem/a.txt", &ctx).await.unwrap_err();
    let PluginError::ValidationError(text) = err else {
        panic!("应为校验错误");
    };
    let parsed: VdfsValidationError = serde_json::from_str(&text).expect("应为结构化校验载荷");
    assert_eq!(parsed.fields[0].field, "text");
}

#[tokio::test]
async fn delete_mkdir_and_dir_root_guards() {
    let (fs, _) = fs_roots();

    let ctx = ctx_with(vdfs_delete::Request { recursive: true });
    assert!(dispatch(&fs, "vap://mem/sub", &ctx).await.is_ok());

    let ctx = ctx_with(vdfs_delete::Request::default());
    assert!(matches!(
        dispatch(&fs, "vap://mem", &ctx).await,
        Err(PluginError::Forbidden(_))
    ));

    let ctx = ctx_with(vdfs_mkdir::ACTION_KEY);
    assert!(matches!(
        dispatch(&fs, "vap://mem", &ctx).await,
        Err(PluginError::ValidationError(_))
    ));
}

#[tokio::test]
async fn dir_root_is_not_readable() {
    let (fs, _) = fs_roots();
    let ctx = ctx_with(vdfs_read::ACTION_KEY);
    let err = dispatch(&fs, "vap://mem", &ctx).await.unwrap_err();
    assert!(matches!(err, PluginError::Forbidden(_)));
}

// 三条 `move` 用例（同类别转发 / 跨子目录拒绝 / 跨半拒绝）已随移动整条下线删除。
// 下线后它们没有对应的不变式可钉（守卫与操作一起没了），故一并删除——**不要**
// 因为「地址翻译」还想验而把它们改写成别的操作：那三例考的是 move 的地址解析，
// 与 list / stat 的翻译口径无关，后者另有用例。
//
// 但「跨子目录移动」那例顺带覆盖的**另一件事**被单独留了下来（下一个用例）：
// 一个只实现了一部分操作的 provider，其未实现的操作要以 `NotImplemented` 原样
// 穿出门面。那是「新 provider 只要实现一部分就能挂上去」的前提。

/// 「什么都不实现」的 provider：未实现的操作以 `NotImplemented` 原样穿出门面，
/// 不变成内部错误、不 panic。
#[tokio::test]
async fn unimplemented_ops_surface_as_not_implemented() {
    let fs = UnifiedFs::with_physical(
        Some(Arc::new(TestRoot {
            dirs: vec![("bare", Arc::new(Bare) as Arc<dyn Plugin>)],
        })),
        Arc::new(PhysicalFs::new()),
    );
    let ctx = ctx_with(vdfs_stat::ACTION_KEY);
    let err = dispatch(&fs, "vap://bare/x", &ctx).await.unwrap_err();
    let err = plugin_error_as_vdfs(err);
    assert!(matches!(err, VdfsError::NotImplemented), "实际：{err:?}");
}

#[tokio::test]
async fn watch_unwatch_forward_relative_path() {
    let (fs, rec) = fs_roots();
    let watch = ctx_with(vdfs_watch::ACTION_KEY);
    assert!(dispatch(&fs, "vap://mem/sub", &watch).await.is_ok());
    let unwatch = ctx_with(vdfs_unwatch::ACTION_KEY);
    assert!(dispatch(&fs, "vap://mem/sub", &unwatch).await.is_ok());
    assert_eq!(rec.seen(), vec!["sub", "sub"], "provider 收到相对路径");
}

/// 树遍历从虚拟根均匀展开：类别本身也是树的一层
#[tokio::test]
async fn tree_walks_uniformly_from_root() {
    let (fs, _) = fs_roots();
    let ctx = ctx_with(vdfs_tree::Request::default());
    let t = dispatch(&fs, "vap://", &ctx)
        .await
        .unwrap()
        .get::<VdfsTreeResponse>()
        .unwrap();
    let paths: Vec<&str> = t.nodes.iter().map(|n| n.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "vap://mem",
            "vap://mem/a.txt",
            "vap://mem/sub",
            "vap://mem/sub/b.md"
        ]
    );
    assert!(!t.truncated);
}

#[tokio::test]
async fn tree_respects_depth_and_limit() {
    let (fs, _) = fs_roots();

    let ctx = ctx_with(vdfs_tree::Request {
        depth: Some(1),
        limit: None,
    });
    let t = dispatch(&fs, "vap://mem", &ctx)
        .await
        .unwrap()
        .get::<VdfsTreeResponse>()
        .unwrap();
    assert_eq!(
        t.nodes.iter().map(|n| n.path.as_str()).collect::<Vec<_>>(),
        vec!["vap://mem/a.txt", "vap://mem/sub"],
        "depth=1 → 只到直接子节点"
    );

    let ctx = ctx_with(vdfs_tree::Request {
        depth: None,
        limit: Some(2),
    });
    let t = dispatch(&fs, "vap://", &ctx)
        .await
        .unwrap()
        .get::<VdfsTreeResponse>()
        .unwrap();
    assert!(t.truncated);
    assert_eq!(t.nodes.len(), 2);
}

/// 物理半经统一分发读写磁盘：WORKDIR 由 ctx 键透传到物理层
#[tokio::test]
async fn physical_half_reads_and_writes_disk() {
    let dir = std::env::temp_dir().join(format!(
        "symbio-host-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let fs = UnifiedFs::with_protected_roots(None, Vec::new());

    let wctx = ctx_in(&dir);
    wctx.set_payload(vdfs_write::Request {
        content: VdfsContent::text("hi"),
    })
    .unwrap();
    let w = dispatch(&fs, "hello.txt", &wctx)
        .await
        .unwrap()
        .get::<vdfs_write::Response>()
        .unwrap();
    assert!(w.created);
    assert!(dir.join("hello.txt").exists());

    let rctx = ctx_in(&dir);
    rctx.set_payload(vdfs_read::ACTION_KEY).unwrap();
    let c = dispatch(&fs, "hello.txt", &rctx)
        .await
        .unwrap()
        .get::<VdfsContent>()
        .unwrap();
    assert_eq!(c.text.as_deref(), Some("hi"));

    let _ = std::fs::remove_dir_all(&dir);
}

/// 变更事件：门面已把路径补成展示地址，本层**原样透传**（不再换信封）
#[test]
fn change_event_passes_display_paths_through() {
    // 物理半的地址原样保留
    let n = VdfsChange::bare("README.md");
    assert_eq!(n.path, "README.md");
    assert!(n.data.is_none());
}

// ==================== 根解析 ====================

/// 无能力管理器、无父插件 → 统一文件系统仍可用：虚拟层为空、物理层照常
#[tokio::test]
async fn resolve_fs_degrades_to_empty_vfs() {
    let fs = resolve_fs(None, &ctx_empty()).await;

    let data = dispatch(&fs, "vap://", &ctx_with(vdfs_list::Request::default()))
        .await
        .unwrap()
        .get::<vdfs_list::Response>()
        .unwrap();
    assert_eq!(data.path, "vap://");
    assert!(data.items.is_empty(), "虚拟层降级为空目录而非报错");

    // 具体虚拟地址一律 NotFound
    let ctx = ctx_with(vdfs_list::Request::default());
    assert!(matches!(
        dispatch(&fs, "vap://mem", &ctx).await,
        Err(PluginError::NotFound(_))
    ));

    // 物理半不受降级影响（缺 WORKDIR 是接线错误，不是 NotFound）
    let ctx = ctx_with(vdfs_list::Request::default());
    assert!(matches!(
        dispatch(&fs, "", &ctx).await,
        Err(PluginError::InternalError(_))
    ));
}

#[tokio::test]
async fn resolve_fs_carries_host_protected_roots_without_blocking_the_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("workspace");
    let protected = base.join("plugins");
    std::fs::create_dir_all(protected.join("model/p1")).unwrap();
    let manifest = protected.join("model/p1/provider.json");
    std::fs::write(&manifest, r#"{"api_key":"secret"}"#).unwrap();
    std::fs::create_dir_all(base.join("work")).unwrap();
    std::fs::write(base.join("work/notes.md"), "workspace").unwrap();

    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set(WORKDIR, base.to_string_lossy().into_owned());
    ctx.set_raw(
        super::HOST_VDFS_PROTECTED_ROOTS,
        Arc::new(vec![protected.to_string_lossy().into_owned()]),
    );
    ctx.set_payload(vdfs_read::ACTION_KEY).unwrap();
    let fs = resolve_fs(None, &ctx).await;
    let absolute = manifest.to_string_lossy().replace('\\', "/");

    assert!(matches!(
        dispatch(&fs, &absolute, &ctx)
            .await
            .map_err(plugin_error_as_vdfs),
        Err(VdfsError::Forbidden(_))
    ));
    assert!(dispatch(&fs, "work/notes.md", &ctx).await.is_ok());
}

/// `ctx` 已带能力管理器 → 直接读其中的根（LLM 链路）
#[tokio::test]
async fn resolve_fs_prefers_visitor_slot() {
    let rec = Rec::new();
    let visitor: Arc<dyn Registry> = Arc::new(DefaultToolVisitor::new());
    visitor
        .put(CapabilityRow::mount_root(root_with(&rec)))
        .await;

    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set(CAPABILITY_VISITOR, visitor);

    let fs = resolve_fs(None, &ctx).await;
    let data = dispatch(&fs, "vap://mem", &ctx_with(vdfs_list::Request::default()))
        .await
        .unwrap()
        .get::<vdfs_list::Response>()
        .unwrap();
    assert_eq!(data.node.name, "mem");
    assert_eq!(data.items.len(), 2);
}

/// 无能力管理器 → 父插件本身就是虚拟层根（前端链路）
#[tokio::test]
async fn resolve_fs_uses_parent_plugin_as_root() {
    let rec = Rec::new();
    let parent: Arc<dyn Plugin> = root_with(&rec);
    let fs = resolve_fs(Some(&parent), &ctx_empty()).await;

    let items = dispatch(&fs, "vap://", &ctx_with(vdfs_list::Request::default()))
        .await
        .unwrap()
        .get::<vdfs_list::Response>()
        .unwrap()
        .items;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].node.name, "mem");
    assert_eq!(items[0].path, "vap://mem");
}

// ── 截断必须自带续查地址（2026-10-13，`d781a6c7` 号会话）────────────────────
//
// 那次会话一次递归树调用用 500 个配额打根目录，长度被
// `tmp` 这类噪声吃掉大半，`docs/adr` 只剩一个目录节点——回执却只说
// `truncated: true`，没说缺了什么。于是模型开始**猜**文件名（一路猜到 `.md`），
// 132 次「找不到文件」后被用户中止，会话零产出。
//
// 教训：**只声明「被截断了」而不给补全地址，等于把补全交给猜**。

#[tokio::test]
async fn a_truncated_tree_names_what_it_did_not_expand() {
    let (fs, _) = fs_roots();
    // limit=2 ⇒ 只塞得下根层的前两格，其余目录一次都不会被展开
    let ctx = ctx_with(vdfs_tree::Request {
        depth: None,
        limit: Some(2),
    });
    let t = dispatch(&fs, "vap://", &ctx)
        .await
        .unwrap()
        .get::<VdfsTreeResponse>()
        .unwrap();

    assert!(t.truncated, "配额不足 ⇒ 截断");
    assert!(
        !t.pending.is_empty(),
        "截断必须列出没展开的目录——否则调用方只能靠猜去补（`d781a6c7` 就是这么跑飞的）"
    );
    assert!(
        t.message.contains("pending") && t.message.contains("vdfs_list"),
        "message 要指明续查办法（用什么工具、看哪个字段），写着截断两个字不够：{:?}",
        t.message
    );
    assert!(
        !t.message.contains("vdfs_tree"),
        "LLM 树工具已删除，截断提示不得再推荐它：{:?}",
        t.message
    );
    assert!(
        t.message.contains('2'),
        "message 要点出本次配额是多少（知道上限才知道要不要调大）：{:?}",
        t.message
    );
}

/// 反向：没截断时回执不带任何新字段——不截断的输出与改动前逐字一致（零回归面）。
#[tokio::test]
async fn an_untruncated_tree_carries_no_extra_facts() {
    let (fs, _) = fs_roots();
    let ctx = ctx_with(vdfs_tree::Request::default());
    let t = dispatch(&fs, "vap://", &ctx)
        .await
        .unwrap()
        .get::<VdfsTreeResponse>()
        .unwrap();

    assert!(!t.truncated);
    assert!(t.pending.is_empty(), "没截断 ⇒ 没有待续查目录");
    assert!(t.message.is_empty(), "没截断 ⇒ 不啰嗦");
}
