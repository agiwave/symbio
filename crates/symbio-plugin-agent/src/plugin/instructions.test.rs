//! `instructions.rs` 的单元测试 —— 三级回落（工作区 > 智能体 > 插件）、只读。

use super::*;
use std::path::Path;
use std::sync::Arc;
use symbio_plugin_api::PluginInvokeRequest;
use tempfile::TempDir;

/// 构造带两级作用域 provider 的 ctx，并按需落文件。
fn ctx_with(
    agent_dir: Option<&Path>,
    work_dir: Option<&Path>,
    agent_body: Option<&str>,
    work_body: Option<&str>,
) -> Arc<dyn PluginInvokeRequest> {
    if let (Some(d), Some(b)) = (agent_dir, agent_body) {
        std::fs::write(d.join(INSTRUCTION_FILE_NAME), b).unwrap();
    }
    if let (Some(d), Some(b)) = (work_dir, work_body) {
        std::fs::write(d.join(INSTRUCTION_FILE_NAME), b).unwrap();
    }
    let ctx: Arc<dyn PluginInvokeRequest> =
        Arc::new(symbio_plugin_api::PluginSimpleRequest::new(None, None));
    symbio_providers::attach_scope_providers(
        &*ctx,
        Some(symbio_providers::agent_home_from_addr(
            &symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/session"),
            agent_dir,
            work_dir,
        )),
    );
    ctx
}

/// 在插件目录落一份 AGENTS.md（兜底默认人格）。
fn write_plugin(plugin_dir: &Path, body: &str) {
    std::fs::write(plugin_dir.join(INSTRUCTION_FILE_NAME), body).unwrap();
}

#[tokio::test]
async fn workspace_overrides_agent_and_plugin() {
    let agent = TempDir::new().unwrap();
    let work = TempDir::new().unwrap();
    let plugin = TempDir::new().unwrap();
    write_plugin(plugin.path(), "插件级人格");
    let ctx = ctx_with(
        Some(agent.path()),
        Some(work.path()),
        Some("智能体级人格"),
        Some("工作区级人格"),
    );

    let seg = resolve(&ctx, plugin.path()).await.unwrap();
    assert_eq!(seg.title, WORKSPACE_TITLE);
    assert!(seg.body.contains("工作区级人格"), "{}", seg.body);
    assert!(!seg.body.contains("智能体级人格"), "覆盖后不该再读智能体级");
    assert!(!seg.body.contains("插件级人格"), "覆盖后不该再读插件级");
}

#[tokio::test]
async fn agent_falls_back_when_workspace_absent() {
    let agent = TempDir::new().unwrap();
    let plugin = TempDir::new().unwrap();
    write_plugin(plugin.path(), "插件级人格");
    let ctx = ctx_with(Some(agent.path()), None, Some("智能体级人格"), None);

    let seg = resolve(&ctx, plugin.path()).await.unwrap();
    assert_eq!(seg.title, AGENT_TITLE);
    assert!(seg.body.contains("智能体级人格"));
    assert!(
        !seg.body.contains("插件级人格"),
        "智能体级有内容就不该回落插件级"
    );
}

#[tokio::test]
async fn plugin_falls_back_when_both_absent() {
    let agent = TempDir::new().unwrap();
    let work = TempDir::new().unwrap();
    let plugin = TempDir::new().unwrap();
    write_plugin(plugin.path(), "插件级人格");
    // 工作区文件存在但为空、智能体级不存在 → 回落插件级
    let ctx = ctx_with(Some(agent.path()), Some(work.path()), None, Some("   \n"));

    let seg = resolve(&ctx, plugin.path()).await.unwrap();
    assert_eq!(seg.title, PLUGIN_TITLE);
    assert!(seg.body.contains("插件级人格"));
}

#[tokio::test]
async fn nothing_injects_nothing() {
    let agent = TempDir::new().unwrap();
    let work = TempDir::new().unwrap();
    let plugin = TempDir::new().unwrap();
    let ctx = ctx_with(Some(agent.path()), Some(work.path()), None, None);

    assert!(resolve(&ctx, plugin.path()).await.is_none());
}
