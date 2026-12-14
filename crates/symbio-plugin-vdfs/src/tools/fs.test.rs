//! `tools/fs.rs` 的单元测试：审计与统一 FS 调用。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;

use async_trait::async_trait;
use std::sync::Mutex;
use symbio_plugin_api::collectors::DefaultToolVisitor;
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::VdfsError;
use symbio_plugin_api::{
    respond, respond_empty, ActionRequest, Plugin, PluginInvokeResponse, PluginMeta, PluginPayload,
    VdfsAccess, VdfsItem, VdfsNode,
};
use symbio_plugin_api::{CapabilityRow, PluginInvokeRequestExt, PluginSimpleRequest, WORKDIR};

/// 记录收到路径与动作的虚拟层替身（各操作全部直通，便于断言门面转出来的内部口径）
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

/// route + Action 契约下的替身：动作标识住 ctx（`payload_key()`），载荷住各自的桶；
/// 地址只经 route 的 `path` 参数进来——树内相对路径（`""`、`<子目录>/…`）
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
        match ctx.payload_key().as_deref() {
            // 读一次给齐三面：替身按 `wants` 填，门面把三面装进同一个回包。
            //
            // 替身对**任何**地址都同时给「子项」与「正文」（它是个万能桩）：访问位
            // 就照这个事实声明 `r` + `l`，否则 `wants` 会把某一面收走，桩也就不万能了。
            Some(vdfs_read::ACTION_KEY) => {
                self.note(&path);
                let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
                let mut node = VdfsNode::dir("", "rec", VdfsAccess::LIST_TRAVERSE);
                node.access.read = true;
                let caps = node.access;
                let mut out = vdfs_read::Response::at(path.clone(), node);
                if req.wants(vdfs_read::Face::Children, caps) {
                    // 替身不填地址：分发层按 `<父地址>/<name>` 回填（展示口径）
                    out.children = Some(vdfs_read::Children::of(vec![VdfsItem::new(
                        VdfsNode::file("a.txt", "a.txt", VdfsAccess::READ),
                    )]));
                }
                if req.wants(vdfs_read::Face::Body, caps) {
                    out.body = Some(vdfs_read::Body::of(VdfsContent::text("hello")));
                }
                respond(&out)
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                self.note(&path);
                respond(&vdfs_write::Response {
                    adr: None,
                    name: None,
                    created: true,
                })
            }
            Some(vdfs_delete::Request::ACTION_KEY) => {
                self.note(&path);
                respond_empty()
            }
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}

/// 把替身登记为 **`vap://` 的服务者**（工具链路取根的唯一途径），
/// 收到的路径一律是树内相对路径（`""`、`<子目录>/…`）。
async fn tool_with_root(root: Arc<Rec>) -> ToolFs {
    let visitor: Arc<dyn Registry> = Arc::new(DefaultToolVisitor::new());
    visitor.put(CapabilityRow::mount_root(root)).await;
    ToolFs::new(visitor)
}

fn ctx() -> Arc<dyn PluginInvokeRequest> {
    Arc::new(PluginSimpleRequest::new(None, None))
}

/// 只要正文面（物理 / 虚拟两条链路共用同一套门面调用）
async fn read(
    fs: &ToolFs,
    ctx: &Arc<dyn PluginInvokeRequest>,
    addr: &str,
) -> VdfsResult<VdfsContent> {
    let out = fs
        .inspect(ctx, addr, &vdfs_read::Request::body_only())
        .await?;
    out.body
        .map(|b| b.content)
        .ok_or_else(|| VdfsError::invalid("该地址没有正文面"))
}

/// 只要子项面
async fn children(
    fs: &ToolFs,
    ctx: &Arc<dyn PluginInvokeRequest>,
    addr: &str,
) -> VdfsResult<Vec<VdfsItem>> {
    let out = fs
        .inspect(ctx, addr, &vdfs_read::Request::children_only())
        .await?;
    Ok(out.children.map(|c| c.items).unwrap_or_default())
}

/// 虚拟地址：`vap://<子目录>/…` 进虚拟层时剥成树内相对路径 `<子目录>/…`
#[tokio::test]
async fn virtual_address_is_routed_to_root() {
    let rec = Rec::new();
    let vdfs = tool_with_root(rec.clone()).await;
    read(&vdfs, &ctx(), "vap://setting/appearance")
        .await
        .unwrap();
    assert_eq!(rec.seen(), vec!["vap://setting/appearance"]);
}

/// `vap://` 本体 = 根目录：列目录进树内口径就是空串
#[tokio::test]
async fn virtual_root_lists_through_the_same_root() {
    let rec = Rec::new();
    let vdfs = tool_with_root(rec.clone()).await;
    children(&vdfs, &ctx(), "vap://").await.unwrap();
    assert_eq!(rec.seen(), vec!["vap://"]);
    // `vap://` 与 `vap://` 等价
    children(&vdfs, &ctx(), "vap://").await.unwrap();
    assert_eq!(rec.seen(), vec!["vap://", "vap://"]);
}

/// 裸地址属于物理层：**不触达**虚拟根，也不被补任何前缀
#[tokio::test]
async fn bare_address_never_reaches_the_virtual_root() {
    let rec = Rec::new();
    let vdfs = tool_with_root(rec.clone()).await;
    // 物理层没有 workdir 参数 → Internal（而不是「未知挂载点」）
    let err = read(&vdfs, &ctx(), "README.md").await.unwrap_err();
    assert!(matches!(err, VdfsError::Internal(_)), "应为 {err:?}");
    assert!(
        rec.seen().is_empty(),
        "裸地址不得被翻译成虚拟层路径：{:?}",
        rec.seen()
    );
}

