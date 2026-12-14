//! 插件管理插件 —— 本智能体的**插件集合**：启用 / 停用 / 添加 / 卸载，以及各插件的配置
//!
//! ## 定位
//!
//! 「这个智能体由哪些插件组成」是**容器的事实**：插件根下一层目录 = 一个插件
//! （见 `symbio_plugin_api::plugin::dir`）。本插件是那件事在界面上的**唯一门面**——它把容器
//! 产出的注册表条目列成一张清单，并把「启用 / 停用 / 添加 / 卸载」转发回容器执行。
//!
//! | 谁 | 干什么 |
//! |---|---|
//! | 容器（`composite`） | 注册表的**权威**：扫目录、三条判据（合格 / 必需 / 启用）、启停与增删 |
//! | 本插件 | 注册表的**视图**：合成条目节点与动作、转发动词；**不自己扫目录** |
//!
//! 「有哪些插件」因此只有一份实现。本插件不持有任何状态，也不认识任何具体插件——
//! 它只持所在容器的句柄（`ctx.parent()`，注册表动词经容器的 route + vdfs 动作分发转发）。
//!
//! ## 一个条目 = 一个插件 = 一份配置
//!
//! 条目**不是**第二种东西：它就是那个插件的配置，只是入口挂在本插件子树里
//! （`<插件管理>/<插件名>`），读 / 写转发到容器根下的 `<插件名>/PLUGIN.yml`——
//! 同一份配置仍然只有一个**文件**、一份**定义**（拥有者给的那份，见
//! `symbio_plugin_api::capability::configurable`），本插件只转地址，不代管。
//!
//! 为什么需要这个入口：装配动作（启用 / 停用 / 卸载）必须出现在**能表达装配态**的
//! 节点上。而配置条目的真实地址（`<插件名>/PLUGIN.yml`）落在插件自己的资源域里——
//! 在那儿摆装配按钮，等于让每个插件都长出一套「我该不该存在」的界面。
//!
//! ## 动作按装配态显隐：投影键
//!
//! 三个动作各有前提（`启用` 只在停用时、`停用` 只在可停用时、`卸载` 只在非必需时），
//! 而 `DetailAction.when` 只能对**表单模型**求值（见 `schemas/detail.rs`）。因此 `read`
//! 会在配置 JSON 上叠几个投影键（`plugin_enabled` / `plugin_required` /
//! `plugin_can_disable` / `plugin_version`，见 `plugin_dir` 的同名常量），条件据此判定。
//!
//! 三个动作**恒在定义里**（只靠条件显隐），不按当下状态增删：定义是节点的一部分，
//! 而状态一变（见下）调用方只会**重读正文**、不会重新取节点——按状态增删动作会让
//! 按钮停在旧状态上（停用之后连「启用」都不出现）。条件求值用的是重读回来的模型，
//! 所以显隐永远跟得上。
//!
//! ## 装配态一变就广播
//!
//! `act` / `install` / `uninstall` 成功后各广播一次变更（[`vdfs_notify_change`]）：条目集合
//! 与当前选中项的**动作集**都变了，订阅方据此重拉并重读当前项（前端 `useAdr` 的既有
//! 收敛路径），按钮因此不会停在旧状态上。变更直投事件总线（本插件是自管变更源）。

use crate::PLUGIN_ID_MANAGER;
use serde_json::Value;
use std::any::Any;
use std::sync::Arc;
use symbio_plugin_api::undisablable_plugins;
use symbio_plugin_api::vdfs_notify_change;
use symbio_plugin_api::{
    action_call, payload_as, plugin_error_as_vdfs, plugin_registry, respond, ActionRequest,
    AdrNewType, IntoPayload, PluginInvokeRequest, VdfsAccess, VdfsCaller, VdfsContent, VdfsError,
    VdfsItem, VdfsNode, VdfsResult, PLUGIN_PAYLOAD_KEY, VDFS_CALLER, VDFS_EXT_FORM,
    VDFS_PARENT_ADDR, VDFS_STATUS_NONE,
};
use symbio_plugin_api::{creator_has, optional_plugins};

use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    DetailAction, DetailCondition, DetailDefinition, DetailField, DetailSection,
};
use symbio_plugin_api::{
    Plugin, PluginDir, PluginEntry, PluginError, PluginInvokeRequestExt, PluginInvokeResponse,
    PluginMeta, PluginPayload, Registry, CONFIGURABLE_VISITOR, PLUGIN_FILE, PLUGIN_KEY_CAN_DISABLE,
    PLUGIN_KEY_ENABLED, PLUGIN_KEY_MOUNT_ERROR, PLUGIN_KEY_NAME, PLUGIN_KEY_PROVIDER,
    PLUGIN_KEY_REQUIRED, PLUGIN_KEY_VERSION,
};

/// 配置型插件的专属入口（固定清单）：节点挂在本插件清单里，**归属与数据权威**归
/// `ui_prefs`。
///
/// 「一项 = 一个插件」：ui_prefs 是配置型插件，它没有自己的资源域，界面上只以这一项
/// 出现——点进去就是它的配置（外观 + 提示音）。因此列表里**不再重复列出 ui_prefs 的
/// 普通条目**（见 [`list_items`] 的过滤），也**没有独立的「关于」节点**（那不是插件，
/// 版本信息暂不进插件列表）。
///
/// `id` 同时是前端 editor 的「扩展名」（`ext`），前端按 `ext → 渲染器` 的纯 UI 映射
/// 落到外观面板。`body` 是配置文档在**容器根**下的地址，读写转发到 `ui_prefs/PLUGIN.yml`。
struct SectionSpec {
    id: &'static str,
    label: &'static str,
    /// 相对**界面偏好插件根**的路径（挂载名由那个插件自报，这里不写死）。
    body: &'static str,
}

