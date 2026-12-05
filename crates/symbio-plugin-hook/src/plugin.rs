//! Hook 插件 - 提供 Hook 事件机制
//!
//! Hook 通过插件路由机制实现：
//! - 其他插件通过 `hook/fire` 路由触发 Hook（路径前缀是**目录名 `hook`**，
//!   不是 `PluginMeta` 的首参——见 [`HooksPlugin::metadata`] 的说明）
//! - Hook 执行结果通过 PluginMessage 返回
//! - 不需要在共享层中添加特殊处理

use super::executor::HookExecutor;
use super::registry::{HookRegistration, HookRegistry};
use async_trait::async_trait;
use std::sync::{Arc, Weak};
use symbio_plugin_api::hook_fire::Request as HookFireRequest;
use symbio_plugin_api::hooks::HookOutput;
use symbio_plugin_api::ActionRequest;
use symbio_plugin_api::SimpleResponse;
use symbio_plugin_api::PLUGIN_ID_HOOK;
use symbio_plugin_api::{
    Plugin, PluginError, PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse,
    PluginMeta, PluginPayload, PluginStopReason,
};
use tokio::sync::RwLock;

#[derive(Clone)]
pub struct HooksPlugin {
    registry: Arc<RwLock<HookRegistry>>,
    executor: Arc<HookExecutor>,
    parent: Arc<RwLock<Option<Weak<dyn Plugin>>>>,
}

impl HooksPlugin {
    /// 静态工厂：从 PluginInvokeRequest 构造 Plugin 实例
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        let parent = ctx.parent();
        Arc::new(HooksPlugin::new(parent)) as Arc<dyn Plugin>
    }

    pub fn new(parent: Option<Weak<dyn Plugin>>) -> Self {
        Self {
            registry: Arc::new(RwLock::new(HookRegistry::new())),
            executor: Arc::new(HookExecutor::new()),
            parent: Arc::new(RwLock::new(parent)),
        }
    }

    /// 插件元信息。
    ///
    /// 首参（`PluginMeta::id`）**必须等于插件目录名**，这是全仓统一的地址规则：
    /// 容器（`composite`）按**目录名**建实例表并在 `route` 里按它分发
    /// （见 `composite.rs`「目录名 = 实例名」），因此目录名才是真正的路由前缀。
    ///
    /// 这里曾写死 `"hooks"`——与目录名 `hook`、工厂 id `PLUGIN_ID_HOOK` 都不一致。
    /// `Plugin::meta()` 唯一生产消费方是 `composite/vdfs.rs`（读 `order`/`root_access`/
    /// `name`/`description`/`hidden` 聚合组合视图），但路由按目录名分发、
    /// `PluginMeta.id` 不参与路由，所以那个错名**不影响路由**，却足以让
    /// `docs/004-ref/006-当前事实表.md` 的生成器与三处文档写出 `hooks/fire` 这类**不存在的路由**。
    /// 改用 `PLUGIN_ID_HOOK` 后三者对齐，由 `scripts/audits/plugin-entry-audit.mjs` 的 E-001 守住。
    pub fn metadata() -> PluginMeta {
        PluginMeta::new(PLUGIN_ID_HOOK, "钩子插件")
            .with_description("提供事件钩子机制，支持插件间事件订阅与触发")
            .with_version("0.1.0")
            .with_icon(r#"<path d="M12 2v9"/><path d="M12 11a5 5 0 1 0 5 5"/>"#)
    }

    /// 动作分发：按动作标识分派（`path` 在这两个动词上没有额外语义）。
    ///
    /// 未知动作如实报 `NotImplemented`——不落到路径表去猜，也不假装成功。
    async fn handle_actions(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        match ctx.payload_key().as_deref() {
            Some(HookFireRequest::ACTION_KEY) => self.fire(ctx.clone()).await,
            Some(HookRegistration::ACTION_KEY) => self.handle_register(ctx.clone()).await,
            _ => Err(PluginError::NotImplemented),
        }
    }

    /// `hook.fire`：触发一次命名 hook，回包是执行结果本身。
    async fn fire(&self, ctx: Arc<dyn PluginInvokeRequest>) -> PluginInvokeResponse<PluginPayload> {
        let resp = self.handle_fire(ctx).await?;
        Ok(PluginPayload::new(&resp))
    }

    async fn handle_fire(
        &self,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<HookOutput> {
        let req: HookFireRequest = ctx.payload()?;
        let workdir = ctx.get(symbio_plugin_api::WORKDIR).unwrap_or_default();

        let configs = self
            .registry
            .read()
            .await
            .get_hooks(req.event.event_name())
            .await;
        let result = self
            .executor
            .execute(configs.as_slice(), &req.event, &workdir)
            .await;

        Ok(result)
    }

    async fn handle_register(
        &self,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let reg: HookRegistration = ctx.payload()?;

        self.registry.write().await.register(&reg).await;

        Ok(PluginPayload::new(&SimpleResponse::ok()))
    }

    async fn handle_list(&self) -> PluginInvokeResponse<PluginPayload> {
        let hooks = self.registry.read().await.list_hooks().await;
        Ok(PluginPayload::new(&hooks))
    }

    async fn get_parent(&self) -> Option<Arc<dyn Plugin>> {
        let guard = self.parent.read().await;
        guard.as_ref().and_then(|w| w.upgrade())
    }
}

#[async_trait]
impl Plugin for HooksPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    /// 停用即清空注册态：
    /// hook 注册只活在内存里，没有常驻任务——要收口的只有这张名单。
    async fn stop(self: Arc<Self>, _reason: PluginStopReason) -> Result<(), PluginError> {
        self.registry.write().await.clear().await;
        Ok(())
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let path = path.strip_prefix('/').unwrap_or(&path);

        if path.starts_with('/') {
            if let Some(parent) = self.get_parent().await {
                return parent.route(path.to_string(), ctx).await;
            }
        }

        // 统一入口：带动作标识的调用交动作表按标识分派（`hook.fire` 由其它插件经
        // `action_call` 发起）；不带动作标识按 URI 走路径表，两条入口共用同一段实现。
        if ctx.payload_key().is_some() {
            return self.handle_actions(&ctx).await;
        }

        match path {
            // 触发一次命名 hook（生命周期点调用，插件之间的通用挂钩）。
            "fire" => self.fire(ctx).await,
            // 注册一个 hook。
            "register" => self.handle_register(ctx).await,
            // 列出已注册的 hook。
            "list" => self.handle_list().await,
            _ => Err(PluginError::NotFound(format!("Unknown path: {path}"))),
        }
    }
}

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;

symbio_plugin_api::submit_object_creator!(PLUGIN_ID_HOOK, HooksPlugin::build, dyn Plugin);
