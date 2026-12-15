//! `crates/symbio-plugin-composite/src/vdfs.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。
//!
//! ## 迁移说明（「地址 + 动作」）
//!
//! 旧 `VdfsProvider::dispatch(VdfsContext, path, VdfsRequest)` 已整条下线：动作标识
//! 住 ctx 的 `payload_key()`，载荷住对应契约桶，地址是 `route` 的 `path` 参数。
//! 测试替身因此改实现 `Plugin::route`，按 `payload_key()` 分发并以 `respond` /
//! `respond_empty` 回答；`Plugin::get_vfs_provider` 已删除——「这个子插件有没有
//! VDFS 视图」改由容器发一次 `vdfs.read` 探测（应答即暴露，见 `probe_child`）。
//!
//! 所有断言改走 [`CompositeVdfs::handle`]（`Composite::route` 在 `payload_key`
//! 以 `vdfs.` 起头时转入的同一入口）。三条用例按新机制调整了断言口径，结论不变：
//!
//! - `missing_host_ctx_is_an_internal_error` → `missing_action_is_rejected`：
//!   「宿主句柄」这个概念已不存在；没有动作标记就是未知动作，按 `Invalid` 明确
//!   拒绝，而不是静默返回空树；
//! - `rejects_unknown_dir`：「提示现有目录」的措辞随旧根视图删除，现实现只报
//!   `NotFound`（点名未知的那个目录）；
//! - `guards_self_and_child_dir_roots` 里「自身根不可读」由 `Invalid` 变为
//!   `Forbidden`（与统一文件系统的目录根守卫同口径）。

#[allow(unused_imports)]
// 只为把兄弟插件的工厂注册（inventory）链进本测试二进制，见 Cargo.toml 的 dev-dependencies 注。
use symbio as _;

use super::*;

/// 读回包是**入口信封**（path + node + children）：容器就是访问层，
/// 地址回填与机制动作都在这里完成。测试只关心条目，故取 `children.items`。
fn items_of(resp: PluginPayload) -> Vec<VdfsItem> {
    payload_as::<vdfs_read::Response>(resp)
        .expect("读应答是读回包")
        .children
        .expect("这次读要了 children 面")
        .items
}

/// 同一次读的另外两面：自述恒在 `node`，正文在 `body`。
fn node_of(resp: PluginPayload) -> VdfsNode {
    payload_as::<vdfs_read::Response>(resp)
        .expect("读应答是读回包")
        .node
}

fn body_of(resp: PluginPayload) -> VdfsContent {
    payload_as::<vdfs_read::Response>(resp)
        .expect("读应答是读回包")
        .body
        .expect("这次读要了 body 面")
        .content
}

use indexmap::IndexMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use symbio_plugin_api::collectors::DefaultToolVisitor;
use symbio_plugin_api::testkit::VDFS_KIND_DIR;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::{
    plugin_error_as_vdfs, IntoPayload, PluginInvokeRequest, PluginInvokeRequestExt, PluginPayload,
    PluginSimpleRequest, CAPABILITY_VISITOR,
};

type PluginInvokeResponse = symbio_plugin_api::PluginInvokeResponse<PluginPayload>;

/// 造一个带动作（与可选负载）的调用方上下文。
///
/// 契约形态的 `set_payload` 会一并写入动作标记——所以 `vdfs.read` 的隐藏开关
/// 直接写进 `vdfs_read::Request.with_hidden`，不再有 `VDFS_PARAM_WITH_HIDDEN` 那种
/// 调用级参数袋。
fn ctx_with(payload: impl IntoPayload) -> Arc<dyn PluginInvokeRequest> {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set_payload(payload).unwrap();
    ctx
}

fn ctx_empty() -> Arc<dyn PluginInvokeRequest> {
    Arc::new(PluginSimpleRequest::new(None, None))
}

/// 可信 Manager 语境下的调用上下文（装配动词的授权判据读 `VDFS_CALLER`）。
fn caller_ctx(
    caller: Option<VdfsCaller>,
    payload: impl IntoPayload,
) -> Arc<dyn PluginInvokeRequest> {
    let ctx = ctx_with(payload);
    if let Some(caller) = caller {
        ctx.set(VDFS_CALLER, caller);
    }
    ctx
}

