//! Sandbox 插件 —— 横切沙箱接口的实现方 / 发布方 + 档案 VDFS 管理面（ / 裁决 B）。
//!
//! ## 两种身份同处一个插件
//!
//! 1. [`Plugin`]：能力收集期把引擎作为 [`SandboxFace`] 句柄发布进 ctx 共享槽，
//!    供 tool 拦截与各工具查询；在 `TRAVERSE_AVAILABLE_OPTIONS` 广播里贡献沙箱选项；
//!    route 上按动作分发控制路由（grant / grants / revoke）与档案 VDFS 管理面。
//! 2. **档案 VDFS 管理面**：沙箱档案的增删改查（挂 `<根>/sandbox`），落本插件自己的
//!    存储；前端按通用 VDFS 资源机制渲染，**没有专用组件、不理解沙箱概念**。
//!
//! 策略与配置全在本 crate 内部（[`crate::engine`] / [`crate::detail`]），不进架构层。

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use crate::PLUGIN_ID_SANDBOX;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use symbio_plugin_api::collectors::{
    approval_policy_init_slot, approval_policy_publish, APPROVAL_GRANTS,
};
use symbio_plugin_api::{
    plugin_dir_from_ctx, respond, respond_empty, sandbox_publish, vdfs_unwatch_changes,
    vdfs_watch_changes, ActionRequest, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginInvokeResponse,
};
use symbio_plugin_api::{
    AdrNewType, CapabilityRiskLevel, Plugin, PluginDir, PluginError, PluginMeta, PluginPayload,
    SandboxFace, VdfsAccess, VdfsCaller, VdfsChange, VdfsChangeSink, VdfsContent, VdfsError,
    VdfsItem, VdfsNode, VdfsResult, VdfsValidationError, VDFS_CALLER, VDFS_EXT_FORM, VDFS_SINK,
    VDFS_STATUS_NONE,
};
use symbio_providers::{vdfs_id_of, vdfs_safe_segment, SingleFileVdfs};

use crate::detail::sandbox_detail_definition;
use crate::engine::{Engine, SandboxProfileConfig, SandboxRegistry, SandboxValidationError};
use crate::grants::GrantStore;
use crate::policy::Policy;
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_mkdir;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_unwatch;
use symbio_plugin_api::vdfs_watch;
use symbio_plugin_api::vdfs_write;

const LABEL: &str = "沙箱";
const MANIFEST: &str = "sandbox.json";

/// 内置沙箱档（只读）：用户可复制后改，不可删除/改名。
/// 它们是开箱即用的安全档位，承接原 mode/risk_level 的常见组合。
fn builtin_profiles() -> Vec<(String, SandboxProfileConfig)> {
    vec![
        (
            "none".into(),
            SandboxProfileConfig {
                name: "不限制".into(),
                description: Some("显式关闭沙箱限制；仍由平台强制审批闸门执行".into()),
                builtin: true,
                approval_mode: Some("auto".into()),
                risk_threshold: Some("high".into()),
                allow_agent_approval: Some(false),
                allow_permanent_approval: Some(false),
                ..Default::default()
            },
        ),
        (
            "default".into(),
            SandboxProfileConfig {
                name: "默认".into(),
                description: Some("交互模式 + 中风险阈值（等价旧默认）".into()),
                builtin: true,
                approval_mode: Some("interactive".into()),
                risk_threshold: Some("medium".into()),
                ..Default::default()
            },
        ),
        (
            "strict".into(),
            SandboxProfileConfig {
                name: "严格".into(),
                description: Some("交互模式 + 低风险阈值，仅低风险操作自动放行".into()),
                builtin: true,
                approval_mode: Some("interactive".into()),
                risk_threshold: Some("low".into()),
                allow_permanent_approval: Some(false),
                ..Default::default()
            },
        ),
        (
            "unattended".into(),
            SandboxProfileConfig {
                name: "无人值守".into(),
                description: Some("自动模式 + 中风险阈值，需审批时拒绝而非弹卡".into()),
                builtin: true,
                approval_mode: Some("auto".into()),
                risk_threshold: Some("medium".into()),
                allow_agent_approval: Some(false),
                allow_permanent_approval: Some(false),
                ..Default::default()
            },
        ),
    ]
}

/// 详情定义（JSON 形态）——**唯一出处**：档案节点的 `schema` 与新建类型的 `schema`
/// 都读它，因此「点新建」的草稿表单与「选中一项」的详情表单是同一张。
/// 与 mcp / skill 的 `detail_definition()` 同形；缺了它，form 渲染器拿不到 `sections`。
fn detail_definition() -> serde_json::Value {
    serde_json::to_value(sandbox_detail_definition()).unwrap_or(serde_json::Value::Null)
}

