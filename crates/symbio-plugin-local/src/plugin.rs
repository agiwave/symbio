//! Local Tools 插件实现

pub use super::local_config::LocalConfig;
use super::policy::{AutonomyLevel, SecurityPolicy};
use super::{
    ask_user::AskUserTool, codebase_search::CodebaseSearchTool, content_search::ContentSearchTool,
    shell::ShellTool, todo_write::TodoWriteTool,
};
// 审批闸门的判定住在能力注册收口点（`register_tool` 写端口绑定时裹上的
// `GatedExecutor`）；本插件只交声明，不再有第二条路径去判闸。
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::{Arc, Weak};
use symbio_plugin_api::collectors::{ApprovalEffect, ApprovalSummary, FactsOf, RiskOf};
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::PLUGIN_ID_LOCAL;
use symbio_plugin_api::{
    plugin_dir_from_ctx, respond, ActionRequest, CapabilityMeta, CapabilityRiskLevel, Plugin,
    PluginConfigFile, PluginDir, PluginError, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginInvokeResponse, PluginMeta, PluginPayload, PortExecutor, VdfsAccess, VdfsCaller,
    VdfsError, VdfsItem, VdfsNode, VdfsResult, PLUGIN_FILE, VDFS_CALLER,
};
use symbio_plugin_api::{DetailDefinition, DetailField, DetailOption, DetailSection};
use tokio::sync::RwLock;

// ==================== 配置文档（`<根>/local/PLUGIN.yml`） ====================

/// 本地工具配置的定义 —— **定义由配置的拥有者产出**。
///
/// 字段真源即 [`LocalConfig`]：默认值从 `Default` 读出，不写第二份字面量
/// （历史上定义寄居在 plugin_manager 插件里，schema 与 serde 各写一份默认值，
/// 出现过面板显示值与实际行为不符的漂移）。
fn config_definition() -> DetailDefinition {
    let d = LocalConfig::default();
    // 首屏只放"这个智能体能做什么"的决策项；超时/频次/白名单是低频调参，
    // 收进折叠的高级区，避免 9 项平铺把人劝退。
    let mut def = DetailDefinition::form(
        "本地工具设置",
        vec![
            DetailField::select(
                "autonomy",
                "自主级别",
                vec![
                    DetailOption {
                        value: "readonly".into(),
                        label: "只读（禁止一切命令）".into(),
                        description: None,
                    },
                    DetailOption {
                        value: "supervised".into(),
                        label: "监督（危险操作需批准）".into(),
                        description: None,
                    },
                    DetailOption {
                        value: "full".into(),
                        label: "完全自主（开发者模式）".into(),
                        description: Some(
                            "关闭本地命令的监督审批；平台审批与路径守卫仍然生效".into(),
                        ),
                    },
                ],
                match d.autonomy {
                    AutonomyLevel::ReadOnly => "readonly",
                    AutonomyLevel::Supervised => "supervised",
                    AutonomyLevel::Full => "full",
                },
            ),
            DetailField::toggle(
                "require_approval_for_medium_risk",
                "中风险命令需审批",
                "监督模式下中风险命令（mkdir/mv/cp 等）需用户批准",
                d.require_approval_for_medium_risk,
            ),
            DetailField::toggle(
                "block_high_risk_commands",
                "阻止高风险命令",
                "直接拒绝高风险命令（rm/shutdown 等），不提供审批机会",
                d.block_high_risk_commands,
            ),
        ],
    );
    def.sections.push(DetailSection {
        title: Some("高级：限额与路径".into()),
        collapsed: true,
        fields: vec![
            DetailField::number(
                "shell_timeout",
                "Shell 超时（秒）",
                "Shell 命令执行超时时间",
                1.0,
                3600.0,
                json!(d.shell_timeout),
            ),
            DetailField::number(
                "max_actions_per_hour",
                "每小时动作上限",
                "Shell 调用频次上限，0 = 不限流",
                0.0,
                1_000_000.0,
                json!(d.max_actions_per_hour),
            ),
            DetailField::toggle(
                "workspace_only",
                "限制文件访问在工作区内",
                "开启后命令与文件读取的绝对路径仅限工作区与下方白名单根目录",
                d.workspace_only,
            ),
            DetailField::list(
                "allowed_commands",
                "命令白名单",
                "每行一个命令名（支持 npm.cmd / python.exe 形态）；留空 = 不限制",
            ),
            DetailField::list(
                "forbidden_paths",
                "路径黑名单",
                "每行一个路径，支持 ~ 展开；留空 = 不限制",
            ),
            DetailField::list(
                "allowed_roots",
                "额外允许的根目录",
                "每行一个绝对路径，仅在「限制文件访问在工作区内」开启时生效",
            ),
        ],
    });
    def
}

