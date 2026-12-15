//! `memory/vdfs.rs` 的单元测试 —— 挂载点的寻址、闸门与不可删除（三个作用域）。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;
use crate::PLUGIN_ID_MEMORY;
use std::path::Path;
use std::sync::Arc;
use symbio_plugin_api::{
    payload_as, plugin_error_as_vdfs, IntoPayload, Plugin, PluginError, PluginInvokeRequest,
    PluginInvokeRequestExt, PluginPayload, PluginSimpleRequest, VdfsResult, WORKDIR,
};
use tempfile::TempDir;

type Ctx = Arc<dyn PluginInvokeRequest>;

/// 在某宿主目录下造一个本插件实例（插件目录 = `<宿主目录>/memory`）
fn plugin_in(host: &std::path::Path) -> Arc<MemoryPlugin> {
    Arc::new(MemoryPlugin::new(
        symbio_plugin_api::PluginDir::at(host.join(PLUGIN_ID_MEMORY), PLUGIN_ID_MEMORY),
        super::super::config::MemoryConfig::default(),
    ))
}

/// 构造调用上下文；`workdir` 为 `None` 即「没有工作区」
fn vctx(workdir: Option<&str>, agent_dir: Option<&Path>) -> Ctx {
    let ctx: Ctx = Arc::new(PluginSimpleRequest::new(None, None));
    if let Some(w) = workdir {
        ctx.set(WORKDIR, w.to_string());
    }
    symbio_providers::attach_scope_providers(
        &*ctx,
        Some(symbio_providers::agent_home_from_addr(
            &symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/a1"),
            agent_dir,
            workdir.map(Path::new),
        )),
    );
    ctx
}

fn manager_vctx(workdir: Option<&str>, agent_dir: Option<&Path>) -> Ctx {
    let ctx: Ctx = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set(VDFS_CALLER, VdfsCaller::Manager);
    if let Some(w) = workdir {
        ctx.set(WORKDIR, w.to_string());
    }
    symbio_providers::attach_scope_providers(
        &*ctx,
        Some(symbio_providers::agent_home_from_addr(
            &symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/a1"),
            agent_dir,
            workdir.map(Path::new),
        )),
    );
    ctx
}

/// 以「route + Action」信封发起一次 vdfs 动作调用，返回原始回包（空载荷用例用）。
async fn call_raw(
    p: &Arc<MemoryPlugin>,
    ctx: &Ctx,
    addr: &str,
    payload: impl IntoPayload,
) -> Result<PluginPayload, PluginError> {
    let sub = ctx.fork();
    sub.set_payload(payload)?;
    p.clone().route(addr.to_string(), sub).await
}

/// 读回包的三个取面助手：读只有一个动作，回包是信封（`node` + 可选 `children` /
/// `body`）。测试关心「哪一面」，信封形状由共享助手收口。
async fn node_of(
    p: &Arc<MemoryPlugin>,
    ctx: &Ctx,
    addr: &str,
    payload: impl IntoPayload,
) -> VdfsResult<VdfsNode> {
    symbio_plugin_api::vdfs_node_of(
        call_raw(p, ctx, addr, payload)
            .await
            .map_err(plugin_error_as_vdfs)?,
    )
}

async fn items_of(
    p: &Arc<MemoryPlugin>,
    ctx: &Ctx,
    addr: &str,
    payload: impl IntoPayload,
) -> VdfsResult<Vec<VdfsItem>> {
    symbio_plugin_api::vdfs_list_items(
        call_raw(p, ctx, addr, payload)
            .await
            .map_err(plugin_error_as_vdfs)?,
    )
}

async fn body_of(
    p: &Arc<MemoryPlugin>,
    ctx: &Ctx,
    addr: &str,
    payload: impl IntoPayload,
) -> VdfsResult<VdfsContent> {
    symbio_plugin_api::vdfs_body_of(
        call_raw(p, ctx, addr, payload)
            .await
            .map_err(plugin_error_as_vdfs)?,
    )
}

/// 以「route + Action」信封发起一次 vdfs 动作调用：动作/载荷一次写进 ctx，
/// 域错误从 PluginError 翻回。
async fn call<T>(
    p: &Arc<MemoryPlugin>,
    ctx: &Ctx,
    addr: &str,
    payload: impl IntoPayload,
) -> VdfsResult<T>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Clone + Send + Sync + 'static,
{
    let sub = ctx.fork();
    sub.set_payload(payload).map_err(plugin_error_as_vdfs)?;
    let resp = p
        .clone()
        .route(addr.to_string(), sub)
        .await
        .map_err(plugin_error_as_vdfs)?;
    payload_as(resp)
}

// ==================== 寻址 ====================