/// 管理面只接受宿主显式注入的可信 Manager；模型与未知主体一律拒绝。
fn ensure_management_context(ctx: &Arc<dyn PluginInvokeRequest>) -> VdfsResult<()> {
    if ctx.get(VDFS_CALLER) != Some(VdfsCaller::Manager) {
        return Err(VdfsError::Forbidden("只有管理界面可以修改沙箱策略".into()));
    }
    Ok(())
}

fn invalid_profile(errors: Vec<SandboxValidationError>) -> VdfsError {
    let mut validation = VdfsValidationError::new("沙箱档案不合法");
    for error in errors {
        validation = validation.with_field(error.field, error.message);
    }
    VdfsError::Invalid(validation)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct GrantRequest {
    #[serde(default)]
    sandbox_adr: Option<String>,
    tool: String,
    risk: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct GrantsRequest {
    #[serde(default)]
    sandbox_adr: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct RevokeRequest {
    sandbox_adr: String,
    tool: String,
}

// 控制动词的请求体类型。`grant`/`grants`/`revoke` 是**按 URI 寻址**的控制动词：
// 调用信封只有 `sandbox/<动词>` 与请求体，没有动作标识。`ACTION_KEY` 在这里只承担
// `payload::<T>()` 的桶名定位（桶缺席时由通用体桶兜底），不是可路由的动作名。
/// 沙箱档案地址 → 本插件存储键。只有 sandbox owner 解释 `sandbox_adr`；
/// 裸档案名、其它根的地址和多余路径段都不是有效选择。
pub(crate) fn profile_id_of(adr: &str) -> Option<String> {
    let rest = symbio_plugin_api::strip_vap_scheme(adr.trim());
    let mut segments = rest.split('/').filter(|segment| !segment.is_empty());
    if segments.next()? != PLUGIN_ID_SANDBOX {
        return None;
    }
    let id = segments.next()?;
    if segments.next().is_some() {
        return None;
    }
    Some(SandboxPlugin::id_of(id))
}

/// 本插件存储键 → 完整档案地址。仅由 sandbox owner 生产选项与缺省值。
pub(crate) fn sandbox_adr(id: &str) -> String {
    symbio_plugin_api::join_addr(
        symbio_plugin_api::VAP_SCHEME,
        &format!("{PLUGIN_ID_SANDBOX}/{id}"),
    )
}

/// 本会话选中的沙箱档案名：上下文里是完整 `sandbox_adr`。
fn selected_adr(ctx: &dyn symbio_plugin_api::PluginInvokeRequest) -> Option<String> {
    use symbio_plugin_api::PluginInvokeRequestExt;
    ctx.get(symbio_plugin_api::SANDBOX_ADR)
}

fn selected_profile_id(
    ctx: &dyn symbio_plugin_api::PluginInvokeRequest,
) -> Result<Option<String>, PluginError> {
    selected_adr(ctx)
        .as_deref()
        .map(|adr| {
            profile_id_of(adr)
                .ok_or_else(|| PluginError::ValidationError(format!("无效的沙箱档案地址：{adr}")))
        })
        .transpose()
}

/// 永久授权动作标识（档案地址动作；协议镜像与前端 `ADR_ACTION_SANDBOX_GRANT` 对齐）。
pub const SANDBOX_GRANT_ACTION_KEY: &str = "sandbox.grant";
/// 列出永久授权的动作标识。
pub const SANDBOX_GRANTS_ACTION_KEY: &str = "sandbox.grants";
/// 撤销永久授权的动作标识。
pub const SANDBOX_REVOKE_ACTION_KEY: &str = "sandbox.revoke";

impl ActionRequest for GrantRequest {
    const ACTION_KEY: &'static str = SANDBOX_GRANT_ACTION_KEY;
}

impl ActionRequest for GrantsRequest {
    const ACTION_KEY: &'static str = SANDBOX_GRANTS_ACTION_KEY;
}

impl ActionRequest for RevokeRequest {
    const ACTION_KEY: &'static str = SANDBOX_REVOKE_ACTION_KEY;
}

fn ensure_control_context(ctx: &dyn PluginInvokeRequest) -> Result<(), PluginError> {
    if ctx.get(VDFS_CALLER) == Some(VdfsCaller::Manager) {
        Ok(())
    } else {
        Err(PluginError::Forbidden(
            "只有管理界面可以修改沙箱永久授权".into(),
        ))
    }
}

/// Sandbox 插件本体。
///
/// **无插件级"当前选中项"**：沙箱选择是会话级数据，随 `ctx[SANDBOX_ADR]`（地址）传来，
/// 每次 traverse 现取现用并绑定进发布的 [`Engine`]。多会话并行不共享可变选中态。
pub struct SandboxPlugin {
    /// 本插件目录（VDFS 存储根）。
    dir: PluginDir,
    /// 注册表：内置档 + 用户自定义档，收集期重建，执行期只读。
    registry: Arc<RwLock<SandboxRegistry>>,
    reload_lock: Arc<tokio::sync::Mutex<()>>,
    grants: Arc<GrantStore>,
}

impl SandboxPlugin {
    /// 静态工厂（满足 `submit_object_creator!` 协议）。
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        let dir = plugin_dir_from_ctx(&*ctx, PLUGIN_ID_SANDBOX);
        // 旧位置 = 历史版本里兄弟插件的目录名。**这是全仓唯一按插件名推导别人物理落位的
        // 地方**，判据上要写清为什么绕不开：一次性迁移必须读旧数据**原来所在的位置**，而
        // 那个位置就是历史版本的布局，只有这次迁移知道。它的寿命等于「还有人从旧版升级」——
        // 迁移窗口关闭时连同 `GrantStore::load_locked` 的 legacy 分支一起删，不要让它变成常驻。
        //
        // 迁移要读的是「当年那个名字」——那个插件以后改名，旧数据仍在旧名字下，
        // 所以这里只能是字面量，不能取它的部署身份常量，也不能另立常量（那又是第二份家）。
        let legacy_agent_dir = dir
            .dir()
            .parent()
            .map(|parent| parent.join("agent"))
            .unwrap_or_else(|| PathBuf::from("agent"));
        let grants = Arc::new(GrantStore::load(dir.dir(), &legacy_agent_dir));
        Arc::new(SandboxPlugin {
            dir,
            registry: Arc::new(RwLock::new(SandboxRegistry::default())),
            reload_lock: Arc::new(tokio::sync::Mutex::new(())),
            grants,
        }) as Arc<dyn Plugin>
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new(PLUGIN_ID_SANDBOX, LABEL)
            .with_description("安全运行环境：沙箱档案的 VDFS 管理 + 横切沙箱句柄发布")
            .with_version("0.2.0")
            .with_icon(
                r#"<path d="M12 1L3 5v6c0 5.55 3.84 10.74 9 12 5.16-1.26 9-6.45 9-12V5l-9-4z"/>"#,
            )
    }

    /// 磁盘底座（每次现取，跟随 homedir 切换）；根 = 本插件自己的目录。
    fn store(&self) -> SingleFileVdfs {
        SingleFileVdfs::at(self.dir.dir(), PLUGIN_ID_SANDBOX, MANIFEST).with_label(LABEL)
    }

    fn id_of(path: &str) -> String {
        vdfs_safe_segment(&vdfs_id_of(path.trim_matches('/'), PLUGIN_ID_SANDBOX))
    }

    /// 读完全部档案并构造/校验候选集；任一条读取、解析或校验失败都不发布。
    async fn load_registry(&self) -> Result<SandboxRegistry, String> {
        let entries = self
            .store()
            .entries()
            .await
            .map_err(|e| format!("读取沙箱档案失败：{e}"))?;
        let mut profiles = builtin_profiles();
        for entry in entries {
            let raw = entry
                .raw
                .ok_or_else(|| format!("读取沙箱档案 {} 失败：主文件不可用", entry.id))?;
            let cfg = serde_json::from_str::<SandboxProfileConfig>(&raw)
                .map_err(|e| format!("解析沙箱档案 {} 失败：{e}", entry.id))?;
            profiles.push((entry.id, cfg));
        }
        SandboxRegistry::try_from_profiles(profiles).map_err(|errors| {
            errors
                .iter()
                .map(|error| format!("{}：{}", error.field, error.message))
                .collect::<Vec<_>>()
                .join("；")
        })
    }

    /// 事务性重载：完整候选集通过后才在同一个写锁内替换已知良好快照。
    async fn reload(&self) {
        let _reload = self.reload_lock.lock().await;
        if let Err(error) = self.reload_locked().await {
            let has_snapshot = self
                .registry
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .has_snapshot();
            if has_snapshot {
                symbio_plugin_api::plugin_warn!(
                    "sandbox",
                    "重载沙箱档案失败，保留上一份快照：{error}"
                )
            } else {
                symbio_plugin_api::plugin_warn!(
                    "sandbox",
                    "首次加载沙箱档案失败，没有可用快照，执行将失败关闭：{error}"
                )
            }
        }
    }

    async fn reload_locked(&self) -> Result<(), String> {
        self.grants.ensure_ready()?;
        match self.load_registry().await {
            Ok(next) => {
                let mut registry = self.registry.write().unwrap_or_else(|p| p.into_inner());
                registry.replace(next);
                Ok(())
            }
            Err(error) => {
                let mut registry = self.registry.write().unwrap_or_else(|p| p.into_inner());
                registry.reload_error = Some(error.clone());
                Err(error)
            }
        }
    }

    fn control_profile(
        &self,
        ctx: &dyn PluginInvokeRequest,
        requested: Option<&str>,
    ) -> Result<(String, SandboxProfileConfig), PluginError> {
        ensure_control_context(ctx)?;
        self.grants
            .ensure_ready()
            .map_err(PluginError::InternalError)?;
        let selected = selected_profile_id(ctx)?;
        let requested = requested
            .map(|adr| {
                profile_id_of(adr).ok_or_else(|| {
                    PluginError::ValidationError(format!("无效的沙箱档案地址：{adr}"))
                })
            })
            .transpose()?;
        let registry = self.registry.read().unwrap_or_else(|p| p.into_inner());
        let id = registry
            .resolved_profile_id(requested.as_deref().or(selected.as_deref()))
            .map_err(PluginError::ValidationError)?;
        let config = registry
            .profile_config(&id)
            .cloned()
            .ok_or_else(|| PluginError::NotFound(format!("未找到沙箱档案：{id}")))?;
        Ok((id, config))
    }

    async fn previous_profile(&self, id: &str) -> VdfsResult<Option<String>> {
        match self.store().entry(id).await {
            Ok(entry) => entry
                .raw
                .map(Some)
                .ok_or_else(|| VdfsError::internal(format!("沙箱档案「{id}」原文不可读"))),
            Err(VdfsError::NotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// 调用方持有 `reload_lock`；候选集发布失败时恢复本次变更，不能向管理面报假成功。
    async fn reload_after_mutation(&self, id: &str, previous: Option<String>) -> VdfsResult<()> {
        if let Err(error) = self.reload_locked().await {
            let rollback = match previous {
                Some(text) => self.store().write_text(id, &text).await.map(|_| ()),
                None => self.store().remove(id).await,
            };
            match rollback {
                Ok(()) => {
                    if let Err(rollback_reload_error) = self.reload_locked().await {
                        symbio_plugin_api::plugin_warn!(
                            "sandbox",
                            "沙箱档案「{id}」已回滚但重载仍失败：{rollback_reload_error}"
                        )
                    }
                    Err(VdfsError::internal(format!(
                        "沙箱档案「{id}」已回滚；重载失败：{error}"
                    )))
                }
                Err(rollback_error) => Err(VdfsError::internal(format!(
                    "沙箱档案「{id}」重载失败且回滚失败：{error}；回滚错误：{rollback_error}"
                ))),
            }
        } else {
            Ok(())
        }
    }

    /// 管理写入的定义校验 + 类型/语义校验；错误保留表单可定位的字段路径。
    fn parse_profile(value: &serde_json::Value) -> VdfsResult<SandboxProfileConfig> {
        let definition = sandbox_detail_definition();
        definition.validate(value).map_err(VdfsError::Invalid)?;
        Self::validate_rule_table_options(&definition, value)?;
        let cfg: SandboxProfileConfig = serde_json::from_value(value.clone()).map_err(|e| {
            VdfsError::Invalid(VdfsValidationError::new(format!(
                "沙箱档案字段类型不合法：{e}"
            )))
        })?;
        let errors = cfg.validate();
        if errors.is_empty() {
            Ok(cfg)
        } else {
            Err(invalid_profile(errors))
        }
    }

    /// 通用 table 校验只保证单元格是标量；select 列的候选集合由本插件补齐校验。
    fn validate_rule_table_options(
        definition: &symbio_plugin_api::DetailDefinition,
        value: &serde_json::Value,
    ) -> VdfsResult<()> {
        let Some(rows) = value.get("rules").and_then(serde_json::Value::as_array) else {
            return Ok(());
        };
        let Some(rules) = definition
            .sections
            .iter()
            .flat_map(|section| section.fields.iter())
            .find(|field| field.key == "rules")
        else {
            return Ok(());
        };
        let mut validation = VdfsValidationError::new("规则表格不合法");
        for (i, row) in rows.iter().enumerate() {
            let Some(row) = row.as_object() else {
                continue; // 通用定义校验已报告行形状
            };
            for column in &rules.columns {
                let Some(cell) = row.get(&column.key) else {
                    continue; // 通用定义校验已报告缺列
                };
                let field = format!("rules.{i}.{}", column.key);
                let Some(text) = cell.as_str() else {
                    validation = validation.with_field(field, "必须是字符串");
                    continue;
                };
                // kind 是开放事实种类，只由语义校验要求非空，不用 UI 候选封死。
                if column.key != "kind"
                    && !column.options.is_empty()
                    && !column.options.iter().any(|option| option.value == text)
                {
                    validation = validation.with_field(
                        field,
                        format!(
                            "必须是以下之一：{}",
                            column
                                .options
                                .iter()
                                .map(|option| option.value.as_str())
                                .collect::<Vec<_>>()
                                .join(" / ")
                        ),
                    );
                }
            }
        }
        if validation.has_fields() {
            Err(VdfsError::Invalid(validation))
        } else {
            Ok(())
        }
    }

    /// VDFS 列表节点：档案标题取 name，内置档以只读访问位呈现。
    fn archive_node(id: &str, cfg: &SandboxProfileConfig) -> VdfsNode {
        let access = if cfg.builtin {
            VdfsAccess::READ
        } else {
            VdfsAccess::READ_WRITE
        };
        let mut node = VdfsNode::file(id, cfg.name.clone(), access);
        node.kind = PLUGIN_ID_SANDBOX.to_string();
        node.status = VDFS_STATUS_NONE.to_string();
        node.ext = Some(VDFS_EXT_FORM.to_string());
        // 与 mcp / skill 同形：把描述下发到列表卡片与右栏副标题。
        node.description = cfg.description.clone();
        // 节点自携带详情定义：form 渲染器的 definition 完全来自 node.schema。
        // 漏挂会让右栏拿到空定义（无 sections）而白屏，标题也回退成「新建沙箱」。
        node.schema = Some(detail_definition());
        node
    }

    // ── 永久授权的**档案地址动作** ─────────────────────────────────────
    // 从 `sandbox/grant` 这类写死的控制路由搬成档案地址上的动作：
    // `action(<sandbox_adr>, "sandbox.grant"|"sandbox.grants"|"sandbox.revoke")`。
    // 调用方只需持有审批卡下发的 `sandbox_adr`，不必知道沙箱插件的存在。
    // 请求体形状不变（仍带 `sandbox_adr`，由 `control_profile` 解释）。
    fn grant(&self, ctx: &dyn PluginInvokeRequest) -> PluginInvokeResponse<PluginPayload> {
        let req: GrantRequest = ctx.payload()?;
        let tool = req.tool.trim();
        if tool.is_empty() {
            return Err(PluginError::ValidationError("工具名不能为空".into()));
        }
        let risk = CapabilityRiskLevel::parse(req.risk.trim())
            .ok_or_else(|| PluginError::ValidationError("风险等级不合法".into()))?;
        let (id, config) = self.control_profile(ctx, req.sandbox_adr.as_deref())?;
        if !config
            .approval_scopes()
            .contains(symbio_plugin_api::collectors::ApprovalScopes::PERMANENT)
        {
            return Err(PluginError::Forbidden("当前沙箱不允许保存永久授权".into()));
        }
        let threshold = CapabilityRiskLevel::parse(config.risk_ceiling())
            .unwrap_or(CapabilityRiskLevel::Medium);
        if risk > threshold {
            return Err(PluginError::Forbidden(format!(
                "当前沙箱的永久授权上限为 {}，不能保存 {} 授权",
                threshold.as_str(),
                risk.as_str()
            )));
        }
        let grants = self
            .grants
            .grant(&id, tool, risk)
            .map_err(PluginError::InternalError)?;
        Ok(PluginPayload::new(&serde_json::json!({
            "sandbox_adr": sandbox_adr(&id),
            "grants": grants,
        })))
    }

    fn list_grants(&self, ctx: &dyn PluginInvokeRequest) -> PluginInvokeResponse<PluginPayload> {
        let req: GrantsRequest = ctx.payload()?;
        let (id, _) = self.control_profile(ctx, req.sandbox_adr.as_deref())?;
        Ok(PluginPayload::new(&serde_json::json!({
            "sandbox_adr": sandbox_adr(&id),
            "grants": self.grants.list(&id),
        })))
    }

    fn revoke_grant(&self, ctx: &dyn PluginInvokeRequest) -> PluginInvokeResponse<PluginPayload> {
        let req: RevokeRequest = ctx.payload()?;
        let tool = req.tool.trim();
        if tool.is_empty() {
            return Err(PluginError::ValidationError("工具名不能为空".into()));
        }
        let (id, _) = self.control_profile(ctx, Some(&req.sandbox_adr))?;
        let grants = self
            .grants
            .revoke(&id, tool)
            .map_err(PluginError::InternalError)?;
        Ok(PluginPayload::new(&serde_json::json!({
            "sandbox_adr": sandbox_adr(&id),
            "grants": grants,
        })))
    }
}

#[async_trait]
impl Plugin for SandboxPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let path = path.strip_prefix('/').unwrap_or(&path);

        // 统一入口：带动作标识的调用交动作表按标识分派（`path` 是地址参数）。
        // 永久授权控制（`sandbox.grant` | `grants` | `revoke`）与档案 VDFS 管理面
        // 都在那张表里——调用方只需持有完整 `sandbox_adr`，动作标识决定动词。
        if ctx.payload_key().is_some() {
            return self.handle_actions(path, &ctx).await;
        }

        // 永久授权控制已从 `sandbox/grant` | `grants` | `revoke` 的写死路由搬成
        // 档案地址上的动作（见 `handle_actions` 的 sandbox.grant* 分派）；调用方
        // 只需持有审批卡下发的完整 `sandbox_adr`。本插件的 route 现在只承载
        // 档案 VDFS 管理面（带动作标识的调用在上面对 handle_actions 分派）。
        Err(PluginError::NotFound(format!(
            "[sandbox] 未知沙箱路由：{path}"
        )))
    }

    async fn traverse(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        if ctx.get(symbio_plugin_api::CONFIGURABLE_VISITOR).is_some()
            && ctx.get(symbio_plugin_api::CAPABILITY_VISITOR).is_none()
            && ctx.get(symbio_plugin_api::OPTION_VISITOR).is_none()
        {
            return Ok(PluginPayload::new(&Vec::<serde_json::Value>::new()));
        }

        // 收集期重建注册表（读磁盘）保证候选与句柄都是最新的。
        self.reload().await;

        // 选项收集广播：贡献 sandbox_adr（唯一的会话安全选项，承接 mode/risk_level）。
        // 号段 70（见 agent::options 模块文档的号段约定）。
        // 广播端点由 traverse 的 `path` 参数携带（与 agent / heartbeat 同一条协议）。
        if path == symbio_plugin_api::TRAVERSE_AVAILABLE_OPTIONS {
            if let Some(visitor) = ctx.get(symbio_plugin_api::OPTION_VISITOR) {
                const ORDER: i32 = 70;
                // guard 不能跨 await：拷出候选后立即释放。
                let mut archives: Vec<(String, String)> = {
                    let reg = self.registry.read().unwrap_or_else(|p| p.into_inner());
                    reg.archives()
                        .iter()
                        .map(|(id, cfg)| (id.clone(), cfg.name.clone()))
                        .collect()
                };
                archives.sort_by(|a, b| a.1.cmp(&b.1));
                // 选项构造只接受 owner 内部档案键；非法地址直接报错，不回落默认。
                let selected = selected_profile_id(ctx.as_ref())?;
                let warning = {
                    let reg = self.registry.read().unwrap_or_else(|p| p.into_inner());
                    reg.reload_error.clone()
                };
                let has_snapshot = self
                    .registry
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .has_snapshot();
                let field = crate::detail::sandbox_option_field(
                    &archives,
                    selected.as_deref(),
                    warning.as_deref(),
                    has_snapshot,
                );
                visitor
                    .put(symbio_plugin_api::CapabilityRow::option(ORDER, field))
                    .await;
            }
            return Ok(PluginPayload::new(&Vec::<serde_json::Value>::new()));
        }

        // 按本会话选中的 sandbox_adr 绑定引擎句柄（地址只在 owner 内解析）：
        // 选择随 ctx 来自会话 metadata，插件不留跨会话共享选中态。
        let selected = selected_profile_id(ctx.as_ref())?;
        let projected_grants = {
            let registry = self.registry.read().unwrap_or_else(|p| p.into_inner());
            registry
                .resolved_profile_id(selected.as_deref())
                .ok()
                .and_then(|id| {
                    let config = registry.profile_config(&id)?;
                    let threshold = CapabilityRiskLevel::parse(config.risk_ceiling())
                        .unwrap_or(CapabilityRiskLevel::Medium);
                    Some(self.grants.list(&id).capped_at(threshold))
                })
                .unwrap_or_default()
        };
        ctx.set(
            APPROVAL_GRANTS,
            serde_json::to_string(&projected_grants).unwrap_or_else(|_| "{}".into()),
        );
        approval_policy_init_slot(&ctx);
        let face: Arc<dyn SandboxFace> =
            Arc::new(Engine::new(self.registry.clone(), selected.clone()));
        if !sandbox_publish(&ctx, face) {
            symbio_plugin_api::plugin_warn!(
                "sandbox",
                "沙箱句柄已被发布（同一趟收集里两个沙箱插件？）——保留先到的那一份"
            );
        }
        let policy = Policy::create(self.registry.clone(), self.grants.clone(), selected);
        if !approval_policy_publish(&ctx, policy) {
            symbio_plugin_api::plugin_warn!(
                "sandbox",
                "审批策略已被发布（同一趟收集里两个沙箱插件？）——保留先到的那一份"
            );
        }
        Ok(PluginPayload::new(&Vec::<serde_json::Value>::new()))
    }
}

impl SandboxPlugin {
    /// 动作分发：按动作标识（`ctx.payload_key()`）分派，`path` 是地址参数。
    ///
    /// `path` 是**子树内相对地址**（`""` = 挂载根），与动作、负载一样来自调用信封；
    /// 各分支与旧 `VdfsProvider::dispatch` 逐分支一致。写面动作（write / delete /
    /// action）一律先过可信宿主检查。
    async fn handle_actions(
        &self,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        match ctx.payload_key().as_deref() {
            // 永久授权控制：档案地址上的动作（原 sandbox/grant|grants|revoke 路由）。
            Some(GrantRequest::ACTION_KEY) => self.grant(ctx.as_ref()),
            Some(GrantsRequest::ACTION_KEY) => self.list_grants(ctx.as_ref()),
            Some(RevokeRequest::ACTION_KEY) => self.revoke_grant(ctx.as_ref()),
            Some(vdfs_list::Request::ACTION_KEY) => {
                if !path.trim_matches('/').is_empty() {
                    return Err(VdfsError::not_found(format!("{LABEL}是叶子资源：{path}")).into());
                }
                let reg = self.registry.read().unwrap_or_else(|p| p.into_inner());
                let mut nodes: Vec<VdfsNode> = reg
                    .archives()
                    .iter()
                    .map(|(id, cfg)| Self::archive_node(id, cfg))
                    .collect();
                nodes.sort_by(|a, b| a.name.cmp(&b.name));
                let items: Vec<VdfsItem> = nodes.into_iter().map(VdfsItem::new).collect();
                respond(&items)
            }
            Some(vdfs_stat::ACTION_KEY) => {
                if path.trim_matches('/').is_empty() {
                    return respond(
                        &VdfsNode::dir("", LABEL, VdfsAccess::LIST).with_new_type(Some(
                            AdrNewType::new(PLUGIN_ID_SANDBOX, LABEL)
                                .with_description("新建沙箱档案（内置档只读，可复制后修改）")
                                .with_node_ext(VDFS_EXT_FORM)
                                .with_schema(detail_definition()),
                        )),
                    );
                }
                let id = Self::id_of(path);
                let reg = self.registry.read().unwrap_or_else(|p| p.into_inner());
                let cfg = reg
                    .archives()
                    .get(&id)
                    .ok_or_else(|| VdfsError::not_found(format!("未找到{LABEL}档案：{id}")))?;
                respond(&Self::archive_node(&id, cfg))
            }
            Some(vdfs_read::ACTION_KEY) => {
                if path.trim_matches('/').is_empty() {
                    return Err(VdfsError::invalid(format!("该路径是目录：{path}")).into());
                }
                let id = Self::id_of(path);
                let reg = self.registry.read().unwrap_or_else(|p| p.into_inner());
                let cfg = reg
                    .archives()
                    .get(&id)
                    .ok_or_else(|| VdfsError::not_found(format!("未找到{LABEL}档案：{id}")))?;
                // 表单的 json 字段直接消费结构化值（allowed_facts / blocked_tools 已在
                // cfg 里）；不再注入 `_json` 字符串——那层转换是表单机制没有 json
                // widget 时的历史绕法，现已由通用 widget 承担。
                let value = serde_json::to_value(cfg)
                    .map_err(|e| VdfsError::internal(format!("序列化沙箱详情失败：{e}")))?;
                let text = serde_json::to_string_pretty(&value)
                    .map_err(|e| VdfsError::internal(format!("序列化沙箱详情失败：{e}")))?;
                respond(&VdfsContent::text(text).with_mime("application/json"))
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                ensure_management_context(ctx)?;
                let req: vdfs_write::Request = ctx.payload()?;
                let content = &req.content;
                if content.binary {
                    return Err(VdfsError::invalid(format!("{LABEL}不接受二进制写入")).into());
                }
                let id = if path.trim_matches('/').is_empty() {
                    if !content.create {
                        return Err(VdfsError::invalid("写挂载根需要 create 意图").into());
                    }
                    vdfs_safe_segment(&symbio_providers::vdfs_auto_id(PLUGIN_ID_SANDBOX))
                } else {
                    Self::id_of(path)
                };
                // 地址先按存储口径规范化，再保护内置 id；路径字符串不是授权依据。
                if builtin_profiles().iter().any(|(k, _)| k == &id) {
                    return Err(VdfsError::Forbidden(format!(
                        "内置沙箱「{id}」只读；请复制后修改"
                    ))
                    .into());
                }
                let text = content.as_text().unwrap_or_default();
                if text.trim().is_empty() {
                    return Err(VdfsError::Invalid(
                        VdfsValidationError::new("沙箱档案不能为空")
                            .with_field("content", "请提交完整的沙箱档案 JSON"),
                    )
                    .into());
                }
                let mut value: serde_json::Value = serde_json::from_str(text)
                    .map_err(|e| VdfsError::invalid(format!("沙箱档案不是合法 JSON：{e}")))?;
                // json widget 提交的是结构化值（allowed_facts / blocked_tools 已是对象），
                // serde 直接反序列化即可；留空的 json 字段被前端省略 ⇒ `#[serde(default)]`
                // 的空 HashMap 生效（留空 = 不限制）。旧的 `_json` 字符串转换已随机制增强删除。
                if let Some(obj) = value.as_object_mut() {
                    obj.insert("builtin".into(), serde_json::json!(false));
                }
                let cfg = Self::parse_profile(&value)?;
                let _reload = self.reload_lock.lock().await;
                let previous = self.previous_profile(&id).await?;
                let created = self
                    .store()
                    .write_json(&id, &serde_json::to_value(&cfg).unwrap_or_default())
                    .await?;
                self.reload_after_mutation(&id, previous).await?;
                let generated = path.trim_matches('/').is_empty().then_some(id);
                respond(&vdfs_write::Response {
                    adr: None,
                    name: generated,
                    created,
                })
            }
            Some(vdfs_delete::Request::ACTION_KEY) => {
                ensure_management_context(ctx)?;
                if path.trim_matches('/').is_empty() {
                    return Err(VdfsError::Forbidden(format!("不可删除挂载点：{path}")).into());
                }
                let id = Self::id_of(path);
                if builtin_profiles().iter().any(|(k, _)| k == &id) {
                    return Err(VdfsError::Forbidden(format!("内置沙箱「{id}」不可删除")).into());
                }
                let _reload = self.reload_lock.lock().await;
                let previous = self.previous_profile(&id).await?;
                self.store().remove(&id).await?;
                self.reload_after_mutation(&id, previous).await?;
                respond_empty()
            }
            Some(crate::detail::ACTION_COPY) => {
                ensure_management_context(ctx)?;
                let id = Self::id_of(path);
                let _reload = self.reload_lock.lock().await;
                let mut cfg = {
                    let reg = self.registry.read().unwrap_or_else(|p| p.into_inner());
                    reg.archives()
                        .get(&id)
                        .cloned()
                        .ok_or_else(|| VdfsError::not_found(format!("未找到{LABEL}档案：{id}")))?
                };
                cfg.builtin = false;
                cfg.name = format!("{}（副本）", cfg.name);
                let cfg = Self::parse_profile(&serde_json::to_value(cfg).map_err(|error| {
                    VdfsError::internal(format!("序列化沙箱档案失败：{error}"))
                })?)?;
                let new_id = vdfs_safe_segment(&symbio_providers::vdfs_auto_id(PLUGIN_ID_SANDBOX));
                self.store()
                    .write_json(&new_id, &serde_json::to_value(&cfg).unwrap_or_default())
                    .await?;
                self.reload_after_mutation(&new_id, None).await?;
                respond(&symbio_plugin_api::action::Outcome {
                    ok: true,
                    message: format!("已创建沙箱「{}」", cfg.name),
                    data: Some(serde_json::json!({ "adr": sandbox_adr(&new_id) })),
                })
            }
            Some(vdfs_mkdir::ACTION_KEY) => Err(VdfsError::NotImplemented.into()),
            Some(vdfs_watch::ACTION_KEY) => {
                // sink 缺席即静默：没有编排方时订阅照记（空壳 sink，投递无出口）
                let sink: VdfsChangeSink = ctx
                    .get(VDFS_SINK)
                    .unwrap_or_else(|| Arc::new(|_: VdfsChange| {}) as VdfsChangeSink);
                vdfs_watch_changes(PLUGIN_ID_SANDBOX, path, sink).await?;
                respond_empty()
            }
            Some(vdfs_unwatch::ACTION_KEY) => {
                vdfs_unwatch_changes(PLUGIN_ID_SANDBOX, path).await?;
                respond_empty()
            }
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID_SANDBOX, SandboxPlugin::build, dyn Plugin);

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
