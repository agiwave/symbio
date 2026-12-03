//! `crates/symbio-plugin-vdfs/src/fs.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;

use async_trait::async_trait;
use std::path::Path;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_watch;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    payload_as, plugin_error_as_vdfs, respond_empty, ActionRequest, IntoPayload,
    PluginInvokeRequest, PluginInvokeRequestExt, PluginMeta, PluginSimpleRequest, VdfsContent,
    VDFS_PARENT_ADDR, WORKDIR,
};

type Ctx = Arc<dyn PluginInvokeRequest>;
type Resp = PluginInvokeResponse<PluginPayload>;

/// key-only 动作（stat / read / watch / …）的门面调用：动作标识写进标记桶
async fn call_key<T>(fs: &UnifiedFs, addr: &str, action: &'static str) -> VdfsResult<T>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Clone + Send + Sync + 'static,
{
    let ctx: Ctx = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set_payload(action).unwrap();
    let resp = fs
        .call(action, addr, &ctx)
        .await
        .map_err(plugin_error_as_vdfs)?;
    payload_as(resp)
}

/// 带负载动作（vdfs_list::Request / vdfs_write::Request 等）的门面调用：
/// 动作标识与载荷一次写进 ctx，动作名从契约类型上拿（`ActionRequest::ACTION_KEY`）
async fn call_req<T, P>(fs: &UnifiedFs, addr: &str, payload: P) -> VdfsResult<T>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Clone + Send + Sync + 'static,
    P: ActionRequest + IntoPayload,
{
    let ctx: Ctx = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set_payload(payload).unwrap();
    let resp = fs
        .call(P::ACTION_KEY, addr, &ctx)
        .await
        .map_err(plugin_error_as_vdfs)?;
    payload_as(resp)
}

/// 记录收到路径与形状的虚拟层替身
struct V {
    seen: std::sync::Mutex<Vec<String>>,
    parents: std::sync::Mutex<Vec<String>>,
}

impl V {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            seen: std::sync::Mutex::new(Vec::new()),
            parents: std::sync::Mutex::new(Vec::new()),
        })
    }
    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
    fn parents(&self) -> Vec<String> {
        self.parents.lock().unwrap().clone()
    }
}