#[tokio::test]
async fn root_node_leaves_its_name_to_the_caller() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let root = node_of(&p, &vctx(None, Some(tmp.path())), "", vdfs_read::ACTION_KEY)
        .await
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
    let nodes = items_of(
        &p,
        &vctx(None, Some(tmp.path())),
        "",
        vdfs_read::Request::children_only(),
    )
    .await
    .unwrap();
    assert_eq!(nodes.len(), 1, "没选工作区 → 只有智能体记忆");
    assert_eq!(nodes[0].node.name, MEMORY_FILE);
    assert_eq!(nodes[0].node.seg(), Some(PLUGIN_ID_MEMORY));

    // 选了工作区：两份都在
    let nodes = items_of(
        &p,
        &vctx(Some(ws.path().to_string_lossy().as_ref()), Some(tmp.path())),
        "",
        vdfs_read::Request::children_only(),
    )
    .await
    .unwrap();
    assert_eq!(nodes.len(), 2, "智能体 + 工作区各一条");
    assert_eq!(nodes[0].node.name, MEMORY_FILE);
    assert_eq!(
        nodes[1].node.name,
        workspace::MOUNT_FILE,
        "工作区条目用挂载名"
    );
    assert_eq!(nodes[1].node.access, VdfsAccess::READ_WRITE);
    assert!(
        !nodes[1].node.deletable,
        "记忆不可删除（删除恒被拒绝）：节点要关掉机制默认的删除入口"
    );
    let contract = nodes[1]
        .node
        .schema_contract()
        .expect("记忆节点要带自描述契约（正文怎么写、能写多大）");
    assert!(contract["body"]["description"]
        .as_str()
        .is_some_and(|d| d.contains("上限")));
    assert_eq!(
        nodes[1].node.effective_ext().as_deref(),
        Some("md"),
        "挂载名即呈现扩展名"
    );
    assert_eq!(nodes[1].node.seg(), Some("workspace"));
}

/// 工作区记忆没有工作区 = 资源不存在（不是「空文件」）
#[tokio::test]
async fn workspace_without_workdir_is_absent() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let stat = node_of(
        &p,
        &vctx(None, Some(tmp.path())),
        workspace::MOUNT_FILE,
        vdfs_read::ACTION_KEY,
    )
    .await;
    assert!(stat.is_err(), "没有工作区 → stat 如实 NotFound");
    let read = body_of(
        &p,
        &vctx(None, Some(tmp.path())),
        workspace::MOUNT_FILE,
        vdfs_read::ACTION_KEY,
    )
    .await;
    assert!(read.is_err(), "没有工作区 → read 无从谈起");
}

/// 根下没有子目录：`sub` 这个地址不存在，读它就是 NotFound（不是空清单）
#[tokio::test]
async fn no_subdirectories_under_the_root() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let err = items_of(
        &p,
        &vctx(None, Some(tmp.path())),
        "sub",
        vdfs_read::Request::children_only(),
    )
    .await
    .unwrap_err();
    // 合读后自述先跑：未知地址在自述那一步就 NotFound，不会再走到「列子项」。
    assert!(format!("{err:?}").contains("未知路径：sub"), "{err:?}");
}

