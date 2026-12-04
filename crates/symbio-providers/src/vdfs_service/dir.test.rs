//! `crates/symbio-providers/src/vdfs_service/dir.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;

use std::path::Path;
use symbio_platform::kernel::vdfs::VdfsChangeSink;
use symbio_plugin_api::{
    payload_as, plugin_error_as_vdfs, IntoPayload, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginSimpleRequest,
};

type Ctx = Arc<dyn PluginInvokeRequest>;

fn vctx() -> Ctx {
    Arc::new(PluginSimpleRequest::new(None, None))
}

/// route + Action 信封下的调用：动作/载荷一次写进 ctx，域错误从 PluginError 翻回
async fn call<T>(p: Arc<dyn Plugin>, addr: &str, payload: impl IntoPayload) -> VdfsResult<T>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Clone + Send + Sync + 'static,
{
    let ctx = vctx();
    ctx.set_payload(payload).unwrap();
    let resp = p
        .route(addr.to_string(), ctx)
        .await
        .map_err(plugin_error_as_vdfs)?;
    payload_as(resp)
}

/// 无形响应动作（delete / mkdir / watch / unwatch）：空载荷，只关心成败与错误形状
async fn call_unit(p: Arc<dyn Plugin>, addr: &str, payload: impl IntoPayload) -> VdfsResult<()> {
    let ctx = vctx();
    ctx.set_payload(payload).unwrap();
    p.route(addr.to_string(), ctx)
        .await
        .map_err(plugin_error_as_vdfs)?;
    Ok(())
}

fn store_in(base: &Path) -> Arc<dyn Plugin> {
    Arc::new(DirVdfs::at(base, "skill", "SKILL.md").with_label("技能"))
}

#[tokio::test]
async fn entry_is_a_drillable_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("skill");
    let s = store_in(&base);

    let _ = call::<vdfs_write::Response>(
        s.clone(),
        "demo.skill",
        vdfs_write::Request {
            content: VdfsContent::text("# demo"),
        },
    )
    .await
    .unwrap();
    assert!(base.join("demo/SKILL.md").exists());

    // 条目内部进地址空间：写一个附属文件，再从根下钻读回
    let _ = call::<vdfs_write::Response>(
        s.clone(),
        "demo/scripts/run.sh",
        vdfs_write::Request {
            content: VdfsContent::text("echo hi"),
        },
    )
    .await
    .unwrap();
    let c = call::<VdfsContent>(s.clone(), "demo/scripts/run.sh", vdfs_read::ACTION_KEY)
        .await
        .unwrap();
    assert_eq!(c.as_text(), Some("echo hi"));
    let items = call::<Vec<VdfsItem>>(s.clone(), "demo", vdfs_list::Request::default())
        .await
        .unwrap();
    let names: Vec<&str> = items.iter().map(|it| it.node.name.as_str()).collect();
    assert_eq!(names, vec!["scripts", "SKILL.md"], "目录在前、按名升序");

    // 根清单把条目呈现为**目录**（可下钻），不是叶子文件
    let root = call::<Vec<VdfsItem>>(s.clone(), "", vdfs_list::Request::default())
        .await
        .unwrap();
    assert_eq!(root.len(), 1);
    assert!(root[0].node.is_dir());
    assert_eq!(root[0].node.name, "demo");
    assert!(root[0].node.access.traverse);
}

#[tokio::test]
async fn non_ascii_text_degrades_to_binary_channel() {
    let tmp = tempfile::tempdir().unwrap();
    let store = DirVdfs::at(tmp.path(), "skill", "SKILL.md");
    std::fs::create_dir_all(store.entry_dir("demo")).unwrap();
    std::fs::write(store.inner_path("demo", "img.bin"), [0u8, 159, 1, 2]).unwrap();
    let c = call::<VdfsContent>(Arc::new(store), "demo/img.bin", vdfs_read::ACTION_KEY)
        .await
        .unwrap();
    assert!(c.binary, "非 UTF-8 内容必须走二进制通道，而不是报错");
}

