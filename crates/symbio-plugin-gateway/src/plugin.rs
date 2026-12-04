//! 网关插件 —— 负责「本应用如何被调用」以及「本应用调用谁」
//!
//! 挂载于 worker composite 之下（与 `model`/`agent` 平级），故 `ctx.parent()` 即为
//! worker，调用 `parent.route(ctx)` 等价于既有的 `root.route`：能转发前端会发起的全部路径
//!（`agent/*`、`model/*`、`vdfs/*` …）。因此本插件**无需任何新全局注册表**。

use async_trait::async_trait;
use std::sync::{Arc, Weak};
use symbio_plugin_api::PLUGIN_ID_GATEWAY;
use symbio_plugin_api::{
    plugin_dir_from_ctx, respond, ActionRequest, Plugin, PluginConfigFile, PluginDir, PluginError,
    PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta, PluginPayload,
    PluginStopReason, VdfsAccess, VdfsCaller, VdfsError, VdfsItem, VdfsNode, VdfsResult,
    PLUGIN_FILE, VDFS_CALLER,
};
use symbio_plugin_api::{DetailDefinition, DetailField, DetailOption};
use tokio::sync::RwLock;
use tracing::{info, warn};

use super::config::GatewayConfig;
use super::server;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_write;

// ==================== 配置文档（`<根>/gateway/PLUGIN.yml`） ====================

/// 网关配置的定义 —— **定义由配置的拥有者产出**。
///
/// 默认值从 [`GatewayConfig::default()`] 读出，不写第二份字面量。
fn config_definition() -> DetailDefinition {
    let d = GatewayConfig::default();
    DetailDefinition::form(
        "开放接口",
        vec![
            DetailField::toggle("inbound_enabled", "启用入站服务", "", d.inbound_enabled)
                .with_description(
                    "开启后本应用通过 HTTP/WebSocket 对外提供与前端完全一致的 API，\
                     第三方或其他 Symbio 实例可据此驱动本应用",
                ),
            DetailField::select(
                "inbound_protocol",
                "入站协议",
                vec![
                    DetailOption {
                        value: "native".into(),
                        label: "native（不监听端口）".into(),
                        description: None,
                    },
                    DetailOption {
                        value: "http".into(),
                        label: "http（监听端口，第三方/其他实例可访问）".into(),
                        description: None,
                    },
                ],
                &d.inbound_protocol,
            ),
            DetailField::text(
                "inbound_bind",
                "监听地址",
                "127.0.0.1 仅本机；0.0.0.0 暴露给全网（需配合访问令牌）",
            ),
            DetailField::number(
                "inbound_port",
                "监听端口",
                "",
                1.0,
                65535.0,
                serde_json::json!(d.inbound_port),
            ),
            DetailField::password(
                "inbound_token",
                "访问令牌 (API Key)",
                "Bearer Token；回环地址可留空，非回环地址必填",
                "留空则不校验（仅限 127.0.0.1）",
            ),
            DetailField::toggle(
                "inbound_readonly",
                "只读模式",
                "仅放行查询类路径，禁止写操作与命令执行",
                d.inbound_readonly,
            ),
            DetailField::number(
                "inbound_max_connections",
                "并发连接上限",
                "同时存活的连接数；到顶后新连接排队等待，不报错",
                1.0,
                1024.0,
                serde_json::json!(d.inbound_max_connections),
            ),
        ],
    )
}

/// worker 构造完整插件树是为了拿到执行端口，不是为了对外服务：让它照宿主的入站配置
/// 监听会与控制面的同一个端口打架，请求随机落到没有分发桥的那棵树上。
///
/// `serve` 也是同样的问题：控制面已经在该端口提供静态 UI 和 API，网关再绑一次会让
/// `GET /` 随机变成网关的 404。serve 通过 `SYMBIO_SERVER_PORT` 告知实际端口，
/// 同端口时不再重复监听；需要对外入站时把 `gateway.inbound_port` 配成另一个端口。
fn effective_config(
    mut config: GatewayConfig,
    process_role: Option<&str>,
    serve_port: Option<u16>,
) -> GatewayConfig {
    if process_role == Some("worker")
        || (process_role == Some("server") && serve_port == Some(config.inbound_port))
    {
        config.inbound_enabled = false;
    }
    config
}

/// 配置正文只对管理界面开放（与机制侧 `ensure_config_manager` 同一条判据，改读新上下文）。
fn ensure_manager(ctx: &Arc<dyn PluginInvokeRequest>) -> VdfsResult<()> {
    if ctx.get(VDFS_CALLER) == Some(VdfsCaller::Manager) {
        Ok(())
    } else {
        Err(VdfsError::Forbidden(
            "只有管理界面可以访问插件配置正文".into(),
        ))
    }
}