/// 注册用的工具条目：自述快照 + 风险回答 + 端口执行体。
///
/// 工具改形为 [`PortExecutor`] 后不再有 `Arc<dyn Capability>` 可藏；`traverse` 把
/// 这三样交给注册收口点（`register_tool`），闸门与行都在那里成形。本插件**不执行**
/// 工具——`route` 对工具名一律 `NotFound`。
struct ToolEntry {
    meta: CapabilityMeta,
    /// `None` = 静态档（`meta.effective_risk()`，与 `register_tool` 的 `risk = None`
    /// 分支同义）；`Some` = 风险随参数变化的覆写闭包（shell）。
    risk: Option<RiskOf>,
    /// 沙箱事实提取器：工具**自己**知道参数语义（`command` / 工作目录），
    /// 把它翻成开放 kind 事实交给闸门查沙箱。沙箱不认识工具名，闸门不认识配置项。
    /// `None` = 该工具不提交事实（绝大多数工具），走原审批判定。
    facts: Option<FactsOf>,
    approval: Option<ApprovalSummary>,
    executor: Arc<dyn PortExecutor>,
}

#[derive(Clone)]
pub struct LocalPlugin {
    config: Arc<RwLock<LocalConfig>>,
    /// 配置文件的呈现与校验（`<根>/local/PLUGIN.yml`）——节点形状 / 校验 / 落盘
    /// 都在它手上，落盘写的是**本插件自己目录里的**文件
    config_file: PluginConfigFile,
    tool_impls: Arc<Vec<ToolEntry>>,
    parent: Arc<RwLock<Option<Weak<dyn Plugin>>>>,
    security: Arc<SecurityPolicy>,
}

impl LocalPlugin {
    /// 静态工厂：从 PluginInvokeRequest 构造 Plugin 实例
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        // 自己的目录由容器经 `PLUGIN_DIR` 告知；配置就存在那里的 PLUGIN.yml
        let dir = plugin_dir_from_ctx(&*ctx, PLUGIN_ID_LOCAL);
        let config: LocalConfig = match dir.load::<LocalConfig>() {
            Ok(Some(c)) => c,
            Ok(None) => LocalConfig::default(),
            Err(e) => {
                symbio_plugin_api::plugin_warn!("local", "读取自身配置失败，改用默认值：{e}");
                LocalConfig::default()
            }
        };

        let parent = ctx.parent();