/// workdir 经 ctx 键（`WORKDIR`）注入物理层（缺了就解析不了相对地址）
#[tokio::test]
async fn workdir_reaches_the_physical_layer() {
    let dir = std::env::temp_dir().join(format!("symbio-toolvdfs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("hello.txt"), "hi").unwrap();

    let rec = Rec::new();
    let vdfs = tool_with_root(rec.clone()).await;
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set(WORKDIR, dir.to_string_lossy().into_owned());

    let c = read(&vdfs, &ctx, "hello.txt").await.unwrap();
    assert_eq!(c.text.as_deref(), Some("hi"));
    assert!(rec.seen().is_empty(), "物理地址不该出现在虚拟层");

    // 工作目录根：`.` 可列、不可读（`/` 已经不是它了 —— ）
    let items = children(&vdfs, &ctx, ".").await.unwrap();
    assert_eq!(items[0].node.name, "hello.txt");
    // 工作目录根是**目录**：访问位里没有 `r`，合读因此不给正文面——不是报错，
    // 是如实回答「这里没有正文」。`parts` 点名 `body` 也只能收窄，不能凭空造出来。
    assert!(matches!(
        read(&vdfs, &ctx, ".").await.unwrap_err(),
        VdfsError::Invalid(_)
    ));

    // 写入 / 建目录 / 删除走同一条物理通道
    vdfs.write(&ctx, "sub/new.txt", &VdfsContent::text("x"), false)
        .await
        .unwrap();
    assert!(dir.join("sub/new.txt").exists());
    vdfs.write(&ctx, "empty-dir", &VdfsContent::dir(), false)
        .await
        .unwrap();
    assert!(dir.join("empty-dir").is_dir());
    vdfs.delete(&ctx, "sub/new.txt", false).await.unwrap();
    assert!(!dir.join("sub/new.txt").exists());
    vdfs.delete(&ctx, "sub", true).await.unwrap();
    assert!(!dir.join("sub").exists());

    let _ = std::fs::remove_dir_all(&dir);
}

// 两条 `move` 用例（跨半被拒 / 同半转发）已随移动整条下线删除。
// `ToolFs` 不再有 `move_item`，跨半也不再可能（载荷里没有第二个地址）。

/// 审计只看**绝对地址**：相对地址恒在工作目录内；虚拟地址不是磁盘路径
#[test]
fn audit_flags_only_absolute_changes_outside_workdir() {
    let wd = std::env::temp_dir();
    let inside = wd.join("symbio-audit").join("a.txt");
    let outside = wd.parent().unwrap().join("symbio-outside-a.txt");

    assert!(!outside_workdir(&wd.to_string_lossy(), "README.md"));
    assert!(!outside_workdir(&wd.to_string_lossy(), "vap://agent"));
    assert!(!outside_workdir(
        &wd.to_string_lossy(),
        &inside.to_string_lossy()
    ));
    assert!(outside_workdir(
        &wd.to_string_lossy(),
        &outside.to_string_lossy()
    ));
}

/// `..` 穿越在分流阶段就失败，两条链路共享同一条守卫
#[tokio::test]
async fn traversal_is_rejected_on_both_links() {
    let rec = Rec::new();
    let vdfs = tool_with_root(rec.clone()).await;
    for bad in ["../../etc/passwd", "vap://../../x"] {
        let err = read(&vdfs, &ctx(), bad).await.unwrap_err();
        assert!(matches!(err, VdfsError::Invalid(_)), "{bad} 应被拒");
        assert!(err.to_string().contains("向上穿越"));
    }
    assert!(rec.seen().is_empty());
}

/// edit = read → 精确替换 → write 的组合（组合逻辑对两半同构）
#[tokio::test]
async fn edit_composes_read_and_write() {
    let rec = Rec::new();
    let vdfs = tool_with_root(rec.clone()).await;
    let r = vdfs
        .edit(&ctx(), "vap://a.txt", "hello", "world")
        .await
        .unwrap();
    assert_eq!(r.replaced, 1);
    assert_eq!(
        rec.seen(),
        vec!["vap://a.txt", "vap://a.txt"],
        "先 read 后 write"
    );

    let err = vdfs
        .edit(&ctx(), "vap://a.txt", "nope", "x")
        .await
        .unwrap_err();
    assert!(matches!(err, VdfsError::Invalid(_)));
}

/// search = 递归 list + glob 过滤的组合（走 `list`，各层的安全规则随之生效）
#[tokio::test]
async fn search_composes_list_walk() {
    let rec = Rec::new();
    let vdfs = tool_with_root(rec.clone()).await;
    let r = vdfs.search(&ctx(), "vap://x", "*.txt").await.unwrap();
    assert_eq!(r.results, vec!["vap://x/a.txt"], "结果与请求地址同坐标系");
    assert!(!r.truncated);
    assert_eq!(rec.seen(), vec!["vap://x"], "搜索走虚拟层的 list");
}

/// 无容器注册根时降级为空文件系统（而非报错），物理层照常可用
#[tokio::test]
async fn missing_root_degrades_to_empty_virtual_layer() {
    let visitor: Arc<dyn Registry> = Arc::new(DefaultToolVisitor::new());
    let vdfs = ToolFs::new(visitor);
    let items = children(&vdfs, &ctx(), "vap://").await.unwrap();
    assert!(items.is_empty(), "无容器 = 无资源类别，但仍是一棵合法的树");
}