const UI_SECTIONS: [SectionSpec; 1] = [SectionSpec {
    id: "appearance",
    label: "界面",
    body: "PLUGIN.yml",
}];

/// 按 id 取分区声明
fn section_of(id: &str) -> Option<&'static SectionSpec> {
    UI_SECTIONS.iter().find(|s| s.id == id)
}

/// 配置型插件的入口节点：归属 `ui_prefs`，可读写（它就是那份配置）。
///
/// ⚠️ **显式声明无状态**（[`VDFS_STATUS_NONE`]）：分区是静态的，没有「运行中 / 就绪」
/// 可言。节点 `status` 缺省是 `active`，不清掉就会在列表里画一个绿点——那是个不存在
/// 的信息（见 `docs/003-design/010-ADR前端页面规范.md` §4.2）。
/// 界面偏好入口的挂载名：由**那个插件自己报**（`AssemblyRole::PrefsOwner`）。
///
/// 本插件不认识兄弟插件的名字：清单里要跳过哪个普通条目、专属入口的节点归属谁，
/// 问的都是「谁是界面偏好入口」。没链接它时整体没有这一面（清单不追加分区，路径
/// 落到「未知路径」）——那正是「这个构建里没有界面偏好插件」的正确形态。
fn prefs_owner() -> Option<&'static str> {
    symbio_plugin_api::role_plugin(symbio_plugin_api::AssemblyRole::PrefsOwner)
}

fn section_node(s: &SectionSpec, owner: &str) -> VdfsNode {
    let mut n = VdfsNode::file(s.id, s.label, VdfsAccess::READ_WRITE);
    n.kind = owner.to_string();
    n.ext = Some(s.id.to_string());
    n.status = symbio_plugin_api::VDFS_STATUS_NONE.to_string();
    // 用户不会用内部的 `appearance` / 「界面」称呼这个面板，他们说的是「外观」「主题」
    // 「字体」「提示音」。自述带上这些词，列表行与面板副标题才是人话（不再是一个光秃
    // 秃的「界面」）；入口的发现由前端那条壳级命令负责，不依赖这里。
    if s.id == "appearance" {
        n.description = Some("外观与提示音：主题、字体大小、会话结束提示音".to_string());
    }
    // 图标由后端节点自述给出（与 ui_prefs 挂载点同一张图）；前端不再按 kind 猜图。
    n = n.with_icon(
        r#"<line x1="4" y1="21" x2="4" y2="14"/><line x1="4" y1="10" x2="4" y2="3"/><line x1="12" y1="21" x2="12" y2="12"/><line x1="12" y1="8" x2="12" y2="3"/><line x1="20" y1="21" x2="20" y2="16"/><line x1="20" y1="12" x2="20" y2="3"/><line x1="1" y1="14" x2="7" y2="14"/><line x1="9" y1="8" x2="15" y2="8"/><line x1="17" y1="16" x2="23" y2="16"/>"#,
    );
    n
}

/// 「添加插件」新建类型的渲染器键：草稿据此渲染市场面板。
///
/// 市场不是 VDFS 里的一个节点，而是「添加插件」这个入口打开的一张页面：候选随
/// `new_type.schema` 下发，安装写回当前目录（= 容器根上的安装动词）。
const MARKET_EXT: &str = "market";

/// 候选 = 声明为可选 ∧ 当前未装配（没有挂载实例）∧ 本构建确实链接了该工厂。
///
/// 「未装配」按**挂载实例**判，不按目录存在判：历史 homedir 会残留旧版默认装配留下的
/// 可选插件目录，那些目录既没挂上也不在跑，不该把市场占满到「一个都没有」——从市场
/// 安装它们走的正是容器 `install`（只按实例表判重），会把目录重新启用。
///
/// 第三项不可省：只按 `optional_plugins()` 渲染会给一个「点了没反应」的按钮——
/// 那个工厂若没被链接进本二进制，容器没有它的 creator，安装只会得到 NotFound。
fn market_candidates<F: Fn(&str) -> bool>(entries: &[PluginEntry], linked: F) -> Vec<Value> {
    optional_plugins()
        .iter()
        .filter(|id| !entries.iter().any(|e| e.name == **id && e.mounted))
        .filter(|id| linked(id))
        .map(|id| {
            serde_json::json!({
                "name": id,
                "provider": id,
                "source": "builtin",
                "label": id,
            })
        })
        .collect()
}

/// 条件：`key == value`
fn cond_equals(key: &str, value: Value) -> DetailCondition {
    DetailCondition {
        key: key.to_string(),
        equals: Some(value),
        ..Default::default()
    }
}

/// 条件：全部成立（`all` 存在时其余字段被忽略，故只填 `all`）
fn cond_all(conds: Vec<DetailCondition>) -> DetailCondition {
    DetailCondition {
        all: conds,
        ..Default::default()
    }
}

/// 条目名：本目录下的**单段**路径。
///
/// 插件名 = 插件根下的一层目录名（见 `plugin_dir`），不含 `/`——多段路径在本子树里
/// 没有对应的东西，如实报「未知插件」而不是硬拆首段。
fn leaf(path: &str) -> VdfsResult<&str> {
    let p = path.trim_matches('/');
    if p.is_empty() || p.contains('/') {
        return Err(VdfsError::not_found(format!("未知插件：{path}")));
    }
    Ok(p)
}

