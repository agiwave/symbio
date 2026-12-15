//! `vdfs_read` 的结果形状契约 —— **一个工具，三个面**。
//!
//! 合并前是 `vdfs_stat` / `vdfs_list` / `vdfs_read` 三个工具：模型拿到一个地址时
//! 不知道它是「像文档一样有正文」还是「像目录一样有子项」，只能先猜一个、错了再换
//! ——这是**每读一个陌生地址平均两次往返**的来源。本文件把合并后的判据逐条钉住：
//!
//! 1. **缺省一次拿齐**：目录给 `children`、文件给 `body`，`node` 恒给；
//! 2. **工具面不暴露契约层的 `parts` / `children` 窗口**：参数只有
//!    `path` / `offset` / `max_lines` / `ignore`，避免把工具面撑成第二个协议；
//! 3. 正文仍在 `body.content` 字符串里（消费方 `extract_result` 第 1 条判据），
//!    带行号与分页读数。

use super::*;
use std::sync::Arc;
use symbio_plugin_api::collectors::DefaultToolVisitor;
use symbio_plugin_api::{
    ExecEnv, PluginInvokeRequest, PluginInvokeRequestExt, PluginSimpleRequest, WORKDIR,
};

fn empty_fs() -> Arc<ToolFs> {
    Arc::new(ToolFs::new(Arc::new(DefaultToolVisitor::new())))
}

/// 在临时工作目录里造一棵最小树：`sub/` 里一个文件，根上一个文本文件。
fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("sub")).unwrap();
    std::fs::write(root.join("sub/inner.md"), "x\n").unwrap();
    std::fs::write(root.join("note.txt"), "alpha\nbeta\ngamma\n").unwrap();
    dir
}

async fn read(args: Value, workdir: &str) -> Result<Value, PluginError> {
    let req = PluginSimpleRequest::new(None, None);
    req.set(WORKDIR, workdir.to_string());
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(req);
    let env = ExecEnv::from_request(&*ctx);
    ReadTool::new(empty_fs()).run(args, &env, ctx).await
}

/// 文本文件：缺省给 `node` + `body`，正文在 `body.content` 里带行号与分页读数。
#[tokio::test]
async fn a_text_file_gives_node_and_body_in_one_call() {
    let dir = fixture();
    let data = read(
        json!({ "path": "note.txt", "offset": 2, "max_lines": 1 }),
        &dir.path().to_string_lossy(),
    )
    .await
    .expect("读取应成功");

    assert_eq!(
        data["path"],
        json!("note.txt"),
        "回显请求地址，不是物理路径"
    );
    assert!(
        data["node"]["name"].is_string(),
        "node 面缺省必须给：模型靠它知道类型与访问位"
    );
    assert!(
        data.get("children").is_none(),
        "文件没有 children 面，缺省不该出现这个键"
    );

    let content = data["body"]["content"]
        .as_str()
        .expect("正文必须在 body.content 字符串里（extract_result 第 1 条判据）");
    assert!(
        content.contains("2: beta"),
        "行号必须从 1 起且与请求窗口对齐（实际: {content:?}）"
    );
    assert!(
        !content.contains("alpha"),
        "窗口外的行不该出现（实际: {content:?}）"
    );
    assert!(
        content.contains("[行 2-2，共 3 行]"),
        "分页读数缺失——模型靠它决定下一次 offset（实际: {content:?}）"
    );
    assert_eq!(data["body"]["total_lines"].as_u64(), Some(3));
}

/// 工具面只留常用参数：`children` 窗口（`limit` / `before` / `with_hidden`）
/// 与契约层的 `parts` 收窄不展开给 LLM，避免参数膨胀与同名歧义。
#[test]
fn meta_keeps_llm_surface_minimal() {
    let meta = ReadTool::new(empty_fs()).meta();
    let mut keys: Vec<&str> = meta.input_schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["ignore", "max_lines", "offset", "path"]);
    assert!(
        meta.input_schema["properties"].get("parts").is_none(),
        "parts 是契约层收窄，不属于模型参数"
    );
}

/// 目录：缺省给 `node` + `children`，**一次调用**就知道里面有什么。
///
/// 这正是合并要解决的问题：合并前模型得先 `vdfs_stat` 或 `vdfs_list` 试一次。
#[tokio::test]
async fn a_directory_gives_node_and_children_in_one_call() {
    let dir = fixture();
    let data = read(json!({ "path": "." }), &dir.path().to_string_lossy())
        .await
        .expect("列目录应成功");

    assert!(data["node"].is_object(), "node 面缺省必须给");
    let names: Vec<&str> = data["children"]
        .as_array()
        .expect("目录要给 children 面")
        .iter()
        .map(|e| e["name"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        names,
        vec!["sub", "note.txt"],
        "目录在前、文件在后；工作目录根的其余内容不该串进来"
    );
    assert!(
        data.get("body").is_none(),
        "目录部分没有 r 位，不该硬塞一个 body"
    );
    // 未截断的目录不报计数——children 数组本身就是账目，message 复述它信息量为零。
    assert!(
        data.get("message").is_none(),
        "未截断时回执不报计数，把上下文留给数据：{}",
        data["message"]
    );
}

/// 路径不存在：以地址为主语，物理位置标明「在工作目录 … 下找」——上下文，不是候选地址。
#[tokio::test]
async fn a_missing_path_names_the_address_and_labels_the_workdir_as_context() {
    let dir = fixture();
    let err = read(json!({ "path": "nope.md" }), &dir.path().to_string_lossy())
        .await
        .expect_err("不存在的文件应报错");
    let text = err.to_string();
    assert!(
        text.contains("'nope.md'"),
        "文案要点名失败的那个地址（实际: {text}）"
    );
    assert!(
        text.contains("在工作目录"),
        "物理位置要作为「在哪找的」出现，而不是光秃秃一条路径（实际: {text}）"
    );
    assert!(
        !text.contains("插件未找到"),
        "一次路径拼错不该读成「工具没装」（实际: {text}）"
    );
}
