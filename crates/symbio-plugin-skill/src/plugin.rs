use crate::types::SkillConfig;
use crate::PLUGIN_ID_SKILL;
use async_trait::async_trait;
use std::sync::Arc;
use symbio_plugin_api::{
    plugin_dir_from_ctx, DetailDefinition, DetailField, Plugin, PluginConfigFile, PluginDir,
    PluginError, PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta,
    PluginPayload,
};
use tokio::sync::RwLock;

pub struct SkillPlugin {
    config: Arc<RwLock<SkillConfig>>,
    /// 本插件自己的目录（构造时由父插件经 `PLUGIN_DIR` 告知）
    dir: PluginDir,
    /// 配置文档：设置页据此列出 `<根>/skill/PLUGIN.yml`。
    config_file: PluginConfigFile,
}

impl SkillPlugin {
    /// 静态工厂：从 PluginInvokeRequest 构造 Plugin 实例
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        // 自己的目录由父插件经 `PLUGIN_DIR` 告知。
        let dir = plugin_dir_from_ctx(&*ctx, PLUGIN_ID_SKILL);

        // 配置真源是**本插件自己的目录**：`<根>/skill/PLUGIN.yml`。
        // 未发布产品、无存量配置需兼容（SP-003 §6），不再回退读请求注入的
        // `ctx.config()`：缺席即用出厂值。默认值只有 `SkillConfig::default()` 一份。
        let config: SkillConfig = match dir.load::<SkillConfig>() {
            Ok(Some(c)) => c,
            Ok(None) => SkillConfig::default(),
            Err(e) => {
                symbio_plugin_api::plugin_warn!("skill", "读取自身配置失败，改用默认值：{e}");
                SkillConfig::default()
            }
        };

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
            .with_description("Skill 技能包（每项一份 SKILL.md），智能体经 vdfs_read 读取的可复用能力片段。")
            .with_version("0.2.0")
            .with_order(4)
            .with_icon(r#"<path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"/>"#)
        // 「根下可新建类型」由挂载点自持（根节点自述里的 `VdfsNode::new_type`，
        // 见下方 `handle_actions` 的 stat 分支）——它是挂载点的动态自述，容器
        // 合成根节点时发一次 `Stat` 现场取，不进这份同步纯数据
    }
}

// ==================== VDFS 挂载点（`<根>/skill`） ====================
//
// VDFS 是唯一协议、唯一地址空间：列 / 读 / 写 / 删 / 动作的语义都在
// [`SkillPlugin::handle_actions`] 的 route 动作分发里表达（动作标识与负载在 ctx 上，
// 见 [`ActionRequest`]）。
//
// 存储走 `providers::DirVdfs`（一个技能 = 一个目录，主文件
// `SKILL.md`）：条目寻址、原子写、mtime、整包 zip、变更广播都在集中实现里，
// 本模块只剩 **skill 特有的两件事**——SKILL.md 的摘要解析（frontmatter →
// 标题/摘要/config）与写前的表单校验。