fn ensure_manager(ctx: &Arc<dyn PluginInvokeRequest>) -> VdfsResult<()> {
    if ctx.get(VDFS_CALLER) != Some(VdfsCaller::Manager) {
        return Err(VdfsError::Forbidden(
            "只有管理界面可以修改插件装配或配置".into(),
        ));
    }
    Ok(())
}

/// 装配态是标签而不是运行态：借用 `status` 会让前端把装配位误画成绿点。
fn assembly_label(entry: &PluginEntry) -> &'static str {
    if !entry.enabled {
        "已停用"
    } else if entry.mounted {
        "已启用"
    } else if entry.mount_error.is_some() {
        "装配失败"
    } else {
        "未挂载"
    }
}

/// 条目节点：一个插件在界面上的样子
///
/// 有配置文档的插件沿用**拥有者给的呈现定义**（标题 / 表单定义都在里面），本插件只
/// 追加装配动作；没有配置文档的（如 `telegram`）合成一张只读概览——否则它在列表里
/// 点开是一片空白，连装配按钮都没有落脚处。
///
/// `access` 恒为 `rw`：条目的正文（那份配置）是可改的，与它是不是必需无关——「不可
/// 删除」由动作的条件表达（见 [`management_actions`]），不靠把节点降成只读。
///
/// **显式声明无状态**（[`VDFS_STATUS_NONE`]）：插件条目没有「运行中 / 就绪」这种会变化
/// 的运行时状态——启用 / 停用是装配位，不是运行态；装配失败的原因随节点描述呈现。
/// 不清掉节点 `status` 的缺省（`active`）就会在列表每一项上画一个绿点，那是凭空造出来的
/// 信息（见 `docs/003-design/010-ADR前端页面规范.md` §4.2）。启用 / 停用的判定仍在
/// 动作的条件里（见 `read` 的投影键），不依赖状态点。
fn entry_node(entry: &PluginEntry, config: Option<VdfsItem>) -> VdfsNode {
    let mut definition = match config.as_ref() {
        Some(item) => item
            .node
            .schema
            .clone()
            .and_then(|v| serde_json::from_value::<DetailDefinition>(v).ok())
            .unwrap_or_else(|| overview_definition(entry)),
        None => overview_definition(entry),
    };
    definition.actions.extend(management_actions());

    // 标题的回落链：配置声明的标题 → 插件元数据的名字 → 目录名。
    // 停用的插件**未被构造**，后两项都可能为空（见 `PluginEntry`），因此不能只取一处。
    let mut title = config
        .as_ref()
        .map(|c| c.node.title.clone())
        .unwrap_or_default();
    if title.is_empty() {
        title = entry.title.clone();
    }
    if title.is_empty() {
        title = entry.name.clone();
    }

    let mut n = VdfsNode::file(entry.name.clone(), title, VdfsAccess::READ_WRITE);
    n.kind = PLUGIN_ID_MANAGER.to_string();
    n.ext = Some(VDFS_EXT_FORM.to_string());
    // 注册表身份已经过规范化；投影节点前再调用同一函数，避免其它合法构造
    // `PluginEntry` 的路径绕过收口。非法值不带该属性，由前端走类别兜底。
    if let Some(icon) = entry
        .icon
        .as_deref()
        .and_then(PluginDir::normalize_svg_icon)
    {
        n.attributes
            .insert("plugin_icon".to_string(), serde_json::Value::String(icon));
    }
    let mut tags = vec![Value::String(assembly_label(entry).to_string())];
    if entry.required {
        tags.push(Value::String("必需".to_string()));
    }
    n.attributes
        .insert("meta_tags".to_string(), Value::Array(tags));
    let description = config
        .as_ref()
        .and_then(|c| c.node.description.clone())
        .or_else(|| entry.description.clone());
    n.description = match &entry.mount_error {
        Some(reason) => Some(match description.filter(|d| !d.trim().is_empty()) {
            // 失败原因补充用途说明，不能把插件自己的用户语义顶掉。
            Some(description) => format!("{description}；装配失败：{reason}"),
            None => format!("装配失败：{reason}"),
        }),
        None => description,
    };
    // 条目**显式无状态**：启用 / 停用是装配位、不是运行态，装配失败原因随描述呈现，
    // 没有「运行中 / 就绪」这种会变化的量可画。留着缺省的 `active` 会在每一项上画
    // 一个绿点——那是凭空造出来的信息（规范 §4.2）。装配态仍由 read 的投影键与
    // 动作条件表达（见 `management_actions`），不依赖状态点。
    n.status = VDFS_STATUS_NONE.to_string();
    n.schema = serde_json::to_value(&definition).ok();
    n
}

/// 无配置文档的插件的条目定义：一张只读概览。
///
/// `binding = info` 表示**没有可保存的东西**（它不是资源）——条目上的动作是装配动作，
/// 与保存无关。`static` 字段的值来自 `read` 注入的投影键。
///
/// 装配失败时追加一个「装配失败原因」字段（排在最前——它是此刻最该被看见的信息）：
/// 此前原因只出现在列表卡片描述与日志里，用户点开条目看到的是一张与成功插件
/// 无异的概览（实测踩过：hook 装配失败，详情页没有任何提示）。
fn overview_definition(entry: &PluginEntry) -> DetailDefinition {
    let static_field = |key: &str, label: &str| DetailField {
        key: key.to_string(),
        label: label.to_string(),
        widget: "static".to_string(),
        ..Default::default()
    };
    let mut fields = vec![
        static_field(PLUGIN_KEY_NAME, "插件名"),
        static_field(PLUGIN_KEY_PROVIDER, "插件工厂"),
        static_field(PLUGIN_KEY_VERSION, "版本"),
    ];
    if entry.mount_error.is_some() {
        fields.insert(0, static_field(PLUGIN_KEY_MOUNT_ERROR, "装配失败原因"));
    }
    DetailDefinition {
        binding: "info".to_string(),
        title_fallback: Some(entry.name.clone()),
        sections: vec![DetailSection {
            title: None,
            collapsed: false,
            visible_when: None,
            fields,
        }],
        ..Default::default()
    }
}

