//! `crates/symbio-plugin-subagent/src/host/vdfs.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;
use symbio_plugin_api::{PluginDir, PluginInvokeRequest};

#[tokio::test]
async fn whole_agent_package_operations_require_a_manager() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join(PLUGIN_ID_SUBAGENT);
    std::fs::create_dir_all(&root).unwrap();
    agent_fixture(&root, "demo", &[]);
    let plugin = AgentPlugin::new_with_dir(PluginDir::at(root.clone(), PLUGIN_ID_SUBAGENT));
    let cases = [
        ("demo", VdfsRequest::Delete { recursive: true }),
        (
            "",
            VdfsRequest::Action {
                action: VDFS_ACTION_IMPORT.into(),
                payload: None,
            },
        ),
        (
            "demo",
            VdfsRequest::Action {
                action: VDFS_ACTION_EXPORT.into(),
                payload: None,
            },
        ),
    ];
    for caller in [None, Some(VdfsCaller::Model)] {
        let host: Arc<dyn PluginInvokeRequest> =
            Arc::new(symbio_plugin_api::PluginSimpleRequest::new(None, None));
        if let Some(caller) = caller {
            host.set(VDFS_CALLER, caller);
        }
        let ctx = vdfs_context(&host);
        for (path, req) in cases.clone() {
            let err = plugin.dispatch(&ctx, path, req).await.unwrap_err();
            assert!(matches!(err, VdfsError::Forbidden(_)), "{err:?}");
        }
    }
    assert!(tmp.path().join(PLUGIN_ID_SUBAGENT).join("demo").exists());

    let host: Arc<dyn PluginInvokeRequest> =
        Arc::new(symbio_plugin_api::PluginSimpleRequest::new(None, None));
    host.set(VDFS_CALLER, VdfsCaller::Manager);
    plugin
        .dispatch(
            &vdfs_context(&host),
            "demo",
            VdfsRequest::Delete { recursive: true },
        )
        .await
        .unwrap();
    assert!(!tmp.path().join(PLUGIN_ID_SUBAGENT).join("demo").exists());
}

/// `<id>` 之后是 Agent 目录内的任意相对路径（可多段）
#[test]
fn rel_path_splits_agent_and_inner_path() {
    assert!(matches!(parse_rel_path(""), RelPath::Root));
    assert!(matches!(parse_rel_path("/"), RelPath::Root));
    assert!(matches!(parse_rel_path("b1"), RelPath::Agent { id: "b1" }));
    assert!(matches!(
        parse_rel_path("b1.subagent"),
        RelPath::Agent { id: "b1.subagent" }
    ));
    match parse_rel_path("b1/skill/foo/SKILL.md") {
        RelPath::File { id, rel } => {
            assert_eq!(id, "b1");
            assert_eq!(rel, "skill/foo/SKILL.md");
        }
        other => panic!("期望 File，实际：{other:?}"),
    }
    // `AGENTS.md` 不是保留名：它只是包里的一个普通文件（内容由子树的 `memory`
    // 实例解释，本插件不代读）
    match parse_rel_path("b1/AGENTS.md") {
        RelPath::File { id, rel } => {
            assert_eq!(id, "b1");
            assert_eq!(rel, "AGENTS.md");
        }
        other => panic!("期望 File，实际：{other:?}"),
    }
    assert!(matches!(
        parse_rel_path("b1/skill/AGENTS.md"),
        RelPath::File { .. }
    ));
}

/// 路径末段 → 子智能体 id（去掉 `.subagent` 呈现扩展名）
#[test]
fn id_of_strips_presentation_extension() {
    assert_eq!(id_of("demo"), "demo");
    assert_eq!(id_of("demo.subagent"), "demo");
}

// ==================== 概览载荷（「已装能力」的形状） ====================

/// 在临时目录里手搭一个 agent 目录：`<root>/<id>/{manifest.yaml, skill/a, mcp/b, …}`
///
/// 直接写盘（不走 zip 导入）：本组用例关心的是**目录内容 → 概览载荷**这一步，
/// 导入链有自己的测试。这样每个类别下能有确定数目的条目，断言才钉得住。
fn agent_fixture(root: &std::path::Path, id: &str, subdirs: &[(&str, usize)]) -> AgentDirRecord {
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.yaml"),
        format!(
            "spec: \"agent-dir/v2\"\nid: \"{id}\"\nname: \"演示\"\nversion: \"1.0.0\"\nrequires:\n  spec: \"^2\"\n"
        ),
    )
    .unwrap();
    for (kind, n) in subdirs {
        for i in 0..*n {
            std::fs::create_dir_all(dir.join(format!("{kind}/item{i}"))).unwrap();
        }
    }
    AgentDirStore::load_record(&dir).expect("夹具应是合法 agent 目录")
}