use symbio_plugin_api::{
    plugin_error_as_vdfs, respond, respond_empty, vdfs_unwatch_changes, vdfs_watch_changes,
    ActionRequest,
};
use symbio_plugin_api::{
    vdfs_export, vdfs_import, AdrNewType, VdfsAccess, VdfsCaller, VdfsChange, VdfsChangeSink,
    VdfsContent, VdfsError, VdfsItem, VdfsNode, VdfsResult, VDFS_CALLER, VDFS_EXT_FORM, VDFS_SINK,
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
    /// 动作分发：按动作标识（`ctx.payload_key()`）分派，`path` 是地址参数。
    ///
    /// `path` 是**子树内相对地址**（`""` = 挂载根），与动作、负载一样来自调用信封；
    /// 各分支与旧 `VdfsProvider::dispatch` 逐分支一致。
    async fn handle_actions(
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
                    // （[`vdfs_import::Request::ACTION_KEY`]，见 `detail::skill_detail_definition`）。
                    // 导入**不是类型里的字段**：类型只说「这类东西落成后长什么样」
                    //。
                    //
                    // `ext = skill` 是**呈现扩展名**（`id_of` 按它剥地址后缀），落成后
                    // 的节点 `ext = form`——两者不同，故显式声明 `node_ext` 与详情定义。
                    return respond(
                        &VdfsNode::dir("", LABEL, VdfsAccess::LIST).with_new_type(Some(
                            AdrNewType::new(PLUGIN_ID_SKILL, LABEL)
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
                // （`vdfs_import::Request::ACTION_KEY`）。这里显式拒绝，而不是让它落到文本分支
                // ——那会报「manifest 不是合法 JSON」，让人以为是内容格式问题，
                // 而真正的原因是**用错了通道**。
                if content.binary {
                    return Err(VdfsError::invalid(format!(
                        "{}不接受二进制写入：整包导入请走 `{}` 动作",
                        LABEL,
                        vdfs_import::Request::ACTION_KEY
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
                let normalized = validate_manifest(&id, &manifest).map_err(plugin_error_as_vdfs)?;
                let created = self.store().write_text(&id, &normalized).await?;
                // 名字只在**匿名写**（打在挂载根上）时才需要交回：具名写的名字是
                // 调用方自己给的（见 [`vdfs_write::Response::name`]）。
                let generated = path.trim_matches('/').is_empty().then_some(id);
                respond(&vdfs_write::Response {
                    adr: None,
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
            Some(vdfs_import::Request::ACTION_KEY) => {
                ensure_manager(ctx)?;
                let req: vdfs_import::Request = ctx.payload()?;
                // 「导入」落在**挂载根**上（草稿详情页那条动作就打在根上）：
                // 条目名由包的文件名推导——使用方给不了名字，也就没有「导到哪个
                // 名字下」这回事。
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
                respond(&symbio_plugin_api::action::Outcome {
                    ok: true,
                    message: format!(
                        "{}{LABEL}「{name}」",
                        if created { "已导入" } else { "已覆盖" }
                    ),
                    data: None,
                })
            }
            Some(vdfs_export::Request::ACTION_KEY) => {
                ensure_manager(ctx)?;
                let _req: vdfs_export::Request = ctx.payload()?;
                if path.is_empty() {
                    return Err(
                        VdfsError::invalid(format!("「导出」只对{LABEL}条目可用：{path}")).into(),
                    );
                }
                let id = id_of(path);
                let pack = self.store().export_pack(&id).await?;
                let data = serde_json::to_value(&pack)
                    .map_err(|e| VdfsError::internal(format!("导出结果序列化失败: {e}")))?;
                respond(&symbio_plugin_api::action::Outcome {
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
            // mkdir 等动作对本挂载点无意义（与旧 dispatch 的兜底分支一致）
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

        // 统一入口：带动作标识的调用交动作表按标识分派（`path` 是地址参数）。
        // 技能内容不设私有路由——已安装技能经 `<根>/skill` 寻址（一个技能 =
        // 一个目录，主文件 `SKILL.md`），读它走 `vdfs.read`，不再有按名执行的入口。
        if ctx.payload_key().is_some() {
            return self.handle_actions(path, &ctx).await;
        }
        Err(PluginError::NotFound(format!("路径不存在: {path}")))
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // 技能不再注册为模型工具（执行能力已移除）：技能经 `<根>/skill` 寻址，
        // 模型用 `vdfs_read` 读 `SKILL.md` 原文。本插件只剩两条配置面贡献。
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
            "关掉后不编译新技能（已编译的技能仍可经 vdfs_read 读取）；卸载本插件同样让这一格\
             缺席，读方按出厂值收敛",
            d.skill_compile_enabled,
        )],
    )
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID_SKILL, SkillPlugin::build, dyn Plugin);

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