/// 条目上的**装配动作**：启用 / 停用 / 卸载。
///
/// 显隐判据全部取自 `read` 注入的投影键（见模块文档「动作按装配态显隐」）。
///
/// 卸载声明为真实的 `vdfs.delete` 动作键：它既换掉了兜底文案（「删除」→「卸载」），
/// 也**顶掉了**兜底那一个——必需插件于是连按钮都不出现，而不是点了才报错。
/// 前端只按后端下发的动作键转发，不认识「卸载」是一条删除。
fn management_actions() -> Vec<DetailAction> {
    vec![
        // 启用：只在停用时可见
        DetailAction {
            id: plugin_registry::enable::ACTION_KEY.to_string(),
            label: "启用".to_string(),
            style: "primary".to_string(),
            when: Some(cond_equals(PLUGIN_KEY_ENABLED, Value::Bool(false))),
            busy_label: Some("启用中…".to_string()),
            ..Default::default()
        },
        // 停用：已启用**且**允许停用时可见（界面底座插件拒绝停用，见 `undisablable_plugins()`）
        DetailAction {
            id: plugin_registry::disable::ACTION_KEY.to_string(),
            label: "停用".to_string(),
            style: "secondary".to_string(),
            when: Some(cond_all(vec![
                cond_equals(PLUGIN_KEY_ENABLED, Value::Bool(true)),
                cond_equals(PLUGIN_KEY_CAN_DISABLE, Value::Bool(true)),
            ])),
            busy_label: Some("停用中…".to_string()),
            ..Default::default()
        },
        // 卸载：非必需时可见（必需插件「可以停用，但不可删除」）
        DetailAction {
            id: vdfs_delete::Request::ACTION_KEY.to_string(),
            label: "卸载".to_string(),
            style: "danger".to_string(),
            when: Some(cond_equals(PLUGIN_KEY_REQUIRED, Value::Bool(false))),
            busy_label: Some("卸载中…".to_string()),
            ..Default::default()
        },
    ]
}

/// 无状态：注册表在容器那里，本插件只持容器句柄（转发动词用）。
pub struct PluginManagerPlugin {
    /// 所在容器。
    ///
    /// 装配期经 `ctx.parent()` 取一次——子插件回到容器是既有通道（`local`
    /// 取父引用同款）；注册表动词经容器的 route + vdfs 动作分发转发。取不到时
    /// （未装配 / 单测）为 `None`，注册表类操作如实报错，条目合成与分区仍照常可用。
    parent: Option<Arc<dyn Plugin>>,
}

impl PluginManagerPlugin {
    /// 直接给定所在容器（测试用：不必真的装配一个容器）
    fn with_parent(parent: Option<Arc<dyn Plugin>>) -> Self {
        Self { parent }
    }

    /// 静态工厂：从 PluginInvokeRequest 构造 Plugin 实例
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        let parent = ctx.parent().and_then(|w| w.upgrade());
        Arc::new(Self::with_parent(parent)) as Arc<dyn Plugin>
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new(PLUGIN_ID_MANAGER, "插件管理")
            .with_description("本智能体的插件：启用 / 停用 / 添加 / 卸载，以及各插件的配置。")
            .with_version("0.1.0")
            .with_order(6)
            .with_icon(r#"<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1 0 2.83 2 2 0 0 1-2.83 0l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83 0 2 2 0 0 1 0-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 0-2.83 2 2 0 0 1 2.83 0l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 0 2 2 0 0 1 0 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/>"#)
    }

    // ==================== 转发：本插件是视图，动词在容器 ====================

    /// 把一次请求转发给**所在容器的根**。
    ///
    /// 转发前把当前父地址**清空**：插件根就是地址空间的根，容器据此为每个子目录续出
    /// `<根>/<插件>`（见 `symbio_platform::sdk::vdfs::descend_addr` 的「顶层为空，落到静态声明
    /// 的根」）。带着本插件的挂载点转过去，容器的子上下文会算成
    /// `<根>/plugin_manager/<插件>`——那是错的。
    ///
    /// 转发即「route + Action」装配：fork 当前 ctx、清父地址、把载荷按动作落桶，
    /// 再打容器 `route(path)`。
    async fn forward(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        path: &str,
        payload: impl IntoPayload,
    ) -> PluginInvokeResponse<PluginPayload> {
        let parent = self
            .parent
            .as_ref()
            .ok_or_else(|| VdfsError::internal("插件管理插件不在容器中：无法访问插件注册表"))?;
        let sub = ctx.fork();
        sub.set(VDFS_PARENT_ADDR, String::new());
        sub.set_payload(payload)?;
        parent.clone().route(path.to_string(), sub).await
    }