/// 导出 → 导入往返，且导入即整目录覆盖（附属文件不残留）
///
/// 节点动作是 owner 插件的自持动词：存储层直接出 `export_pack` / `import_pack`
/// 两个原语（owner 的 `export` / `import` 动作分支就是对它们的调用）。
#[tokio::test]
async fn pack_roundtrip_replaces_whole_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let store = DirVdfs::at(tmp.path(), "skill", "SKILL.md");
    let _ = call::<vdfs_write::Response>(
        Arc::new(store.clone()),
        "demo",
        vdfs_write::Request {
            content: VdfsContent::text("# demo"),
        },
    )
    .await
    .unwrap();
    let _ = call::<vdfs_write::Response>(
        Arc::new(store.clone()),
        "demo/extra.txt",
        vdfs_write::Request {
            content: VdfsContent::text("x"),
        },
    )
    .await
    .unwrap();

    let pack = store.export_pack("demo").await.unwrap();
    assert_eq!(pack.id, "demo", "导出包以条目 id 作顶层目录名");

    // 换一个只含主文件的包导回：附属文件必须消失
    let _ = call::<vdfs_write::Response>(
        Arc::new(store.clone()),
        "other",
        vdfs_write::Request {
            content: VdfsContent::text("# only"),
        },
    )
    .await
    .unwrap();
    let only = store.export_pack("other").await.unwrap();
    store
        .import_pack("demo", &super::super::pack::decode_b64(&only.b64).unwrap())
        .await
        .unwrap();
    assert!(
        !store.inner_path("demo", "extra.txt").exists(),
        "导入即替换：旧包里没覆盖到的文件不得残留"
    );
    assert_eq!(store.read_text("demo").await.unwrap(), "# only");
}

/// 带子结构的条目非 `recursive` 不得删除
#[tokio::test]
async fn delete_with_children_needs_recursive() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());
    let store = DirVdfs::at(tmp.path(), "skill", "SKILL.md");
    let _ = call::<vdfs_write::Response>(
        s.clone(),
        "demo",
        vdfs_write::Request {
            content: VdfsContent::text("# demo"),
        },
    )
    .await
    .unwrap();
    let _ = call::<vdfs_write::Response>(
        s.clone(),
        "demo/a.txt",
        vdfs_write::Request {
            content: VdfsContent::text("x"),
        },
    )
    .await
    .unwrap();
    assert!(
        call_unit(s.clone(), "demo", vdfs_delete::Request { recursive: false })
            .await
            .is_err()
    );
    call_unit(s.clone(), "demo", vdfs_delete::Request { recursive: true })
        .await
        .unwrap();
    assert!(!store.exists("demo"), "recursive 删除后条目目录必须消失");
}

#[tokio::test]
async fn mkdir_conflicts_on_existing_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());
    let store = DirVdfs::at(tmp.path(), "skill", "SKILL.md");
    call_unit(s.clone(), "demo", vdfs_mkdir::ACTION_KEY)
        .await
        .unwrap();
    let err = call_unit(s.clone(), "demo", vdfs_mkdir::ACTION_KEY)
        .await
        .unwrap_err();
    // 线上通道只有 PluginError 一种语言：Conflict 经 `From<VdfsError>` 收敛为
    // ValidationError（文案带「冲突：」前缀），翻回域侧即 `Invalid`。
    let VdfsError::Invalid(v) = err else {
        panic!("应为冲突类错误");
    };
    assert!(
        v.message.contains("条目已存在"),
        "拒绝理由要点名冲突对象：{}",
        v.message
    );
    // 空条目（无主文件）读不到内容，但列得出来
    assert!(store.read_text("demo").await.is_err());
    assert_eq!(store.entries().await.unwrap().len(), 1);
}

/// 呈现扩展名不是地址的一部分：`demo` / `demo.skill` 同解
#[tokio::test]
async fn presentation_ext_is_not_part_of_the_address() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());
    let _ = call::<vdfs_write::Response>(
        s.clone(),
        "demo.skill",
        vdfs_write::Request {
            content: VdfsContent::text("# a"),
        },
    )
    .await
    .unwrap();
    let c = call::<VdfsContent>(s.clone(), "demo", vdfs_read::ACTION_KEY)
        .await
        .unwrap();
    assert_eq!(c.as_text(), Some("# a"));
    let node = call::<VdfsNode>(s, "demo.skill", vdfs_stat::ACTION_KEY)
        .await
        .unwrap();
    assert_eq!(node.name, "demo");
}

