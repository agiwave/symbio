use super::skill_response::assemble_response;
use crate::loader::{
    cap_skills, load_skills_from_dirs_with_budget, load_skills_from_scope, merge_skills, LoadBudget,
};
use crate::skill_tool::SkillExecuteTool;
use crate::types::{Skill, SkillConfig};
use async_trait::async_trait;
use std::path::Path;
use std::sync::Arc;
use symbio_plugin_api::PLUGIN_ID_SKILL;
use symbio_plugin_api::{
    plugin_dir_from_ctx, DetailDefinition, DetailField, Plugin, PluginConfigFile, PluginDir,
    PluginError, PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta,
    PluginPayload, AGENT_VDFS, TRAVERSE_AVAILABLE_TOOLS, WORKSPACE_VDFS,
};
use tokio::sync::RwLock;

/// 把路径表达成 `root` 下的 VDFS 相对地址（统一 `/` 分隔）。
/// 不在 root 下 → `None`，调用方据此走物理回退（绝对路径配置 / exe 兜底）。
fn relative_to(root: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(root)
        .ok()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .filter(|s| !s.is_empty())
}

pub struct SkillPlugin {
    config: Arc<RwLock<SkillConfig>>,
    /// 本插件自己的目录（构造时由父插件经 `PLUGIN_DIR` 告知）
    dir: PluginDir,
    /// 配置文档：设置页据此列出 `<根>/skill/PLUGIN.yml`。
    config_file: PluginConfigFile,
}

impl SkillPlugin {
    /// 把 skill_dirs 里的 `{HOMEDIR}` 占位符解析为**本作用域的系统根**
    ///
    /// ⚠️ 作用域根**由父插件经 `PLUGIN_DIR` 告知的目录推出**（本插件目录的上一级），
    /// **不能**读全局 `HomedirRegistry`：子 Agent 里 skill 的挂载点是
    /// `<agent dir>/skill`，读全局会指向系统级 `<homedir>/skills`——那是**父/系统**的
    /// 技能目录，与 `load_skills_for_tool` 的「子树自包含」直接相抵。
    fn resolve_skill_dirs_template(dirs: &mut [String], scope_root: &Path) {
        let skills_dir = scope_root.join("skills").to_string_lossy().to_string();
        for d in dirs.iter_mut() {
            if d.contains("{HOMEDIR}/skills") {
                *d = d.replace("{HOMEDIR}/skills", &skills_dir);
            }
        }
    }

    /// 静态工厂：从 PluginInvokeRequest 构造 Plugin 实例
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        // 自己的目录由父插件经 `PLUGIN_DIR` 告知——先取它，再用它推作用域根。
        let dir = plugin_dir_from_ctx(&*ctx, PLUGIN_ID_SKILL);

        // 配置真源是**本插件自己的目录**：`<根>/skill/PLUGIN.yml`。
        // 未发布产品、无存量配置需兼容（SP-003 §6），不再回退读请求注入的
        // `ctx.config()`：缺席即用出厂值。默认值只有 `SkillConfig::default()` 一份，
        // 不再在装配处复制一份路径表——那两份此前就漂过一次（少一条作用域级目录）。
        let mut config: SkillConfig = match dir.load::<SkillConfig>() {
            Ok(Some(c)) => c,
            Ok(None) => SkillConfig::default(),
            Err(e) => {
                symbio_plugin_api::plugin_warn!("skill", "读取自身配置失败，改用默认值：{e}");
                SkillConfig::default()
            }
        };