pub struct GatewayPlugin {
    config: Arc<RwLock<GatewayConfig>>,
    /// 配置文件的呈现与校验（`<根>/gateway/PLUGIN.yml`）——落盘写的是自己目录里的文件
    config_file: PluginConfigFile,
    /// 父插件（worker composite）弱引用，用于转发请求
    parent: Arc<RwLock<Option<Weak<dyn Plugin>>>>,
    /// 入站服务句柄（为空表示未启动）
    server: Arc<RwLock<Option<server::ServerHandle>>>,
}

impl GatewayPlugin {
    /// 静态工厂：从 PluginInvokeRequest 构造 Plugin 实例（submit_object_creator! 自注册）
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        let dir = plugin_dir_from_ctx(&*ctx, PLUGIN_ID_GATEWAY);
        let config: GatewayConfig = match dir.load::<GatewayConfig>() {
            Ok(Some(c)) => c,
            Ok(None) => GatewayConfig::default(),
            Err(e) => {
                symbio_plugin_api::plugin_warn!("gateway", "读取自身配置失败，改用默认值：{e}");
                GatewayConfig::default()
            }
        };
        let role = std::env::var("SYMBIO_PROCESS_ROLE").ok();
        let serve_port = std::env::var("SYMBIO_SERVER_PORT")
            .ok()
            .and_then(|port| port.parse().ok());
        let shared_with_server = role.as_deref() == Some("server")
            && serve_port == Some(config.inbound_port)
            && config.inbound_enabled;
        let config = effective_config(config, role.as_deref(), serve_port);
        if shared_with_server {
            symbio_plugin_api::plugin_warn!(
                "gateway",
                "入站端口与控制面相同，跳过网关监听；如需对外入站，请把 gateway.inbound_port 改为其它端口"
            );
        }
        let parent = ctx.parent();
        let arc = Arc::new(Self::new(parent, config, dir));
        // 启动期若已启用入站服务，则拉起监听（配置变更后由 VDFS 写入路径重建）
        let arc2 = arc.clone();
        tokio::spawn(async move {
            arc2.start_server_logged().await;
        });
        arc
    }

    pub fn new(parent: Option<Weak<dyn Plugin>>, config: GatewayConfig, dir: PluginDir) -> Self {
        Self {
            config: Arc::new(RwLock::new(config)),
            config_file: PluginConfigFile::new(dir, "开放接口", config_definition()),
            parent: Arc::new(RwLock::new(parent)),
            server: Arc::new(RwLock::new(None)),
        }
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new(PLUGIN_ID_GATEWAY, "开放接口")
            .with_description("本应用如何被调用（入站，对外提供服务）。")
            .with_version("0.1.0")
            .with_order(9)
            .with_icon(r#"<path d="M4 12h4l2-5 4 10 2-5h4"/><circle cx="12" cy="12" r="10"/>"#)
            .with_hidden(true)
    }

    async fn get_parent(&self) -> Option<Arc<dyn Plugin>> {
        self.parent.read().await.as_ref().and_then(|w| w.upgrade())
    }

    /// 按当前配置启动入站服务（仅 http 协议且 enabled 时监听端口）。
    /// 失败经返回值上交，由调用方决定呈现方式（CLI 无 tracing subscriber，
    /// `warn!` 在那里不可见——见 [`Self::start_server_logged`]）。
    pub async fn start_server(&self) -> Result<(), String> {
        let cfg = self.config.read().await.clone();
        if !cfg.inbound_enabled || cfg.inbound_protocol != "http" {
            return Ok(());
        }
        let Some(parent) = self.get_parent().await else {
            return Err("父插件不可用，无法启动入站服务".to_string());
        };
        match server::start(&cfg, parent).await {
            Ok(Some(handle)) => {
                info!(
                    addr = %format!("{}:{}", cfg.inbound_bind, cfg.inbound_port),
                    "[gateway] 入站服务已启动"
                );
                *self.server.write().await = Some(handle);
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(e) => {
                warn!(error = %e, "[gateway] 入站服务启动失败");
                Err(e)
            }
        }
    }

    /// 启动入站服务并让失败在**无 tracing subscriber** 的宿主（CLI）里也可见：
    /// 构造期 fire-and-forget spawn 里的错误原先只进 `warn!`，被静默丢弃——
    /// 端口被占/绑定失败时调用方只看到「网关没起来」却无从归因。
    pub async fn start_server_logged(&self) {
        if let Err(e) = self.start_server().await {
            symbio_plugin_api::plugin_warn!("gateway", "入站服务启动失败：{e}");
        }
    }

    /// 停止入站服务
    pub async fn stop_server(&self) {
        if let Some(handle) = self.server.write().await.take() {
            server::stop(handle).await;
            info!("[gateway] 入站服务已停止");
        }
    }

    /// 应用配置变更：先停再启（端口/开关/协议变更必须重建监听）
    async fn apply_config(&self) {
        self.stop_server().await;
        self.start_server_logged().await;
    }

    /// 动作分发：按动作标识（`ctx.payload_key()`）分派，`path` 是地址参数。
    ///
    /// 本插件在 VDFS 上的全部内容 = 一份配置文档（`<根>/gateway/PLUGIN.yml`）：
    /// 空 path 列 / stat 出这份文档的入口，读写打在 `PLUGIN.yml` 上——与配置挂载点
    /// 四动作骨架的语义逐字一致，改走「地址 + Action」装配。
    async fn handle_actions(
        &self,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let file = &self.config_file;
        let slot = &self.config;
        let not_found = || PluginError::NotFound(format!("未知路径：{path}"));
        match ctx.payload_key().as_deref() {
            // 挂载根下恒为「一个配置文件」：空路径列它，非空路径无子项
            Some(vdfs_list::Request::ACTION_KEY) => {
                if path.is_empty() {
                    return respond(&vec![VdfsItem::new(file.node())]);
                }
                Err(
                    VdfsError::not_found(format!("{MOUNT_TITLE}是配置挂载点，没有子项：{path}"))
                        .into(),
                )
            }
            // 自身根：名字留空——存储侧不知道自己的挂载名，由使用方回填
            Some(vdfs_stat::ACTION_KEY) => {
                if path.is_empty() {
                    return respond(&VdfsNode::dir("", MOUNT_TITLE, VdfsAccess::LIST));
                }
                if path == PLUGIN_FILE {
                    return respond(&file.node());
                }
                Err(not_found())
            }
            Some(vdfs_read::ACTION_KEY) => {
                if path == PLUGIN_FILE {
                    ensure_manager(ctx)?;
                    return respond(&file.read(slot).await?);
                }
                Err(not_found())
            }
            // 写 = 配置的唯一写入路径：校验 → 原子落盘 → 发布内存 → 广播；
            // 副作用（重启入站监听）在 apply 之后
            Some(vdfs_write::Request::ACTION_KEY) => {
                if path == PLUGIN_FILE {
                    ensure_manager(ctx)?;
                    let req = ctx.payload::<vdfs_write::Request>()?;
                    let resp: vdfs_write::Response = file.apply(slot, &req.content).await?;
                    self.after_write().await;
                    return respond(&resp);
                }
                Err(not_found())
            }
            // 其余动作在纯配置挂载点上没有语义
            _ => Err(not_found()),
        }
    }
}

#[async_trait]
impl Plugin for GatewayPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    /// 停用即收口入站服务：
    /// 停止接受新连接、关闭实时通道；已进入分派的请求跑完（语义住在
    /// `server::stop` 的文档里，不在调用点复述）。
    async fn stop(self: Arc<Self>, _reason: PluginStopReason) -> Result<(), PluginError> {
        self.stop_server().await;
        Ok(())
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // 统一入口：带动作标识的调用交动作表按标识分派（`path` 是地址参数），
        // 否则按 URI 走本插件的路径表；两种入口不分「资源动作」与「控制动作」。
        if ctx.payload_key().is_some() {
            return self.handle_actions(&path, &ctx).await;
        }

        let path = path.strip_prefix('/').unwrap_or(&path);

        match path {
            // 入站网关的运行状态：是否启用、协议、监听地址与端口、是否已在监听。
            "status" => {
                let cfg = self.config.read().await;
                // 配置说「想绑哪儿」，`inbound_addr` 说「真的绑上了哪儿」。端口 0 /
                // 端口冲突时两者不同，状态面只报前者就是在说谎。
                let addr = self
                    .server
                    .read()
                    .await
                    .as_ref()
                    .map(|h| h.local_addr().to_string());
                let running = addr.is_some();
                Ok(PluginPayload::new(&serde_json::json!({
                    "inbound_enabled": cfg.inbound_enabled,
                    "inbound_protocol": cfg.inbound_protocol,
                    "inbound_bind": cfg.inbound_bind,
                    "inbound_port": cfg.inbound_port,
                    "inbound_addr": addr,
                    "inbound_readonly": cfg.inbound_readonly,
                    "inbound_running": running,
                })))
            }
            _ => Err(PluginError::NotFound(format!("[gateway] 未知路径: {path}"))),
        }
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // 顺带声明「本插件有一份配置文档」（设置页据此列出并指路）
        symbio_plugin_api::capability_announce_configurable(&ctx, &self.config_file).await;
        Ok(PluginPayload::new(&Vec::<serde_json::Value>::new()))
    }
}

// ==================== VDFS：配置文档（`<根>/gateway/PLUGIN.yml`） ====================
//
// 本插件在 VDFS 上的全部内容 = 一个配置文档。四动作分发在本插件
// `handle_actions`（route 的 `vdfs.*` 分派）里按契约装配，本处只留挂载点标题
// 与写后副作用（重启入站监听）。

/// 挂载点根节点的标题（handle_actions 的自答分支与配置文件标签共用这一份）。
const MOUNT_TITLE: &str = "开放接口";

impl GatewayPlugin {
    /// 监听重启：`apply` 已把新配置写进槽，这里据新配置重启入站服务。
    async fn after_write(&self) {
        self.apply_config().await;
    }
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID_GATEWAY, GatewayPlugin::build, dyn Plugin);

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