/// 广播频道按 `kind` 全局持有（同一 provider 会被每次 traverse 重新构造），
/// 因此订阅类测试必须用**独占的 kind**，否则与同 binary 内其它测试互相串台。
#[tokio::test]
async fn watch_and_unwatch_are_paired() {
    let tmp = tempfile::tempdir().unwrap();
    let s: Arc<dyn Plugin> = Arc::new(DirVdfs::at(tmp.path(), "watch-skill", "SKILL.md"));
    let store = DirVdfs::at(tmp.path(), "watch-skill", "SKILL.md");
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink: VdfsChangeSink = {
        let seen = seen.clone();
        Arc::new(move |c: symbio_platform::kernel::vdfs::VdfsChange| {
            seen.lock().unwrap().push(c.path);
        })
    };
    // sink 经 ctx 键传入（容器转发时改写坐标系）；动作标识在标记桶上
    let ctx = vctx();
    ctx.set_payload(vdfs_watch::ACTION_KEY).unwrap();
    ctx.set(VDFS_SINK, sink);
    s.clone().route(String::new(), ctx).await.unwrap();

    store.write_text("demo", "# x").await.unwrap();
    // 广播是同步投递；给本轮调度一点时间
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(seen.lock().unwrap().as_slice(), ["demo"]);

    let ctx = vctx();
    ctx.set_payload(vdfs_unwatch::ACTION_KEY).unwrap();
    s.route(String::new(), ctx).await.unwrap();
    store.write_text("demo", "# y").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(seen.lock().unwrap().len(), 1, "unwatch 后不得再收到事件");
}

#[tokio::test]
async fn locked_list_and_delete_do_not_reenter_the_mutation_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());
    let store = DirVdfs::at(tmp.path(), "skill", "SKILL.md");
    store.write_text("demo", "# demo").await.unwrap();

    tokio::time::timeout(std::time::Duration::from_secs(5), store.entries())
        .await
        .expect("持锁列表不得重入变更锁")
        .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        call_unit(s, "demo", vdfs_delete::Request { recursive: true }),
    )
    .await
    .expect("持锁删除不得重入变更锁")
    .unwrap();
    assert!(!store.exists("demo"), "删除成功后条目目录必须消失");
}

#[cfg(unix)]
fn try_directory_link(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
fn try_directory_link(target: &Path, link: &Path) -> bool {
    if std::os::windows::fs::symlink_dir(target, link).is_ok() {
        return true;
    }
    use std::os::windows::process::CommandExt as _;
    let command = format!("mklink /J \"{}\" \"{}\"", link.display(), target.display());
    std::process::Command::new("cmd")
        .args(["/D", "/C"])
        .raw_arg(command)
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[tokio::test]
async fn inner_operations_reject_preexisting_directory_links() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());
    let store = DirVdfs::at(tmp.path(), "skill", "SKILL.md");
    store.write_text("demo", "# demo").await.unwrap();
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "keep").unwrap();
    if !try_directory_link(&outside, &store.entry_dir("demo").join("link")) {
        eprintln!("directory link creation unsupported; skipping inner-link test");
        return;
    }

    let results: Vec<VdfsResult<()>> = vec![
        call::<VdfsContent>(s.clone(), "demo/link/secret.txt", vdfs_read::ACTION_KEY)
            .await
            .map(|_: VdfsContent| ()),
        call::<Vec<VdfsItem>>(s.clone(), "demo/link", vdfs_list::Request::default())
            .await
            .map(|_| ()),
        call::<VdfsNode>(s.clone(), "demo/link", vdfs_stat::ACTION_KEY)
            .await
            .map(|_| ()),
        call::<vdfs_write::Response>(
            s.clone(),
            "demo/link/new.txt",
            vdfs_write::Request {
                content: VdfsContent::text("escape"),
            },
        )
        .await
        .map(|_| ()),
        call_unit(s.clone(), "demo/link/new-dir", vdfs_mkdir::ACTION_KEY).await,
        call_unit(s, "demo/link", vdfs_delete::Request { recursive: true }).await,
    ];
    for result in results {
        assert!(
            matches!(result, Err(VdfsError::Forbidden(_))),
            "条目内链接一律拒绝，实际 {result:?}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(outside.join("secret.txt")).unwrap(),
        "keep"
    );
    assert!(!outside.join("new.txt").exists());
    assert!(!outside.join("new-dir").exists());
}