/// 统一分发入口：动作在 ctx 上，地址是参数。
async fn dispatch(
    vdfs: &CompositeVdfs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse {
    vdfs.handle(addr, ctx).await
}

/// 只暴露一个 `a.txt` 的叶子插件。
///
/// 目录名 / 顺序 / 隐藏由**假插件的 meta** 决定；这里的 `route` 只回答自己
/// 子树内的 vdfs 动作——`vdfs.read` 是容器探测「你是否暴露」的唯一判据。
struct LeafPlugin;

#[async_trait::async_trait]
impl Plugin for LeafPlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("leaf", "leaf")
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse {
        match ctx.payload_key().as_deref() {
            // 读一次给齐三面：根是目录（只给 children），叶子给正文。
            Some(vdfs_read::ACTION_KEY) => {
                let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
                let node = if path.is_empty() {
                    VdfsNode::dir("", "leaf", VdfsAccess::LIST_TRAVERSE)
                } else {
                    VdfsNode::file("a.txt", "A", VdfsAccess::READ)
                };
                let caps = node.access;
                let mut out = vdfs_read::Response::at(path.clone(), node);
                if req.wants(vdfs_read::Face::Children, caps) {
                    out.children = Some(vdfs_read::Children::of(vec![VdfsItem::new(
                        VdfsNode::file("a.txt", "A", VdfsAccess::READ),
                    )]));
                }
                if req.wants(vdfs_read::Face::Body, caps) {
                    out.body = Some(vdfs_read::Body::of(VdfsContent::text(format!(
                        "leaf:{path}"
                    ))));
                }
                respond(&out)
            }
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}

/// 假子插件：自述来自 meta，vdfs 动作由自己应答（不再经 `get_vfs_provider`）。
struct FakeChild {
    dir: &'static str,
    label: &'static str,
    order: i32,
    hidden: bool,
}

#[async_trait::async_trait]
impl Plugin for FakeChild {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new(self.dir, self.label)
            .with_order(self.order)
            .with_hidden(self.hidden)
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse {
        match ctx.payload_key().as_deref() {
            // 容器经 `probe_child` 发这一条来判断「是否有 VDFS 视图」，并取回 new_type。
            // 读一次给齐三面：目录根只给 `children`（没有 `r` 位，正文面自然不给），
            // 叶子给自述 + 正文。
            Some(vdfs_read::ACTION_KEY) => {
                let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
                let node = if path.is_empty() {
                    let mut n = VdfsNode::dir(self.dir, self.label, VdfsAccess::LIST_TRAVERSE);
                    n.hidden = self.hidden;
                    n
                } else {
                    VdfsNode::file("a.txt", "A", VdfsAccess::READ)
                };
                let caps = node.access;
                let mut out = vdfs_read::Response::at(path.clone(), node);
                if req.wants(vdfs_read::Face::Children, caps) {
                    out.children = Some(vdfs_read::Children::of(vec![VdfsItem::new(
                        VdfsNode::file("a.txt", "A", VdfsAccess::READ),
                    )]));
                }
                if req.wants(vdfs_read::Face::Body, caps) {
                    out.body = Some(vdfs_read::Body::of(VdfsContent::text(format!(
                        "leaf:{path}"
                    ))));
                }
                respond(&out)
            }
            // 「目录已存在」是 child 自己的判定——容器不替子插件判类型。
            // 建目录是 `vdfs.write` 的一种载荷（`kind=dir`），不是独立动作。
            Some(vdfs_write::Request::ACTION_KEY) => {
                let req = ctx.payload::<vdfs_write::Request>()?;
                if req.content.is_dir_write() {
                    Err(VdfsError::invalid("目录已存在，无需创建").into())
                } else {
                    // FakeChild 没实现「写正文」：容器照常转发，落到这里
                    Err(VdfsError::NotImplemented.into())
                }
            }
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse {
        Ok(PluginPayload::new(&Vec::<serde_json::Value>::new()))
    }
}

/// 假子插件：把**给定的**插件作为自己的子树转发目标
///
/// 与 [`FakeChild`] 的区别只有一个：那个自带固定叶子行为，这个让测试自带一个
/// 只关心某一两个动作的替身（如「只实现 `write`」的插件）。
struct ProviderChild {
    dir: &'static str,
    provider: Arc<dyn Plugin>,
    icon: Option<&'static str>,
}

#[async_trait::async_trait]
impl Plugin for ProviderChild {
    fn meta(&self) -> PluginMeta {
        let mut meta = PluginMeta::new(self.dir, self.dir);
        if let Some(icon) = self.icon {
            meta = meta.with_icon(icon);
        }
        meta
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse {
        // 自己就是一层薄壳：子树的动作原样交给内置替身（它自己负责相对路径语义）。
        self.provider.clone().route(path, ctx).await
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse {
        Ok(PluginPayload::new(&Vec::<serde_json::Value>::new()))
    }
}

/// 由实例表造一个容器视图——与装配期同形：`PluginRegistry` 持有实例表，
/// 视图只读它（视图本身没有状态）。
///
/// 插件根用**真实缺省根**：这些测试不碰目录（`children_of` 只读实例表），
/// 用不着为了造一棵假的目录树而引入临时目录。
/// 一次性临时插件根（自增序号，供**容器 helper 内部**使用）
///
/// 与文件下方按 `tag` 命名的 [`temp_root`] 并存：那个供用例显式指名（一个 tag 一个
/// 用例），这个供 helper 自动取号——`container()` 被多个用例调用，共用一个 tag 会让
/// 并行测试互删目录。
///
/// 用真实 `homedir` 会让用例随用户环境漂——目录标题现在来自磁盘上的 manifest
/// ，必须由测试自己铺。
fn fresh_root() -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let p = std::env::temp_dir().join(format!(
        "symbio-vdfs-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// 造一份最小 `PLUGIN.yml`：装配方字段 + **身份**（标题即 `label`）
fn put_manifest(root: &Path, dir: &str, title: &str) {
    let d = root.join(dir);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join(symbio_plugin_api::PLUGIN_FILE),
        format!("plugin_provider: {dir}\nplugin_name: {dir}\nplugin_title: {title}\n"),
    )
    .unwrap();
}

fn container_map_at(root: PathBuf, map: IndexMap<String, Arc<dyn Plugin>>) -> CompositeVdfs {
    CompositeVdfs::new(Arc::new(PluginRegistry::with_instances(
        Arc::new(RwLock::new(map)),
        root,
        Vec::new(),
    )))
}

fn container_map(map: IndexMap<String, Arc<dyn Plugin>>) -> CompositeVdfs {
    container_map_at(fresh_root(), map)
}

/// 造容器：临时插件根 + 每个子插件一份带身份的 `PLUGIN.yml`
///
/// 子目录的**标题来自 manifest**，而 `order` / `hidden` 仍来自
/// 假插件的 `meta()`——两类字段两个来源，正是本文件要锁住的契约。
fn container(children: Vec<FakeChild>) -> CompositeVdfs {
    let root = fresh_root();
    let mut map: IndexMap<String, Arc<dyn Plugin>> = IndexMap::new();
    for c in children {
        put_manifest(&root, c.dir, c.label);
        map.insert(c.dir.to_string(), Arc::new(c));
    }
    container_map_at(root, map)
}

/// 只含一个子插件的容器，子插件把 `provider` 暴露在 `dir` 下
fn container_of(dir: &'static str, provider: Arc<dyn Plugin>) -> CompositeVdfs {
    let mut map: IndexMap<String, Arc<dyn Plugin>> = IndexMap::new();
    map.insert(
        dir.to_string(),
        Arc::new(ProviderChild {
            dir,
            provider,
            icon: None,
        }),
    );
    container_map(map)
}

/// 子插件的子目录以**自己 meta 的 name** 作为标题出现在本目录下，并按 order 升序
#[tokio::test]
async fn self_listing_shows_child_dirs_by_registered_name() {
    let vdfs = container(vec![
        FakeChild {
            dir: "alpha",
            label: "甲",
            order: 20,
            hidden: false,
        },
        FakeChild {
            dir: "beta",
            label: "乙",
            order: 10,
            hidden: false,
        },
    ]);

    let items = items_of(
        dispatch(&vdfs, "", &ctx_with(vdfs_read::Request::children_only()))
            .await
            .unwrap(),
    );
    assert_eq!(items.len(), 2);
    assert_eq!(
        items
            .iter()
            .map(|it| it.node.name.as_str())
            .collect::<Vec<_>>(),
        vec!["beta", "alpha"],
        "目录名来自子插件自己的注册；顺序按 meta.order"
    );
    // 容器**就是**访问层：条目地址按请求地址回填（`<请求地址>/<name>`）
    assert!(
        items[0].path.ends_with(&items[0].node.name) && !items[0].path.is_empty(),
        "条目地址由容器按请求地址回填"
    );
    assert_eq!(items[0].node.title, "乙");
    assert_eq!(items[0].node.kind, VDFS_KIND_DIR);

    let root_node = node_of(
        dispatch(&vdfs, "", &ctx_with(vdfs_read::ACTION_KEY))
            .await
            .unwrap(),
    );
    // 节点是纯自述：它不带地址，容器也不知道自己的挂载名
    assert!(root_node.name.is_empty(), "挂载名由使用方在注册时选定");
    assert!(root_node.is_dir());
}

/// 挂载点直接从 `PluginMeta.icon` 发射，也必须经统一规范化；非法值不占 `icon`。
#[tokio::test]
async fn mount_nodes_only_emit_normalized_meta_icons() {
    let mut map: IndexMap<String, Arc<dyn Plugin>> = IndexMap::new();
    map.insert(
        "safe".to_string(),
        Arc::new(ProviderChild {
            dir: "safe",
            provider: Arc::new(LeafPlugin),
            icon: Some(r#"<circle r='10' cy='12' cx='12'/>"#),
        }),
    );
    map.insert(
        "unsafe".to_string(),
        Arc::new(ProviderChild {
            dir: "unsafe",
            provider: Arc::new(LeafPlugin),
            icon: Some(r#"<path onclick="alert(1)"/>"#),
        }),
    );
    let vdfs = container_map(map);

    let items = items_of(
        dispatch(&vdfs, "", &ctx_with(vdfs_read::Request::children_only()))
            .await
            .unwrap(),
    );
    let safe = items.iter().find(|it| it.node.name == "safe").unwrap();
    assert_eq!(
        safe.node.attributes.get("icon").and_then(|v| v.as_str()),
        Some(r#"<circle cx="12" cy="12" r="10"/>"#)
    );
    let unsafe_node = items.iter().find(|it| it.node.name == "unsafe").unwrap();
    assert!(!unsafe_node.node.attributes.contains_key("icon"));
}

/// 挂载点读自身的说明兜底：容器列根时挂载点说明取自 `PLUGIN.yml` 身份；
/// 属主自己的根节点若没写说明，直接读该挂载点也必须看到同一句——否则
/// 「列根有、钻进去没有」，模型刚看到的一句用途在下一步就丢了。
#[tokio::test]
async fn mount_root_read_keeps_manifest_description_when_owner_omits_it() {
    let root = fresh_root();
    let dir = root.join("leaf");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(symbio_plugin_api::PLUGIN_FILE),
        "plugin_provider: leaf\nplugin_name: leaf\nplugin_title: 叶子\nplugin_description: 叶子插件的说明\n",
    )
    .unwrap();
    let mut map: IndexMap<String, Arc<dyn Plugin>> = IndexMap::new();
    map.insert("leaf".to_string(), Arc::new(LeafPlugin));
    let vdfs = container_map_at(root, map);

    let items = items_of(
        dispatch(&vdfs, "", &ctx_with(vdfs_read::Request::children_only()))
            .await
            .unwrap(),
    );
    let listed = items.iter().find(|it| it.node.name == "leaf").unwrap();
    assert_eq!(listed.node.description.as_deref(), Some("叶子插件的说明"));

    let node = node_of(
        dispatch(&vdfs, "leaf", &ctx_with(vdfs_read::Request::node_only()))
            .await
            .unwrap(),
    );
    assert_eq!(
        node.description.as_deref(),
        Some("叶子插件的说明"),
        "挂载点自身的读回包不能把列根时给的说明丢掉"
    );
}

/// 隐藏属性：`meta.hidden` 的子目录不出现在列表里，但**照常可寻址**
///
/// 与文件系统的隐藏属性同义——隐藏只影响列表，不是权限也不是卸载。
#[tokio::test]
async fn hidden_dirs_are_filtered_from_listing_but_still_reachable() {
    let vdfs = container(vec![
        FakeChild {
            dir: "shown",
            label: "看得见",
            order: 1,
            hidden: false,
        },
        FakeChild {
            dir: "masked",
            label: "看不见",
            order: 2,
            hidden: true,
        },
    ]);

    // 列表里只有未隐藏的那个
    let root = items_of(
        dispatch(&vdfs, "", &ctx_with(vdfs_read::Request::children_only()))
            .await
            .unwrap(),
    );
    assert_eq!(
        root.iter()
            .map(|it| it.node.name.as_str())
            .collect::<Vec<_>>(),
        vec!["shown"]
    );

    // 发现用（按 kind 认段名）带开关：隐藏节点回到清单里——导航看不见的，发现看得见
    let named = items_of(
        dispatch(
            &vdfs,
            "",
            &ctx_with(vdfs_read::Request {
                with_hidden: true,
                ..Default::default()
            }),
        )
        .await
        .unwrap(),
    );
    assert_eq!(
        named
            .iter()
            .map(|it| it.node.name.as_str())
            .collect::<Vec<_>>(),
        vec!["shown", "masked"]
    );

    // 但按路径 stat 照常命中，且**如实报告**隐藏属性
    let n = node_of(
        dispatch(&vdfs, "masked", &ctx_with(vdfs_read::ACTION_KEY))
            .await
            .unwrap(),
    );
    assert_eq!(n.name, "masked");
    assert_eq!(n.title, "看不见");
    assert!(n.hidden, "stat 不该替消费者隐瞒属性");

    // 子树内容也照常可读
    let items = items_of(
        dispatch(
            &vdfs,
            "masked",
            &ctx_with(vdfs_read::Request::children_only()),
        )
        .await
        .unwrap(),
    );
    assert_eq!(items[0].node.name, "a.txt");
    assert!(
        items[0].path.ends_with("a.txt") && !items[0].path.is_empty(),
        "条目地址由容器按请求地址回填"
    );
}

/// 隐藏属性是机制级的：子插件交回来的 `list` 里标了 `hidden` 的条目同样不出现
///
/// 回归「裸清单」一侧（子插件回答 `Vec<VdfsItem>`，容器负责过滤）；入口信封
/// 一侧的透传见 [`child_list_envelope_is_forwarded_verbatim`]。
#[tokio::test]
async fn hidden_children_from_any_provider_are_filtered() {
    struct MixedPlugin;

    #[async_trait::async_trait]
    impl Plugin for MixedPlugin {
        fn meta(&self) -> PluginMeta {
            PluginMeta::new("mixed", "mixed")
        }

        async fn route(
            self: Arc<Self>,
            _path: String,
            ctx: Arc<dyn PluginInvokeRequest>,
        ) -> PluginInvokeResponse {
            match ctx.payload_key().as_deref() {
                Some(vdfs_read::ACTION_KEY) => {
                    let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
                    let node = VdfsNode::dir("mixed", "mixed", VdfsAccess::LIST_TRAVERSE);
                    let caps = node.access;
                    let mut out = vdfs_read::Response::at(String::new(), node);
                    if req.wants(vdfs_read::Face::Children, caps) {
                        let mut masked = VdfsNode::file("secret.txt", "内部", VdfsAccess::READ);
                        masked.hidden = true;
                        out.children = Some(vdfs_read::Children::of(vec![
                            VdfsItem::new(VdfsNode::file("a.txt", "A", VdfsAccess::READ)),
                            VdfsItem::new(masked),
                        ]));
                    }
                    respond(&out)
                }
                _ => Err(VdfsError::NotImplemented.into()),
            }
        }
    }

    let vdfs = container_of("mixed", Arc::new(MixedPlugin));
    let items = items_of(
        dispatch(
            &vdfs,
            "mixed",
            &ctx_with(vdfs_read::Request::children_only()),
        )
        .await
        .unwrap(),
    );
    assert_eq!(
        items
            .iter()
            .map(|it| it.node.name.as_str())
            .collect::<Vec<_>>(),
        vec!["a.txt"],
        "机制级的隐藏属性与 provider 是谁无关"
    );
}

/// 每个子插件用**独立**收集器：provider 不会张冠李戴
#[tokio::test]
async fn per_child_collection_keeps_ownership() {
    let vdfs = container(vec![
        FakeChild {
            dir: "alpha",
            label: "甲",
            order: 1,
            hidden: false,
        },
        FakeChild {
            dir: "beta",
            label: "乙",
            order: 2,
            hidden: false,
        },
    ]);
    let dirs = vdfs.children_of(&ctx_empty()).await.unwrap();

    for (dir, label) in [("alpha", "甲"), ("beta", "乙")] {
        let (name, p) = dirs.iter().find(|(n, _)| n == dir).expect("该子目录应存在");
        assert_eq!(name, dir);
        assert_eq!(p.meta().name, label, "插件与目录名一一对应");
    }
}

/// 子插件各以**挂载名**作为目录名出现：两个不同挂载名的插件各自一个目录，
/// 不合并（目录名唯一性由容器实例表的键保证）。列表顺序按 meta.order 升序。
#[tokio::test]
async fn distinct_mount_names_each_get_a_dir() {
    let mut map: IndexMap<String, Arc<dyn Plugin>> = IndexMap::new();
    map.insert(
        "plugin_a".to_string(),
        Arc::new(FakeChild {
            dir: "a",
            label: "甲",
            order: 2,
            hidden: false,
        }),
    );
    map.insert(
        "plugin_b".to_string(),
        Arc::new(FakeChild {
            dir: "b",
            label: "乙",
            order: 1,
            hidden: false,
        }),
    );
    let vdfs = container_map(map);

    let dirs = vdfs.children_of(&ctx_empty()).await.unwrap();
    assert_eq!(dirs.len(), 2, "两个不同挂载名 → 两个目录");
    // 顺序按 meta.order：plugin_b(1) 先于 plugin_a(2)
    assert_eq!(dirs[0].0, "plugin_b");
    assert_eq!(dirs[0].1.meta().name, "乙");
    assert_eq!(dirs[1].0, "plugin_a");
    assert_eq!(dirs[1].1.meta().name, "甲");

    let root = items_of(
        dispatch(&vdfs, "", &ctx_with(vdfs_read::Request::children_only()))
            .await
            .unwrap(),
    );
    assert_eq!(root.len(), 2);
}

/// 子树内的路径被拆回相对路径交给叶子插件；返回项**不带地址**，
/// 由访问层按请求地址回填（本层不知道自己被挂在哪里）
#[tokio::test]
async fn delegates_relative_path_and_leaves_address_to_the_host() {
    let vdfs = container(vec![FakeChild {
        dir: "alpha",
        label: "甲",
        order: 1,
        hidden: false,
    }]);

    let items = items_of(
        dispatch(
            &vdfs,
            "alpha",
            &ctx_with(vdfs_read::Request::children_only()),
        )
        .await
        .unwrap(),
    );
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].node.name, "a.txt", "provider 交回的是相对形态");
    assert!(
        items[0].path.ends_with("a.txt") && !items[0].path.is_empty(),
        "相对名由容器补成完整地址"
    );

    let c = body_of(
        dispatch(&vdfs, "alpha/a.txt", &ctx_with(vdfs_read::ACTION_KEY))
            .await
            .unwrap(),
    );
    assert_eq!(
        c.text.as_deref(),
        Some("leaf:a.txt"),
        "provider 收到的是相对路径"
    );
}

/// 无子插件 → 空树（自身目录仍可列出）
#[tokio::test]
async fn empty_container_is_an_empty_vfs() {
    let vdfs = container(Vec::new());
    let items = items_of(
        dispatch(&vdfs, "", &ctx_with(vdfs_read::Request::children_only()))
            .await
            .unwrap(),
    );
    assert!(items.is_empty());
    let n = node_of(
        dispatch(&vdfs, "", &ctx_with(vdfs_read::ACTION_KEY))
            .await
            .unwrap(),
    );
    assert!(n.name.is_empty(), "容器不知道自己的挂载名");
}

/// 自身目录与子目录的守卫：不可读 / 移，mkdir 报已存在
///
/// ⚠️ **写不在此列**：写子目录根 = 写在**挂载点目录自身**上，那是「新建」的
/// 机制形态（使用方只说建在哪个目录，不说叫什么）。容器**不做类型特判**，
/// 一律转发给子插件判定——这里 `FakeChild` 没实现 `write`，
/// 所以落到 `NotImplemented`，而不是容器自己抛 `Forbidden`。
///
/// ⚠️ **删也不在此列**：「删掉这个目录」与「卸载这个插件」是同一件事，容器把它
/// 转给注册表执行（见 [`deleting_child_dir_root_uninstalls_the_plugin`]）。
#[tokio::test]
async fn guards_self_and_child_dir_roots() {
    let vdfs = container(vec![FakeChild {
        dir: "alpha",
        label: "甲",
        order: 1,
        hidden: false,
    }]);

    // 「目录自身不可读」在合读后**不再是报错**：读一次照样给自述与子项，只是没有
    // 正文面——目录没有可读的字节，这一面就是不给（`parts` 只能收窄，不发明）。
    let dir_root = payload_as::<vdfs_read::Response>(
        dispatch(&vdfs, "alpha", &ctx_with(vdfs_read::ACTION_KEY))
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(dir_root.body.is_none(), "目录根没有正文面");
    assert!(dir_root.node.is_dir());
    assert!(
        plugin_error_as_vdfs(
            dispatch(
                &vdfs,
                "alpha",
                &ctx_with(vdfs_write::Request {
                    content: VdfsContent::text("x")
                })
            )
            .await
            .map(|_| ())
            .unwrap_err()
        )
        .is_not_implemented(),
        "容器不替子插件判「目录自身能不能写」，只转发"
    );
    assert!(matches!(
        plugin_error_as_vdfs(
            dispatch(
                &vdfs,
                "alpha",
                &ctx_with(vdfs_write::Request {
                    content: VdfsContent::dir()
                })
            )
            .await
            .map(|_| ())
            .unwrap_err()
        ),
        VdfsError::Invalid(_)
    ));
    // 自身目录：读一次给自述与子项（左栏就靠它），但没有正文面——容器根是目录。
    let own = payload_as::<vdfs_read::Response>(
        dispatch(&vdfs, "", &ctx_with(vdfs_read::ACTION_KEY))
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(own.node.is_dir(), "容器根是目录");
    assert!(own.children.is_some(), "自身目录可列");
    assert!(own.body.is_none(), "容器根没有正文面");
}

// ==================== 子目录根的删除 = 卸载 ====================

/// 装配面的安装 / 启停 / 卸载只接受可信 Manager；普通读取不受影响。
#[tokio::test]
async fn plugin_assembly_verbs_require_a_trusted_manager() {
    let root = temp_root("assembly-authz");
    put_manifest(&root, "alpha", "甲");
    let mut map: IndexMap<String, Arc<dyn Plugin>> = IndexMap::new();
    map.insert(
        "alpha".to_string(),
        Arc::new(FakeChild {
            dir: "alpha",
            label: "甲",
            order: 1,
            hidden: false,
        }),
    );
    let vdfs = CompositeVdfs::new(Arc::new(PluginRegistry::with_instances(
        Arc::new(RwLock::new(map)),
        root.clone(),
        Vec::new(),
    )));

    for caller in [None, Some(symbio_plugin_api::VdfsCaller::Model)] {
        assert!(matches!(
            plugin_error_as_vdfs(
                dispatch(&vdfs, "alpha", &caller_ctx(caller, vdfs_delete::ACTION_KEY))
                    .await
                    .map(|_| ())
                    .unwrap_err()
            ),
            VdfsError::Forbidden(_)
        ));
        for error in [
            dispatch(
                &vdfs,
                "",
                &caller_ctx(
                    caller,
                    plugin_registry::enable::Request {
                        name: "alpha".into(),
                    },
                ),
            )
            .await,
            dispatch(
                &vdfs,
                "",
                &caller_ctx(
                    caller,
                    plugin_registry::disable::Request {
                        name: "alpha".into(),
                    },
                ),
            )
            .await,
        ] {
            assert!(matches!(
                plugin_error_as_vdfs(error.map(|_| ()).unwrap_err()),
                VdfsError::Forbidden(_)
            ));
        }
        assert!(matches!(
            plugin_error_as_vdfs(
                dispatch(
                    &vdfs,
                    "",
                    &caller_ctx(
                        caller,
                        vdfs_write::Request {
                            content: VdfsContent::text("{}").with_create(),
                        }
                    ),
                )
                .await
                .map(|_| ())
                .unwrap_err()
            ),
            VdfsError::Forbidden(_)
        ));
        assert!(root.join("alpha").exists());
    }
    assert!(dispatch(
        &vdfs,
        "alpha/a.txt",
        &caller_ctx(
            Some(symbio_plugin_api::VdfsCaller::Manager),
            vdfs_read::ACTION_KEY
        ),
    )
    .await
    .is_ok());
    let _ = std::fs::remove_dir_all(&root);
}

/// 一次性临时插件根（目录名带进程号，避免并行测试互相踩）
fn temp_root(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("symbio-composite-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// 删子目录根 = **卸载**：容器不再自己拦，而是转给注册表——插件目录随之消失。
///
/// 判据是「插件目录存在与否」而不是「资源树里有没有它」（见 `registry.rs`）：
/// 所以卸载就是一次整棵子树的删除，没有可选的深度。
#[tokio::test]
async fn deleting_child_dir_root_uninstalls_the_plugin() {
    let root = temp_root("uninstall");
    std::fs::create_dir_all(root.join("alpha")).unwrap();
    std::fs::write(
        root.join("alpha").join(symbio_plugin_api::PLUGIN_FILE),
        r#"{"plugin_provider": "alpha"}"#,
    )
    .unwrap();

    let mut map: IndexMap<String, Arc<dyn Plugin>> = IndexMap::new();
    map.insert(
        "alpha".to_string(),
        Arc::new(FakeChild {
            dir: "alpha",
            label: "甲",
            order: 1,
            hidden: false,
        }),
    );
    let vdfs = CompositeVdfs::new(Arc::new(PluginRegistry::with_instances(
        Arc::new(RwLock::new(map)),
        root.clone(),
        Vec::new(),
    )));

    dispatch(
        &vdfs,
        "alpha",
        &caller_ctx(
            Some(symbio_plugin_api::VdfsCaller::Manager),
            vdfs_delete::ACTION_KEY,
        ),
    )
    .await
    .unwrap();
    assert!(!root.join("alpha").exists(), "卸载 = 删掉插件目录");

    let _ = std::fs::remove_dir_all(&root);
}

/// 有插件目录、但实例表里没有它（装配失败 / 停用 / 旧版残留）时照样能卸载。
/// 卸载按目录存在判，不能先被 `resolve` 的已挂载实例表挡成「目录不存在」。
#[tokio::test]
async fn deleting_unmounted_plugin_dir_uninstalls_it() {
    let root = temp_root("uninstall-unmounted");
    std::fs::create_dir_all(root.join("alpha")).unwrap();
    std::fs::write(
        root.join("alpha").join(symbio_plugin_api::PLUGIN_FILE),
        r#"{"plugin_provider": "alpha"}"#,
    )
    .unwrap();

    // 实例表为空：目录存在但没有挂载实例
    let vdfs = CompositeVdfs::new(Arc::new(PluginRegistry::with_instances(
        Arc::new(RwLock::new(IndexMap::new())),
        root.clone(),
        Vec::new(),
    )));

    dispatch(
        &vdfs,
        "alpha",
        &caller_ctx(
            Some(symbio_plugin_api::VdfsCaller::Manager),
            vdfs_delete::ACTION_KEY,
        ),
    )
    .await
    .unwrap();
    assert!(
        !root.join("alpha").exists(),
        "有目录但没挂上，也必须能从管理页卸载"
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// 写在挂载点目录自身：`rel` 原样（空串）转发；回执里只有**名字**，没有地址
///
/// 「新建 = 写目录自身」在容器层唯一要做的事就是转发——新条目落在哪，由调用方拿
/// 自己的请求地址 + 回执里的名字拼出来（见 `vdfs_write::Response::name`）。容器不再
/// 替子插件拼前缀：它连自己挂在哪里都不知道。
#[tokio::test]
async fn dir_root_write_is_forwarded_verbatim() {
    /// 支持「无名字新建」的假插件：只记录收到的 `rel`，返回自己生成的名字
    struct RootWritablePlugin;

    #[async_trait::async_trait]
    impl Plugin for RootWritablePlugin {
        fn meta(&self) -> PluginMeta {
            PluginMeta::new("rw", "rw")
        }

        async fn route(
            self: Arc<Self>,
            path: String,
            ctx: Arc<dyn PluginInvokeRequest>,
        ) -> PluginInvokeResponse {
            match ctx.payload_key().as_deref() {
                Some(vdfs_write::Request::ACTION_KEY) => {
                    let _req: vdfs_write::Request = ctx.payload()?;
                    assert_eq!(path, "", "容器必须原样转发空 rel，而不是替子插件拼名字");
                    respond(&vdfs_write::Response {
                        adr: None,
                        name: Some("generated-1".to_string()),
                        created: true,
                    })
                }
                Some(vdfs_read::ACTION_KEY) => {
                    respond(&VdfsNode::dir("rw", "rw", VdfsAccess::LIST_TRAVERSE))
                }
                _ => Err(VdfsError::NotImplemented.into()),
            }
        }
    }

    let vdfs = container_of("rw", Arc::new(RootWritablePlugin));
    let r = payload_as::<vdfs_write::Response>(
        dispatch(
            &vdfs,
            "rw",
            &ctx_with(vdfs_write::Request {
                content: VdfsContent::text("{}").with_create(),
            }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert!(r.created);
    assert_eq!(
        r.name.as_deref(),
        Some("generated-1"),
        "匿名写只交回名字；地址由调用方用请求地址拼"
    );
}

/// 读回的内容**不带地址**：内容总是「请求的那个节点」的内容
///
/// 三个 form 型插件（model / mcp / skill）的 `read` 都把内容原样交回
/// （`VdfsContent::text(…)`）。地址在请求里已经有了，回显没有信息量——从前容器
/// 还替它们补前缀，那是「内容自带地址」时代的遗留。
#[tokio::test]
async fn read_content_carries_no_address() {
    struct EchoContentPlugin;

    #[async_trait::async_trait]
    impl Plugin for EchoContentPlugin {
        fn meta(&self) -> PluginMeta {
            PluginMeta::new("echo", "echo")
        }

        async fn route(
            self: Arc<Self>,
            _path: String,
            ctx: Arc<dyn PluginInvokeRequest>,
        ) -> PluginInvokeResponse {
            match ctx.payload_key().as_deref() {
                Some(vdfs_read::ACTION_KEY) => {
                    let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
                    let node = VdfsNode::file("item.json", "item.json", VdfsAccess::READ);
                    let caps = node.access;
                    let mut out = vdfs_read::Response::at(String::new(), node);
                    if req.wants(vdfs_read::Face::Body, caps) {
                        out.body = Some(vdfs_read::Body::of(VdfsContent::text("{}")));
                    }
                    respond(&out)
                }
                _ => Err(VdfsError::NotImplemented.into()),
            }
        }
    }

    let vdfs = container_of("echo", Arc::new(EchoContentPlugin));
    let c = symbio_plugin_api::vdfs_body_of(
        dispatch(&vdfs, "echo/item.json", &ctx_with(vdfs_read::ACTION_KEY))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(c.text.as_deref(), Some("{}"));
}

/// 未知目录明确报错
#[tokio::test]
async fn rejects_unknown_dir() {
    let vdfs = container(vec![
        FakeChild {
            dir: "alpha",
            label: "甲",
            order: 1,
            hidden: false,
        },
        FakeChild {
            dir: "beta",
            label: "乙",
            order: 2,
            hidden: false,
        },
    ]);

    let err = plugin_error_as_vdfs(
        dispatch(
            &vdfs,
            "nope",
            &ctx_with(vdfs_read::Request::children_only()),
        )
        .await
        .map(|_| ())
        .unwrap_err(),
    );
    assert!(matches!(err, VdfsError::NotFound(_)));
    // 旧实现会在这里顺带列出已有目录；现在的 `forward` 只点名未知的那一个。
    assert!(err.to_string().contains("nope"), "提示未知的目录名");
}

/// 没有动作标记 = 不是 vdfs 调用（路由误入）→ 明确报错而非静默空树
///
/// 旧版这里测的是「缺宿主句柄 → INTERNAL_ERROR」；「宿主句柄」随旧 VDFS 接口
/// 下线，等价的不变式变成「没有动作就不知道要做什么，必须拒绝」。
#[tokio::test]
async fn missing_action_is_rejected() {
    let vdfs = container(Vec::new());
    // Ok 侧不可 `Debug`，故用 `.map(|_| ())` 再 `unwrap_err`
    let err = plugin_error_as_vdfs(
        dispatch(&vdfs, "chat/send", &ctx_empty())
            .await
            .map(|_| ())
            .unwrap_err(),
    );
    assert!(matches!(err, VdfsError::NotFound(_)));
    let err = plugin_error_as_vdfs(
        dispatch(&vdfs, "", &ctx_empty())
            .await
            .map(|_| ())
            .unwrap_err(),
    );
    assert!(matches!(err, VdfsError::Invalid(_)));
}

// ==================== 嵌套装配：多段注册名 ====================
//
// 子智能体子树里的 provider 经 子智能体插件的作用域代理（SubAgentVisitor）
// 以 **多段名** 注册进系统容器：`agent/<智能体名>/<name>`。这里的测试
// 用合成多段名模拟该形态，钉住三件事：可寻址（resolve 最长前缀）、
// 派发期父地址 = 完整挂载点、根清单的呈现形态。

/// 回声插件：`read` 返回 `<标签>:<父地址>/<path>`，同时验证两件事——
/// 收到的地址是子树相对路径、上下文父地址已被派发改写为完整挂载点。
struct EchoPlugin {
    label: &'static str,
}

#[async_trait::async_trait]
impl Plugin for EchoPlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("echo", "echo")
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse {
        match ctx.payload_key().as_deref() {
            Some(vdfs_read::ACTION_KEY) => {
                let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
                let node = VdfsNode::file("echo", "echo", VdfsAccess::READ);
                let caps = node.access;
                let mut out = vdfs_read::Response::at(path.clone(), node);
                if req.wants(vdfs_read::Face::Body, caps) {
                    let parent = ctx.get(VDFS_PARENT_ADDR).unwrap_or_default();
                    out.body = Some(vdfs_read::Body::of(VdfsContent::text(format!(
                        "{}:{parent}/{path}",
                        self.label
                    ))));
                }
                respond(&out)
            }
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}

/// 子插件直接在自己的 `route` 上应答 vdfs 动作（系统链路）；
/// 目录名 = 实例表的挂载名；与 LLM 链路经 `Registry` 收集互不干扰。
#[tokio::test]
async fn sub_provider_served_via_route() {
    let mut map: IndexMap<String, Arc<dyn Plugin>> = IndexMap::new();
    map.insert(
        "agent".to_string(),
        Arc::new(ProviderChild {
            dir: "agent",
            provider: Arc::new(EchoPlugin { label: "outer" }),
            icon: None,
        }),
    );
    let vdfs = container_map(map);

    // 子插件以挂载名 "agent" 成为目录（`children_of` 只读实例表）
    let dirs = vdfs.children_of(&ctx_empty()).await.unwrap();
    assert_eq!(dirs.len(), 1);
    assert_eq!(dirs[0].0, "agent");
    assert_eq!(dirs[0].1.meta().name, "agent");

    // 经组合视图读子插件：父地址续接、相对路径透传
    let c = body_of(
        dispatch(&vdfs, "agent/x/f.md", &ctx_with(vdfs_read::ACTION_KEY))
            .await
            .unwrap(),
    );
    let text = c.text.as_deref().unwrap();
    assert!(text.starts_with("outer:"), "挂载名命中: {text}");
    assert!(
        text.ends_with("/agent/x/f.md"),
        "父地址 + 相对路径 = 完整挂载点地址（根名无关）: {text}"
    );
}

// ==================== 条目地址不在本层回填 ====================
//
// 地址是「某一份列表」给条目的定位，按 `<请求地址>/<name>` 推导即可，由**访问层**
// 统一回填（`crates/symbio-plugin-vdfs/src/actions.rs::fill_paths`）。容器**不碰**它——它连自己挂在
// 哪里都不知道，自己填必然缺前缀（嵌套时就是缺外层那一段）。
//
// 子 provider 只在「地址推不出来」时才自己填（`VdfsItem::path`，如设置页条目
// 指向另一个挂载点）；那种地址只有拥有者知道，分发层**原样透出**。

/// 显式给了地址的插件（模拟「地址跨挂载点」的设置页条目）
struct ExplicitPather;

#[async_trait::async_trait]
impl Plugin for ExplicitPather {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("outer", "outer")
    }

    async fn route(
        self: Arc<Self>,
        _path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse {
        match ctx.payload_key().as_deref() {
            Some(vdfs_read::ACTION_KEY) => {
                let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
                let node = VdfsNode::dir("outer", "outer", VdfsAccess::LIST_TRAVERSE);
                let caps = node.access;
                let mut out = vdfs_read::Response::at(String::new(), node);
                if req.wants(vdfs_read::Face::Children, caps) {
                    out.children = Some(vdfs_read::Children::of(vec![VdfsItem::new(
                        VdfsNode::dir("inner", "内层", VdfsAccess::LIST),
                    )
                    .with_path("elsewhere/inner")]));
                }
                respond(&out)
            }
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}

/// 未填地址的插件（常态：地址由分发层推导）
struct BlankPather;

#[async_trait::async_trait]
impl Plugin for BlankPather {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("outer", "outer")
    }

    async fn route(
        self: Arc<Self>,
        _path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse {
        match ctx.payload_key().as_deref() {
            Some(vdfs_read::ACTION_KEY) => {
                let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
                let node = VdfsNode::dir("outer", "outer", VdfsAccess::LIST_TRAVERSE);
                let caps = node.access;
                let mut out = vdfs_read::Response::at(String::new(), node);
                if req.wants(vdfs_read::Face::Children, caps) {
                    out.children = Some(vdfs_read::Children::of(vec![VdfsItem::new(
                        VdfsNode::dir("inner", "内层", VdfsAccess::LIST),
                    )]));
                }
                respond(&out)
            }
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}

#[tokio::test]
async fn container_fills_item_addresses_from_provider_or_request() {
    // ① 未填 → 容器按请求地址回填（`<请求地址>/<name>`）
    let vdfs = container_of("outer", Arc::new(BlankPather));
    let items = items_of(
        dispatch(
            &vdfs,
            "outer",
            &ctx_with(vdfs_read::Request::children_only()),
        )
        .await
        .unwrap(),
    );
    assert!(
        items.iter().all(|it| !it.path.is_empty()),
        "容器按请求地址回填条目地址"
    );

    // ② 自己填过 → 原样透出（「地址推不出来」的条目，只有拥有者知道）
    let vdfs = container_of("outer", Arc::new(ExplicitPather));
    let items = items_of(
        dispatch(
            &vdfs,
            "outer",
            &ctx_with(vdfs_read::Request::children_only()),
        )
        .await
        .unwrap(),
    );
    assert_eq!(
        items.iter().map(|it| it.path.as_str()).collect::<Vec<_>>(),
        vec!["elsewhere/inner"],
        "拥有者显式给的地址不被改写"
    );
}

/// 子插件回答**入口信封**（`vdfs_read::Response`）时，容器原样透传。
///
/// 回归 `vdfs.rs::forward` 的形状分流：信封是对象（`path` + `node` + `items`），
/// 隐藏过滤由入口插件自己完成；容器若把信封当裸清单解析，就成了「map 当
/// sequence」——报错或丢字段。这里钉住「不被二次加工」。
#[tokio::test]
async fn child_list_envelope_is_forwarded_verbatim() {
    struct EnvelopePlugin;

    #[async_trait::async_trait]
    impl Plugin for EnvelopePlugin {
        fn meta(&self) -> PluginMeta {
            PluginMeta::new("env", "env")
        }

        async fn route(
            self: Arc<Self>,
            _path: String,
            ctx: Arc<dyn PluginInvokeRequest>,
        ) -> PluginInvokeResponse {
            match ctx.payload_key().as_deref() {
                Some(vdfs_read::ACTION_KEY) => respond(&vdfs_read::Response {
                    path: "env/sub".to_string(),
                    node: VdfsNode::dir("sub", "子目录", VdfsAccess::LIST),
                    children: Some(vdfs_read::Children::of(vec![VdfsItem::new(
                        VdfsNode::file("b.md", "B", VdfsAccess::READ),
                    )
                    .with_path("env/sub/b.md")])),
                    body: None,
                }),
                _ => Err(VdfsError::NotImplemented.into()),
            }
        }
    }

    let vdfs = container_of("env", Arc::new(EnvelopePlugin));
    let data = payload_as::<vdfs_read::Response>(
        dispatch(
            &vdfs,
            "env/sub",
            &ctx_with(vdfs_read::Request::children_only()),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        data.path,
        display("env/sub"),
        "入口地址按请求地址回填：子插件不知道自己被挂在哪"
    );
    assert_eq!(data.node.name, "sub");
    let items = data.children.expect("要了 children 面").items;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].node.name, "b.md");
    assert_eq!(
        items[0].path, "env/sub/b.md",
        "已有地址原样保留，容器不重写"
    );
}

/// 子插件在配置声明通道里看到的两个关键词（能力收集器 / 配置收集器）
struct ProbeChild {
    seen: Arc<std::sync::Mutex<(bool, bool)>>,
}

#[async_trait::async_trait]
impl Plugin for ProbeChild {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("probe", "探针")
    }

    async fn route(
        self: Arc<Self>,
        _path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse {
        match ctx.payload_key().as_deref() {
            Some(vdfs_read::ACTION_KEY) => {
                let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
                let node = VdfsNode::dir("probe", "探针", VdfsAccess::LIST_TRAVERSE);
                let caps = node.access;
                let mut out = vdfs_read::Response::at(String::new(), node);
                if req.wants(vdfs_read::Face::Children, caps) {
                    out.children = Some(vdfs_read::Children::of(Vec::new()));
                }
                respond(&out)
            }
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }

    async fn traverse(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse {
        if path == TRAVERSE_AVAILABLE_TOOLS {
            *self.seen.lock().unwrap() = (
                ctx.get(CAPABILITY_VISITOR).is_some(),
                ctx.get(CONFIGURABLE_VISITOR).is_some(),
            );
        }
        Ok(PluginPayload::new(&Vec::<serde_json::Value>::new()))
    }
}

/// 配置声明通道是**隔离**的：宿主请求挂着能力收集器时，子插件不得在配置广播里
/// 看到它——否则一次 VDFS 派发就会重跑完整能力收集（agent 子树会以缺失的父地址
/// 拼出错误提示词地址，T57 回归）。
#[tokio::test]
async fn config_broadcast_carries_no_capability_visitor() {
    let seen = Arc::new(std::sync::Mutex::new((false, false)));
    let mut map: IndexMap<String, Arc<dyn Plugin>> = IndexMap::new();
    map.insert(
        "probe".to_string(),
        Arc::new(ProbeChild { seen: seen.clone() }),
    );
    let vdfs = container_map(map);

    // 配置广播发生在 `children_of`（根 list 才会走到它）；能力收集器挂在
    // 宿主请求上，容器必须用干净子上下文发广播。
    let ctx = ctx_with(vdfs_read::Request::children_only());
    let capabilities: Arc<dyn Registry> = Arc::new(DefaultToolVisitor::new());
    ctx.set(CAPABILITY_VISITOR, capabilities);

    let _ = dispatch(&vdfs, "", &ctx).await.unwrap();

    let (has_capability, has_configurable) = *seen.lock().unwrap();
    assert!(!has_capability, "配置通道不得携带能力收集器");
    assert!(has_configurable, "配置通道必须携带配置收集器");
}
