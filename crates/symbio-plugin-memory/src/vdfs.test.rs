//! `memory/vdfs.rs` 的单元测试 —— 挂载点的寻址、闸门与不可删除（三个作用域）。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;
use std::path::Path;
use std::sync::Arc;
use symbio_plugin_api::vdfs_context;
use symbio_plugin_api::{
    PluginInvokeRequest, PluginInvokeRequestExt, PluginSimpleRequest, SESSION_DIR, WORKDIR,
};
use tempfile::TempDir;

/// 在某宿主目录下造一个本插件实例（插件目录 = `<宿主目录>/memory`）
fn plugin_in(host: &std::path::Path) -> MemoryPlugin {
    MemoryPlugin::new(
        symbio_plugin_api::PluginDir::at(host.join(PLUGIN_ID_MEMORY), PLUGIN_ID_MEMORY),
        super::super::config::MemoryConfig::default(),
    )
}

/// 构造 VDFS 调用上下文；`workdir` 为 `None` 即「没有工作区」
fn vctx(workdir: Option<&str>, agent_dir: Option<&Path>) -> VdfsContext {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    if let Some(w) = workdir {
        ctx.set(WORKDIR, w.to_string());
    }
    symbio_providers::attach_scope_providers(&*ctx, agent_dir, workdir.map(Path::new), None);
    vdfs_context(&ctx)
}

fn manager_vctx(workdir: Option<&str>, agent_dir: Option<&Path>) -> VdfsContext {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set(VDFS_CALLER, VdfsCaller::Manager);
    if let Some(w) = workdir {
        ctx.set(WORKDIR, w.to_string());
    }
    symbio_providers::attach_scope_providers(&*ctx, agent_dir, workdir.map(Path::new), None);
    vdfs_context(&ctx)
}

/// 构造同时带会话目录的 VDFS 调用上下文
fn vctx_with_session(session_dir: &str, agent_dir: Option<&Path>) -> VdfsContext {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set(SESSION_DIR, session_dir.to_string());
    symbio_providers::attach_scope_providers(&*ctx, agent_dir, None, Some(Path::new(session_dir)));
    vdfs_context(&ctx)
}

// ==================== 寻址 ====================

#[tokio::test]
async fn root_node_leaves_its_name_to_the_caller() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let root = p
        .dispatch(&vctx(None, Some(tmp.path())), "", VdfsRequest::Stat)
        .await
        .unwrap()
        .into_stat()
        .unwrap();
    assert_eq!(root.name, "", "provider 不知道自己被挂在哪里");
    assert!(root.is_dir());
    assert_eq!(root.access, VdfsAccess::LIST_TRAVERSE);
    assert!(root.new_type.is_none(), "根下不可新建");
}

/// 根下列出**两份记忆**：智能体的恒在；工作区的选了工作区才在
#[tokio::test]
async fn root_lists_both_memory_files() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let ws = TempDir::new().unwrap();

    // 没选工作区：只有智能体记忆
    let nodes = p
        .dispatch(&vctx(None, Some(tmp.path())), "", VdfsRequest::List {})
        .await
        .unwrap()
        .into_list()
        .unwrap();
    assert_eq!(nodes.len(), 1, "没选工作区 → 只有智能体记忆");
    assert_eq!(nodes[0].node.name, MEMORY_FILE);
    assert_eq!(nodes[0].node.kind, PLUGIN_ID_MEMORY);

    // 选了工作区：两份都在
    let nodes = p
        .dispatch(
            &vctx(Some(ws.path().to_string_lossy().as_ref()), Some(tmp.path())),
            "",
            VdfsRequest::List {},
        )
        .await
        .unwrap()
        .into_list()
        .unwrap();
    assert_eq!(nodes.len(), 2, "智能体 + 工作区各一条");
    assert_eq!(nodes[0].node.name, MEMORY_FILE);
    assert_eq!(
        nodes[1].node.name,
        workspace::MOUNT_FILE,
        "工作区条目用挂载名"
    );
    assert_eq!(nodes[1].node.access, VdfsAccess::READ_WRITE);
    assert_eq!(
        nodes[1].node.effective_ext().as_deref(),
        Some("md"),
        "挂载名即呈现扩展名"
    );
    assert_eq!(nodes[1].node.kind, "workspace");
}

/// 有会话目录时列出第三份记忆，挂载名点明作用域
#[tokio::test]
async fn root_lists_session_memory_when_scope_is_supplied() {
    let tmp = TempDir::new().unwrap();
    let sess = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());

    let nodes = p
        .dispatch(
            &vctx_with_session(sess.path().to_string_lossy().as_ref(), Some(tmp.path())),
            "",
            VdfsRequest::List {},
        )
        .await
        .unwrap()
        .into_list()
        .unwrap();
    assert_eq!(nodes.len(), 2, "智能体 + 会话各一条");
    assert_eq!(nodes[1].node.name, SESSION_FILE);
    assert_eq!(nodes[1].node.kind, "session");
}