        // 作用域根 = 本插件目录的上一级（`<root>/skill` → `<root>`）。
        // 与 `PluginDir` 同源：都由父插件告知，不由本插件查全局。
        let scope_root = dir
            .dir()
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| dir.dir().to_path_buf());
        Self::resolve_skill_dirs_template(&mut config.skill_dirs, &scope_root);

        Arc::new(SkillPlugin::new(config, dir)) as Arc<dyn Plugin>
    }

    pub fn new(config: SkillConfig, dir: PluginDir) -> Self {
        Self {
            config: Arc::new(RwLock::new(config)),
            config_file: PluginConfigFile::new(dir.clone(), "技能", config_definition()),
            dir,
        }
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new("skill", "技能")
            .with_description("Skill 技能包（每项一份 SKILL.md），是可复用能力片段的唯一来源。")
            .with_version("0.2.0")
            .with_order(4)
            .with_icon(r#"<path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"/>"#)
        // 「根下可新建类型」由挂载点自持（根节点自述里的 `VdfsNode::new_type`，
        // 见下方 `handle_vdfs` 的 stat 臂）——它是挂载点的动态自述，容器
        // 合成根节点时发一次 `Stat` 现场取，不进这份同步纯数据
    }

    /// 为 LLM 工具（traverse / execute）加载技能
    ///
    /// 保留 exe-path fallback：当 workdir 下找不到任何 skill 时，
    /// 尝试从可执行文件所在目录向上推算项目根目录，兼顾开发阶段使用场景。
    async fn load_skills_for_tool(
        &self,
        workdir: Option<String>,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> Result<Vec<Skill>, PluginError> {
        let config = self.config.read().await;
        let budget = LoadBudget {
            max_skills: config.max_skills,
            max_body_chars: config.max_body_chars,
        };
        let work_path = workdir.as_ref().map(Path::new);
        let scope_root = self.dir.dir().parent().map(Path::to_path_buf);
        let agent_vdfs = ctx.get(AGENT_VDFS).flatten();
        let workspace_vdfs = ctx.get(WORKSPACE_VDFS).flatten();

        // **本插件自己的目录**是第一来源（其后才是配置里的 `skill_dirs`）。
        // 于是子 Agent 的 skill 实例自包含——技能就放在 `<agent dir>/skill/` 下，
        // 不需要任何全局配置，复制整个目录即复制这个 Agent 的全部技能。
        let mut dirs: Vec<String> = Vec::with_capacity(config.skill_dirs.len() + 1);
        dirs.push(self.dir.dir().to_string_lossy().to_string());
        dirs.extend(config.skill_dirs.iter().cloned());

        let mut merged: Vec<Skill> = Vec::new();
        let mut physical_dirs: Vec<String> = Vec::new();
        for d in dirs {
            let p = Path::new(&d);
            //：能表达成作用域相对地址的目录一律走作用域插件——插件不再直读文件。
            // 作用域根与本插件目录同源（`<root>/skill` 的上一级），先试 agent 再试 workspace。
            if let (Some(root), Some(plugin)) = (&scope_root, &agent_vdfs) {
                if let Some(rel) = relative_to(root, p) {
                    merge_skills(
                        &mut merged,
                        load_skills_from_scope(plugin, ctx, &rel, budget).await?,
                    );
                    continue;
                }
            }
            if let (Some(w), Some(plugin)) = (work_path, &workspace_vdfs) {
                if let Some(rel) = relative_to(w, p) {
                    merge_skills(
                        &mut merged,
                        load_skills_from_scope(plugin, ctx, &rel, budget).await?,
                    );
                    continue;
                }
            }
            // 绝对路径配置 / 没有作用域：物理回退（装配与开发期例外）
            physical_dirs.push(d);
        }
        if !physical_dirs.is_empty() {
            let fallback_root = work_path.unwrap_or_else(|| Path::new("."));
            merge_skills(
                &mut merged,
                load_skills_from_dirs_with_budget(&physical_dirs, fallback_root, budget).await?,
            );
        }
        let mut skills = cap_skills(merged, budget);

        // 如果从工作目录没有加载到技能，尝试从项目根目录加载（开发期例外）
        if skills.is_empty() {
            let project_root = if let Ok(exe_path) = std::env::current_exe() {
                exe_path
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf()
            } else {
                Path::new(".").to_path_buf()
            };
            let global_skills =
                load_skills_from_dirs_with_budget(&config.skill_dirs, &project_root, budget)
                    .await?;
            skills.extend(global_skills);
        }
        Ok(skills)
    }

    async fn list_skills(
        &self,
        workdir: Option<String>,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> Result<Vec<Skill>, PluginError> {
        self.load_skills_for_tool(workdir, ctx).await
    }
}

// ==================== VDFS 挂载点（`<根>/skill`） ====================
//
// VDFS 是唯一协议、唯一地址空间：列 / 读 / 写 / 删 / 动作的语义都在
// [`SkillPlugin::handle_vdfs`] 的 route 动作分发里表达（动作标识与负载在 ctx 上，
// 见 [`ActionRequest`]）。
//
// 存储走 `providers::DirVdfs`（一个技能 = 一个目录，主文件
// `SKILL.md`）：条目寻址、原子写、mtime、整包 zip、变更广播都在集中实现里，
// 本模块只剩 **skill 特有的两件事**——SKILL.md 的摘要解析（frontmatter →
// 标题/摘要/config）与写前的表单校验。

use symbio_plugin_api::{
    respond, respond_empty, vdfs_from_plugin_error, vdfs_unwatch_changes, vdfs_watch_changes,
    ActionRequest,
};
use symbio_plugin_api::{
    vdfs_action, VdfsAccess, VdfsCaller, VdfsChange, VdfsChangeSink, VdfsContent, VdfsError,
    VdfsItem, VdfsNewType, VdfsNode, VdfsResult, VDFS_CALLER, VDFS_EXT_FORM, VDFS_SINK,
    VDFS_STATUS_ACTIVE,
};
use symbio_providers::DirVdfs;

use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_unwatch;
use symbio_plugin_api::vdfs_watch;
use symbio_plugin_api::vdfs_write;

const LABEL: &str = "技能";

/// 技能主文件（Markdown，**必须按纯文本落盘**）
const MANIFEST: &str = "SKILL.md";

/// `skill/execute` 的调用契约（`skill.execute`）：按名称执行一个技能。
///
/// `ACTION_KEY` 既是 ctx 载荷桶名，也是调用信封 metadata 上的动作标识——
/// 读写双方都从本类型拿，不写第二份字面量。
#[derive(serde::Deserialize, Clone)]
struct ExecuteRequest {
    name: String,
    args: Option<String>,
}

impl ActionRequest for ExecuteRequest {
    const ACTION_KEY: &'static str = "skill.execute";
}

impl SkillPlugin {
    /// 本插件的磁盘底座（根 = 自己的目录）
    fn store(&self) -> DirVdfs {
        store(&self.dir)
    }
}

/// 磁盘底座（每次现取，跟随 homedir 切换）
///
/// 根 = **本插件自己的目录**（构造时由父插件经 `PLUGIN_DIR` 告知）——
/// 这里不按插件名反推落位，插件不知道、也不该知道自己被放在哪。
fn store(dir: &PluginDir) -> DirVdfs {
    DirVdfs::at(dir.dir(), PLUGIN_ID_SKILL, MANIFEST).with_label(LABEL)
}

/// 路径末段 → 条目 id（去掉 `.skill` 呈现扩展名）
fn id_of(path: &str) -> String {
    symbio_providers::vdfs_id_of(path, PLUGIN_ID_SKILL)
}

/// 目标地址 → 条目 id（`write` 与测试共用的**唯一**判据）。
///
/// 末段非空 ⇒ 名字由使用方给；地址为空 ⇒ **使用方没给名字**（写挂载点目录自身，
/// 即「点新建 → 在详情页填好 → 保存」），id 由本插件生成。目录自身没有可覆盖的
/// 目标，所以必须带 `create` 意图（见 [`VdfsRequest::Write`]）。
fn resolve_id(path: &str, create: bool) -> VdfsResult<String> {
    if !path.trim_matches('/').is_empty() {
        return Ok(id_of(path));
    }
    if !create {
        return Err(VdfsError::invalid(format!(
            "写{LABEL}挂载根需要 create 意图：目录自身没有可覆盖的目标"
        )));
    }
    Ok(symbio_providers::vdfs_auto_id(PLUGIN_ID_SKILL))
}

/// 主文件原文 → VDFS 节点（`ext = form` + 详情定义随节点 `schema` 下发）
///
/// 摘要取自 YAML frontmatter（`name` / `description`）；没有 frontmatter 时标题
/// 就是条目 id、无摘要。主文件缺失（`raw = None`）时降级为以 id 呈现的
/// 占位条目——列表不得因单个坏条目而少一项或多失败。
/// 详情定义（JSON 形态）——**唯一出处**：节点 `schema` 与新建类型 `schema` 都读它，
/// 因此「点新建」的草稿表单与「选中一项」的详情表单是同一张。
fn detail_definition() -> serde_json::Value {
    serde_json::to_value(super::detail::skill_detail_definition())
        .unwrap_or(serde_json::Value::Null)
}

fn node_of(id: &str, raw: Option<&str>) -> VdfsNode {
    let mut n = VdfsNode::file(id, id, VdfsAccess::READ_WRITE);
    n.kind = PLUGIN_ID_SKILL.to_string();
    n.ext = Some(VDFS_EXT_FORM.to_string());
    n.schema = Some(detail_definition());
    n.status = VDFS_STATUS_ACTIVE.to_string();
    let Some(text) = raw else { return n };

    if let Some((yaml, _body)) = super::detail::parse_skill_md(text) {
        if let Some(name) = yaml.get("name").and_then(|v| v.as_str()) {
            n.title = name.to_string();
        }
        if let Some(desc) = yaml.get("description").and_then(|v| v.as_str()) {
            n.description = Some(desc.to_string());
        }
    }
    n
}

/// 表单 manifest → SKILL.md 全文（写盘前的校验/规范化）。
///
/// 强制 BUG-SR6（名称 == 目录 id）与 BUG-SR7（description ≥ 10 字符），
/// 错误在保存时即给出（而非下次加载时）。zip 上传路径不经过本函数。
///
/// 返回**纯文本**而不是 JSON 值：SKILL.md 是 Markdown，必须原样落盘——包成
/// JSON 字符串会让落盘内容带上引号与转义的 `\n`，读回来 frontmatter 就解析不
/// 出来了（`DirVdfs::write_json` 因此对本资源禁用）。
fn validate_manifest(id: &str, manifest: &serde_json::Value) -> Result<String, PluginError> {
    super::detail::manifest_to_skill_md(id, manifest)
}

/// `write { create }` 的最小清单。
///
/// `manifest_to_skill_md` 要求 `name` 与目录名（id）一致、`description`
/// 至少 10 字符，故这里给出同名的骨架描述，用户随后在详情里完善。
fn new_manifest(id: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "name": id,
        "description": format!("{id}：请填写该技能的用途与使用时机（至少 10 字）"),
    })
}

