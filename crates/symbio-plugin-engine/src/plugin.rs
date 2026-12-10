//! Engine 插件入口：引擎定义的 VDFS 资源面 + 模型加载 / 卸载协议。
//!
//! **用户不直接启停引擎**：详情页只有定义字段与只读状态刷新。进程由 `model`
//! 在用户「加载 / 卸载模型」时，经 `engine.start` / `engine.stop` 动作驱动。
//! 资源面与 `model` 的 provider 同构：`<根>/engine/<id>` 是一个叶子条目。

use std::sync::Arc;

use async_trait::async_trait;

use serde_json::{json, Value};
use symbio_plugin_api::engine_control::{self, LoadPhase, LoadStatus};
use symbio_plugin_api::{
    plugin_dir_from_ctx, respond, respond_empty, vdfs_delete, vdfs_list, vdfs_mkdir, vdfs_read,
    vdfs_stat, vdfs_write, ActionRequest, AdrNewType, Plugin, PluginDir, PluginError,
    PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta, PluginPayload,
    VdfsAccess, VdfsCaller, VdfsContent, VdfsError, VdfsNode, VdfsResult, VDFS_CALLER,
    VDFS_EXT_FORM, VDFS_STATUS_ACTIVE, VDFS_STATUS_DISABLED,
};
use symbio_providers::SingleFileVdfs;

use crate::config::{config_of, normalize, EngineConfig};
use crate::process::{EngineRuntime, EngineStatus};
use crate::PLUGIN_ID_ENGINE;

const LABEL: &str = "引擎";
const MANIFEST: &str = "engine.json";

/// 只读状态刷新的动作标识（详情页按钮；与跨插件路由是两回事）。
pub mod status {
    pub const ACTION_KEY: &str = "engine.status";
}

/// 管理面才允许改定义；启停是 `model` 的内部调用，不在这里判管理面。
fn ensure_manager(ctx: &Arc<dyn PluginInvokeRequest>) -> VdfsResult<()> {
    if ctx.get(VDFS_CALLER) != Some(VdfsCaller::Manager) {
        return Err(VdfsError::Forbidden("只有管理界面可以修改引擎配置".into()));
    }
    Ok(())
}

fn detail_definition() -> Value {
    serde_json::to_value(crate::detail::engine_detail_definition()).unwrap_or(Value::Null)
}

fn node_of(cfg: &EngineConfig, status: &EngineStatus) -> VdfsNode {
    let mut node = VdfsNode::file(&cfg.id, cfg.name.clone(), VdfsAccess::READ_WRITE);
    node.kind = PLUGIN_ID_ENGINE.to_string();
    node.ext = Some(VDFS_EXT_FORM.to_string());
    node.schema = Some(detail_definition());
    node.status = if !cfg.enabled {
        VDFS_STATUS_DISABLED.to_string()
    } else {
        VDFS_STATUS_ACTIVE.to_string()
    };
    node.description = Some(match status.model_path.as_deref() {
        Some(model_path) if !model_path.trim().is_empty() => {
            format!("{model_path} · {}", status.endpoint)
        }
        _ => status.endpoint.clone(),
    });
    node = node
        .with_attribute("running", json!(status.running))
        .with_attribute("ready", json!(status.ready))
        .with_attribute("managed", json!(status.managed))
        .with_attribute("endpoint", json!(status.endpoint))
        .with_attribute("enabled", json!(cfg.enabled));
    if let Some(model_path) = &status.model_path {
        node = node.with_attribute("model_path", json!(model_path));
    }
    node
}

#[derive(Clone)]
pub struct EnginePlugin {
    dir: PluginDir,
    runtime: Arc<EngineRuntime>,
}

impl EnginePlugin {
    pub fn metadata() -> PluginMeta {
        PluginMeta::new("engine", "引擎")
            .with_description(
                "本地推理引擎的定义与运行状态；引擎启停由 model 的加载/卸载动作驱动。",
            )
            .with_version("0.1.0")
            .with_order(3)
            .with_icon(r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 8h4M7 12h10M7 16h6"/>"#)
    }

    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        let dir = plugin_dir_from_ctx(&*ctx, PLUGIN_ID_ENGINE);
        Arc::new(Self::new(dir))
    }

    pub fn new(dir: PluginDir) -> Self {
        Self {
            dir,
            runtime: Arc::new(EngineRuntime::new()),
        }
    }

    fn store(&self) -> SingleFileVdfs {
        SingleFileVdfs::at(self.dir.dir(), PLUGIN_ID_ENGINE, MANIFEST).with_label(LABEL)
    }

    fn id_of(path: &str) -> String {
        symbio_providers::vdfs_id_of(path, PLUGIN_ID_ENGINE)
    }

