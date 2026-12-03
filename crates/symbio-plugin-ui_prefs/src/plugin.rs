//! ui_prefs 插件本体 —— 界面偏好的**后端权威**。
//!
//! ## 为什么独立成插件
//!
//! 外观 / 提示音此前是 `plugin_manager` 的自有分区，数据在前端 localStorage 里，
//! 后端没有任何归属——这破坏了「一切皆插件」的一致性。本插件把那两份
//! 数据接成一份配置文档 `<根>/ui_prefs/PLUGIN.yml`，读写与落盘由
//! [`PluginConfigFile`] 承担；前端 localStorage 退为**首屏快照 + 离线降级**（见 `main.ts`）。
//!
//! ## 不声明 configurable（刻意）
//!
//! 普通配置型插件会经 `capability_announce_configurable` 把自己的表单声明挂到
//! 插件管理条目上。本插件**不做这件事**：外观 / 提示音的入口是
//! `<插件管理>/appearance`，由 `plugin_manager` 把读写转发到这里；若再声明一份
//! configurable，用户会在 `ui_prefs` 条目里看到第二张外观表单——同一份数据的两个
//! 入口，其中一张还是通用表单，不是专属面板。

use super::config::{config_definition, UiPrefsConfig};
use async_trait::async_trait;
use std::sync::Arc;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::PLUGIN_ID_UI_PREFS;
use symbio_plugin_api::{
    plugin_dir_from_ctx, respond, ActionRequest, Plugin, PluginConfigFile, PluginDir, PluginError,
    PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta, PluginPayload,
    VdfsAccess, VdfsCaller, VdfsError, VdfsItem, VdfsNode, PLUGIN_FILE, VDFS_CALLER,
};
use tokio::sync::RwLock;

/// 界面偏好插件
pub struct UiPrefsPlugin {
    /// 生效配置（写入经 [`PluginConfigFile::apply`] 落盘）
    config: Arc<RwLock<UiPrefsConfig>>,
    /// 配置文件的呈现与校验（`<根>/ui_prefs/PLUGIN.yml`）
    config_file: PluginConfigFile,
}

impl UiPrefsPlugin {
    /// 静态工厂：从 PluginInvokeRequest 构造 Plugin 实例
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        let dir = plugin_dir_from_ctx(&*ctx, PLUGIN_ID_UI_PREFS);
        let config: UiPrefsConfig = match dir.load::<UiPrefsConfig>() {
            Ok(Some(c)) => c,
            Ok(None) => UiPrefsConfig::default(),
            Err(e) => {
                symbio_plugin_api::plugin_warn!("ui_prefs", "读取界面偏好失败，改用默认值：{e}");
                UiPrefsConfig::default()
            }
        };
        Arc::new(Self::new(dir, config)) as Arc<dyn Plugin>
    }

    pub fn new(dir: PluginDir, config: UiPrefsConfig) -> Self {
        Self {
            config: Arc::new(RwLock::new(config)),
            config_file: PluginConfigFile::new(dir, "界面偏好", config_definition()),
        }
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new(PLUGIN_ID_UI_PREFS, "界面偏好")
            .with_description("外观与提示音的后端权威数据；入口在插件管理的「外观」分区。")
            .with_version("0.1.0")
            .with_order(14)
            .with_icon(r#"<line x1="4" y1="21" x2="4" y2="14"/><line x1="4" y1="10" x2="4" y2="3"/><line x1="12" y1="21" x2="12" y2="12"/><line x1="12" y1="8" x2="12" y2="3"/><line x1="20" y1="21" x2="20" y2="16"/><line x1="20" y1="12" x2="20" y2="3"/><line x1="1" y1="14" x2="7" y2="14"/><line x1="9" y1="8" x2="15" y2="8"/><line x1="17" y1="16" x2="23" y2="16"/>"#)
            // 配置型挂载点：入口在**插件管理的外观分区**，不进侧边栏
            .with_hidden(true)
    }
}

/// 无装配上下文的实例（仅测试）
#[cfg(test)]
impl Default for UiPrefsPlugin {
    fn default() -> Self {
        Self::new(
            PluginDir::at(
                std::env::temp_dir().join("symbio-test/ui_prefs"),
                PLUGIN_ID_UI_PREFS,
            ),
            UiPrefsConfig::default(),
        )
    }
}

#[async_trait]
impl Plugin for UiPrefsPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    /// 路由入口：`vdfs.` 动作走配置文档四臂，其余无自有协议——界面偏好一律经 VDFS 访问。
    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        if ctx.payload_key().is_some_and(|k| k.starts_with("vdfs.")) {
            return self.handle_vdfs(&path, &ctx).await;
        }
        Err(PluginError::NotFound(format!(
            "ui_prefs 无自有协议路由 `{path}`；界面偏好一律经 VDFS 访问（{}）",
            symbio_plugin_api::absolute_addr(&ctx, symbio_plugin_api::PLUGIN_FILE)
        )))
    }
}

// ==================== VDFS：`<根>/ui_prefs/PLUGIN.yml` ====================

/// 挂载点根节点的标题（handle_vdfs 的自答臂与配置文件标签共用这一份）。
const MOUNT_TITLE: &str = "界面偏好";

/// 配置正文只对管理界面开放（读 / 写正文前检查；元数据不受限）。
fn ensure_config_manager(ctx: &Arc<dyn PluginInvokeRequest>) -> Result<(), VdfsError> {
    if ctx.get(VDFS_CALLER) != Some(VdfsCaller::Manager) {
        return Err(VdfsError::Forbidden(
            "只有管理界面可以访问插件配置正文".into(),
        ));
    }
    Ok(())
}

impl UiPrefsPlugin {
    /// vdfs 动作分发：route 按 `vdfs.` 前缀 payload key 转入，各臂与配置挂载点语义一致。
    async fn handle_vdfs(
        &self,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let file = &self.config_file;
        let not_found = || VdfsError::not_found(format!("未知路径：{path}"));
        match ctx.payload_key().as_deref() {
            // 挂载根下恒为「一个配置文件」：空路径列它，非空路径无子项
            Some(vdfs_list::Request::ACTION_KEY) => {
                if path.is_empty() {
                    respond(&vec![VdfsItem::new(file.node())])
                } else {
                    Err(VdfsError::not_found(format!(
                        "{MOUNT_TITLE}是配置挂载点，没有子项：{path}"
                    ))
                    .into())
                }
            }
            // 自身根：**名字留空**——存储侧不知道自己的挂载名，由使用方回填
            Some(vdfs_stat::ACTION_KEY) => match path {
                "" => respond(&VdfsNode::dir("", MOUNT_TITLE, VdfsAccess::LIST)),
                PLUGIN_FILE => respond(&file.node()),
                _ => Err(not_found().into()),
            },
            Some(vdfs_read::ACTION_KEY) => {
                if path == PLUGIN_FILE {
                    ensure_config_manager(ctx)?;
                    let content = file.read(&self.config).await?;
                    return respond(&content);
                }
                Err(not_found().into())
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                if path == PLUGIN_FILE {
                    ensure_config_manager(ctx)?;
                    let req: vdfs_write::Request = ctx.payload()?;
                    let resp = file.apply(&self.config, &req.content).await?;
                    return respond(&resp);
                }
                Err(not_found().into())
            }
            _ => Err(not_found().into()),
        }
    }
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID_UI_PREFS, UiPrefsPlugin::build, dyn Plugin);

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
