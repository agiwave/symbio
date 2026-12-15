//! Glossary 插件本体：VDFS 资源挂载（`<根>/glossary/define`），不注册独立工具。
//!
//! 其余扩展面（声明 / 上下文 / 行为）走 `symbio-plugin-api` 的链接期收集，不需要
//! 插件实例参与。**资源由实例应答**：停用插件 ⇒ 实例不构造 ⇒ 地址不可达、行为不生效。

use crate::resource::define_adr;
use crate::PLUGIN_ID_GLOSSARY;
use async_trait::async_trait;
use std::sync::Arc;
use symbio_plugin_api::{
    Plugin, PluginError, PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse,
    PluginMeta, PluginPayload, VdfsAccess,
};

pub struct GlossaryPlugin;

impl GlossaryPlugin {
    /// 工厂方法（满足 `submit_object_creator!` 协议）。无状态、无配置。
    pub fn build(_ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        Arc::new(GlossaryPlugin) as Arc<dyn Plugin>
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new(PLUGIN_ID_GLOSSARY, "术语表")
            .with_description("定义项目术语（Domain×Opened），并把当前术语表作为上下文段喂回")
            .with_version("0.1.0")
            .with_icon(r#"<path d="M4 19.5A2.5 2.5 0 0 1 6.5 17H20"/><path d="M6.5 2H20v20H6.5A2.5 2.5 0 0 1 4 19.5v-15A2.5 2.5 0 0 1 6.5 2z"/>"#)
            .with_root_access(VdfsAccess::LIST_TRAVERSE)
    }
}

#[async_trait]
impl Plugin for GlossaryPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        if ctx.payload_key().is_some() {
            return self.handle_actions(&path, &ctx).await;
        }
        Err(PluginError::NotFound(format!(
            "[glossary] 无自有协议路由：{path}；请经 VDFS 访问 {}",
            define_adr()
        )))
    }
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID_GLOSSARY, GlossaryPlugin::build, dyn Plugin);

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