    fn resolve_id(path: &str, create: bool) -> VdfsResult<String> {
        if !path.trim_matches('/').is_empty() {
            return Ok(Self::id_of(path));
        }
        if !create {
            return Err(VdfsError::invalid(format!(
                "写{LABEL}挂载根需要 create 意图：目录自身没有可覆盖的目标"
            )));
        }
        Ok(symbio_providers::vdfs_auto_id(PLUGIN_ID_ENGINE))
    }

    async fn config_on_disk(&self, id: &str) -> VdfsResult<EngineConfig> {
        let entry = self.store().entry(id).await?;
        config_of(id, entry.raw.as_deref().unwrap_or_default())
            .ok_or_else(|| VdfsError::internal(format!("引擎「{id}」的清单不是合法配置")))
    }

    async fn nodes(&self) -> Vec<VdfsNode> {
        let mut out = Vec::new();
        let Ok(entries) = self.store().entries().await else {
            return out;
        };
        for entry in entries {
            let Some(cfg) = config_of(&entry.id, entry.raw.as_deref().unwrap_or_default()) else {
                continue;
            };
            let status = self.runtime.status(&cfg).await;
            let mut node = node_of(&cfg, &status);
            node.updated_at = entry.updated_at;
            out.push(node);
        }
        out
    }

    /// 动作回执：成功/失败都带数据，调用方据此刷新徽标。
    fn outcome(
        ok: bool,
        message: String,
        data: impl serde::Serialize,
    ) -> PluginInvokeResponse<PluginPayload> {
        respond(&symbio_plugin_api::action::Outcome {
            ok,
            message,
            data: Some(serde_json::to_value(data).unwrap_or(Value::Null)),
        })
    }

    /// 引擎内部运行态 → 跨插件面只保留模型加载事实。
    fn load_status_of(status: &EngineStatus) -> LoadStatus {
        let phase = if status.ready {
            LoadPhase::Ready
        } else if status.running {
            LoadPhase::Loading
        } else {
            LoadPhase::Idle
        };
        LoadStatus {
            phase,
            loaded: status.ready,
            endpoint: status.endpoint.clone(),
            model_path: status.model_path.clone(),
            model: status.model.clone(),
            message: status.message.clone(),
        }
    }

    /// 失败回执也要带端点与请求的模型，调用方才能把错误落回具体条目。
    fn failed_load_status(cfg: &EngineConfig, model_path: &str, message: &str) -> LoadStatus {
        LoadStatus {
            phase: LoadPhase::Failed,
            loaded: false,
            endpoint: cfg.endpoint(),
            model_path: Some(model_path.to_string()),
            model: None,
            message: message.to_string(),
        }
    }

