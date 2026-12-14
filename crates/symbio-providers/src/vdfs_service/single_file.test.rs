//! `crates/symbio-providers/src/vdfs_service/single_file.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;

use std::path::Path;
use symbio_plugin_api::vdfs_test;
use symbio_plugin_api::{
    payload_as, plugin_error_as_vdfs, IntoPayload, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginSimpleRequest, VdfsItem,
};

type Ctx = Arc<dyn PluginInvokeRequest>;

fn vctx() -> Ctx {
    Arc::new(PluginSimpleRequest::new(None, None))
}

/// route + Action 信封下的调用：动作/载荷一次写进 ctx，域错误从 PluginError 翻回
async fn call<T>(
    p: impl Plugin + Clone + 'static,
    addr: &str,
    payload: impl IntoPayload,
) -> VdfsResult<T>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Clone + Send + Sync + 'static,
{
    let ctx = vctx();
    ctx.set_payload(payload).unwrap();
    let resp = Arc::new(p)
        .route(addr.to_string(), ctx)
        .await
        .map_err(plugin_error_as_vdfs)?;
    payload_as(resp)
}

/// 三面合读：一次调用拿到自述 / 子项 / 正文
async fn inspect(p: impl Plugin + Clone + 'static, addr: &str) -> VdfsResult<vdfs_read::Response> {
    call(p, addr, vdfs_read::Request::default()).await
}

/// 只要子项面（`parts` 收窄成 children）
async fn children_of(p: impl Plugin + Clone + 'static, addr: &str) -> VdfsResult<Vec<VdfsItem>> {
    let req = vdfs_read::Request {
        parts: Some(vec![vdfs_read::Face::Children]),
        ..Default::default()
    };
    let out = call::<vdfs_read::Response>(p, addr, req).await?;
    Ok(out.children.map(|c| c.items).unwrap_or_default())
}

/// 只要自述面（`parts` 收窄成 node）
async fn node_of(p: impl Plugin + Clone + 'static, addr: &str) -> VdfsResult<VdfsNode> {
    let req = vdfs_read::Request {
        parts: Some(vec![vdfs_read::Face::Node]),
        ..Default::default()
    };
    Ok(call::<vdfs_read::Response>(p, addr, req).await?.node)
}

/// 只要正文面（`parts` 收窄成 body）
async fn body_of(p: impl Plugin + Clone + 'static, addr: &str) -> VdfsResult<VdfsContent> {
    let req = vdfs_read::Request {
        parts: Some(vec![vdfs_read::Face::Body]),
        ..Default::default()
    };
    let out = call::<vdfs_read::Response>(p, addr, req).await?;
    out.body
        .map(|b| b.content)
        .ok_or_else(|| VdfsError::internal("回包里没有 body 面"))
}

/// 无形响应动作（delete）：空载荷，只关心成败与错误形状
async fn call_unit(
    p: impl Plugin + Clone + 'static,
    addr: &str,
    payload: impl IntoPayload,
) -> VdfsResult<()> {
    let ctx = vctx();
    ctx.set_payload(payload).unwrap();
    Arc::new(p)
        .route(addr.to_string(), ctx)
        .await
        .map_err(plugin_error_as_vdfs)?;
    Ok(())
}

fn store_in(base: &Path) -> SingleFileVdfs {
    SingleFileVdfs::at(base, "model", "provider.json").with_label("模型")
}

#[tokio::test]
async fn writes_then_reads_the_main_file_only() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());

    assert!(s.entries().await.unwrap().is_empty(), "空类别是合法状态");
    assert!(s.write_text("p1", "{\"id\":\"p1\"}").await.unwrap());
    assert_eq!(s.read_text("p1").await.unwrap(), "{\"id\":\"p1\"}");

    // 条目内部不进地址空间：主文件之外的文件列不出来。
    //
    // 合读之后这条不再靠「列举报错」守住，而是**结构上不可能**：`p1` 是叶子，
    // 访问位里没有 `l`，[`vdfs_read::Request::wants`] 直接不给 `children` 面
    // （`parts` 只能收窄、不能发明）。断言因此比原来更强——不是「问了会错」，
    // 是「连问的通道都不存在」。
    std::fs::create_dir_all(s.entry_dir("p1").join("secret")).unwrap();
    std::fs::write(s.entry_dir("p1").join("secret/note.txt"), b"x").unwrap();
    let out = inspect(s.clone(), "p1").await.unwrap();
    assert!(
        out.children.is_none(),
        "单文件型不得暴露条目内部：{:?}",
        out.children
    );
    assert!(
        !out.node.access.list,
        "叶子的访问位不该带 l：{:?}",
        out.node.access
    );
    assert_eq!(s.entries().await.unwrap().len(), 1);
}