/// 管理面只接受宿主显式注入的可信 Manager；模型与未知主体一律拒绝。
fn ensure_manager(ctx: &Arc<dyn PluginInvokeRequest>) -> VdfsResult<()> {
    if ctx.get(VDFS_CALLER) != Some(VdfsCaller::Manager) {
        return Err(VdfsError::Forbidden(
            "只有管理界面可以修改、导入或导出技能包".into(),
        ));
    }
    Ok(())
}

impl SkillPlugin {
    /// route 的 vdfs 动作分发面（`payload_key()` 以 `vdfs.` 起头的调用）。
    ///
    /// `path` 是**子树内相对地址**（`""` = 挂载根），与动作、负载一样来自调用信封；
    /// 各臂与旧 `VdfsProvider::dispatch` 逐分支一致。
    async fn handle_vdfs(
        &self,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        match ctx.payload_key().as_deref() {
            Some(vdfs_list::Request::ACTION_KEY) => {
                if !path.is_empty() {
                    return Err(VdfsError::not_found(format!(
                        "{LABEL}是叶子资源，没有子项：{path}"
                    ))
                    .into());
                }
                let items: Vec<VdfsItem> = self
                    .store()
                    .entries()
                    .await?
                    .iter()
                    .map(|e| VdfsItem::new(node_of(&e.id, e.raw.as_deref())))
                    .collect();
                respond(&items)
            }
            Some(vdfs_stat::ACTION_KEY) => {
                if path.is_empty() {
                    // 自身根：名字留空——provider 不知道自己的挂载名，由使用方回填。
                    //
                    // 根的自述里带着「可新建类型」：根下可新建**一种**类型（技能）。
                    // 草稿页与落成后的条目是**同一张**详情（`node_ext = form` + 详情
                    // 定义），因此「点添加」与「选中一项」在交互上没有第二种形态
                    // ——差别只在草稿没有内容，且此时**多出一条「导入整包」动作**
                    // （[`vdfs_action::VDFS_ACTION_IMPORT`]，见 `detail::skill_detail_definition`）。
                    // 导入**不是类型里的字段**：类型只说「这类东西落成后长什么样」
                    //。
                    //
                    // `ext = skill` 是**呈现扩展名**（`id_of` 按它剥地址后缀），落成后
                    // 的节点 `ext = form`——两者不同，故显式声明 `node_ext` 与详情定义。
                    return respond(
                        &VdfsNode::dir("", LABEL, VdfsAccess::LIST).with_new_type(Some(
                            VdfsNewType::new(PLUGIN_ID_SKILL, LABEL)
                                .with_description(format!(
                                    "新建{LABEL}（在详情页里填好，保存时一次写入）"
                                ))
                                .with_node_ext(VDFS_EXT_FORM)
                                .with_schema(detail_definition()),
                        )),
                    );
                }
                let e = self.store().entry(&id_of(path)).await?;
                respond(&node_of(&e.id, e.raw.as_deref()))
            }
            // 详情读的是**表单能填的形状**（config JSON），不是 Markdown 原文——
            // 原文由 `read(<id>/SKILL.md)` 这一真实地址给出（目录型天然支持）。
            Some(vdfs_read::ACTION_KEY) => {
                if path.is_empty() {
                    return Err(
                        VdfsError::invalid(format!("该路径是目录，不可读取内容：{path}")).into(),
                    );
                }
                let text = self.store().read_text(&id_of(path)).await?;
                let value = super::detail::skill_md_to_config(&text).unwrap_or_else(|| {
                    serde_json::json!({ "name": id_of(path), "description": "", "content": text })
                });
                let body = serde_json::to_string_pretty(&value)
                    .map_err(|e| VdfsError::internal(format!("配置序列化失败：{e}")))?;
                respond(&VdfsContent::text(body).with_mime("application/json"))
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                ensure_manager(ctx)?;
                let req: vdfs_write::Request = ctx.payload()?;
                let content = &req.content;
                // 二进制载荷**不再是创建通道**：整包导入已改走详情页动作
                // （`vdfs_action::VDFS_ACTION_IMPORT`）。这里显式拒绝，而不是让它落到文本分支
                // ——那会报「manifest 不是合法 JSON」，让人以为是内容格式问题，
                // 而真正的原因是**用错了通道**。
                if content.binary {
                    return Err(VdfsError::invalid(format!(
                        "{}不接受二进制写入：整包导入请走 `{}` 动作",
                        LABEL,
                        vdfs_action::VDFS_ACTION_IMPORT
                    ))
                    .into());
                }
                // 无名字（写在挂载点目录自身）→ 「新建一项，名字由本插件生成」。
                // 目录自身没有可覆盖的目标，因此必须有 create 意图（见 `VdfsContent::create`）。
                let id = resolve_id(path, content.create)?;
                let text = content.as_text().unwrap_or_default();
                // `create` 只管「不存在时怎么办」，**不改变内容的处理方式**：草稿详情页
                // 填好的字段必须原样落盘。唯一例外是**内容为空**——「先建一个，随后再填」
                // 是合法形态，此时落一份最小内容。
                let manifest = if content.create && text.trim().is_empty() {
                    new_manifest(&id)
                } else {
                    serde_json::from_str::<serde_json::Value>(text)
                        .map_err(|e| VdfsError::invalid(format!("manifest 不是合法 JSON：{e}")))?
                };
                // SKILL.md 是 Markdown：走**纯文本**写入，不能被 JSON 序列化
                let normalized =
                    validate_manifest(&id, &manifest).map_err(vdfs_from_plugin_error)?;
                let created = self.store().write_text(&id, &normalized).await?;
                // 名字只在**匿名写**（打在挂载根上）时才需要交回：具名写的名字是
                // 调用方自己给的（见 [`vdfs_write::Response::name`]）。
                let generated = path.trim_matches('/').is_empty().then_some(id);
                respond(&vdfs_write::Response {
                    name: generated,
                    created,
                })
            }
            Some(vdfs_delete::Request::ACTION_KEY) => {
                ensure_manager(ctx)?;
                if path.is_empty() {
                    return Err(VdfsError::Forbidden(format!("不可删除挂载点：{path}")).into());
                }
                let id = id_of(path);
                // 存在性校验：删除不存在的条目应报 NotFound 而非静默成功
                let s = self.store();
                s.entry(&id).await?;
                s.remove(&id).await?;
                respond_empty()
            }
            Some(vdfs_action::Request::ACTION_KEY) => {
                let req: vdfs_action::Request = ctx.payload()?;
                if matches!(
                    req.action.as_str(),
                    vdfs_action::VDFS_ACTION_IMPORT | vdfs_action::VDFS_ACTION_EXPORT
                ) {
                    ensure_manager(ctx)?;
                }
                // 「导入」落在**挂载根**上（草稿详情页那条动作就打在根上）：
                // 条目名由包的文件名推导——使用方给不了名字，也就没有「导到哪个
                // 名字下」这回事。其余动作（export）都作用在**已有条目**上。
                if req.action == vdfs_action::VDFS_ACTION_IMPORT {
                    if !path.trim_matches('/').is_empty() {
                        return Err(VdfsError::invalid(format!(
                            "「导入」只对{LABEL}挂载根可用：{path}"
                        ))
                        .into());
                    }
                    let pack = symbio_providers::VdfsUnpack::from_payload(req.payload.as_ref())
                        .map_err(|e| VdfsError::invalid(e.0))?;
                    let bytes = pack.bytes().map_err(|e| VdfsError::invalid(e.0))?;
                    let name = pack.name_of(PLUGIN_ID_SKILL);
                    let created = self.store().import_pack(&name, &bytes).await?;
                    return respond(&vdfs_action::Response {
                        action: req.action,
                        ok: true,
                        message: format!(
                            "{}{LABEL}「{name}」",
                            if created { "已导入" } else { "已覆盖" }
                        ),
                        data: None,
                    });
                }
                if req.action != vdfs_action::VDFS_ACTION_EXPORT {
                    return Err(VdfsError::NotImplemented.into());
                }
                if path.is_empty() {
                    return Err(
                        VdfsError::invalid(format!("「导出」只对{LABEL}条目可用：{path}")).into(),
                    );
                }
                let id = id_of(path);
                let pack = self.store().export_pack(&id).await?;
                let data = serde_json::to_value(&pack)
                    .map_err(|e| VdfsError::internal(format!("导出结果序列化失败: {e}")))?;
                respond(&vdfs_action::Response {
                    action: req.action,
                    ok: true,
                    message: format!("已打包「{}」", pack.filename),
                    data: Some(data),
                })
            }
            Some(vdfs_watch::ACTION_KEY) => {
                // sink 缺席即静默：没有编排方时订阅照记（空壳 sink，投递无出口）
                let sink: VdfsChangeSink = ctx
                    .get(VDFS_SINK)
                    .unwrap_or_else(|| Arc::new(|_: VdfsChange| {}) as VdfsChangeSink);
                vdfs_watch_changes(PLUGIN_ID_SKILL, path, sink).await?;
                respond_empty()
            }
            Some(vdfs_unwatch::ACTION_KEY) => {
                vdfs_unwatch_changes(PLUGIN_ID_SKILL, path).await?;
                respond_empty()
            }
            // mkdir 等动作对本挂载点无意义（与旧 dispatch 的兜底臂一致）
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}

#[async_trait]
impl Plugin for SkillPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let path = path.strip_prefix('/').unwrap_or(&path);

        // vdfs 资源调用（动作标记以 `vdfs.` 起头）：挂载点的列 / 读 / 写 / 删 /
        // 动作全在这里应答
        if ctx.payload_key().is_some_and(|k| k.starts_with("vdfs.")) {
            return self.handle_vdfs(path, &ctx).await;
        }

        match path {
            // 按名称执行一个技能，返回它的定义正文。
            "execute" => {
                let req: ExecuteRequest = ctx.payload()?;

                let skills = self
                    .list_skills(ctx.get(symbio_plugin_api::WORKDIR), &ctx)
                    .await?;
                let skill = skills
                    .into_iter()
                    .find(|s| s.name == req.name)
                    .ok_or_else(|| {
                        PluginError::NotFound(format!("Skill not found: {}", req.name))
                    })?;

                // 组装（参数提示检查 / 变量替换 / 基目录前缀）与 `read_skill` 同一处：
                // 两条路径对同一个技能给出同一种答复，不再有「工具侧检查、兜底臂放过」。
                Ok(PluginPayload::new(&assemble_response(
                    &skill,
                    req.args.as_deref(),
                )?))
            }
            _ => {
                let skills = self
                    .list_skills(ctx.get(symbio_plugin_api::WORKDIR), &ctx)
                    .await?;
                if let Some(skill) = skills.into_iter().find(|s| s.name == path) {
                    // 名称路由没有 args 入口 ⇒ 声明了 `argument_hint` 的技能在这里
                    // 与 `skill/execute` 一样返回校验错误，而不是把未替换的模板直接交出去。
                    return Ok(PluginPayload::new(&assemble_response(&skill, None)?));
                }
                Err(PluginError::NotFound(format!("路径不存在: {path}")))
            }
        }
    }