    async fn handle_actions(
        &self,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let key = ctx.payload_key();
        if matches!(
            key.as_deref(),
            Some(vdfs_write::Request::ACTION_KEY) | Some(vdfs_delete::Request::ACTION_KEY)
        ) {
            ensure_manager(ctx)?;
        }

        match key.as_deref() {
            Some(vdfs_list::Request::ACTION_KEY) => {
                if !path.is_empty() {
                    return Err(VdfsError::not_found(format!(
                        "{LABEL}是叶子资源，没有子项：{path}"
                    ))
                    .into());
                }
                respond(&self.nodes().await)
            }
            Some(vdfs_stat::ACTION_KEY) => {
                if path.is_empty() {
                    return respond(
                        &VdfsNode::dir("", LABEL, VdfsAccess::LIST).with_new_type(Some(
                            AdrNewType::new(PLUGIN_ID_ENGINE, LABEL)
                                .with_description("新建推理引擎定义（模型由 model 侧加载）")
                                .with_node_ext(VDFS_EXT_FORM)
                                .with_schema(detail_definition()),
                        )),
                    );
                }
                let id = Self::id_of(path);
                let cfg = self.config_on_disk(&id).await?;
                let entry = self.store().entry(&id).await?;
                let status = self.runtime.status(&cfg).await;
                let mut node = node_of(&cfg, &status);
                node.updated_at = entry.updated_at;
                respond(&node)
            }
            Some(vdfs_read::ACTION_KEY) => {
                if path.is_empty() {
                    return Err(
                        VdfsError::invalid(format!("该路径是目录，不可读取内容：{path}")).into(),
                    );
                }
                let text = self.store().read_text(&Self::id_of(path)).await?;
                respond(&VdfsContent::text(text).with_mime("application/json"))
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                let req = ctx.payload::<vdfs_write::Request>()?;
                let content = req.content;
                if content.binary {
                    return Err(VdfsError::invalid(format!("{LABEL}不支持整包导入（zip）")).into());
                }
                let id = Self::resolve_id(path, content.create)?;
                let text = content.as_text().unwrap_or_default();
                let value = if text.trim().is_empty() {
                    serde_json::to_value(EngineConfig {
                        id: id.clone(),
                        name: id.clone(),
                        ..Default::default()
                    })
                    .unwrap_or_else(|_| json!({ "id": id, "name": id }))
                } else {
                    serde_json::from_str::<Value>(text).map_err(|e| {
                        VdfsError::invalid(format!("engine.json 不是合法 JSON：{e}"))
                    })?
                };
                let cfg: EngineConfig = serde_json::from_value(value)
                    .map_err(|e| VdfsError::invalid(format!("引擎配置无效：{e}")))?;
                let normalized = normalize(cfg, &id).map_err(VdfsError::invalid)?;
                let text = serde_json::to_string_pretty(&normalized)
                    .map_err(|e| VdfsError::internal(e.to_string()))?;
                let created = self.store().write_text(&id, &text).await?;
                let generated = path.trim_matches('/').is_empty().then_some(id);
                respond(&vdfs_write::Response {
                    adr: None,
                    name: generated,
                    created,
                })
            }
            Some(vdfs_delete::Request::ACTION_KEY) => {
                if path.is_empty() {
                    return Err(VdfsError::Forbidden(format!("不可删除挂载点：{path}")).into());
                }
                let id = Self::id_of(path);
                let cfg = self.config_on_disk(&id).await?;
                // 删除定义前先停掉自己拉起的进程：留下一个没有定义的孤儿服务，
                // 用户既看不到也停不了。
                if self.runtime.status(&cfg).await.managed {
                    if let Err(error) = self.runtime.stop(&cfg).await {
                        symbio_plugin_api::plugin_warn!(
                            crate::PLUGIN_ID_ENGINE,
                            "删除引擎前停止进程失败（继续删除定义）：{error}"
                        );
                    }
                }
                self.store().remove(&id).await?;
                respond_empty()
            }
            Some(engine_control::start::ACTION_KEY) => {
                if path.is_empty() {
                    return Err(VdfsError::invalid("引擎启动必须落在具体引擎条目上").into());
                }
                let req = ctx.payload::<engine_control::start::Request>()?;
                let id = Self::id_of(path);
                let cfg = self.config_on_disk(&id).await?;
                match self
                    .runtime
                    .start(&cfg, &req.model_path, req.model_name.as_deref())
                    .await
                {
                    Ok(status) => {
                        let load = Self::load_status_of(&status);
                        Self::outcome(true, load.message.clone(), load)
                    }
                    Err(message) => {
                        let load = Self::failed_load_status(&cfg, &req.model_path, &message);
                        Self::outcome(false, message, load)
                    }
                }
            }
            Some(engine_control::stop::ACTION_KEY) => {
                if path.is_empty() {
                    return Err(VdfsError::invalid("引擎停止必须落在具体引擎条目上").into());
                }
                let id = Self::id_of(path);
                let cfg = self.config_on_disk(&id).await?;
                match self.runtime.stop(&cfg).await {
                    Ok(status) => {
                        let load = Self::load_status_of(&status);
                        Self::outcome(true, load.message.clone(), load)
                    }
                    Err(message) => {
                        let load = LoadStatus {
                            phase: LoadPhase::Failed,
                            message: message.clone(),
                            ..Self::load_status_of(&self.runtime.status(&cfg).await)
                        };
                        Self::outcome(false, message, load)
                    }
                }
            }
            Some(engine_control::load_status::ACTION_KEY) => {
                if path.is_empty() {
                    return Err(VdfsError::invalid("「模型状态」只对引擎条目可用").into());
                }
                let id = Self::id_of(path);
                let cfg = self.config_on_disk(&id).await?;
                respond(&Self::load_status_of(&self.runtime.status(&cfg).await))
            }
            Some(status::ACTION_KEY) => {
                if path.is_empty() {
                    return Err(VdfsError::invalid("「状态」只对引擎条目可用").into());
                }
                let id = Self::id_of(path);
                let cfg = self.config_on_disk(&id).await?;
                let current = self.runtime.status(&cfg).await;
                Self::outcome(true, current.message.clone(), current)
            }
            Some(vdfs_mkdir::ACTION_KEY) => Err(VdfsError::NotImplemented.into()),
            other => Err(PluginError::NotFound(format!(
                "{PLUGIN_ID_ENGINE} 无此动作：{other:?}"
            ))),
        }
    }
}

#[async_trait]
impl Plugin for EnginePlugin {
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
        let path = path.strip_prefix('/').unwrap_or(&path);
        // 跨插件面只有动作（`engine.start` / `engine.stop` / `engine.load_status`）；
        // 引擎运行态是本插件内部事实，不再开只读路由。
        Err(PluginError::NotFound(format!(
            "{PLUGIN_ID_ENGINE} 无此路由：{path}"
        )))
    }

    async fn stop(
        self: Arc<Self>,
        _reason: symbio_plugin_api::PluginStopReason,
    ) -> Result<(), PluginError> {
        self.runtime.stop_all().await;
        Ok(())
    }
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID_ENGINE, EnginePlugin::build, dyn Plugin);

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