/// 磁盘布局不变：`<base>/<category>/<id>/<manifest>`
#[tokio::test]
async fn keeps_the_existing_disk_layout() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(&tmp.path().join("model"));
    s.write_text("p1", "{}").await.unwrap();
    assert!(tmp.path().join("model/p1/provider.json").exists());
}

#[tokio::test]
async fn default_provider_ops_work_without_any_differential() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());

    let _ = call::<vdfs_write::Response>(
        s.clone(),
        "p1.model",
        vdfs_write::Request {
            content: VdfsContent::text("{\"id\":\"p1\"}"),
        },
    )
    .await
    .unwrap();
    // 呈现扩展名不是地址的一部分
    let c = body_of(s.clone(), "p1").await.unwrap();
    assert_eq!(c.as_text(), Some("{\"id\":\"p1\"}"));
    let node = node_of(s.clone(), "p1.model").await.unwrap();
    assert_eq!(node.name, "p1");
    assert_eq!(node.ext.as_deref(), Some("json"));
    assert_eq!(node.access, VdfsAccess::READ_WRITE);

    let listed = children_of(s.clone(), "").await.unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|it| it.node.name.as_str())
            .collect::<Vec<_>>(),
        vec!["p1"]
    );

    let err = call_unit(s.clone(), "nope", vdfs_delete::Request { recursive: false })
        .await
        .unwrap_err();
    assert!(
        matches!(err, VdfsError::NotFound(_)),
        "删除不存在的条目报 NotFound：{err:?}"
    );
    call_unit(s.clone(), "p1", vdfs_delete::Request { recursive: false })
        .await
        .unwrap();
    assert!(s.entries().await.unwrap().is_empty());
}

/// 删不存在的条目：落盘侧幂等告警（内存同步仍要跑到）
#[tokio::test]
async fn remove_is_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());
    s.remove("ghost").await.unwrap();
}

/// 导出 → 导入原样往返（导出的包能直接导回）
#[tokio::test]
async fn pack_roundtrips_through_the_binary_channel() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());
    s.write_text("p1", "{\"id\":\"p1\"}").await.unwrap();
    let pack = s.export_pack("p1").await.unwrap();
    let bytes = super::super::pack::decode_b64(&pack.b64).unwrap();

    s.write_text("p1", "stale").await.unwrap();
    assert!(
        !s.import_pack("p1", &bytes).await.unwrap(),
        "同名导入是覆盖，不是新建"
    );
    assert_eq!(s.read_text("p1").await.unwrap(), "{\"id\":\"p1\"}");
}

/// 克隆与临时重建的 store 共享 base 锁；并发保存后只能是完整内容之一。
#[tokio::test]
async fn cloned_and_reconstructed_stores_serialize_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("model");
    let mut tasks = Vec::new();
    for i in 0..16 {
        // 每个任务都重新构造，而不是依赖某个实例字段里的锁。
        let store = store_in(&base);
        let payload = format!("{i:02}:{}:complete", "y".repeat(48 * 1024));
        tasks.push(tokio::spawn(async move {
            store.write_text("p1", &payload).await.unwrap();
            payload
        }));
    }
    let mut expected = Vec::new();
    for task in tasks {
        expected.push(task.await.unwrap());
    }

    let store = store_in(&base);
    let actual = store.read_text("p1").await.unwrap();
    assert!(expected.contains(&actual));
    let names: Vec<_> = std::fs::read_dir(store.entry_dir("p1"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("provider.json")]);
}