    async fn traverse(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        if path == TRAVERSE_AVAILABLE_TOOLS {
            let skills = self
                .list_skills(ctx.get(symbio_plugin_api::WORKDIR), &ctx)
                .await?;

            if !skills.is_empty() && ctx.get(symbio_plugin_api::CAPABILITY_VISITOR).is_some() {
                let tool = SkillExecuteTool::new(skills);
                let meta = tool.meta();
                symbio_plugin_api::collectors::register_tool(&ctx, meta, None, Arc::new(tool))
                    .await;
            }
        }
        // 本轮配置快照贡献：编译开关的真源在本插件的 PLUGIN.yml，
        // 由本插件交值；宿主只按 owner 合并，不认识键名。
        let compile_enabled = self.config.read().await.skill_compile_enabled;
        symbio_plugin_api::capability_announce_config_snapshot(
            &ctx,
            "skill_compile_enabled",
            serde_json::json!(compile_enabled),
        )
        .await;
        symbio_plugin_api::capability_announce_configurable(&ctx, &self.config_file).await;
        Ok(PluginPayload::new(&Vec::<serde_json::Value>::new()))
    }
}

fn config_definition() -> DetailDefinition {
    let d = SkillConfig::default();
    DetailDefinition::form(
        "技能",
        vec![DetailField::toggle(
            "skill_compile_enabled",
            "启用技能编译",
            "关掉后不编译新技能（已编译的仍可执行）；卸载本插件同样让这一格\
             缺席，读方按出厂值收敛",
            d.skill_compile_enabled,
        )],
    )
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID_SKILL, SkillPlugin::build, dyn Plugin);

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