        Arc::new(LocalPlugin::new(parent, config, dir)) as Arc<dyn Plugin>
    }

    pub fn new(parent: Option<Weak<dyn Plugin>>, config: LocalConfig, dir: PluginDir) -> Self {
        // 策略来自配置文档（默认全放开，见 PolicyRules::default 的说明）
        let security = Arc::new(SecurityPolicy::new(config.policy_rules()));
        // 读取 shell_timeout 配置（默认 60s，见 LocalConfig::default）
        let shell_timeout = config.shell_timeout;
        let config_lock = Arc::new(RwLock::new(config));
        let shell = Arc::new(ShellTool::new(Arc::clone(&security), shell_timeout));
        let content_search = Arc::new(ContentSearchTool::new(Arc::clone(&security)));
        // 下面两个**不持策略**（与 `ask_user` 同类的「没有可判的路径」）：审批闸门由
        // 收口点 `DefaultToolVisitor::put` 统一加壳（见 `sdk/collectors/approval.rs`），
        // 理由见各自结构体文档。
        let todo_write = Arc::new(TodoWriteTool);
        let codebase_search = Arc::new(CodebaseSearchTool);
        // 询问用户：不接触文件系统，故不持 SecurityPolicy；产出 user_prompt 节点
        // 等用户回答（与下面的 confirm 审批共用同一套节点 / 回填机制）。
        let ask_user = Arc::new(AskUserTool);

        // 文件编辑类能力（read/edit/write/delete/list/search）已迁入 VDFS 的物理层
        // （见 crates/symbio-plugin-vdfs/src/physical.rs），由 `vdfs` 插件以 `vdfs_*` 工具统一暴露，
        // 此处不再提供原生工具。本插件在 VDFS 上只挂一个**配置文件**。
        //
        // shell 是唯一的**动态风险**工具：风险随命令而变（`git status` 是 Low，
        // `rm -rf ./` 是 High）。闭包捕获**同一份** `SecurityPolicy`，判定复用执行期
        // 同一个 [`SecurityPolicy::command_risk_level`]——审批卡上写的档与真正执行时
        // 判的档必然一致；闸门自己算一遍的话，两处规则会各自漂移。其余工具静态档
        // （`risk = None`，交 `register_tool` 读 `meta.effective_risk()`）。
        let shell_risk: RiskOf = {
            let security = Arc::clone(&security);
            Arc::new(move |args: &Value| {
                args.get("command")
                    .and_then(|v| v.as_str())
                    .map(|cmd| security.command_risk_level(cmd))
                    // 参数缺失/非字符串：执行期会以 ValidationError 拒掉，这里按最高档算
                    .unwrap_or(CapabilityRiskLevel::High)
            })
        };
        // shell 的意图事实提取器：只有 shell 自己知道 `args["command"]`
        // 是命令、ctx[WORKDIR] 是工作目录。翻成开放 kind 事实交给闸门查沙箱；
        // 沙箱按用户配的规则做 deny / 风险档覆盖，双方都不认识对方的实现细节。
        let shell_facts: FactsOf = Arc::new(|args: &Value, ctx: &Arc<dyn PluginInvokeRequest>| {
            args.get("command")
                .and_then(|v| v.as_str())
                .map(|command| {
                    super::policy::command_intent_facts(
                        command,
                        ctx.get(symbio_plugin_api::WORKDIR).as_deref(),
                    )
                })
                .unwrap_or_default()
        });
        let search_facts: FactsOf = Arc::new(|args: &Value, ctx: &Arc<dyn PluginInvokeRequest>| {
            args.get("path")
                .and_then(|v| v.as_str())
                .map(|path| {
                    let expanded =
                        symbio_plugin_api::plugin_expand_tilde_path(std::path::Path::new(path));
                    vec![symbio_plugin_api::SandboxFact::new(
                        "vdfs_path",
                        symbio_plugin_api::vdfs_resolve_path(
                            &expanded.to_string_lossy(),
                            ctx.get(symbio_plugin_api::WORKDIR)
                                .as_deref()
                                .unwrap_or_default(),
                        ),
                    )]
                })
                .unwrap_or_default()
        });
        let tool_impls: Vec<ToolEntry> = vec![
            ToolEntry {
                meta: shell.meta(),
                risk: Some(shell_risk),
                facts: Some(shell_facts),
                approval: Some(ApprovalSummary::targeted(
                    "执行系统命令",
                    ApprovalEffect::SYSTEM_EXECUTE,
                    "command",
                    "命令",
                )),
                executor: shell,
            },
            ToolEntry {
                meta: content_search.meta(),
                risk: None,
                facts: Some(search_facts.clone()),
                approval: None,
                executor: content_search,
            },
            ToolEntry {
                meta: todo_write.meta(),
                risk: None,
                facts: None,
                approval: None,
                executor: todo_write,
            },
            ToolEntry {
                meta: codebase_search.meta(),
                risk: None,
                facts: Some(search_facts),
                approval: None,
                executor: codebase_search,
            },
            ToolEntry {
                meta: ask_user.meta(),
                risk: None,
                facts: None,
                approval: None,
                executor: ask_user,
            },
        ];

        Self {
            config: config_lock,
            config_file: PluginConfigFile::new(dir, "本地工具", config_definition()),
            tool_impls: Arc::new(tool_impls),
            parent: Arc::new(RwLock::new(parent)),
            security,
        }
    }

    async fn get_parent(&self) -> Option<Arc<dyn Plugin>> {
        let guard = self.parent.read().await;
        guard.as_ref().and_then(|w| w.upgrade())
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new("local", "本地工具")
            .with_description("本地 Shell / 文件工具的配置。")
            .with_version("0.1.0")
            .with_order(7)
            .with_icon(
                r#"<polyline points="4 17 10 11 4 5"/><line x1="12" y1="19" x2="20" y2="19"/>"#,
            )
            .with_hidden(true)
    }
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