/// 会话记忆经挂载名读写，物理落点是 `{session_dir}/MEMORY.md`
#[tokio::test]
async fn session_memory_uses_mount_name_and_physical_session_file() {
    let tmp = TempDir::new().unwrap();
    let sess = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());

    p.dispatch(
        &vctx_with_session(sess.path().to_string_lossy().as_ref(), Some(tmp.path())),
        SESSION_FILE,
        VdfsRequest::Write {
            content: VdfsContent::text("本会话私有。"),
        },
    )
    .await
    .unwrap();

    assert_eq!(
        std::fs::read_to_string(sess.path().join(session::SESSION_MEMORY_FILE)).unwrap(),
        "本会话私有。"
    );
    let text = p
        .dispatch(
            &vctx_with_session(sess.path().to_string_lossy().as_ref(), Some(tmp.path())),
            SESSION_FILE,
            VdfsRequest::Read,
        )
        .await
        .unwrap()
        .into_read()
        .unwrap()
        .text
        .unwrap();
    assert_eq!(text, "本会话私有。");
}

/// 工作区记忆没有工作区 = 资源不存在（不是「空文件」）
#[tokio::test]
async fn workspace_without_workdir_is_absent() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let stat = p
        .dispatch(
            &vctx(None, Some(tmp.path())),
            workspace::MOUNT_FILE,
            VdfsRequest::Stat,
        )
        .await;
    assert!(stat.is_err(), "没有工作区 → stat 如实 NotFound");
    let read = p
        .dispatch(
            &vctx(None, Some(tmp.path())),
            workspace::MOUNT_FILE,
            VdfsRequest::Read,
        )
        .await;
    assert!(read.is_err(), "没有工作区 → read 无从谈起");
}

/// 根下没有子目录
#[tokio::test]
async fn no_subdirectories_under_the_root() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let err = p
        .dispatch(&vctx(None, Some(tmp.path())), "sub", VdfsRequest::List {})
        .await
        .unwrap_err();
    assert!(format!("{err:?}").contains("没有子目录"), "{err:?}");
}

#[tokio::test]
async fn memory_file_is_readable_and_writable() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());

    // 还没写过 → 空串（不是错误）
    let text = p
        .dispatch(
            &vctx(None, Some(tmp.path())),
            MEMORY_FILE,
            VdfsRequest::Read,
        )
        .await
        .unwrap()
        .into_read()
        .unwrap()
        .text
        .unwrap();
    assert_eq!(text, "");

    let resp = p
        .dispatch(
            &vctx(None, Some(tmp.path())),
            MEMORY_FILE,
            VdfsRequest::Write {
                content: VdfsContent::text("只改必要之处"),
            },
        )
        .await
        .unwrap()
        .into_write()
        .unwrap();
    assert!(resp.created, "首次写入 = 新建");

    assert_eq!(
        std::fs::read_to_string(tmp.path().join(MEMORY_FILE)).unwrap(),
        "只改必要之处",
        "写到宿主目录下，与落位规则同源"
    );
}

/// 工作区记忆经挂载名读写，物理落点是 `{workdir}/MEMORY.md`
#[tokio::test]
async fn workspace_file_roundtrips_to_the_physical_memory_file() {
    let tmp = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let c = vctx(Some(ws.path().to_string_lossy().as_ref()), Some(tmp.path()));

    let first = p
        .dispatch(
            &c,
            workspace::MOUNT_FILE,
            VdfsRequest::Write {
                content: VdfsContent::text("偏好中文"),
            },
        )
        .await
        .unwrap()
        .into_write()
        .unwrap();
    assert!(first.created, "首次写入即创建");

    let again = p
        .dispatch(
            &c,
            workspace::MOUNT_FILE,
            VdfsRequest::Write {
                content: VdfsContent::text("偏好中文 + 简洁"),
            },
        )
        .await
        .unwrap()
        .into_write()
        .unwrap();
    assert!(!again.created, "覆盖写入不是创建");

    let content = p
        .dispatch(&c, workspace::MOUNT_FILE, VdfsRequest::Read)
        .await
        .unwrap()
        .into_read()
        .unwrap();
    assert_eq!(content.text.as_deref(), Some("偏好中文 + 简洁"));

    // 物理落点：工作区根的 MEMORY.md（三层统一），不是挂载名
    assert_eq!(
        std::fs::read_to_string(ws.path().join(workspace::WORK_MEMORY_FILE)).unwrap(),
        "偏好中文 + 简洁",
        "写的是物理文件，挂载名只是寻址面"
    );
    assert!(
        !tmp.path().join(workspace::MOUNT_FILE).exists(),
        "宿主目录下不得出现挂载名文件（那写错地方了）"
    );
}

