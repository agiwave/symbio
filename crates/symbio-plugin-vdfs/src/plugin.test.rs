//! `crates/symbio-plugin-vdfs/src/plugin.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;

use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::PluginSimpleRequest;

fn build_plugin() -> Arc<dyn Plugin> {
    VdfsPlugin::build(Arc::new(PluginSimpleRequest::new(None, None)))
}

fn ctx_with_path() -> Arc<dyn PluginInvokeRequest> {
    Arc::new(PluginSimpleRequest::new(None, None))
}

#[test]
fn tool_path_facts_resolve_physical_addresses_but_preserve_virtual_root() {
    assert_eq!(
        path_intent_fact(r"src\main.rs", r"C:\work\repo"),
        symbio_plugin_api::SandboxFact::new("vdfs_path", "c:/work/repo/src/main.rs")
    );
    assert_eq!(
        path_intent_fact("vap://sandbox/strict", "/workspace"),
        symbio_plugin_api::SandboxFact::new("vdfs_path", "vap://sandbox/strict")
    );
    assert_eq!(
        path_intent_fact("VAP://sandbox/strict", "/workspace"),
        symbio_plugin_api::SandboxFact::new("vdfs_path", "vap://sandbox/strict")
    );
    assert_eq!(
        path_intent_fact("/etc/passwd", "/workspace"),
        symbio_plugin_api::SandboxFact::new("vdfs_path", "/etc/passwd")
    );
}

#[tokio::test]
async fn route_unknown_path_is_not_found() {
    let err = build_plugin()
        .route("bogus".to_string(), ctx_with_path())
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::NotFound(_)));
}

/// 根不由本插件回答：空地址上的 `vdfs.read` 是容器在体系根上的动作（根归容器）。
/// 没有容器时本插件不会给出根清单——报错即可，具体错误由物理半的上下文决定。
#[tokio::test]
async fn root_list_belongs_to_the_container_not_this_plugin() {
    let ctx = ctx_with_path();
    ctx.set_payload(vdfs_read::Request::children_only())
        .unwrap();
    assert!(build_plugin().route(String::new(), ctx).await.is_err());
}

/// 无容器时未知子目录仍报 NotFound：虚拟半降级语义——只有「自身目录」可列出 /
/// 可 stat（内容为空），其余地址一律 `NotFound`。消费者无需为「没有容器」写分支：
/// 「系统没有资源」与「资源为空」表现一致。
#[tokio::test]
async fn list_unknown_dir_is_not_found_even_without_a_container() {
    let ctx = ctx_with_path();
    ctx.set_payload(vdfs_read::Request::children_only())
        .unwrap();
    let err = build_plugin()
        .route("vap://nope".to_string(), ctx)
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::NotFound(_)));
}

/// LLM 工具面固定名单：**读只有一个入口**（`vdfs_read` 一次给 `node` / `children` /
/// `body` 三面）。分三个工具就是逼模型先猜地址是文档还是目录，猜错一次多一次往返。
#[test]
fn tools_cover_all_ops() {
    let visitor: Arc<dyn symbio_plugin_api::Registry> =
        Arc::new(symbio_plugin_api::collectors::DefaultToolVisitor::new());
    let names: Vec<String> = tools::vdfs_tools(Arc::new(ToolFs::new(visitor)))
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

/// 静态声明可达（本 crate 编译进了 vdfs 插件，它提交了根名）。
/// 具体的名字归本插件——这里只钉「声明机制在工作」，并把归一化结果钉在常量上。
#[test]
fn declaration_is_reachable_and_normalized() {
    let root = symbio_plugin_api::descend_addr("", "");
    assert_eq!(root, VAP_ADDR_ROOT);
    // 根是方案前缀：只保留 `://`，不再带路径分隔符。
    assert!(
        root.ends_with("://") && !root.starts_with('/'),
        "应已归一化: {root}"
    );
}

/// 转发跳的改写规则：顶层落到声明的根；嵌套时在当前父地址上续接
#[test]
fn descend_starts_at_root_then_layers() {
    // 顶层（转发方自己没有父地址）→ 根 + 本级名（方案根后不另加分隔符）
    assert_eq!(
        symbio_plugin_api::descend_addr("", "agent"),
        format!("{VAP_ADDR_ROOT}agent")
    );
    assert_eq!(
        symbio_plugin_api::descend_addr("  ", "agent"),
        format!("{VAP_ADDR_ROOT}agent")
    );
    // 嵌套（转发方已有父地址）→ 原地续接，不回落到根
    assert_eq!(
        symbio_plugin_api::descend_addr("@elsewhere/agent/b1", "sub"),
        "@elsewhere/agent/b1/sub"
    );
}