/// **「已装能力」是结构化的**，不是一句在源头拼好的话。
///
/// 从前的形状是 `capabilities: "skill、mcp、model"`（`join("、")` 的产物）——
/// 那一句话把「哪一类有几个条目」的信息在源头就丢掉了，详情页再想分开摆也
/// 摆不出来。这条用例钉住三件事：类别清单有序、逐类条目数正确、计数与清单
/// 长度一致。
#[test]
fn dir_info_emits_structured_capabilities() {
    let tmp = tempfile::tempdir().unwrap();
    // 三类，条目数各不相同（避免「碰巧相等」让断言失去区分度）
    let record = agent_fixture(
        tmp.path(),
        "demo",
        &[("skill", 2), ("mcp", 1), ("model", 3)],
    );
    let store = AgentDirStore::new(tmp.path());
    let info = agent_dir_info(&record, &store);

    // ① 类别清单（有序；顺序 = 目录枚举顺序，后端不重排）
    let kinds: Vec<String> = info["capability_kinds"]
        .as_array()
        .expect("capability_kinds 应是数组")
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(kinds.len(), 3, "三类能力：{kinds:?}");
    for k in ["skill", "mcp", "model"] {
        assert!(kinds.contains(&k.to_string()), "缺少类别 {k}：{kinds:?}");
    }

    // ② 逐类条目数（对象形状——前端 `staticDisplay` 逐项展开）
    let caps = info["capabilities"]
        .as_object()
        .expect("capabilities 应是对象（类别 → 条目数），不是拼接好的字符串");
    assert_eq!(caps["skill"], serde_json::json!(2));
    assert_eq!(caps["mcp"], serde_json::json!(1));
    assert_eq!(caps["model"], serde_json::json!(3));

    // ③ 计数与清单长度一致（同一份真相的两种呈现，不许各算各的）
    assert_eq!(info["capability_count"], serde_json::json!(3));
    assert_eq!(caps.len(), kinds.len());
}

/// 没有装配任何能力目录的 agent：能力为空，但**不崩、不撒谎**。
///
/// 三个字段都要给出可用值（`0` / `[]` / `{}`），而不是缺键——缺键会让详情页的
/// static 字段显示成 `—`，而这里「确实是 0 类」是个确切事实。
#[test]
fn dir_info_with_no_capabilities_is_empty_not_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let record = agent_fixture(tmp.path(), "bare", &[]);
    let store = AgentDirStore::new(tmp.path());
    let info = agent_dir_info(&record, &store);

    assert_eq!(info["capability_count"], serde_json::json!(0));
    assert_eq!(info["capability_kinds"], serde_json::json!([]));
    assert_eq!(info["capabilities"], serde_json::json!({}));
}

/// 类别名**不设白名单**：目录里挂了一个没人认识的名字，也必须如实出现。
///
/// agent 目录的子目录由「挂了哪些插件」决定（见 `agent/README.md`），不是一张
/// 固定表。写死类别表就会与真实来源形成两份真相——本用例用一个显然不在任何
/// 预设清单里的名字来钉这一点。
#[test]
fn dir_info_lists_unknown_categories_verbatim() {
    let tmp = tempfile::tempdir().unwrap();
    let record = agent_fixture(tmp.path(), "odd", &[("custom_widget", 1)]);
    let store = AgentDirStore::new(tmp.path());
    let info = agent_dir_info(&record, &store);

    assert_eq!(
        info["capability_kinds"],
        serde_json::json!(["custom_widget"])
    );
    assert_eq!(info["capabilities"]["custom_widget"], serde_json::json!(1));
}

/// 列表节点显式无状态：子智能体是静态配置，不该顶着缺省 `active` 的绿点。
///
/// 前端按 `status` 决定画不画状态点（vdfsCards.cardStatusOf / VdfsCard.showStatus），
/// 缺省 `active` 会画一个不存在的「就绪」提示——这里把「无状态」作为数据下发，
/// 前端零业务改动（同 plugin_manager 分区节点的处置）。
#[test]
fn agent_dir_node_declares_no_status() {
    let tmp = tempfile::tempdir().unwrap();
    let record = agent_fixture(tmp.path(), "demo", &[("skill", 1)]);
    let store = AgentDirStore::new(tmp.path());
    let node = agent_dir_node(&record, &store);

    assert_eq!(node.status, symbio_plugin_api::VDFS_STATUS_NONE);
    assert_eq!(node.kind, PLUGIN_ID_SUBAGENT);
    assert_eq!(node.name, "demo");
    assert_eq!(node.title, "演示");
    assert_eq!(node.ext.as_deref(), Some(VDFS_EXT_FORM));
    assert!(!node.access.write, "子智能体条目只读");
}
