//! `vdfs_list` 的结果形状契约。
//!
//! 三条判据都来自实跑观察，不是设想：
//! 1. **目录在前**——`ToolFs::list` 本就按「目录优先、名升序」排好，本工具再排一次。
//!    此前那一次比较器写反（`tb.cmp(ta)`），线上输出一直是**文件在前**，而注释与工具
//!    描述都写着目录在前；没有用例锁形状，反向排序发了很久没人发现。
//! 2. **回执自带账目**——`message` 报「N 个目录 + M 个文件」。实测会话
//!    cli1a175d1ea440：输出 28 条、文件排在前的那一段先被读完，模型只复述了它读到的
//!    前 17 条，然后宣布剩下的「是第二层」。条数写在回执上它就知道自己该说几个。
//! 3. **根的写法**——工作目录根是 `'.'`，回执也照它印。`'/'` 不是它的别名：
//!    首部的 `/` 是操作系统的绝对锚点，把 `'/'` 当根写法会让模型下一次
//!    照着回执去列磁盘根。此前描述与示例互相打脸（`PATH_DESC` 说 `'/'` 会被剥掉，
//!    示例却在用 `'/'` 当根），这里把「示例的形式真的能用」变成用例。

use super::*;
use std::sync::Arc;
use symbio_plugin_api::collectors::DefaultToolVisitor;
use symbio_plugin_api::{
    ExecEnv, PluginInvokeRequest, PluginInvokeRequestExt, PluginSimpleRequest, WORKDIR,
};

fn empty_fs() -> Arc<ToolFs> {
    Arc::new(ToolFs::new(Arc::new(DefaultToolVisitor::new())))
}

/// 在临时工作目录里造一棵最小树：两个目录、三个文件。
fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("docs")).unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("README.md"), "hello\n").unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\n").unwrap();
    std::fs::write(root.join("LICENSE"), "mit\n").unwrap();
    dir
}

async fn list(path: &str, workdir: &str, ignore: Option<Value>) -> Value {
    let req = PluginSimpleRequest::new(None, None);
    req.set(WORKDIR, workdir.to_string());
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(req);
    let env = ExecEnv::from_request(&*ctx);
    let mut args = json!({ "path": path });
    if let Some(ig) = ignore {
        args["ignore"] = ig;
    }
    ListTool::new(empty_fs())
        .run(args, &env, ctx)
        .await
        .expect("列举应成功")
}

/// 目录排在文件之前，各自按名称升序；`message` 把两类条数分别报出来。
#[tokio::test]
async fn directories_come_first_and_the_receipt_counts_both_kinds() {
    let dir = fixture();
    let data = list(".", &dir.path().to_string_lossy(), None).await;

    let names: Vec<&str> = data["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec!["docs", "src", "Cargo.toml", "LICENSE", "README.md"],
        "目录必须在前（名升序），文件在后（名升序）；实际: {names:?}"
    );
    assert_eq!(data["count"].as_u64(), Some(5));
    let message = data["message"].as_str().unwrap();
    assert!(
        message.contains("2 个目录 + 3 个文件"),
        "回执要自带账目，弱模型才不会把没复述的条目当成不存在（实际: {message}）"
    );
}

/// `'.'` 是工作目录根，回执照原样印它——`'/'` 已经不是根写法（首部的 `/` 是绝对
/// 锚点，`PATH_DESC` 与 `normalize_addr` 同一口径）。
#[tokio::test]
async fn the_workdir_root_is_named_by_a_dot_not_by_a_slash() {
    let wd = fixture();
    let workdir = wd.path().to_string_lossy().to_string();
    let data = list(".", &workdir, None).await;
    let names: Vec<&str> = data["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert!(
        names.starts_with(&["docs", "src"]),
        "`.` 应列出工作目录根且目录在前（实际: {names:?}）"
    );
}

/// `ignore` 按名称 glob 过滤，计数随之变小（过滤发生在排序与计数之前）。
#[tokio::test]
async fn ignore_glob_filters_before_the_count_is_reported() {
    let dir = fixture();
    let data = list(
        ".",
        &dir.path().to_string_lossy(),
        Some(json!(["*.toml", "src"])),
    )
    .await;
    let names: Vec<&str> = data["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec!["docs", "LICENSE", "README.md"],
        "被 ignore 命中的目录与文件都不该出现（实际: {names:?}）"
    );
    assert!(
        data["message"]
            .as_str()
            .unwrap()
            .contains("1 个目录 + 2 个文件"),
        "账目按过滤后的条目算：{}",
        data["message"]
    );
}

/// 条目回显**自述与契约面名**，但绝不内联契约正文。
///
/// 三层 token 策略的中间一层：`list` 是最热路径，只报「有这个面」；
/// 契约正文由 `vdfs_stat` 给（内联或 `$ref`），模型真要用时再读。
#[test]
fn entries_carry_description_and_contract_faces_without_inlining() {
    use symbio_plugin_api::{ContractFace, NodeContract, VdfsAccess};
    let node = VdfsNode::dir("todo", "任务清单", VdfsAccess::LIST)
        .with_description("本会话的任务清单：一条任务一个文件")
        .with_contract(Some(
            NodeContract::new()
                .with_children(ContractFace::inline(json!({ "type": "object" })))
                .with_body(ContractFace::reference("vap://agent/x/todo/_schema", 1234)),
        ));
    let e = entry_of(&node);
    assert_eq!(
        e["description"],
        json!("本会话的任务清单：一条任务一个文件")
    );
    assert_eq!(e["contract"], json!(["children", "body"]));
    let text = e.to_string();
    assert!(
        !text.contains("$ref"),
        "list 不内联契约，哪怕它是引用：{text}"
    );
    assert!(!text.contains("1234"), "体积数字也只属 stat 那一层：{text}");
}

/// 说明压成一行并截断：换行会让「一行一个条目」的结构在读的时候散架。
#[test]
fn a_multiline_description_is_flattened_and_clipped() {
    use symbio_plugin_api::VdfsAccess;
    let long = format!("第一行\n第二行 {}", "长".repeat(200));
    let node = VdfsNode::dir("d", "d", VdfsAccess::LIST).with_description(long);
    let e = entry_of(&node);
    let d = e["description"].as_str().expect("要有说明");
    assert!(!d.contains('\n'), "换行必须压平");
    assert!(d.chars().count() <= DESC_MAX_CHARS + 1, "超长要截断：{d}");
    assert!(d.ends_with('…'), "截断要留省略号：{d}");
}

/// 没有自述 / 没有契约的节点：两个键都不出现（不是空值）。
#[test]
fn a_plain_node_gains_no_empty_keys() {
    use symbio_plugin_api::VdfsAccess;
    let e = entry_of(&VdfsNode::file("a.md", "a", VdfsAccess::READ));
    assert!(e.get("description").is_none());
    assert!(e.get("contract").is_none());
}
