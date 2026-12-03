//! setting 插件本体 —— 本智能体自身的**信息设置**（见 [`super`] 的模块文档）。
//!
//! 本插件只有一件事：**把「我是谁、我怎么说话」交给模型看，并让用户改得动它**。
//! 因此它在 `traverse` 里交出两样东西——
//!
//! 1. **系统提示词**（`CapabilityRow::prompt`）：[`segment`] 拼出的【本智能体】段；
//! 2. **VDFS 挂载点**（`<根>/setting`）：配置文档本身，用户在设置页 / 该地址上编辑。
//!
//! 挂载点是**纯配置挂载点**：四臂 vdfs 动作（list / stat / read / write）由本文件的
//! [`SettingPlugin::handle_vdfs`] 按 route 动作分发（`vdfs.` 前缀 payload key）回答，
//! 呈现与校验共用 [`PluginConfigFile`]。
//!
//! ## 本插件不认识「系统」与「子智能体」
//!
//! 它被装配在哪个智能体目录下，就描述哪个智能体——两个作用域是**同一个插件的两个
//! 实例**。子树实例的注册经作用域访问器加 `agent/<id>/` 前缀，
//! 与系统侧并集且不撞名。

use super::config::{config_definition, SettingConfig};
use super::instructions;
use super::segment;
use async_trait::async_trait;
use std::sync::Arc;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::PLUGIN_ID_SETTING;
use symbio_plugin_api::{
    capability_announce_configurable, plugin_dir_from_ctx, respond, ActionRequest, CapabilityRow,
    Plugin, PluginConfigFile, PluginDir, PluginError, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginInvokeResponse, PluginMeta, PluginPayload, VdfsAccess, VdfsCaller, VdfsError, VdfsItem,
    VdfsNode, CAPABILITY_VISITOR, PLUGIN_FILE, TRAVERSE_AVAILABLE_TOOLS, VDFS_CALLER,
};
use tokio::sync::RwLock;

/// setting 插件。
pub struct SettingPlugin {
    /// 生效配置（配置文档的写入经 [`PluginConfigFile::apply`] 落在这里）
    config: Arc<RwLock<SettingConfig>>,
    /// 配置文件的呈现与校验（`<根>/setting/PLUGIN.yml`）
    config_file: PluginConfigFile,
}

impl SettingPlugin {
    /// 静态工厂：从 PluginInvokeRequest 构造 Plugin 实例
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        let dir = plugin_dir_from_ctx(&*ctx, PLUGIN_ID_SETTING);
        let config: SettingConfig = match dir.load::<SettingConfig>() {
            Ok(Some(c)) => c,
            Ok(None) => SettingConfig::default(),
            Err(e) => {
                symbio_plugin_api::plugin_warn!("setting", "读取自身配置失败，改用默认值：{e}");
                SettingConfig::default()
            }
        };
        Arc::new(Self::new(dir, config)) as Arc<dyn Plugin>
    }

    pub fn new(dir: PluginDir, config: SettingConfig) -> Self {
        Self {
            config: Arc::new(RwLock::new(config)),
            config_file: PluginConfigFile::new(dir, "智能体", config_definition()),
        }
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new(PLUGIN_ID_SETTING, "智能体")
            .with_description("本智能体自身的信息：显示名、简介与回答偏好（语言 / 详略）。")
            .with_version("0.1.0")
            // 在既有挂载点之后（… / work 11 / memory 12）
            .with_order(13)
            .with_icon(r#"<path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2"/><circle cx="12" cy="7" r="4"/>"#)
            // 配置型挂载点：入口在**设置页**，不进侧边栏（与 web / local / gateway 同一口径）
            .with_hidden(true)
    }

    /// 参与能力收集：交出**系统提示词**（档案段 + 两级指令段）。
    ///
    /// 档案全空 → 静默跳过：缺省状态不该往提示词里塞一个空标题。
    /// 指令段由文件是否存在决定，与档案字段无关（见 [`instructions`]）。
    async fn contribute_prompt(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        visitor: &Arc<dyn symbio_plugin_api::Registry>,
    ) {
        let cfg = self.config.read().await.clone();

        // ① 两级指令：工作区级覆盖智能体级，至多一条
        if let Some(seg) = instructions::resolve(ctx, cfg.agents_file_name()).await {
            visitor
                .put(CapabilityRow::prompt(seg.name, instructions::render(&seg)))
                .await;
        }

        // ② 档案 / 偏好（全空 → 不注入）
        if let Some(text) = segment::segment(&cfg) {
            visitor
                .put(CapabilityRow::prompt(segment::SEGMENT_NAME, text))
                .await;
        }
    }
}

/// 无装配上下文的实例（仅测试）。目录给临时目录——**不读全局系统根**。
#[cfg(test)]
impl Default for SettingPlugin {
    fn default() -> Self {
        Self::new(
            PluginDir::at(
                std::env::temp_dir().join("symbio-test/setting"),
                PLUGIN_ID_SETTING,
            ),
            SettingConfig::default(),
        )
    }
}

#[async_trait]
impl Plugin for SettingPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    /// 路由入口：`vdfs.` 动作走配置文档四臂，其余无自有协议——本插件的全部内容
    /// 就是一份配置文档，走 VDFS。
    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        if ctx.payload_key().is_some_and(|k| k.starts_with("vdfs.")) {
            return self.handle_vdfs(&path, &ctx).await;
        }
        Err(PluginError::NotFound(format!(
            "setting 无自有协议路由 `{path}`：智能体配置一律经 VDFS 访问（{}）",
            symbio_plugin_api::absolute_addr(&ctx, symbio_plugin_api::PLUGIN_FILE)
        )))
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
            // 系统提示词：两级指令 + 本智能体的自述与偏好
            self.contribute_prompt(&ctx, &visitor).await;
        }

        // 顺带声明「本插件有一份配置文档」（设置页据此列出并指路）
        capability_announce_configurable(&ctx, &self.config_file).await;

        Ok(PluginPayload::new(&Vec::<serde_json::Value>::new()))
    }
}

// ==================== VDFS：配置文档（`<根>/setting/PLUGIN.yml`） ====================

/// 挂载点根节点的标题（handle_vdfs 的自答臂与配置文件标签共用这一份）。
const MOUNT_TITLE: &str = "智能体";

/// 配置正文只对管理界面开放（读 / 写正文前检查；元数据不受限）。
fn ensure_config_manager(ctx: &Arc<dyn PluginInvokeRequest>) -> Result<(), VdfsError> {
    if ctx.get(VDFS_CALLER) != Some(VdfsCaller::Manager) {
        return Err(VdfsError::Forbidden(
            "只有管理界面可以访问插件配置正文".into(),
        ));
    }
    Ok(())
}

impl SettingPlugin {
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

symbio_plugin_api::submit_object_creator!(PLUGIN_ID_SETTING, SettingPlugin::build, dyn Plugin);

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