/// 容量闸门在共享实现里（本插件不重复实现），但拒绝必须能透到调用方——两个作用域同规
#[tokio::test]
async fn writes_over_the_limit_are_rejected_for_both_scopes() {
    let tmp = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    let cfg = super::super::config::MemoryConfig {
        memory_max_bytes: 8,
        workspace_max_bytes: 8,
        ..super::super::config::MemoryConfig::default()
    };
    let p = MemoryPlugin::new(
        symbio_plugin_api::PluginDir::at(tmp.path().join(PLUGIN_ID_MEMORY), PLUGIN_ID_MEMORY),
        cfg,
    );
    let c = vctx(Some(ws.path().to_string_lossy().as_ref()), Some(tmp.path()));

    for (path, label) in [(MEMORY_FILE, "智能体"), (workspace::MOUNT_FILE, "工作区")] {
        let err = p
            .dispatch(
                &c,
                path,
                VdfsRequest::Write {
                    content: VdfsContent::text("x".repeat(64)),
                },
            )
            .await
            .unwrap_err();
        assert!(
            format!("{err:?}").contains("超出容量上限"),
            "{label}超限必须拒绝（不静默截断）：{err:?}"
        );
    }
}

/// 二进制内容两个作用域都拒绝
#[tokio::test]
async fn binary_writes_are_rejected_for_both_scopes() {
    let tmp = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let c = vctx(Some(ws.path().to_string_lossy().as_ref()), Some(tmp.path()));
    for path in [MEMORY_FILE, workspace::MOUNT_FILE] {
        let err = p
            .dispatch(
                &c,
                path,
                VdfsRequest::Write {
                    content: VdfsContent::binary("AA==", 1),
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, VdfsError::Invalid(_)),
            "`{path}` 应拒绝二进制：{err:?}"
        );
    }
}

/// 记忆不可删除（累积型资源）：要清空就写入空内容——两个作用域同规
#[tokio::test]
async fn memory_cannot_be_deleted() {
    let tmp = TempDir::new().unwrap();
    let ws = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let c = vctx(Some(ws.path().to_string_lossy().as_ref()), Some(tmp.path()));

    for path in [MEMORY_FILE, workspace::MOUNT_FILE] {
        let err = p
            .dispatch(&c, path, VdfsRequest::Delete { recursive: false })
            .await
            .unwrap_err();
        assert!(
            format!("{err:?}").contains("写入空内容"),
            "`{path}` 删除应被拒绝：{err:?}"
        );
    }

    let err = p
        .dispatch(&c, "", VdfsRequest::Delete { recursive: true })
        .await
        .unwrap_err();
    assert!(format!("{err:?}").contains("不可删除挂载点"), "{err:?}");
}

/// 配置文档不并列在列表里，但按**真实文件名**仍然可达
#[tokio::test]
async fn config_document_is_reachable_by_its_real_name() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let node = p
        .dispatch(
            &vctx(None, Some(tmp.path())),
            PLUGIN_FILE,
            VdfsRequest::Stat,
        )
        .await
        .unwrap()
        .into_stat()
        .unwrap();
    assert_eq!(node.name, PLUGIN_FILE);
    assert_eq!(node.ext.as_deref(), Some(symbio_plugin_api::VDFS_EXT_FORM));
}

/// **内存态 = 落盘态**（项四）：经配置文档写口改一次闸门，正在生效的那份与
/// 从盘上重新读出来的那份必须逐字段相同——两处状态、一处漂移没人知道，而闸门值
/// 漂移的后果是「面板上写着 999、实际拒绝在 16 KiB」这种没有任何报错的错。
///
/// 用**部分字段**提交（表单的真实形状：只改两项）：`apply` 落内存前按结构体补全
/// 缺省、落盘写的是提交的那份映射，所以「盘上少字段」是常态。判据因此不是
/// 「文件里有五个键」，而是**从这份文件重启得到的内存态 == 当前内存态**。
#[tokio::test]
async fn config_write_leaves_memory_and_disk_in_agreement() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());

    p.dispatch(
        &manager_vctx(None, Some(tmp.path())),
        PLUGIN_FILE,
        VdfsRequest::Write {
            content: VdfsContent::text(r#"{"workspace_enabled": false, "memory_max_bytes": 999}"#),
        },
    )
    .await
    .unwrap()
    .into_write()
    .unwrap();

    let in_memory = serde_json::to_value(&*p.config_slot().read().await).unwrap();
    let on_disk = serde_json::to_value(
        p.config_file()
            .dir()
            .load::<super::super::config::MemoryConfig>()
            .expect("落盘配置应可解析")
            .expect("写过一次 ⇒ 文件在"),
    )
    .unwrap();
    assert_eq!(in_memory, on_disk, "内存槽与盘上重载必须逐字段相同");
    // 未提交的两项照走缺省（不是被清零，也不是沿用上一份的部分值）
    assert_eq!(
        in_memory["memory_inject_max_bytes"],
        serde_json::json!(4 * 1024)
    );
    assert_eq!(
        in_memory["workspace_max_bytes"],
        serde_json::json!(16 * 1024)
    );

    // 重启：同目录再读一次，闸门取值与写之前的内存态一致（读的是同一份文件）。
    let restarted = p
        .config_file()
        .dir()
        .load::<super::super::config::MemoryConfig>()
        .unwrap()
        .unwrap();
    assert_eq!(restarted.effective_memory_max_bytes(), 999);
    assert!(!restarted.workspace_enabled);
}