/// 补丁读—合并—写共用一把锁，两个并发更新不能互相覆盖。
#[tokio::test]
async fn updates_merge_against_the_latest_committed_value() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());
    s.write_text("p1", r#"{"left":0,"right":0}"#).await.unwrap();
    let mut tasks = Vec::new();
    for key in ["left", "right"] {
        let store = s.clone();
        tasks.push(tokio::spawn(async move {
            store
                .update_json(
                    "p1",
                    move |previous| async move {
                        tokio::task::yield_now().await;
                        let mut value: serde_json::Value =
                            serde_json::from_str(&previous.unwrap()).unwrap();
                        value[key] = serde_json::json!(1);
                        Ok((value, ()))
                    },
                    |()| async {},
                )
                .await
                .unwrap()
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    let value: serde_json::Value = serde_json::from_str(&s.read_text("p1").await.unwrap()).unwrap();
    assert_eq!(value, serde_json::json!({ "left": 1, "right": 1 }));
}

/// 发布内存视图必须占住同一个串行边界，否则并发删除会把已落盘资源从内存里抹掉。
#[tokio::test]
async fn mutations_publish_before_releasing_the_storage_lock() {
    use std::time::Duration;
    use tokio::sync::oneshot;
    use tokio::time::timeout;

    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());
    s.write_text("p1", r#"{"value":0}"#).await.unwrap();

    let (save_entered, save_entered_rx) = oneshot::channel();
    let (save_release, save_release_rx) = oneshot::channel();
    let saving = s.clone();
    let save = tokio::spawn(async move {
        saving
            .update_json(
                "p1",
                |_| async { Ok((serde_json::json!({ "value": 1 }), ())) },
                |()| async move {
                    save_entered.send(()).unwrap();
                    save_release_rx.await.unwrap();
                },
            )
            .await
    });
    save_entered_rx.await.unwrap();

    let removing = s.clone();
    let mut remove = tokio::spawn(async move { removing.remove("p1").await });
    assert!(timeout(Duration::from_millis(50), &mut remove)
        .await
        .is_err());
    save_release.send(()).unwrap();
    save.await.unwrap().unwrap();
    remove.await.unwrap().unwrap();
    assert!(!s.exists("p1"));

    s.write_text("p1", r#"{"value":0}"#).await.unwrap();
    let (remove_entered, remove_entered_rx) = oneshot::channel();
    let (remove_release, remove_release_rx) = oneshot::channel();
    let removing = s.clone();
    let remove = tokio::spawn(async move {
        removing
            .remove_with("p1", || async move {
                remove_entered.send(()).unwrap();
                remove_release_rx.await.unwrap();
            })
            .await
    });
    remove_entered_rx.await.unwrap();

    let saving = s.clone();
    let mut save = tokio::spawn(async move {
        saving
            .update_json(
                "p1",
                |_| async { Ok((serde_json::json!({ "value": 2 }), ())) },
                |()| async {},
            )
            .await
    });
    assert!(timeout(Duration::from_millis(50), &mut save).await.is_err());
    remove_release.send(()).unwrap();
    remove.await.unwrap().unwrap();
    save.await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&s.read_text("p1").await.unwrap()).unwrap(),
        serde_json::json!({ "value": 2 })
    );
}

#[tokio::test]
async fn update_commit_finishes_publication_after_the_caller_is_cancelled() {
    use std::time::Duration;
    use tokio::sync::oneshot;
    use tokio::time::timeout;

    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());
    s.write_text("p1", r#"{"value":0}"#).await.unwrap();
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let (published_tx, published_rx) = oneshot::channel();
    let saving = s.clone();
    let caller = tokio::spawn(async move {
        saving
            .update_json(
                "p1",
                |_| async { Ok((serde_json::json!({ "value": 1 }), ())) },
                |()| async move {
                    entered_tx.send(()).unwrap();
                    release_rx.await.unwrap();
                    published_tx.send(()).unwrap();
                },
            )
            .await
    });
    entered_rx.await.unwrap();
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    release_tx.send(()).unwrap();
    timeout(Duration::from_secs(2), published_rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&s.read_text("p1").await.unwrap()).unwrap(),
        serde_json::json!({ "value": 1 })
    );
}

#[tokio::test]
async fn delete_commit_finishes_publication_after_the_caller_is_cancelled() {
    use std::time::Duration;
    use tokio::sync::oneshot;
    use tokio::time::timeout;

    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());
    s.write_text("p1", r#"{"value":0}"#).await.unwrap();
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let (published_tx, published_rx) = oneshot::channel();
    let removing = s.clone();
    let caller = tokio::spawn(async move {
        removing
            .remove_with("p1", || async move {
                entered_tx.send(()).unwrap();
                release_rx.await.unwrap();
                published_tx.send(()).unwrap();
            })
            .await
    });
    entered_rx.await.unwrap();
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    release_tx.send(()).unwrap();
    timeout(Duration::from_secs(2), published_rx)
        .await
        .unwrap()
        .unwrap();
    assert!(!s.exists("p1"));
}

fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write as _;
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default();
        for (name, content) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(content).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

#[tokio::test]
async fn export_rejects_linked_entry_and_linked_children() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "secret").unwrap();
    let s = store_in(&tmp.path().join("model"));
    s.write_text("p1", "{}").await.unwrap();

    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&outside, s.entry_dir("p1").join("escape")).is_ok();
    #[cfg(windows)]
    let linked =
        std::os::windows::fs::symlink_dir(&outside, s.entry_dir("p1").join("escape")).is_ok() || {
            use std::os::windows::process::CommandExt as _;
            let command = format!(
                "mklink /J \"{}\" \"{}\"",
                s.entry_dir("p1").join("escape").display(),
                outside.display()
            );
            std::process::Command::new("cmd")
                .args(["/D", "/C"])
                .raw_arg(command)
                .status()
                .map(|status| status.success())
                .unwrap_or(false)
        };
    if !linked {
        eprintln!("directory link creation unsupported; skipping export link test");
        return;
    }

    assert!(matches!(
        s.export_pack("p1").await,
        Err(VdfsError::Forbidden(_))
    ));
}