#[tokio::test]
async fn memory_file_is_readable_and_writable() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let ctx = vctx(None, Some(tmp.path()));

    // 还没写过 → 空串（不是错误）
    let text = body_of(&p, &ctx, MEMORY_FILE, vdfs_read::ACTION_KEY)
        .await
        .unwrap()
        .text
        .unwrap();
    assert_eq!(text, "");

    let resp = call::<vdfs_write::Response>(
        &p,
        &ctx,
        MEMORY_FILE,
        vdfs_write::Request {
            content: VdfsContent::text("只改必要之处"),
        },
    )
    .await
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

    let first = call::<vdfs_write::Response>(
        &p,
        &c,
        workspace::MOUNT_FILE,
        vdfs_write::Request {
            content: VdfsContent::text("偏好中文"),
        },
    )
    .await
    .unwrap();
    assert!(first.created, "首次写入即创建");

    let again = call::<vdfs_write::Response>(
        &p,
        &c,
        workspace::MOUNT_FILE,
        vdfs_write::Request {
            content: VdfsContent::text("偏好中文 + 简洁"),
        },
    )
    .await
    .unwrap();
    assert!(!again.created, "覆盖写入不是创建");

    let content = body_of(&p, &c, workspace::MOUNT_FILE, vdfs_read::ACTION_KEY)
        .await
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
    let p = Arc::new(MemoryPlugin::new(
        symbio_plugin_api::PluginDir::at(tmp.path().join(PLUGIN_ID_MEMORY), PLUGIN_ID_MEMORY),
        cfg,
    ));
    let c = vctx(Some(ws.path().to_string_lossy().as_ref()), Some(tmp.path()));

    for (path, label) in [(MEMORY_FILE, "智能体"), (workspace::MOUNT_FILE, "工作区")] {
        let err = call::<vdfs_write::Response>(
            &p,
            &c,
            path,
            vdfs_write::Request {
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
        let err = call::<vdfs_write::Response>(
            &p,
            &c,
            path,
            vdfs_write::Request {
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
        let err = call_raw(&p, &c, path, vdfs_delete::ACTION_KEY)
            .await
            .unwrap_err();
        let err = plugin_error_as_vdfs(err);
        assert!(
            format!("{err:?}").contains("写入空内容"),
            "`{path}` 删除应被拒绝：{err:?}"
        );
    }

    let err = plugin_error_as_vdfs(
        call_raw(&p, &c, "", vdfs_delete::ACTION_KEY)
            .await
            .unwrap_err(),
    );
    assert!(format!("{err:?}").contains("不可删除挂载点"), "{err:?}");
}

/// 配置文档不并列在列表里，但按**真实文件名**仍然可达
#[tokio::test]
async fn config_document_is_reachable_by_its_real_name() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let node = node_of(
        &p,
        &vctx(None, Some(tmp.path())),
        PLUGIN_FILE,
        vdfs_read::ACTION_KEY,
    )
    .await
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

    call::<vdfs_write::Response>(
        &p,
        &manager_vctx(None, Some(tmp.path())),
        PLUGIN_FILE,
        vdfs_write::Request {
            content: VdfsContent::text(r#"{"workspace_enabled": false, "memory_max_bytes": 999}"#),
        },
    )
    .await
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
/// （稳定指令 AGENTS.md 归 agent，动态记忆与配置彻底分离。）
#[tokio::test]
async fn config_document_never_carries_memory_body() {
    let tmp = TempDir::new().unwrap();
    let p = plugin_in(tmp.path());
    let ctx = vctx(None, Some(tmp.path()));

    // 经记忆文件写口写一段正文
    call::<vdfs_write::Response>(
        &p,
        &ctx,
        MEMORY_FILE,
        vdfs_write::Request {
            content: VdfsContent::text("记住：部署走蓝绿。"),
        },
    )
    .await
    .unwrap();

    // 读配置文档：不含任何正文字段，只有闸门
    let content = body_of(&p, &ctx, PLUGIN_FILE, vdfs_read::ACTION_KEY)
        .await
        .unwrap();
    let model: serde_json::Value =
        serde_json::from_str(content.as_text().unwrap_or_default()).unwrap();
    assert!(model.get("agent_memory").is_none(), "配置不再投影记忆正文");
    assert!(model.get("memory_max_bytes").is_some());

    // 正文只在 MEMORY.md 里
    assert_eq!(
        p.store(&vctx(None, Some(tmp.path())))
            .await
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
    let ctx = vctx(None, Some(tmp.path()));

    // 先写正文
    call::<vdfs_write::Response>(
        &p,
        &ctx,
        MEMORY_FILE,
        vdfs_write::Request {
            content: VdfsContent::text("原记忆正文"),
        },
    )
    .await
    .unwrap();

    // 写配置：只带闸门
    call::<vdfs_write::Response>(
        &p,
        &manager_vctx(None, Some(tmp.path())),
        PLUGIN_FILE,
        vdfs_write::Request {
            content: VdfsContent::text(r#"{"memory_max_bytes":777}"#),
        },
    )
    .await
    .unwrap();
    assert_eq!(p.config_slot().read().await.memory_max_bytes, 777);

    // 正文未被配置写入碰过
    assert_eq!(
        p.store(&vctx(None, Some(tmp.path())))
            .await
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
        let host: Ctx = Arc::new(PluginSimpleRequest::new(None, None));
        if let Some(caller) = caller {
            host.set(VDFS_CALLER, caller);
        }
        symbio_providers::attach_scope_providers(
            &*host,
            Some(symbio_providers::agent_home_from_addr(
                &symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/a1"),
                Some(tmp.path()),
                None,
            )),
        );
        let err = call::<vdfs_write::Response>(
            &p,
            &host,
            PLUGIN_FILE,
            vdfs_write::Request {
                content: VdfsContent::text(r#"{"memory_max_bytes":1}"#),
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err, VdfsError::Forbidden(_)), "{err:?}");
        assert_ne!(p.config_slot().read().await.memory_max_bytes, 1);
        call::<vdfs_write::Response>(
            &p,
            &host,
            MEMORY_FILE,
            vdfs_write::Request {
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
    let err = body_of(
        &p,
        &vctx(None, Some(tmp.path())),
        "nope.md",
        vdfs_read::ACTION_KEY,
    )
    .await
    .unwrap_err();
    assert!(format!("{err:?}").contains("未知路径"), "{err:?}");
}