/// 树内口径替身：按动作应答（地址只进不猜——route 的 `path` 参数）
#[async_trait]
impl Plugin for V {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("v", "v")
    }

    async fn route(self: Arc<Self>, path: String, ctx: Ctx) -> Resp {
        self.seen.lock().unwrap().push(path.clone());
        self.parents
            .lock()
            .unwrap()
            .push(ctx.get(VDFS_PARENT_ADDR).unwrap_or_default());
        match ctx.payload_key().as_deref() {
            Some(vdfs_list::Request::ACTION_KEY) => {
                let n = VdfsNode::dir("agent", "会话", VdfsAccess::dir(true, true));
                // 替身按**树内口径**给出条目地址——门面负责翻回展示口径
                respond(&vec![VdfsItem::new(n).with_path("agent")])
            }
            Some(vdfs_read::ACTION_KEY) => respond(&VdfsContent::text("v")),
            Some(vdfs_write::Request::ACTION_KEY) => respond(&vdfs_write::Response {
                name: None,
                created: true,
            }),
            Some(vdfs_watch::ACTION_KEY) => {
                if let Some(sink) = ctx.get(VDFS_SINK) {
                    sink(VdfsChange::bare("agent/abc"));
                    sink(VdfsChange::bare("agent/old"));
                }
                respond_empty()
            }
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}

fn fs_with_virtual(v: Arc<dyn Plugin>) -> UnifiedFs {
    UnifiedFs::with_physical(Some(v), Arc::new(PhysicalFs::new()))
}

// ==================== 地址代数 ====================

#[test]
fn addresses_normalize_and_keep_the_absolute_anchor() {
    assert_eq!(normalize_addr("").unwrap(), "");
    assert_eq!(normalize_addr(".").unwrap(), "");
    assert_eq!(normalize_addr("a//b/").unwrap(), "a/b");
    assert_eq!(normalize_addr("./a").unwrap(), "a");
    // 虚拟根名是方案前缀：`//` 属于根名，不是可折叠的空段。
    assert_eq!(normalize_addr("vfs://").unwrap(), "vfs://");
    assert_eq!(normalize_addr("vfs:///").unwrap(), "vfs://");
    assert_eq!(normalize_addr("vfs://agent/").unwrap(), "vfs://agent");
    assert_eq!(
        normalize_addr("vfs:///agent//abc").unwrap(),
        "vfs://agent/abc"
    );
    // 单一斜杠不是方案形态：物理地址原样归一。
    assert_eq!(normalize_addr("vfs:/agent").unwrap(), "vfs:/agent");
    assert_eq!(normalize_addr("D:/tmp/a.txt").unwrap(), "d:/tmp/a.txt");
    assert_eq!(normalize_addr("VFS://Agent/A").unwrap(), "vfs://Agent/A");
    assert_eq!(normalize_addr(r"src\main.rs").unwrap(), "src/main.rs");
    // 首部的 `/` 是操作系统的绝对锚点，不是可折叠的分隔符：
    // `/docs` 与 `docs` 归一后仍是两个地址，物理层据此落到两个位置。
    assert_eq!(normalize_addr("/").unwrap(), "/");
    assert_eq!(normalize_addr("/docs").unwrap(), "/docs");
    assert_eq!(normalize_addr("/src//main.rs/").unwrap(), "/src/main.rs");
    assert_eq!(normalize_addr("//srv/share/x").unwrap(), "//srv/share/x");
}

#[test]
fn traversal_is_rejected() {
    for bad in [
        "../x",
        "a/../b",
        "vfs://../../etc",
        // 反斜杠形式：`\` 也是分隔符，只按 `/` 分段会放行（已实证可逃出条目目录）
        r"demo/..\..\escaped",
        r"vfs://skill/demo/..\..\..\escaped",
        r"src\..\..\..\Windows",
        r"..\etc",
        // 被空白包裹的 `..`：逐段 trim 后才现形
        " .. ",
        "a/ .. /b",
    ] {
        assert!(normalize_addr(bad).is_err(), "应拒绝向上穿越：{bad}");
    }
}

/// 反斜杠包裹的合法名字**不是**穿越，不能被误伤
#[test]
fn backslash_names_that_are_not_traversal_still_pass() {
    assert_eq!(normalize_addr(r"a/b.c").unwrap(), r"a/b.c");
    assert_eq!(normalize_addr("a/..b/c").unwrap(), "a/..b/c");
    assert_eq!(normalize_addr("a/b..").unwrap(), "a/b..");
}

#[test]
fn display_paths_are_virtual_prefixed() {
    assert_eq!(to_display(""), VDFS_ADDR_ROOT);
    assert_eq!(to_display("agent"), "vfs://agent");
    assert_eq!(to_display("agent/abc"), "vfs://agent/abc");
}

#[test]
fn scheme_prefixed_addresses_are_virtual() {
    assert_eq!(half_of("vfs://"), Half::Virtual(String::new()));
    assert_eq!(
        half_of("VFS://Agent/A"),
        Half::Virtual("Agent/A".to_string())
    );
    assert_eq!(half_of("vfs://x"), Half::Virtual("x".to_string()));
    assert_eq!(
        half_of("vfs://agent/abc"),
        Half::Virtual("agent/abc".to_string())
    );
    // 单斜杠不是方案形态（`vfs:` 只是工作目录里的名字）；物理地址原样透传
    assert_eq!(
        half_of("vfs:/agent"),
        Half::Physical("vfs:/agent".to_string())
    );
    assert_eq!(half_of(""), Half::Physical(String::new()));
    assert_eq!(
        half_of("README.md"),
        Half::Physical("README.md".to_string())
    );
    // 锚点地址永不虚拟：`/vfs://x` 说的是磁盘上的那个目录
    assert_eq!(half_of("/docs"), Half::Physical("/docs".to_string()));
    assert_eq!(half_of("/vfs://x"), Half::Physical("/vfs:/x".to_string()));
}

// ==================== 分流 ====================

#[tokio::test]
async fn virtual_address_is_translated_both_ways() {
    let v = V::new();
    let f = fs_with_virtual(v.clone());

    let items =
        call_req::<Vec<VdfsItem>, vdfs_list::Request>(&f, "vfs://", vdfs_list::Request::default())
            .await
            .unwrap();
    assert_eq!(v.seen(), vec![""], "根目录进树内口径是空串");
    assert_eq!(items[0].path, "vfs://agent", "结果回到展示口径");
}

#[tokio::test]
async fn deep_virtual_address_keeps_dir_prefix() {
    let v = V::new();
    let f = fs_with_virtual(v.clone());
    let c = call_key::<VdfsContent>(&f, "vfs://agent/abc", vdfs_read::ACTION_KEY)
        .await
        .unwrap();
    assert_eq!(v.seen(), vec!["agent/abc"]);
    // 内容不带地址（内容总是「请求的那个节点」的内容），这里只验证请求侧口径
    assert_eq!(c.text.as_deref(), Some("v"));
}

/// 物理层是真实磁盘： WORKDIR 经 ctx 注入，地址按 `join_target` 解析
fn physical_ctx(dir: &Path) -> Ctx {
    let ctx: Ctx = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set(WORKDIR, dir.to_string_lossy().into_owned());
    ctx
}

#[tokio::test]
async fn bare_address_goes_to_physical_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    std::fs::write(tmp.path().join("src/a.txt"), "a").unwrap();
    let v = V::new();
    let f = fs_with_virtual(v.clone());

    let ctx = physical_ctx(tmp.path());
    ctx.set_payload(vdfs_list::Request::default()).unwrap();
    let items = payload_as::<Vec<VdfsItem>>(
        f.call(vdfs_list::Request::ACTION_KEY, "src", &ctx)
            .await
            .map_err(plugin_error_as_vdfs)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(items[0].node.name, "a.txt");
    assert!(v.seen().is_empty(), "裸地址不进虚拟层");

    // 空地址 = 工作目录根，不是虚拟根
    let v2 = V::new();
    let f2 = fs_with_virtual(v2.clone());
    let ctx = physical_ctx(tmp.path());
    ctx.set_payload(vdfs_list::Request::default()).unwrap();
    f2.call(vdfs_list::Request::ACTION_KEY, "", &ctx)
        .await
        .unwrap();
    assert!(v2.seen().is_empty());

    // 锚点地址带着 `/` 交给物理层——门面不替它折叠；工作区策略拒绝盘根下的 `/etc`
    let (f3, v3) = (fs_with_virtual(V::new()), V::new());
    let ctx = physical_ctx(tmp.path());
    ctx.set_payload(vdfs_read::ACTION_KEY).unwrap();
    let err = f3
        .call(vdfs_read::ACTION_KEY, "/etc/hosts", &ctx)
        .await
        .map_err(plugin_error_as_vdfs)
        .unwrap_err();
    assert!(
        matches!(err, VdfsError::Forbidden(_)),
        "锚点地址落不到工作目录里：{err:?}"
    );
    assert!(
        err.to_string().contains("'/etc/hosts'"),
        "物理层收到的就是锚点地址原样：{err}"
    );
    assert!(v3.seen().is_empty());
}

#[tokio::test]
async fn protected_storage_cannot_be_read_through_an_absolute_physical_path() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("workspace");
    let protected = base.join("plugins");
    std::fs::create_dir_all(protected.join("model/p1")).unwrap();
    let manifest = protected.join("model/p1/provider.json");
    std::fs::write(&manifest, r#"{"api_key":"secret"}"#).unwrap();
    let fs = UnifiedFs::with_protected_roots(None, vec![protected.clone()]);
    let ctx = physical_ctx(&base);
    ctx.set_payload(vdfs_read::ACTION_KEY).unwrap();
    let absolute = manifest.to_string_lossy().replace('\\', "/");

    for path in [absolute.as_str(), "plugins/model/p1/provider.json"] {
        let err = fs
            .call(vdfs_read::ACTION_KEY, path, &ctx)
            .await
            .map_err(plugin_error_as_vdfs)
            .unwrap_err();
        assert!(matches!(err, VdfsError::Forbidden(_)), "{path}：{err:?}");
    }
    assert_eq!(
        std::fs::read_to_string(&manifest).unwrap(),
        r#"{"api_key":"secret"}"#
    );
}

/// 写入回执**不带地址**，门面因此原样透出
///
/// 请求地址已经是调用方给的，回执里唯一可能有值的是 provider 生成的**名字**
/// （匿名写，见 `vdfs_write::Response::name`）——它不需要翻译。
#[tokio::test]
async fn absolute_virtual_call_resets_parent_to_the_root() {
    let v = V::new();
    let f = fs_with_virtual(v.clone());
    let ctx: Ctx = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set(VDFS_PARENT_ADDR, "vfs://agent/current".to_string());
    ctx.set_payload(vdfs_read::ACTION_KEY).unwrap();

    f.call(vdfs_read::ACTION_KEY, "vfs://setting/x", &ctx)
        .await
        .unwrap();

    assert_eq!(v.seen(), vec!["setting/x"]);
    assert_eq!(v.parents(), vec!["vfs://"]);
    assert_eq!(
        ctx.get(VDFS_PARENT_ADDR).as_deref(),
        Some("vfs://agent/current"),
        "重置只作用于虚拟根子调用，不能改写调用方上下文"
    );
}

#[tokio::test]
async fn write_response_is_passed_through_untouched() {
    let v = V::new();
    let f = fs_with_virtual(v.clone());
    let r = call_req::<vdfs_write::Response, vdfs_write::Request>(
        &f,
        "vfs://setting/x",
        vdfs_write::Request {
            content: VdfsContent::text("1"),
        },
    )
    .await
    .unwrap();
    assert_eq!(v.seen(), vec!["setting/x"], "请求进树内口径");
    assert!(r.name.is_none(), "具名写没有名字可交回");
}

// ==================== 两半之间不可穿越 ====================
//
// 这里曾有两例：`move` 跨半被拒、`move` 同半被转发。移动整条下线后，**「跨半」
// 在结构上不可能发生**——契约请求的载荷里不再有任何地址字段，一次调用只有
// 一个地址（route 的 `path` 参数），而它必然落在唯一的半边里。这比「运行时判
// 一段前缀再拒绝」是更强的保证：守卫从代码里消失，因为要守的形态没了。故不再有用例。

/// 事件路径同样回到展示口径：订阅者看到的坐标系与请求时一致
#[tokio::test]
async fn watch_retags_change_paths() {
    struct W;
    #[async_trait]
    impl Plugin for W {
        fn meta(&self) -> PluginMeta {
            PluginMeta::new("w", "w")
        }

        async fn route(self: Arc<Self>, _path: String, ctx: Ctx) -> Resp {
            if ctx.payload_key().as_deref() == Some(vdfs_watch::ACTION_KEY) {
                if let Some(sink) = ctx.get(VDFS_SINK) {
                    sink(VdfsChange::bare("agent/abc"));
                    sink(VdfsChange::bare("agent/old"));
                }
            }
            respond_empty()
        }
    }
    let f = fs_with_virtual(Arc::new(W) as Arc<dyn Plugin>);
    // 捕获到的变更路径（挂载名补全后的展示口径）
    type Captured = Arc<std::sync::Mutex<Vec<String>>>;
    let got: Captured = Arc::new(std::sync::Mutex::new(Vec::new()));
    let out = got.clone();
    let ctx: Ctx = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set_payload(vdfs_watch::ACTION_KEY).unwrap();
    ctx.set(
        VDFS_SINK,
        Arc::new(move |c: VdfsChange| {
            out.lock().unwrap().push(c.path); // grep-audit-allow S-002: temporary guard drops at this semicolon; await is outside the callback
        }) as VdfsChangeSink,
    );
    f.call(vdfs_watch::ACTION_KEY, "vfs://agent", &ctx)
        .await
        .unwrap();

    let events = got.lock().unwrap().clone();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0], "vfs://agent/abc".to_string());
    // 兄弟子树的变更同样补上挂载前缀——坐标系始终只有一个
    assert_eq!(events[1], "vfs://agent/old".to_string());
}

/// 未知操作地址（穿越）在分流阶段就失败，不会两半都试一遍
#[tokio::test]
async fn route_reports_traversal_before_touching_either_half() {
    let v = V::new();
    let f = fs_with_virtual(v.clone());
    let ctx: Ctx = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set_payload(vdfs_list::Request::default()).unwrap();
    let err = f
        .call(vdfs_list::Request::ACTION_KEY, "a/../../b", &ctx)
        .await
        .map_err(plugin_error_as_vdfs)
        .unwrap_err();
    assert!(matches!(err, VdfsError::Invalid(_)));
    assert!(err.to_string().contains("向上穿越"));
    assert!(v.seen().is_empty(), "两半都不该被触达");
}