    /// 容器的注册表条目（经 `plugin.list` 动作）——本插件**不自己扫目录**。
    async fn entries(&self, ctx: &Arc<dyn PluginInvokeRequest>) -> VdfsResult<Vec<PluginEntry>> {
        let parent = self
            .parent
            .as_ref()
            .ok_or_else(|| VdfsError::internal("插件管理插件不在容器中：无法访问插件注册表"))?;
        let resp = action_call(parent, "", plugin_registry::list::ACTION_KEY, ctx)
            .await
            .map_err(plugin_error_as_vdfs)?;
        let r = payload_as::<symbio_plugin_api::action::Outcome>(resp)?;
        if !r.ok {
            return Err(VdfsError::internal(r.message));
        }
        let list = r
            .data
            .and_then(|d| d.get(plugin_registry::PLUGINS_FIELD).cloned())
            .ok_or_else(|| {
                VdfsError::internal(format!(
                    "容器未在 {} 回包里给出 {} 字段",
                    plugin_registry::list::ACTION_KEY,
                    plugin_registry::PLUGINS_FIELD
                ))
            })?;
        serde_json::from_value(list)
            .map_err(|e| VdfsError::internal(format!("插件注册表条目解析失败：{e}")))
    }

    /// 单个条目（不存在 → `NotFound`）
    async fn entry_of(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        name: &str,
    ) -> VdfsResult<PluginEntry> {
        self.entries(ctx)
            .await?
            .into_iter()
            .find(|e| e.name == name)
            .ok_or_else(|| VdfsError::not_found(format!("未找到插件：{name}")))
    }

    /// 各插件自己交出来的配置声明（`CONFIGURABLE_VISITOR` 通道，容器广播时收集）。
    ///
    /// 条目自带**真实地址**与呈现定义，本插件只按插件名对上号——「这份配置长什么样」
    /// 只有拥有者说得出来（见 `symbio_plugin_api::capability::configurable`）。
    /// ctx 上已挂收集器就直接读；没挂就向容器补一次广播再读（见
    /// [`Self::config_scan_ctx`]）。容器不可达时静默为空：没有声明条目照样列得出，
    /// 只是少一份表单定义。
    async fn config_entries(&self, ctx: &Arc<dyn PluginInvokeRequest>) -> Vec<VdfsItem> {
        let ctx = match ctx.get(CONFIGURABLE_VISITOR) {
            Some(_) => Arc::clone(ctx),
            None => match self.config_scan_ctx(ctx).await {
                Some(scanned) => scanned,
                None => return Vec::new(),
            },
        };
        let Some(visitor) = ctx.get(CONFIGURABLE_VISITOR) else {
            return Vec::new();
        };
        symbio_plugin_api::capability_configurables(&*visitor).await
    }