#[async_trait]
impl Plugin for LocalPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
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

        if path.starts_with('/') {
            // 绝对地址不归本插件管：原样回传父容器（不剥前缀）
            if let Some(parent) = self.get_parent().await {
                return parent.route(path, ctx).await;
            }
        }

        // 工具不再有第二条执行面（ / ）：执行只经 `port.tool` 契约，
        // 闸门在注册收口点的 `GatedExecutor` 里。按工具名 `route` 一律 `NotFound`——
        // 保留父容器转发，是为了让本插件仍能代理挂在它下面的地址面。
        Err(PluginError::NotFound(format!("路径不存在: {path}")))
    }

    async fn traverse(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        if path != symbio_plugin_api::TRAVERSE_AVAILABLE_TOOLS {
            return Err(symbio_plugin_api::PluginError::NotFound(format!(
                "未知遍历路径: {path}"
            )));
        }

        if ctx.get(symbio_plugin_api::CAPABILITY_VISITOR).is_some() {
            // 注册收口点（`register_tool_with_facts`）一次写两处：裹闸的端口绑定 +
            // 纯数据的工具行。shell 的动态风险闭包与事实提取器随条目交上去，
            // 静态档工具传 `None`（判定回落 `meta.effective_risk()`）。
            for entry in self.tool_impls.iter() {
                symbio_plugin_api::collectors::register_tool_with_summary(
                    &ctx,
                    entry.meta.clone(),
                    entry.risk.clone(),
                    entry.facts.clone(),
                    entry.approval.clone(),
                    Arc::clone(&entry.executor),
                )
                .await;
            }
        }
        // 顺带声明「本插件有一份配置文档」（设置页据此列出并指路）
        symbio_plugin_api::capability_announce_configurable(&ctx, &self.config_file).await;

        Ok(PluginPayload::new(&Vec::<serde_json::Value>::new()))
    }
}

impl LocalPlugin {
    /// 动作分发：按动作标识（`ctx.payload_key()`）分派，`path` 是地址参数。
    ///
    /// 本插件在 VDFS 上的全部内容 = 一份配置文档（`<根>/local/PLUGIN.yml`）：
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
            // 副作用（策略热更）在 apply 之后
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

// ==================== VDFS：配置文档（`<根>/local/PLUGIN.yml`） ====================
//
// 本插件只有配置、没有资源树，因此挂载根的内容恒为「一个配置文件」。
// 节点形状、定义校验、落盘都在 [`PluginConfigFile`] 里；四动作分发在本插件
// `handle_actions`（route 的 `vdfs.*` 分派）里按契约装配，本处只留挂载点标题与写后副作用。
// 地址就是**真实文件名** `PLUGIN.yml`——它是插件目录里的一个普通文件。

/// 挂载点根节点的标题（handle_actions 的自答分支与配置文件标签共用这一份）。
const MOUNT_TITLE: &str = "本地工具";

impl LocalPlugin {
    /// 策略热更：`apply` 已把新配置写进槽，这里同步刷到运行中的
    /// `SecurityPolicy`（限流 / 白名单 / 审批开关即时生效，无需重启）。
    async fn after_write(&self) {
        self.security
            .update_rules(self.config.read().await.policy_rules());
    }
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID_LOCAL, LocalPlugin::build, dyn Plugin);

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