/// 配置文档**只存开关与闸门**，不含记忆正文：正文只在各自的 MEMORY.md 里。
/// （稳定指令 AGENTS.md 归 setting，动态记忆与配置彻底分离。）
#[tokio::test]
async fn config_document_never_carries_memory_body() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());

    // 经记忆文件写口写一段正文
    p.dispatch(
        &vctx(None, Some(tmp.path())),
        MEMORY_FILE,
        VdfsRequest::Write {
            content: VdfsContent::text("记住：部署走蓝绿。"),
        },
    )
    .await
    .unwrap();

    // 读配置文档：不含任何正文字段，只有闸门
    let content = p
        .dispatch(
            &vctx(None, Some(tmp.path())),
            PLUGIN_FILE,
            VdfsRequest::Read,
        )
        .await
        .unwrap()
        .into_read()
        .unwrap();
    let model: serde_json::Value =
        serde_json::from_str(content.as_text().unwrap_or_default()).unwrap();
    assert!(model.get("agent_memory").is_none(), "配置不再投影记忆正文");
    assert!(model.get("memory_max_bytes").is_some());

    // 正文只在 MEMORY.md 里
    assert_eq!(
        p.agent_store(&vctx(None, Some(tmp.path())))
            .await
            .unwrap()
            .read()
            .await
            .unwrap(),
        "记住：部署走蓝绿。"
    );
}

/// 配置写入只动闸门，不影响记忆正文；非法配置被拒绝
#[tokio::test]
async fn config_write_only_touches_gates() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());

    // 先写正文
    p.dispatch(
        &vctx(None, Some(tmp.path())),
        MEMORY_FILE,
        VdfsRequest::Write {
            content: VdfsContent::text("原记忆正文"),
        },
    )
    .await
    .unwrap();

    // 写配置：只带闸门
    p.dispatch(
        &manager_vctx(None, Some(tmp.path())),
        PLUGIN_FILE,
        VdfsRequest::Write {
            content: VdfsContent::text(r#"{"memory_max_bytes":777}"#),
        },
    )
    .await
    .unwrap();
    assert_eq!(p.config_slot().read().await.memory_max_bytes, 777);

    // 正文未被配置写入碰过
    assert_eq!(
        p.agent_store(&vctx(None, Some(tmp.path())))
            .await
            .unwrap()
            .read()
            .await
            .unwrap(),
        "原记忆正文"
    );
}

#[tokio::test]
async fn only_config_mutation_requires_a_manager() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    for caller in [None, Some(VdfsCaller::Model)] {
        let host: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
        if let Some(caller) = caller {
            host.set(VDFS_CALLER, caller);
        }
        symbio_providers::attach_scope_providers(&*host, Some(tmp.path()), None, None);
        let ctx = vdfs_context(&host);
        let err = p
            .dispatch(
                &ctx,
                PLUGIN_FILE,
                VdfsRequest::Write {
                    content: VdfsContent::text(r#"{"memory_max_bytes":1}"#),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, VdfsError::Forbidden(_)), "{err:?}");
        assert_ne!(p.config_slot().read().await.memory_max_bytes, 1);
        p.dispatch(
            &ctx,
            MEMORY_FILE,
            VdfsRequest::Write {
                content: VdfsContent::text("普通记忆仍可写"),
            },
        )
        .await
        .unwrap();
    }
}

/// 未知路径如实报未知（不为「看起来像记忆」的路径编造语义）
#[tokio::test]
async fn unknown_path_is_not_found() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let err = p
        .dispatch(&vctx(None, Some(tmp.path())), "nope.md", VdfsRequest::Read)
        .await
        .unwrap_err();
    assert!(format!("{err:?}").contains("未知路径"), "{err:?}");
}