    /// 向容器补一次配置广播，并挂上收集器：返回挂好表的上下文（供读表）。
    ///
    /// 条目详情（`vdfs.read`）与清单（`vdfs.read`）走的是注册表动词，不是资源树
    /// 根 list——容器的配置广播只挂在容器根的 `vdfs.read` / `vdfs.read` 动作上
    /// （`children_of`），这两条路径拿不到 `CONFIGURABLE_VISITOR`。缺它就由本插件
    /// 补一条：fork 上下文、挂上收集器、清父地址，带根上的 `vdfs.read` 动作标记
    /// 转发容器根——根动作表的 stat 分支走 `children_of`，逐子插件广播
    /// `traverse`，声明写回本插件挂的那张表。不硬编码任何插件——「谁有配置」
    /// 由广播回答。
    ///
    /// **动作标记必须带上**：容器根的纯路由（`route` 空路径、无动作标记）只会得到
    /// NotFound，广播挂在根动作上。父地址清掉——广播与地址无关。回包不需要：
    /// 广播是副作用，本插件只读表。
    async fn config_scan_ctx(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> Option<Arc<dyn PluginInvokeRequest>> {
        let parent = self.parent.as_ref()?;
        let visitor: Arc<dyn Registry> = symbio_plugin_api::collectors::new_registry();
        let sub = ctx.fork();
        sub.set(CONFIGURABLE_VISITOR, visitor.clone());
        sub.set(VDFS_PARENT_ADDR, String::new());
        sub.set_payload(vdfs_read::Request {
            parts: Some(vec![vdfs_read::Face::Node]),
            ..Default::default()
        })
        .ok()?;
        // 广播失败不挡条目渲染（声明通道是增益）：但失败要留痕，不能静默。
        if let Err(e) = parent.clone().route(String::new(), Arc::clone(&sub)).await {
            symbio_plugin_api::plugin_warn!(
                PLUGIN_ID_MANAGER,
                "配置声明广播失败：{e}（条目将回落到只读概览）"
            );
        }
        Some(sub)
    }

    /// 某插件的配置声明（按条目名对号）
    async fn config_of(&self, ctx: &Arc<dyn PluginInvokeRequest>, name: &str) -> Option<VdfsItem> {
        self.config_entries(ctx)
            .await
            .into_iter()
            .find(|c| c.node.name == name)
    }

    // ==================== 节点合成 ====================

    /// 本插件的根：标题 + 「添加插件」入口。
    ///
    /// `new_type` 指向市场页面（`ext` / `node_ext` 均为 `market`），候选随 `schema`
    /// 下发。草稿据此渲染市场面板；用户选中一个插件后写回本目录，由根上的 `Write`
    /// 转发到容器安装。不转发容器的通用安装表单——那是「选一个插件工厂」的空下拉，
    /// 既不是市场，也不会给出候选。
    async fn root_node(&self, ctx: &Arc<dyn PluginInvokeRequest>) -> VdfsNode {
        let mut n = VdfsNode::dir("", "插件管理", VdfsAccess::LIST);
        n.description = Some("本智能体已安装的插件；点右上角「新建」从插件市场添加".to_string());
        let candidates = match self.entries(ctx).await {
            Ok(entries) => market_candidates(&entries, creator_has),
            Err(_) => Vec::new(),
        };
        n.new_type = Some(Box::new(AdrNewType {
            ext: MARKET_EXT.to_string(),
            node_ext: Some(MARKET_EXT.to_string()),
            title: "添加插件".to_string(),
            description: Some("从插件市场选择要安装的可选插件".to_string()),
            // `provider_field` 随 schema 下发：安装载荷的键名只有容器一处定义
            // （`plugin_registry::PROVIDER_FIELD`），前端据此构造载荷，杜绝两侧各写一遍漂移。
            schema: Some(serde_json::json!({
                "candidates": candidates,
                "provider_field": plugin_registry::PROVIDER_FIELD,
            })),
            ..Default::default()
        }));
        n
    }

    /// 清单 = 各插件的条目 + 配置型插件的专属入口。
    ///
    /// 市场不作为节点出现在清单里——它是「添加插件」打开的一张页面，不是又一个
    /// 插件条目。配置型插件 `ui_prefs` 也不作为普通条目出现：它没有资源域，
    /// 界面上只以 [`UI_SECTIONS`] 的那一项（「界面」）出现，点进去就是它的配置——
    /// 「一项 = 一个插件」，不重复。
    async fn list_items(&self, ctx: &Arc<dyn PluginInvokeRequest>) -> VdfsResult<Vec<VdfsItem>> {
        let entries = self.entries(ctx).await?;
        let configs = self.config_entries(ctx).await;
        let mut out: Vec<VdfsItem> = Vec::with_capacity(entries.len() + UI_SECTIONS.len());
        let mut title_counts: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        let prefs = prefs_owner();
        for entry in &entries {
            // 界面偏好由下面的专属入口承载，不再列一条「界面偏好」造成重复。
            if Some(entry.name.as_str()) == prefs {
                continue;
            }
            let config = configs.iter().find(|c| c.node.name == entry.name).cloned();
            // 必装底座若没有可配置项，列出来既删不掉（required）也没什么可改（无 config），
            // 只是噪音：用户点进去只有「插件名 / 工厂 / 版本」三行静态字。隐藏它们——
            // 装配与删除能力不受影响（这仍是注册表里的真实条目，只是不在列表里出现）。
            if entry.required && config.is_none() {
                continue;
            }
            let node = entry_node(entry, config);
            *title_counts.entry(node.title.clone()).or_default() += 1;
            out.push(VdfsItem::new(node));
        }
        // 只按最终可见清单判重：隐藏项不应让唯一可见项多出无意义的实例标签。
        for item in &mut out {
            if title_counts
                .get(&item.node.title)
                .copied()
                .unwrap_or_default()
                > 1
            {
                let tag = format!("实例：{}", item.node.name);
                let tags = item
                    .node
                    .attributes
                    .get_mut("meta_tags")
                    .and_then(Value::as_array_mut);
                if let Some(tags) = tags {
                    tags.push(Value::String(tag));
                }
            }
        }
        if let Some(owner) = prefs {
            out.extend(
                UI_SECTIONS
                    .iter()
                    .map(|s| VdfsItem::new(section_node(s, owner))),
            );
        }
        Ok(out)
    }

    // ==================== 条目的读写与装配动作 ====================

    /// 读条目正文：转发到 `<插件名>/PLUGIN.yml`，并在结果上叠**投影键**。
    ///
    /// 没有配置文档的插件（容器侧报 `NotFound` / 未实现 VDFS）得到一份只含投影键的
    /// 模型——条目详情因此照常渲染出概览与装配动作，而不是一片错误。
    ///
    /// 只回**正文**：节点自述由 [`Self::entry_node`] 一处给出（它还要叠装配动作与
    /// 标题回落链），调用方把两者装进同一个读回包。
    async fn read_entry(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        entry: &PluginEntry,
    ) -> VdfsResult<VdfsContent> {
        let rel = format!("{}/{PLUGIN_FILE}", entry.name);
        let mut model = match self
            .forward(
                ctx,
                &rel,
                vdfs_read::Request {
                    parts: Some(vec![vdfs_read::Face::Body]),
                    ..Default::default()
                },
            )
            .await
        {
            Ok(resp) => {
                let content = payload_as::<vdfs_read::Response>(resp)?
                    .body
                    .map(|b| b.content)
                    .unwrap_or_default();
                serde_json::from_str::<Value>(content.as_text().unwrap_or_default())
                    .unwrap_or_else(|_| Value::Object(serde_json::Map::new()))
            }
            Err(PluginError::NotFound(_)) | Err(PluginError::NotImplemented) => {
                Value::Object(serde_json::Map::new())
            }
            Err(e) => return Err(plugin_error_as_vdfs(e)),
        };
        let obj = model
            .as_object_mut()
            .ok_or_else(|| VdfsError::internal("插件配置的顶层必须是映射"))?;
        obj.insert(
            PLUGIN_KEY_NAME.to_string(),
            Value::String(entry.name.clone()),
        );
        obj.insert(
            PLUGIN_KEY_PROVIDER.to_string(),
            Value::String(entry.provider.clone()),
        );
        obj.insert(PLUGIN_KEY_ENABLED.to_string(), Value::Bool(entry.enabled));
        obj.insert(PLUGIN_KEY_REQUIRED.to_string(), Value::Bool(entry.required));
        obj.insert(
            PLUGIN_KEY_CAN_DISABLE.to_string(),
            Value::Bool(!undisablable_plugins().contains(&entry.name.as_str())),
        );
        obj.insert(
            PLUGIN_KEY_VERSION.to_string(),
            Value::String(entry.version.clone().unwrap_or_default()),
        );
        obj.insert(
            PLUGIN_KEY_MOUNT_ERROR.to_string(),
            Value::String(entry.mount_error.clone().unwrap_or_default()),
        );

        let text = serde_json::to_string_pretty(&model)
            .map_err(|e| VdfsError::internal(format!("插件配置序列化失败：{e}")))?;
        Ok(VdfsContent::text(text).with_mime("application/json"))
    }

    /// 写条目：转发到 `<插件名>/PLUGIN.yml`（**具名写**，`create` 无意义）。
    ///
    /// 校验归拥有者的定义（`PluginConfigFile::apply`），本插件不碰内容——它只把地址接过去。
    async fn write_entry(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        name: &str,
        content: VdfsContent,
    ) -> PluginInvokeResponse<PluginPayload> {
        let rel = format!("{name}/{PLUGIN_FILE}");
        self.forward(ctx, &rel, vdfs_write::Request { content })
            .await
    }

    /// 装配动作：启停（转发容器的注册表动词，插件名随载荷给）。
    ///
    /// 名字走**载荷**而不是路径：容器根上的注册表动词作用在「注册表里的某一项」上，
    /// 而那一项在资源树里可能根本没有位置（停用的插件不在资源树里，见
    /// `composite/vdfs.rs` 的「两个视图」）。
    async fn act(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        name: &str,
        action: &str,
        payload: Option<Value>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let mut fields = payload
            .and_then(|v| match v {
                Value::Object(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default();
        fields.insert(
            plugin_registry::NAME_FIELD.to_string(),
            Value::String(name.to_string()),
        );
        let parent = self
            .parent
            .as_ref()
            .ok_or_else(|| VdfsError::internal("插件管理插件不在容器中：无法访问插件注册表"))?;
        let sub = ctx.fork();
        sub.set(VDFS_PARENT_ADDR, String::new());
        sub.set_payload(action)?;
        let body: Arc<dyn Any + Send + Sync> = Arc::new(Value::Object(fields));
        // **动作桶也要覆盖**：入站动作的请求体按 `from_parts` 落在动作标识桶里
        // （空对象也是一个值），而读方 `payload::<T>()` 优先读动作桶——只写通用体桶
        // 的话容器读到的仍是入站那份空载荷（实测回归：点「停用」报「载荷里给出插件名」）。
        sub.set_raw(action, Arc::clone(&body));
        sub.set_raw(PLUGIN_PAYLOAD_KEY, body);
        let resp = parent.clone().route(String::new(), sub).await?;
        self.announce(name);
        Ok(resp)
    }

    /// 卸载：转发到容器的 `vdfs.delete(<插件名>)`——「删掉这个目录」与「卸载这个插件」
    /// 是同一件事（必需插件由容器拒绝）。回执由容器给出（统一的删除回执），
    /// 本层不另造形状——转发的回包**原样透传**，不在中间丢一次再补空。
    async fn uninstall(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        name: &str,
        recursive: bool,
    ) -> PluginInvokeResponse<PluginPayload> {
        let resp = self
            .forward(ctx, name, vdfs_delete::Request { recursive })
            .await?;
        self.announce(name);
        Ok(resp)
    }

    /// 安装：转发到**容器根上的写**（根上的写就是安装，见
    /// `CompositeVdfs::install_plugin`）。
    ///
    /// 新插件的名字由容器生成并经 [`vdfs_write::Response::name`] 交回——与「新建一项
    /// 资源」同形，调用方本来就知道它请求的是哪个目录，地址不必由 provider 代拼。
    async fn install(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        content: VdfsContent,
    ) -> PluginInvokeResponse<PluginPayload> {
        let w = payload_as::<vdfs_write::Response>(
            self.forward(ctx, "", vdfs_write::Request { content })
                .await?,
        )?;
        if let Some(name) = w.name.clone() {
            self.announce(&name);
        }
        respond(&w)
    }

    /// 广播一次变更：本目录下 `<name>` 这一条（新增 / 移除 / 状态变了）不再是旧样子。
    ///
    /// 这是**既有机制**（`vdfs_notify_change` → 前端 `useAdr` 的防抖重拉 + 重读当前项），
    /// 不是为启停新开的一条通道：装配态变了本来就该让订阅方知道。
    fn announce(&self, name: &str) {
        // 变更帧路径必须是完整展示地址（消费端按作用域前缀匹配，DE-064）：
        // 裸条目名谁也匹配不上，订阅方永远收不到「装配态变了」。
        let root = symbio_plugin_api::declared_addr_root().unwrap_or(symbio_plugin_api::VAP_SCHEME);
        vdfs_notify_change(&symbio_plugin_api::join_addr(
            root,
            &format!("{PLUGIN_ID_MANAGER}/{name}"),
        ));
    }
}

#[async_trait::async_trait]
impl Plugin for PluginManagerPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    /// 本插件已无自有路由：清单与呈现由 `<根>/plugin_manager` 承担
    /// （更早已随 VDFS 下线），vdfs 动作则按 `vdfs.*` 标记转入 `handle_actions`。
    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // 本插件地址面自己实现的动作：vdfs 资源调用 + 插件注册表动词
        // （`plugin.list/enable/disable`，由 detail 的动作按钮与容器转发发起）。
        // 两者都在 `handle_actions` 里按标识分派；注册表动词不以 `vdfs.` 起头，
        // 只按前缀放行会把它们挡在门口。
        if ctx.payload_key().is_some() {
            return self.handle_actions(&path, &ctx).await;
        }
        Err(PluginError::NotFound(format!("未知路径: {path}")))
    }
}

symbio_plugin_api::submit_object_creator!(
    PLUGIN_ID_MANAGER,
    PluginManagerPlugin::build,
    dyn Plugin
);

impl PluginManagerPlugin {
    /// 动作分发：按动作标识（`ctx.payload_key()`）分派，`path` 是地址参数。
    ///
    /// `path` 是子树内相对地址（"" = 挂载根，末段 = 插件名或分区 id）；动作标识住
    /// ctx 的标记桶，可选负载住以标识命名的载荷桶。装配动词一律要求管理界面身份。
    async fn handle_actions(
        &self,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let key = ctx.payload_key();

        // 自身根：可读（自述 + 子项）/ 可写（= 安装一个插件），其余拒绝
        if path.trim_matches('/').is_empty() {
            return match key.as_deref() {
                Some(vdfs_read::Request::ACTION_KEY) => {
                    let req = ctx.payload::<vdfs_read::Request>().unwrap_or_default();
                    let node = self.root_node(ctx).await;
                    let caps = node.access;
                    let mut out = vdfs_read::Response::at(path, node);
                    if req.wants(vdfs_read::Face::Children, caps) {
                        out.children = Some(vdfs_read::Children::of(self.list_items(ctx).await?));
                    }
                    respond(&out)
                }
                Some(vdfs_write::Request::ACTION_KEY) => {
                    ensure_manager(ctx)?;
                    let req = ctx.payload::<vdfs_write::Request>()?;
                    self.install(ctx, req.content).await
                }
                // 未实现的动作标识 = 「这里没有这个动词」，按惯例回 NotImplemented
                // （与 skill 的根兜底同款）。跨插件的可选动作（如 chat 的
                // `participants.list` 发现）据此静默跳过——此前这里回验证失败，
                // chat 把「没实现」当故障刷 WARN。
                _ => Err(VdfsError::NotImplemented.into()),
            };
        }

        let name = leaf(path)?;

        // 配置型插件的专属入口：归属 ui_prefs，正文转发到它的配置文档。
        if let (Some(s), Some(owner)) = (section_of(name), prefs_owner()) {
            return match key.as_deref() {
                Some(vdfs_read::Request::ACTION_KEY) => {
                    let req = ctx.payload::<vdfs_read::Request>().unwrap_or_default();
                    let node = section_node(s, owner);
                    let caps = node.access;
                    let mut out = vdfs_read::Response::at(path, node);
                    if req.wants(vdfs_read::Face::Body, caps) {
                        // 只把 `body` 面转下去：归属方给的面名与这里的一致，回包仍是
                        // 同一个 `vdfs_read::Response`，取它的 `body` 槽即可。
                        let target = format!("{owner}/{}", s.body);
                        let resp = self
                            .forward(
                                ctx,
                                &target,
                                vdfs_read::Request {
                                    parts: Some(vec![vdfs_read::Face::Body]),
                                    ..Default::default()
                                },
                            )
                            .await?;
                        out.body = payload_as::<vdfs_read::Response>(resp)?.body;
                    }
                    respond(&out)
                }
                Some(vdfs_write::Request::ACTION_KEY) => {
                    ensure_manager(ctx)?;
                    let req = ctx.payload::<vdfs_write::Request>()?;
                    let path = format!("{owner}/{}", s.body);
                    self.forward(
                        ctx,
                        &path,
                        vdfs_write::Request {
                            content: req.content,
                        },
                    )
                    .await
                }
                _ => Err(VdfsError::not_found(format!("未知路径：{path}")).into()),
            };
        }

        match key.as_deref() {
            Some(vdfs_read::Request::ACTION_KEY) => {
                let req = ctx.payload::<vdfs_read::Request>().unwrap_or_default();
                let entry = self.entry_of(ctx, name).await?;
                let config = self.config_of(ctx, name).await;
                let node = entry_node(&entry, config);
                let caps = node.access;
                let mut out = vdfs_read::Response::at(path, node);
                if req.wants(vdfs_read::Face::Body, caps) {
                    out.body = Some(vdfs_read::Body::of(self.read_entry(ctx, &entry).await?));
                }
                respond(&out)
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                ensure_manager(ctx)?;
                let req = ctx.payload::<vdfs_write::Request>()?;
                self.write_entry(ctx, name, req.content).await
            }
            Some(plugin_registry::enable::ACTION_KEY) => {
                ensure_manager(ctx)?;
                self.act(ctx, name, plugin_registry::enable::ACTION_KEY, None)
                    .await
            }
            Some(plugin_registry::disable::ACTION_KEY) => {
                ensure_manager(ctx)?;
                self.act(ctx, name, plugin_registry::disable::ACTION_KEY, None)
                    .await
            }
            Some(vdfs_delete::Request::ACTION_KEY) => {
                ensure_manager(ctx)?;
                let req = ctx.payload::<vdfs_delete::Request>()?;
                self.uninstall(ctx, name, req.recursive).await
            }
            // 其余（未知动作）按未找到拒绝
            other => Err(PluginError::NotFound(format!(
                "VDFS: 未知动作 {other:?}（地址 {path}）"
            ))),
        }
    }
}

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
