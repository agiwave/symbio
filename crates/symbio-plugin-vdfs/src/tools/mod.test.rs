//! `crates/symbio-plugin-vdfs/src/tools/mod.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;

use symbio_plugin_api::collectors::DefaultToolVisitor;

fn empty_fs() -> Arc<ToolFs> {
    Arc::new(ToolFs::new(Arc::new(DefaultToolVisitor::new())))
}

#[test]
fn metas_are_llm_ready() {
    for (m, _, _) in vdfs_tools(empty_fs()) {
        assert!(!m.description.is_empty());
        assert_eq!(m.category, Some(CapabilityCategory::Resource));
        assert!(m.input_schema.get("type").is_some());
        // examples 由协议适配层（model）追加给 LLM —— 此处只校验「声明了 examples」，
        // 拼接格式归 model 的 `description_for_llm` 自己测（core 不再承载该格式）。
        assert!(m.examples.as_ref().is_some_and(|e| !e.is_empty()));
    }
}

#[test]
fn mutating_tools_declare_approval_targets_and_effects() {
    let expected = [
        ("vdfs_edit", "file_modify"),
        ("vdfs_write", "file_modify"),
        ("vdfs_delete", "file_delete"),
    ];
    for (meta, _, approval) in vdfs_tools(empty_fs()) {
        if let Some((_, effect)) = expected.iter().find(|(name, _)| *name == meta.name) {
            let summary = approval
                .unwrap_or_else(|| panic!("{} 缺少审批摘要", meta.name))
                .summary(&serde_json::json!({"path": "tmp/x"}));
            assert_eq!(summary["effect"], *effect);
            assert_eq!(summary["target"], "tmp/x");
        } else {
            assert!(approval.is_none(), "{} 无需修改状态", meta.name);
        }
    }
}

/// LLM 工具面固定名单：**读只有一个入口**。
///
/// `vdfs_list` / `vdfs_stat` / `vdfs_read` 合并为 `vdfs_read`——模型拿到地址时不知道
/// 它是「像文档一样有正文」还是「像目录一样有子项」，分三个工具就是逼它先猜一次，
/// 猜错再换一个，这是每读一个陌生地址平均两次往返的来源。合并后 `node` / `children` /
/// `body` 三面由一次调用按访问位与节点类型给出。
///
/// **没有 `vdfs_move`**：移动整条下线了（`vdfs.*` 动作契约里没有带第二个地址的
/// 请求）——核心层不收「两个地址」的操作，要用移动由外层组合，当前外层没提供。
/// **没有 `vdfs_mkdir`**：建目录是 `vdfs_write` 的 `kind=dir`，同一能力不留第二份入口。
#[test]
fn tools_cover_all_ops() {
    let names: Vec<String> = vdfs_tools(empty_fs())
        .iter()
        .map(|(m, _, _)| m.name.clone())
        .collect();
    assert_eq!(
        names,
        vec![
            "vdfs_read",
            "vdfs_edit",
            "vdfs_search",
            "vdfs_write",
            "vdfs_delete",
        ]
    );
}

#[test]
fn search_takes_a_glob_not_the_content_search_pattern() {
    let meta = vdfs_tools(empty_fs())
        .into_iter()
        .find(|(m, _, _)| m.name == "vdfs_search")
        .map(|(m, _, _)| m)
        .expect("vdfs_search 在工具清单里");
    let props = meta.input_schema["properties"].as_object().unwrap();
    assert!(props.contains_key("glob"), "文件名匹配参数名是 glob");
    assert!(
        !props.contains_key("pattern"),
        "不与内容搜索共用含糊的 pattern"
    );
    assert_eq!(meta.input_schema["required"], serde_json::json!(["glob"]));
}

/// `vdfs_write` 的两个 kind：`dir` 建目录且拒绝正文，其余落文件。
///
/// 这是建目录**唯一的路径**：模型侧没有第二个建目录的工具，协议侧也没有第二个
/// 动作（`vdfs.mkdir` 已退场）。所以这两条判据必须钉在这里——它守的不只是工具面，
/// 是整条写入链。
#[tokio::test]
async fn write_kind_dir_creates_a_directory_and_refuses_a_body() {
    use symbio_plugin_api::{
        PluginInvokeRequest, PluginInvokeRequestExt, PluginSimpleRequest, WORKDIR,
    };
    let dir = tempfile::tempdir().unwrap();
    let workdir = dir.path().to_string_lossy().to_string();
    let spec = spec::SPECS
        .iter()
        .find(|s| s.name == "vdfs_write")
        .expect("写工具在这张表里");
    let call = spec.call;

    let run = |args: Value| {
        let fs = empty_fs();
        let req = PluginSimpleRequest::new(None, None);
        req.set(WORKDIR, workdir.clone());
        let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(req);
        async move { call(fs, args, ctx).await }
    };

    // 1. kind=dir 真的建出目录，回执说清楚「创建」
    let ok = run(serde_json::json!({ "path": "notes/today", "kind": "dir" }))
        .await
        .expect("建目录应成功");
    assert_eq!(ok["created"], serde_json::json!(true));
    assert!(
        dir.path().join("notes/today").is_dir(),
        "父目录也要一并建出"
    );

    // 2. 目录没有正文：带上 text 必须**明说拒绝**，不能静默丢弃
    let err = run(serde_json::json!({ "path": "bad", "kind": "dir", "text": "x" }))
        .await
        .expect_err("目录不能带正文");
    assert!(
        err.to_string().contains("目录没有正文"),
        "拒绝理由要指向语义而不是格式：{err}"
    );
    assert!(!dir.path().join("bad").exists(), "被拒的调用不该留下半成品");

    // 3. 未知 kind 不许默认落成文件写
    let err = run(serde_json::json!({ "path": "x", "kind": "socket", "text": "x" }))
        .await
        .expect_err("未知 kind 要报错");
    assert!(err.to_string().contains("kind 只能是 file 或 dir"), "{err}");

    // 4. 缺省 kind 仍是写文件（既有调用零改动）
    let ok = run(serde_json::json!({ "path": "notes/a.md", "text": "# hi\n" }))
        .await
        .expect("写文件应成功");
    assert_eq!(ok["created"], serde_json::json!(true));
    assert!(dir.path().join("notes/a.md").is_file());

    // 5. `create` 是写意图位：带上它照常成功（物理层本来就地创建，凭据不报错）；
    //    它的真实语义（就地创建 + 属主只收角色字段）由属主插件自持（见 agent 的智能体创建）。
    let ok =
        run(serde_json::json!({ "path": "created/with-flag.txt", "text": "x", "create": true }))
            .await
            .expect("create=true 应成功");
    assert_eq!(ok["created"], serde_json::json!(true));
    assert!(dir.path().join("created/with-flag.txt").is_file());
}