#[tokio::test]
async fn inner_write_is_atomic_and_uses_the_shared_mutation_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let store = DirVdfs::at(tmp.path(), "skill", "SKILL.md");
    store.write_text("demo", "# demo").await.unwrap();
    let target = store.inner_path("demo", "a.txt");
    let old_view = store.inner_path("demo", "old-view.txt");
    std::fs::write(&target, "old complete").unwrap();
    std::fs::hard_link(&target, &old_view).unwrap();

    let lock = entry::mutation_lock(&store.base);
    let guard = lock.lock().await;
    let s = store.clone();
    let writer = tokio::spawn(async move { s.write_inner("demo", "a.txt", "new complete").await });
    tokio::task::yield_now().await;
    assert!(
        !writer.is_finished(),
        "内层写必须等待整包发布使用的同一把锁"
    );
    drop(guard);
    tokio::time::timeout(std::time::Duration::from_secs(5), writer)
        .await
        .expect("内层写不得在释放锁后继续卡住")
        .expect("内层写任务不得 panic")
        .unwrap_or_else(|error| panic!("内层写失败：{error:?}"));

    assert_eq!(std::fs::read_to_string(&target).unwrap(), "new complete");
    assert_eq!(std::fs::read_to_string(&old_view).unwrap(), "old complete");
    assert_eq!(
        std::fs::read_dir(store.entry_dir("demo")).unwrap().count(),
        3
    );
}

#[cfg(unix)]
#[tokio::test]
async fn inner_atomic_replacement_preserves_existing_file_mode() {
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = tempfile::tempdir().unwrap();
    let store = DirVdfs::at(tmp.path(), "skill", "SKILL.md");
    let target = store.inner_path("demo", "a.txt");
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(&target, "old").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();

    store.write_inner("demo", "a.txt", "new").await.unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
    assert_eq!(
        std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o640
    );
}

/// 反斜杠形式的 `..` 不得逃出条目目录，provider 直接复用时也必须独立成立。
#[tokio::test]
async fn inner_rel_rejects_separator_smuggling() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());
    let store = DirVdfs::at(tmp.path(), "skill", "SKILL.md");
    store.write_text("demo", "# x").await.unwrap();

    // 哨兵目录放在条目根之外：证明「若没有守卫就真的会够到」
    let outside = tmp.path().join("vdfs-sentinel");
    std::fs::create_dir_all(&outside).unwrap();

    for bad in [
        r"demo/..\..\escaped.txt",
        r"demo/..\escaped.txt",
        r"demo/sub\..\..\escaped.txt",
        r"demo/a\b.txt",
        r"demo/..\vdfs-sentinel",
    ] {
        for r in [
            call::<VdfsContent>(s.clone(), bad, vdfs_read::ACTION_KEY)
                .await
                .map(|_: VdfsContent| ()),
            call::<vdfs_write::Response>(
                s.clone(),
                bad,
                vdfs_write::Request {
                    content: VdfsContent::text("pwned"),
                },
            )
            .await
            .map(|_| ()),
            call_unit(s.clone(), bad, vdfs_delete::Request { recursive: true })
                .await
                .map(|_| ()),
        ] {
            assert!(r.is_err(), "反斜杠路径必须被拒绝：{bad}");
        }
    }

    assert!(outside.exists(), "哨兵目录不得被穿越删除");
    assert!(!tmp.path().join("escaped.txt").exists());
}