#[tokio::test]
async fn failed_import_keeps_old_entry_and_removes_private_staging() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(&tmp.path().join("model"));
    s.write_text("p1", "old complete").await.unwrap();
    std::fs::write(s.entry_dir("p1").join("stale.txt"), "stale").unwrap();
    let bytes = zip_bytes(&[("a", b"file"), ("a/b.txt", b"conflict")]);

    assert!(s.import_pack("p1", &bytes).await.is_err());
    assert_eq!(s.read_text("p1").await.unwrap(), "old complete");
    assert!(s.entry_dir("p1").join("stale.txt").exists());
    let leftovers: Vec<_> = std::fs::read_dir(&s.base)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(leftovers, vec![std::ffi::OsString::from("p1")]);
}

#[tokio::test]
async fn successful_import_replaces_whole_entry_and_leaves_no_staging() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(&tmp.path().join("model"));
    s.write_text("p1", "old").await.unwrap();
    std::fs::write(s.entry_dir("p1").join("stale.txt"), "stale").unwrap();
    let bytes = zip_bytes(&[
        ("p1/provider.json", b"new complete"),
        ("p1/sub/a.txt", b"a"),
    ]);

    assert!(!s.import_pack("p1", &bytes).await.unwrap());
    assert_eq!(s.read_text("p1").await.unwrap(), "new complete");
    assert_eq!(
        std::fs::read_to_string(s.entry_dir("p1").join("sub/a.txt")).unwrap(),
        "a"
    );
    assert!(!s.entry_dir("p1").join("stale.txt").exists());
    let leftovers: Vec<_> = std::fs::read_dir(&s.base)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(leftovers, vec![std::ffi::OsString::from("p1")]);
}

#[test]
fn import_guard_restores_old_entry_and_cleans_only_its_staging() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join(".private-staging");
    let target = tmp.path().join("p1");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("provider.json"), "old").unwrap();
    std::fs::create_dir_all(root.join("new")).unwrap();
    std::fs::write(root.join("new/provider.json"), "partial").unwrap();
    let mut guard = ImportGuard::new(root.clone(), target.clone());
    std::fs::rename(&target, &guard.old).unwrap();
    guard.old_moved = true;
    drop(guard);

    assert_eq!(
        std::fs::read_to_string(target.join("provider.json")).unwrap(),
        "old"
    );
    assert!(!root.exists());
}

#[test]
fn import_guard_preserves_the_only_old_copy_when_rollback_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join(".private-staging");
    let target = tmp.path().join("p1");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("provider.json"), "old").unwrap();
    let mut guard = ImportGuard::new(root.clone(), target.clone());
    std::fs::rename(&target, &guard.old).unwrap();
    guard.old_moved = true;
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("unexpected"), "conflict").unwrap();

    drop(guard);

    assert_eq!(
        std::fs::read_to_string(root.join("old/provider.json")).unwrap(),
        "old"
    );
}

/// 未声明的操作保持 `NotImplemented`（机制据此隐藏入口）
#[tokio::test]
async fn unsupported_ops_stay_not_implemented() {
    let tmp = tempfile::tempdir().unwrap();
    let s = store_in(tmp.path());
    let err = call_unit(
        s.clone(),
        "d",
        vdfs_write::Request {
            content: VdfsContent::dir(),
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, VdfsError::Invalid(_)),
        "单文件型条目没有目录语义（`kind=dir` 的写入必须被拒）：{err:?}"
    );
    let err = call_unit(s, "p1", vdfs_test::Request { payload: None })
        .await
        .unwrap_err();
    assert!(
        matches!(err, VdfsError::NotImplemented),
        "节点动作是 owner 插件的自持动词，本存储不接：{err:?}"
    );
}
