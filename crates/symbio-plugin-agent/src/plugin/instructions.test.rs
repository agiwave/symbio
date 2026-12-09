//! `instructions.rs` 的单元测试 —— 覆盖语义（工作区优先）、只读。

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

#[tokio::test]
async fn workspace_instruction_overrides_agent_instruction() {
    let agent = TempDir::new().unwrap();
    let work = TempDir::new().unwrap();
    let ctx = ctx_with(
        Some(agent.path()),
        Some(work.path()),
        Some("智能体级人格"),
        Some("工作区级人格"),
    );

    let seg = resolve(&ctx).await.unwrap();
    assert!(seg.body.contains("工作区级人格"), "{}", seg.body);
    assert!(!seg.body.contains("智能体级人格"), "覆盖后不该再读智能体级");
    assert!(render(&seg).contains("【指令】"));
}

#[tokio::test]
async fn falls_back_to_agent_instruction_when_workspace_absent() {
    let agent = TempDir::new().unwrap();
    let ctx = ctx_with(Some(agent.path()), None, Some("智能体级人格"), None);

    let seg = resolve(&ctx).await.unwrap();
    assert!(seg.body.contains("智能体级人格"));
    assert!(render(&seg).contains("【指令】"));
}

#[tokio::test]
async fn empty_workspace_falls_back_to_agent() {
    let agent = TempDir::new().unwrap();
    let work = TempDir::new().unwrap();
    // 工作区文件存在但为空 → 视作没有 → 回退智能体级
    let ctx = ctx_with(
        Some(agent.path()),
        Some(work.path()),
        Some("智能体级人格"),
        Some("   \n"),
    );

    let seg = resolve(&ctx).await.unwrap();
    assert!(seg.body.contains("智能体级人格"));
}

#[tokio::test]
async fn no_instruction_anywhere_injects_nothing() {
    let agent = TempDir::new().unwrap();
    let work = TempDir::new().unwrap();
    let ctx = ctx_with(Some(agent.path()), Some(work.path()), None, None);

    assert!(resolve(&ctx).await.is_none());
}
