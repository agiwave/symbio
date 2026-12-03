//! `capabilities` 收集器（工具能力 + 选项）的单元测试。
//!
//! 与实现**同级**分文件（`capabilities.rs` + `capabilities.test.rs`）：
//! 实现只保留生产代码，测试全部放本文件。

use super::*;

use symbio_platform::sdk::capability::capability_option_fields;

// ==================== 选项收集管线（宿主侧） ====================
//
// 原在旧 core 的 `capability/option` 用例，随 `collect_options` 一起搬来
// （先到 `agent/options.rs`，后随收集器合一迁到本文件）。
// 测的是**无父插件时的降级**，不是契约——契约由 `capability/option.rs` 的读协议文档钉住。
//
// 选项行本身的两条（排序 / 去重）是表语义，守门人随 4e 迁到
// `sdk/collectors/tool_visitor.test.rs`（全表共用的唯一实现）。

#[tokio::test]
async fn collect_without_parent_returns_empty() {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(
        symbio_platform::kernel::plugin::PluginSimpleRequest::new(None, None),
    );
    let v = collect_options(None, &ctx).await;
    assert!(capability_option_fields(&*v).await.is_empty());
}

#[test]
fn bound_agent_without_published_scope_falls_back_to_host() {
    // 智能体目录 owner 退场后没有插件发布作用域：绑定 agent_id 仍是合法身份，
    // 权限回落到宿主态，而不是拒绝整轮。
    assert!(require_agent_scope(Some("t84-zero"), None)
        .expect("没有发布作用域不是失败")
        .is_none());
}

#[test]
fn no_agent_bound_may_run_in_host_mode() {
    assert!(require_agent_scope(None, None)
        .expect("没选智能体是合法宿主态")
        .is_none());
}

#[test]
fn published_scope_is_passed_through() {
    let scope = AgentScope {
        id: "t84-zero".into(),
        root: std::path::PathBuf::from("/tmp/agent/t84-zero"),
        permissions: Default::default(),
    };
    let got = require_agent_scope(Some("t84-zero"), Some(scope.clone())).expect("作用域已发布");
    assert_eq!(got.expect("Some").id, scope.id);
}

#[test]
fn published_scope_with_a_different_id_is_rejected() {
    let scope = AgentScope {
        id: "t84-other".into(),
        root: std::path::PathBuf::from("/tmp/agent/t84-other"),
        permissions: Default::default(),
    };
    let err = require_agent_scope(Some("t84-zero"), Some(scope))
        .expect_err("发布作用域与会话绑定不是同一个 Agent 时必须拒绝");
    assert!(
        err.to_string().contains("t84-other"),
        "错误要能指认实际发布的作用域：{err}"
    );
}

/// 作用域校验的真值表（**不依赖并发**）：发布者缺席是正常路径（会话以宿主身份
/// 运行）；发布到了就必须与绑定 id 一致，错配仍拒绝。
#[test]
fn scope_passes_through_or_rejects_a_mismatched_id() {
    let scope = AgentScope {
        id: "t84-zero".into(),
        root: std::path::PathBuf::from("/tmp/agent/t84-zero"),
        permissions: Default::default(),
    };
    // (绑定, 已发布作用域, 本轮是否允许)
    let cases: [(Option<&str>, Option<AgentScope>, bool); 4] = [
        (None, None, true),
        (None, Some(scope.clone()), true),
        (Some("t84-zero"), None, true),
        (Some("t84-zero"), Some(scope.clone()), true),
    ];
    for (bound, published, want_ok) in cases {
        let got = require_agent_scope(bound, published);
        assert_eq!(got.is_ok(), want_ok, "bound={bound:?} 的放行判定翻转");
    }
    let mismatched = AgentScope {
        id: "t84-other".into(),
        root: std::path::PathBuf::from("/tmp/agent/t84-other"),
        permissions: Default::default(),
    };
    assert!(require_agent_scope(Some("t84-zero"), Some(mismatched)).is_err());
}

// ==================== 装配期端口判重（接线判据） ====================

/// 只在自己的 `traverse` 里注册两个**同端口**提供者的父插件。
struct DuplicatePortParent;

struct FixturePort {
    id: &'static str,
}

/// 最小执行体：判重用例从不真执行，容器只判「有没有」。
struct FixtureExecutor;

