//! VDFS 插件 —— **LLM 的地址工具包**
//!
//! ## 职责只有一条
//!
//! `traverse` 中构造 `tools::ToolFs`（持有本次广播的能力管理器）并注册
//! `vdfs_*` 工具：LLM 用它们读、写、列、搜、订阅地址树上的节点。
//!
//! ## 它**不是**路由层
//!
//! 整棵地址树归容器（`CompositeVdfs` + 实例表）：`vap://agent/s1` 由容器按地址
//! 首段直接交给 `agent` 节点，**中间没有转发层**。本插件因此：
//!
//! - 不参与 `route` 分发（地址即路由，没有额外入口段）；
//! - 不回答根（空地址上的 `vdfs.list` 是容器在体系根上的动作）；
//! - 不替别的插件代发动作。
//!
//! 工具执行时也是一条直路：`ToolFs` → `capability_vdfs_root` → 容器 → 属主，
//! 与本插件的 `route` 无关。
//!
//! ## 根名是**协议常量**，不是插件名
//!
//! [`VAP_ADDR_ROOT`] = `VAP_SCHEME`（`vap://`），由平台层静态声明；本插件只是
//! 最早的消费者之一。任何插件拼地址一律 `join_addr(根, 相对路径)`。

use super::{actions, fs::normalize_addr, fs::VAP_ADDR_ROOT, tools, tools::ToolFs};
use crate::PLUGIN_ID_VDFS;
use std::sync::{Arc, Weak};
use symbio_plugin_api::{
    Plugin, PluginError, PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse,
    PluginMeta, PluginPayload, CAPABILITY_VISITOR, TRAVERSE_AVAILABLE_TOOLS,
};
use tokio::sync::RwLock;

// 根名的静态声明：字面量只在本插件内（fs::VAP_ADDR_ROOT），编译期随二进制
// 生效——容器的转发点在任何实例构造之前就要用它。
symbio_plugin_api::inventory::submit! {
    symbio_plugin_api::AddrRootDecl(VAP_ADDR_ROOT)
}

/// VDFS 插件：把**容器注册的 VDFS 根**以一组 `vdfs/*` 操作暴露给前端与 LLM。
///
/// 它不持有挂载点表——根之下有什么，由组合容器决定（见 `crates/symbio-plugin-composite/src/vdfs.rs`）。
pub struct VdfsPlugin {
    parent: Arc<RwLock<Option<Weak<dyn Plugin>>>>,
}

impl VdfsPlugin {
    /// 静态工厂（`submit_object_creator!` 使用）
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        let parent = ctx.parent();
        Arc::new(Self {
            parent: Arc::new(RwLock::new(parent)),
        })
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new("vdfs", "虚拟文件系统")
            .with_description("统一资源与数据访问层（Virtual Dynamic File System）")
            .with_version("0.1.0")
            .with_hidden(true)
    }

    async fn get_parent(&self) -> Option<Arc<dyn Plugin>> {
        let guard = self.parent.read().await;
        guard.as_ref().and_then(|w| w.upgrade())
    }
}

#[async_trait::async_trait]
impl Plugin for VdfsPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // `path` 只剩资源地址：外层容器已经消费 `vdfs` 插件段。这里不能再剥
        // `vdfs/`，否则工作目录下同名的物理目录会被当成协议前缀吃掉。
        let addr = normalize_addr(&path)?;

        // 取容器注册的统一文件系统：本插件只翻译，不认识任何资源类别
        let parent = self.get_parent().await;
        let fs = actions::resolve_fs(parent.as_ref(), &ctx).await;

        // 运行时状态（workdir 等）都在 ctx 上，物理层直接读；本层不再搬运参数。
        actions::handle(&fs, &addr, &ctx).await
    }

    async fn traverse(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        if path != TRAVERSE_AVAILABLE_TOOLS {
            return Err(PluginError::NotFound(format!("未知遍历路径: {path}")));
        }

        if let Some(visitor) = ctx.get(CAPABILITY_VISITOR) {
            // ToolFs 持有本次广播的能力管理器；工具注册进同一个 visitor，
            // 执行时其中已注册好全部挂载资源（容器同时注册的组合根供前端链路用）。
            let fs = Arc::new(ToolFs::new(visitor.clone()));
            // 路径事实提取器：VDFS 工具族的参数统一叫 `path`，工具自己
            // 知道这是路径、翻成开放 kind 事实；沙箱按用户配的目录黑白名单裁决。
            // 沙箱不认识工具名，闸门不认识目录配置——两边只经 `vdfs_path` 对接。
            let path_facts: symbio_plugin_api::collectors::FactsOf = Arc::new(
                |args: &serde_json::Value,
                 ctx: &std::sync::Arc<dyn symbio_plugin_api::PluginInvokeRequest>| {
                    let Some(path) = args.get("path").and_then(|v| v.as_str()) else {
                        return Vec::new();
                    };
                    // 协议分类只有一份实现（crate::protocols）：http/https 走
                    // 网络只读分支，产出 url 事实供沙箱按出站规则裁决；本地/虚拟
                    // 路径才走 vdfs_path 目录黑白名单。两条分支不共用事实键。
                    if crate::protocols::is_outbound_url(path) {
                        vec![symbio_plugin_api::SandboxFact::new(
                            "url",
                            symbio_providers::net::normalized_url_fact(path),
                        )]
                    } else {
                        vec![path_intent_fact(
                            path,
                            ctx.get(symbio_plugin_api::WORKDIR)
                                .as_deref()
                                .unwrap_or_default(),
                        )]
                    }
                },
            );
            for (meta, executor, approval) in tools::vdfs_tools(fs) {
                symbio_plugin_api::collectors::register_tool_with_summary(
                    &ctx,
                    meta,
                    None,
                    Some(path_facts.clone()),
                    approval,
                    executor,
                )
                .await;
            }
        }

        Ok(PluginPayload::new(&Vec::<serde_json::Value>::new()))
    }
}

fn path_intent_fact(path: &str, workdir: &str) -> symbio_plugin_api::SandboxFact {
    let expanded = symbio_plugin_api::plugin_expand_tilde_path(std::path::Path::new(path));
    let raw = expanded.to_string_lossy();
    // 虚拟地址按本插件的地址规则归一（根名是方案前缀，`//` 属于根名）；
    // 其余是物理地址，按工作目录解析。
    let value = match super::fs::normalize_addr(&raw) {
        Ok(addr) if symbio_plugin_api::vdfs_path_within(&addr, VAP_ADDR_ROOT) => addr,
        _ => {
            let normalized = symbio_plugin_api::vdfs_normalize_path(&raw);
            symbio_plugin_api::vdfs_resolve_path(&normalized, workdir)
        }
    };
    symbio_plugin_api::SandboxFact::new("vdfs_path", value)
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID_VDFS, VdfsPlugin::build, dyn Plugin);

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