#[async_trait::async_trait]
impl symbio_plugin_api::port::PortExecutor for FixtureExecutor {
    async fn execute(
        &self,
        _ctx: symbio_plugin_api::port::PortExecContext,
        _input: symbio_plugin_api::port::PortInput,
    ) -> symbio_plugin_api::port::PortOutcome {
        symbio_plugin_api::port::PortOutcome::ok()
    }
}

impl symbio_plugin_api::port::PortProvider for FixturePort {
    fn ports(&self) -> Vec<String> {
        vec!["fixture".to_string()]
    }

    fn provider_id(&self) -> &str {
        self.id
    }

    fn executor(&self) -> Option<Arc<dyn symbio_plugin_api::port::PortExecutor>> {
        Some(Arc::new(FixtureExecutor))
    }
}

#[async_trait::async_trait]
impl Plugin for DuplicatePortParent {
    fn meta(&self) -> symbio_platform::kernel::plugin::PluginMeta {
        symbio_platform::kernel::plugin::PluginMeta::new("duplicate-port", "duplicate-port")
    }

    async fn route(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> symbio_plugin_api::PluginInvokeResponse<symbio_plugin_api::PluginPayload> {
        Err(PluginError::NotFound("duplicate-port".to_string()))
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> symbio_plugin_api::PluginInvokeResponse<symbio_plugin_api::PluginPayload> {
        if ctx.get(symbio_plugin_api::CAPABILITY_VISITOR).is_some() {
            for id in ["a", "b"] {
                let provider: Arc<dyn symbio_plugin_api::port::PortProvider> =
                    Arc::new(FixturePort { id });
                // 登记走装配期容器：同端口第二次登记当场落错误桶。
                symbio_plugin_api::port::register_ports(&ctx, provider.as_ref()).await;
            }
        }
        Ok(symbio_plugin_api::PluginPayload::new(&Vec::<
            serde_json::Value,
        >::new()))
    }
}

/// 判重发生在**登记点**，错误经**调用方 ctx** 可见（`capability_take_errors` 的同一个桶）。
///
/// 这条钉的是接线而不是判重规则本身（规则由 `plugin-api` 的 `port.test.rs` 守）：
/// 容器挂在收集的子 ctx 上，登记错误若不落进桶，两个提供者同端口的装配错误会永远
/// 无人读——判重退化为「照常跑」。
#[tokio::test]
async fn collection_preserves_request_scoped_host_ports() {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(
        symbio_platform::kernel::plugin::PluginSimpleRequest::new(None, None),
    );
    let host_bindings = Arc::new(symbio_plugin_api::port::PortBindings::default());
    assert!(host_bindings
        .bind(
            &["agent.subagent".to_string()],
            "server.worker",
            Some(Arc::new(FixtureExecutor)),
        )
        .is_empty());
    ctx.set(
        symbio_plugin_api::port::PORT_BINDINGS,
        host_bindings.clone(),
    );
    let parent: Arc<dyn Plugin> = Arc::new(DuplicatePortParent);

    collect_capabilities(Some(&parent), &ctx, None).await;

    let collected = ctx
        .get(symbio_plugin_api::port::PORT_BINDINGS)
        .expect("收集器必须发布本轮端口容器");
    assert!(!Arc::ptr_eq(&host_bindings, &collected));
    assert_eq!(host_bindings.bound(), vec!["agent.subagent".to_string()]);
    assert!(collected
        .get("agent.subagent")
        .expect("宿主绑定必须可读")
        .is_some());
    assert!(collected
        .get("fixture")
        .err()
        .expect("插件判重必须保留")
        .contains("fixture"));
}

#[tokio::test]
async fn duplicate_port_providers_are_reported_through_the_collection_ctx() {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(
        symbio_platform::kernel::plugin::PluginSimpleRequest::new(None, None),
    );
    let parent: Arc<dyn Plugin> = Arc::new(DuplicatePortParent);
    collect_capabilities(Some(&parent), &ctx, None).await;

    // 经 plugin-api 的转出口读（与生产 turn 同一条出口；agent 的 sdk 用法是冻结集）。
    let errors = symbio_plugin_api::capability_take_errors(&ctx).await;
    assert_eq!(
        errors.len(),
        1,
        "两个同端口提供者必须落一条判重错误：{errors:?}"
    );
    assert!(
        errors[0].message.contains("fixture"),
        "错误要指名端口：{}",
        errors[0].message
    );
}
