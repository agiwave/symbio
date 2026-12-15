//! `crates/symbio-plugin-plugin_manager/src/plugin.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。
//!
//! 本插件是注册表的**视图**：它的每一个动词都转发给所在容器。因此测试的两端是
//! 「本插件合成/转发了什么」与「容器收到了什么」——用 [`FakeRegistry`] 当容器的
//! 替身（一个实现 `Plugin::route` + vdfs 动作标记的容器根），把后者记下来断言。
//! 这样这些测试不依赖真的装配一个容器，也不依赖磁盘。

use super::*;
use crate::PLUGIN_ID_MANAGER;

use std::collections::HashMap;
use std::sync::Mutex;
use symbio_plugin_api::DetailDefinition;
use symbio_plugin_api::PluginSimpleRequest;

/// 无形响应动作（delete）的回包装配：空载荷。
fn respond_empty() -> PluginInvokeResponse<PluginPayload> {
    Ok(PluginPayload::Empty)
}

// ==================== 容器替身 ====================

/// 启停转发回执：`(动作, 通用体桶, 动作桶)`——动作桶是读方 `payload::<T>()`
/// 的**首选**来源，两桶必须都带插件名（缺一个就是「停用报缺插件名」的回归）。
type ActRecord = (String, Option<Value>, Option<Value>);

/// 容器的替身：一个实现「route + Action」契约的容器根。只答本插件会问的那几个
/// 动作，并把收到的请求记下来。
///
/// 它模拟的正是 `CompositeVdfs` 根上的契约（见 `composite/vdfs.rs`）：
/// `plugin.list` 给注册表、`plugin.enable` / `plugin.disable` 作用在载荷里的
/// 插件名上、根上的 `vdfs.write` 是安装、`vdfs.delete(<插件名>)` 是卸载。
struct FakeRegistry {
    entries: Vec<PluginEntry>,
    acts: Mutex<Vec<ActRecord>>,
    /// 收到的卸载路径
    deletes: Mutex<Vec<String>>,
    /// 收到的安装写：`(path, 文本)`
    writes: Mutex<Vec<(String, String)>>,
    /// 每次安装写的 `create` 位（容器要求为 true）
    writes_create: Mutex<Vec<bool>>,
    /// `vdfs.read(<路径>)` 的正文（按路径给；缺省 = `NotFound`）
    configs: HashMap<String, String>,
    /// 安装时回包的名字（= 容器生成的插件名）
    install_name: String,
    /// 替身容器「广播」的配置声明（插件名）：收到根上的 `vdfs.read` 且 ctx 挂了
    /// 收集器时，把这些声明写进那张表——与真实容器 `children_of` 的广播同形。
    declared: Vec<String>,
}

impl FakeRegistry {
    fn new(entries: Vec<PluginEntry>) -> Self {
        Self {
            entries,
            acts: Mutex::new(Vec::new()),
            deletes: Mutex::new(Vec::new()),
            writes: Mutex::new(Vec::new()),
            writes_create: Mutex::new(Vec::new()),
            configs: HashMap::new(),
            install_name: "telegram".to_string(),
            declared: Vec::new(),
        }
    }

    fn with_config(mut self, path: &str, text: &str) -> Self {
        self.configs.insert(path.to_string(), text.to_string());
        self
    }

    /// 替身容器声明「这些插件有配置文档」，并在收到广播时写回收集表
    fn with_declarations(mut self, names: &[&str]) -> Self {
        self.declared = names.iter().map(|n| n.to_string()).collect();
        self
    }
}

#[async_trait::async_trait]
impl Plugin for FakeRegistry {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("composite", "容器替身")
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        match ctx.payload_key().as_deref() {
            Some(plugin_registry::list::ACTION_KEY) => {
                respond(&symbio_plugin_api::action::Outcome {
                    ok: true,
                    message: format!("共 {} 个插件", self.entries.len()),
                    data: Some(serde_json::json!({ plugin_registry::PLUGINS_FIELD: self.entries })),
                })
            }
            Some(
                action @ (plugin_registry::enable::ACTION_KEY
                | plugin_registry::disable::ACTION_KEY),
            ) => {
                let bucket = |key: &str| {
                    ctx.get_raw(key)
                        .and_then(|value| value.downcast::<Value>().ok())
                        .map(|value| (*value).clone())
                };
                self.acts.lock().unwrap().push((
                    action.to_string(),
                    bucket(PLUGIN_PAYLOAD_KEY),
                    bucket(action),
                ));
                respond(&symbio_plugin_api::action::Outcome {
                    ok: true,
                    message: "ok".to_string(),
                    data: None,
                })
            }
            Some(vdfs_read::ACTION_KEY) => {
                let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
                // 根（空地址）：替身容器的「广播」——ctx 挂了收集器就把声明写回那张表，
                // 与真实容器根读分支的 `children_of` 广播同形（插件名对号）。
                //
                // 容器根只提供注册表条目与安装动词；「添加插件」的页面（new_type）
                // 由 plugin_manager 自己声明，不再转发容器的通用安装表单。
                if path.is_empty() {
                    if let Some(visitor) = ctx.get(CONFIGURABLE_VISITOR) {
                        for name in &self.declared {
                            use symbio_plugin_api::testkit::capability_entry_of;
                            use symbio_plugin_api::{CapabilityRow, PluginConfigFile, PluginDir};
                            visitor
                                .put(CapabilityRow::configurable(capability_entry_of(
                                    &PluginConfigFile::new(
                                        PluginDir::at(std::env::temp_dir(), name),
                                        format!("{name} 的配置"),
                                        DetailDefinition::form("配置", Vec::new()),
                                    ),
                                )))
                                .await;
                        }
                    }
                    let node = VdfsNode::dir("", "系统", VdfsAccess::LIST);
                    let caps = node.access;
                    let mut out = vdfs_read::Response::at(String::new(), node);
                    if req.wants(vdfs_read::Face::Children, caps) {
                        out.children = Some(vdfs_read::Children::of(Vec::new()));
                    }
                    return respond(&out);
                }
                let node = VdfsNode::file(path.clone(), path.clone(), VdfsAccess::READ);
                let caps = node.access;
                let mut out = vdfs_read::Response::at(path.clone(), node);
                if req.wants(vdfs_read::Face::Body, caps) {
                    let Some(text) = self.configs.get(&path).cloned() else {
                        return Err(VdfsError::not_found(format!("没有这份配置：{path}")).into());
                    };
                    out.body = Some(vdfs_read::Body::of(
                        VdfsContent::text(text).with_mime("application/json"),
                    ));
                }
                respond(&out)
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                let req = ctx.payload::<vdfs_write::Request>()?;
                self.writes.lock().unwrap().push((
                    path.clone(),
                    req.content.as_text().unwrap_or_default().to_string(),
                ));
                self.writes_create.lock().unwrap().push(req.content.create);
                respond(&vdfs_write::Response {
                    adr: None,
                    name: Some(self.install_name.clone()),
                    created: true,
                })
            }
            Some(vdfs_delete::ACTION_KEY) => {
                self.deletes.lock().unwrap().push(path);
                respond_empty()
            }
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}

// ==================== 夹具 ====================

/// 一条注册表条目（未构造的插件：标题 / 描述 / 版本可为空）
fn entry(name: &str, provider: &str, required: bool, enabled: bool) -> PluginEntry {
    PluginEntry {
        name: name.to_string(),
        provider: provider.to_string(),
        title: format!("{name} 的名字"),
        description: None,
        version: Some("1.0.0".to_string()),
        icon: None,
        order: 10,
        required,
        enabled,
        mounted: enabled,
        mount_error: None,
    }
}

/// 一条**装配失败**的条目：启用着、没挂上、容器给了原因
fn failed_entry(name: &str, reason: &str) -> PluginEntry {
    PluginEntry {
        mount_error: Some(reason.to_string()),
        mounted: false,
        ..entry(name, "gone_factory", false, true)
    }
}

fn plugin_with(registry: Arc<FakeRegistry>) -> Arc<PluginManagerPlugin> {
    Arc::new(PluginManagerPlugin::with_parent(Some(registry)))
}

/// 无容器可回的插件（未装配 / 单测）
fn plugin_without_registry() -> Arc<PluginManagerPlugin> {
    Arc::new(PluginManagerPlugin::with_parent(None))
}

fn vctx() -> Arc<dyn PluginInvokeRequest> {
    Arc::new(PluginSimpleRequest::new(None, None))
}

fn caller_ctx(caller: Option<VdfsCaller>) -> Arc<dyn PluginInvokeRequest> {
    let ctx = Arc::new(PluginSimpleRequest::new(None, None));
    if let Some(caller) = caller {
        ctx.set(VDFS_CALLER, caller);
    }
    ctx
}

/// 以「route + Action」装配对插件发起一次 vdfs 动作调用，返回原始回包。
async fn vdfs(
    p: &Arc<PluginManagerPlugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    path: &str,
    payload: impl IntoPayload,
) -> Result<PluginPayload, PluginError> {
    let sub = ctx.fork();
    sub.set_payload(payload)?;
    p.clone().route(path.to_string(), sub).await
}

async fn list(p: &Arc<PluginManagerPlugin>, ctx: &Arc<dyn PluginInvokeRequest>) -> Vec<VdfsItem> {
    let resp = vdfs(p, ctx, "", vdfs_read::Request::children_only())
        .await
        .unwrap();
    symbio_plugin_api::vdfs_list_items(resp).unwrap()
}

async fn stat(
    p: &Arc<PluginManagerPlugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    path: &str,
) -> VdfsNode {
    // 只要自述：`parts` 收窄到 `node` 面——不该为了拿一个自述去碰注册表。
    let resp = vdfs(p, ctx, path, vdfs_read::Request::node_only())
        .await
        .unwrap();
    symbio_plugin_api::vdfs_node_of(resp).unwrap()
}

/// 条目节点带的定义（`entry_node` 恒写入 `schema`）
fn definition_of(node: &VdfsNode) -> DetailDefinition {
    serde_json::from_value(node.schema.clone().expect("条目应带定义")).expect("定义应可解析")
}

fn meta_tags_of(node: &VdfsNode) -> Vec<&str> {
    node.attributes
        .get("meta_tags")
        .and_then(Value::as_array)
        .expect("条目节点应带 meta_tags")
        .iter()
        .map(|tag| tag.as_str().expect("meta_tags 应为字符串数组"))
        .collect()
}

fn action_of<'a>(d: &'a DetailDefinition, id: &str) -> &'a DetailAction {
    d.actions
        .iter()
        .find(|a| a.id == id)
        .unwrap_or_else(|| panic!("条目定义里应有动作 {id}"))
}

/// 读条目，取回注入过投影键的模型
async fn read_model(
    p: &Arc<PluginManagerPlugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    name: &str,
) -> Value {
    let resp = vdfs(p, ctx, name, vdfs_read::ACTION_KEY).await.unwrap();
    let content = symbio_plugin_api::vdfs_body_of(resp).unwrap();
    serde_json::from_str(content.as_text().unwrap_or_default()).expect("条目正文应是 JSON")
}

// ==================== 自述 ====================

/// 插件身份：挂载名 = `plugin_manager`，标题与图标供导航使用
#[tokio::test]
async fn metadata_is_the_plugin_manager() {
    let p = plugin_without_registry();
    let meta = p.meta();
    assert_eq!(PLUGIN_ID_MANAGER, "plugin_manager", "插件管理插件的挂载名");
    assert_eq!(meta.name, "插件管理");
    assert!(
        meta.icon.as_deref().is_some_and(|s| s.contains("<path")),
        "图标由插件自给：meta.icon 是一段 SVG 图元内容，不是名字"
    );
    assert_eq!(meta.order, 6);

    // provider 自述不含挂载名——挂载名由使用方在注册时选定
    let root = stat(&p, &vctx(), "").await;
    assert_eq!(root.name, "", "provider 不知道自己的挂载名");
    assert!(root.is_dir());
}

/// 根声明「添加插件」新建类型：市场是点开的那张页面，不是清单里的节点。
///
/// `ext` / `node_ext` 都是 `market`（草稿据此选渲染器），候选随 `schema` 下发——
/// 前端不持第二份插件清单。这里不转发容器的通用安装表单（那是空下拉）。
#[tokio::test]
async fn root_declares_market_new_type_with_candidates() {
    let fake = Arc::new(FakeRegistry::new(Vec::new()));
    let p = plugin_with(fake);

    let root = stat(&p, &vctx(), "").await;
    let t = root.new_type.as_ref().expect("根要声明添加插件的新建类型");
    assert_eq!(t.ext, MARKET_EXT);
    assert_eq!(t.node_ext.as_deref(), Some(MARKET_EXT));
    assert!(
        t.description
            .as_deref()
            .unwrap_or_default()
            .contains("插件市场"),
        "新建类型的说明应把用户指向市场"
    );
    let schema = t.schema.as_ref().expect("候选随 schema 下发");
    assert!(
        schema["candidates"].is_array(),
        "候选是数组；草稿据此渲染市场卡片"
    );
    // 安装载荷的键名随 schema 下发，且必须与容器读取的字段常量一致——
    // 两侧漂移正是「保存失败：请选择一个插件工厂」的根因（slo 装不上）。
    assert_eq!(
        schema["provider_field"].as_str(),
        Some(plugin_registry::PROVIDER_FIELD),
        "下发的 provider_field 必须与容器 install_plugin 读取的字段同名"
    );

    // 容器不可达时仍声明入口，只是候选为空——这是常态，不是「退化」为通用表单
    let orphan = plugin_without_registry();
    let t = stat(&orphan, &vctx(), "")
        .await
        .new_type
        .expect("仍声明添加插件入口");
    assert_eq!(t.ext, MARKET_EXT);
    assert_eq!(
        t.schema.as_ref().unwrap()["candidates"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

// ==================== 清单 ====================

/// 清单 = 各插件条目 + 配置型插件的专属入口；**没有市场节点，也没有重复项**
///
/// 「进管理页先看已装插件」：市场是「添加插件」打开的一张页面（根上的 `new_type`），
/// 不是清单里的又一项。把市场放回清单会重新引入「市场排在长列表末尾、入口看不见」
/// 的旧问题。
///
/// 「一项 = 一个插件」：ui_prefs 的普通条目被过滤，只留「界面」一项；「关于」不是
/// 插件，已从清单移除。
#[tokio::test]
async fn list_has_entries_then_ui_entry_without_duplicates() {
    let fake = Arc::new(FakeRegistry::new(vec![
        entry("alpha", "alpha_factory", false, true),
        entry("beta", "beta_factory", false, false),
        entry(TEST_PREFS_OWNER, "ui_prefs_factory", false, true),
    ]));
    let p = plugin_with(fake);

    let items = list(&p, &vctx()).await;
    let names: Vec<&str> = items.iter().map(|it| it.node.name.as_str()).collect();
    assert_eq!(names, vec!["alpha", "beta", "appearance"]);
    assert!(
        !names.contains(&"market"),
        "市场不是 VDFS 节点，清单里不得出现"
    );
    assert!(
        !names.contains(&TEST_PREFS_OWNER),
        "ui_prefs 的普通条目已被过滤，只留「界面」一项——不重复"
    );
    assert!(!names.contains(&"about"), "「关于」不是插件，已从清单移除");

    // 条目是定义驱动的表单文档，不是目录
    assert_eq!(items[0].node.seg(), Some(PLUGIN_ID_MANAGER));
    assert_eq!(items[0].node.ext.as_deref(), Some(VDFS_EXT_FORM));
    assert!(!items[0].node.is_dir(), "条目是文档，不是目录");

    // 「界面」入口：`ext` 是 appearance（前端据此落到外观面板），标题是「界面」
    assert_eq!(items[2].node.ext.as_deref(), Some("appearance"));
    assert_eq!(items[2].node.title, "界面");
}

/// 必装且无配置项的插件从清单隐藏：列出来既删不掉（required）也没什么可改，只是噪音。
/// 判据取 `entry.required && 无 config`——不硬编码插件名，默认可删的插件即便无配置仍列出。
#[tokio::test]
async fn list_hides_required_plugins_without_config() {
    // 测试环境没有 CONFIGURABLE_VISITOR ⇒ 所有条目的 config 都是 None。
    // alpha 必装（required）⇒ 隐藏；beta 默认可删 ⇒ 即使同样无配置也要列出。
    let fake = Arc::new(FakeRegistry::new(vec![
        entry("alpha", "alpha_factory", true, true),
        entry("beta", "beta_factory", false, true),
    ]));
    let p = plugin_with(fake);

    let items = list(&p, &vctx()).await;
    let names: Vec<&str> = items.iter().map(|it| it.node.name.as_str()).collect();
    assert!(
        !names.contains(&"alpha"),
        "必装且无配置项的 alpha 应从清单隐藏（实际：{names:?}）"
    );
    assert!(
        names.contains(&"beta"),
        "默认可删的 beta 即便无配置也必须列出（实际：{names:?}）"
    );
}

/// 四种装配态都用明确标签表达，不借用会画绿点的运行时 status。
#[tokio::test]
async fn entry_assembly_states_are_explicit_meta_tags() {
    let unmounted = PluginEntry {
        mounted: false,
        ..entry("delta", "delta_factory", false, true)
    };
    let fake = Arc::new(FakeRegistry::new(vec![
        entry("alpha", "alpha_factory", false, true),
        entry("beta", "beta_factory", false, false),
        failed_entry("gamma", "本构建没有工厂 gone_factory（未注册）"),
        unmounted,
    ]));
    let p = plugin_with(fake);

    for (name, label) in [
        ("alpha", "已启用"),
        ("beta", "已停用"),
        ("gamma", "装配失败"),
        ("delta", "未挂载"),
    ] {
        let node = stat(&p, &vctx(), name).await;
        assert_eq!(meta_tags_of(&node), vec![label], "{name} 的装配态标签");
        assert_eq!(node.status, VDFS_STATUS_NONE, "{name} 不应有状态点");
    }
}

/// 必需位只补一个标签，不改变装配态，也不增加状态点。
#[tokio::test]
async fn required_entry_adds_required_meta_tag() {
    let fake = Arc::new(FakeRegistry::new(vec![entry(
        "core",
        "core_factory",
        true,
        true,
    )]));
    let p = plugin_with(fake);

    let node = stat(&p, &vctx(), "core").await;
    assert_eq!(meta_tags_of(&node), vec!["已启用", "必需"]);
    assert_eq!(node.status, VDFS_STATUS_NONE);
}

/// description 只承载插件自己的用途说明，**不拼失败原因**：装配失败状态统一由
/// `meta_tags` 的「装配失败」标签承载（具体原因在正文 `plugin_mount_error`，另测）。
/// 此前在这里拼 reason 是第三份文案，且拼接并不统一（subagent 等条目就漏了）。
#[tokio::test]
async fn failed_entry_keeps_description_clean_and_tags_the_failure() {
    let described = PluginEntry {
        description: Some("协助规划与执行".to_string()),
        ..failed_entry("gamma", "工厂未注册")
    };
    let fake = Arc::new(FakeRegistry::new(vec![
        described,
        failed_entry("delta", "构造时 panic"),
    ]));
    let p = plugin_with(fake);

    // 有用途说明：description 原样保留，不含失败原因。
    let gamma = stat(&p, &vctx(), "gamma").await;
    assert_eq!(gamma.description.as_deref(), Some("协助规划与执行"));
    assert!(
        meta_tags_of(&gamma).contains(&"装配失败"),
        "失败状态由 meta_tags 承载：{:?}",
        meta_tags_of(&gamma)
    );

    // 无用途说明：description 为空（不再是「装配失败：原因」），标签仍在。
    let delta = stat(&p, &vctx(), "delta").await;
    assert_eq!(delta.description, None);
    assert!(meta_tags_of(&delta).contains(&"装配失败"));
}

/// 重复的最终标题用目录实例名消歧，provider 工厂 id 不抢占可见标签；单选 stat 不猜全局重复。
#[tokio::test]
async fn list_disambiguates_duplicate_final_titles_by_instance_name() {
    let same_title = PluginEntry {
        title: "网络工具".to_string(),
        provider: "internal_agent_factory".to_string(),
        ..entry("agent_copy", "other_factory", false, true)
    };
    let fake = Arc::new(FakeRegistry::new(vec![
        entry("web", "web_factory", false, true),
        same_title,
        entry("beta", "beta_factory", false, true),
    ]));
    let p = plugin_with(fake);
    let ctx = ctx_with_configs().await;

    let items = list(&p, &ctx).await;
    for (name, expected) in [
        ("web", vec!["已启用", "实例：web"]),
        ("agent_copy", vec!["已启用", "实例：agent_copy"]),
        ("beta", vec!["已启用"]),
    ] {
        let node = &items
            .iter()
            .find(|item| item.node.name == name)
            .expect("条目应在清单中")
            .node;
        assert_eq!(
            node.title,
            if name == "beta" {
                "beta 的名字"
            } else {
                "网络工具"
            }
        );
        assert_eq!(meta_tags_of(node), expected, "{name} 的清单标签");
    }

    assert_eq!(meta_tags_of(&stat(&p, &ctx, "web").await), vec!["已启用"]);
}

/// 没有配置文档的插件也有一张只读概览——否则点开一片空白，连装配按钮都没有落脚处
#[tokio::test]
async fn entries_without_config_get_a_readonly_overview() {
    let fake = Arc::new(FakeRegistry::new(vec![entry(
        "beta",
        "beta_factory",
        false,
        true,
    )]));
    let p = plugin_with(fake);

    let d = definition_of(&stat(&p, &vctx(), "beta").await);
    assert_eq!(d.binding, "info", "概览是只读的：没有可保存的东西");
    let fields: Vec<&str> = d
        .sections
        .iter()
        .flat_map(|s| s.fields.iter())
        .map(|f| f.key.as_str())
        .collect();
    assert_eq!(
        fields,
        vec![PLUGIN_KEY_NAME, PLUGIN_KEY_PROVIDER, PLUGIN_KEY_VERSION]
    );

    // 标题回落链：配置标题（无）→ 插件元数据的名字
    assert_eq!(stat(&p, &vctx(), "beta").await.title, "beta 的名字");
}

/// 插件自报图标经同一后端函数规范化后投影到节点；非法值不占 `icon`。
#[tokio::test]
async fn entry_carries_only_normalized_self_declared_icon_svg() {
    let raw = r#"<rect ry='2' x='1' width='4' height='5' rx='3' y='2'/>"#;
    let canonical = r#"<rect x="1" y="2" width="4" height="5" rx="3" ry="2"/>"#;
    let with_icon = PluginEntry {
        icon: Some(raw.to_string()),
        ..entry("telegram", "telegram_factory", false, true)
    };
    let unsafe_icon = PluginEntry {
        icon: Some(r#"<path onclick="alert(1)"/>"#.to_string()),
        ..entry("unsafe", "unsafe_factory", false, true)
    };
    let without_icon = entry("plain", "plain_factory", false, true);
    let fake = Arc::new(FakeRegistry::new(vec![
        with_icon,
        unsafe_icon,
        without_icon,
    ]));
    let p = plugin_with(fake);

    let node = stat(&p, &vctx(), "telegram").await;
    assert_eq!(
        node.attributes.get("icon").and_then(|v| v.as_str()),
        Some(canonical),
        "投影前重新规范化，不透传注册表条目的原串"
    );
    let unsafe_node = stat(&p, &vctx(), "unsafe").await;
    assert!(!unsafe_node.attributes.contains_key("icon"));
    let plain = stat(&p, &vctx(), "plain").await;
    assert!(
        plain.attributes.get("icon").is_none(),
        "未声明图标的插件不带该属性，前端走类别兜底"
    );
}

/// 有配置文档的插件沿用**拥有者给的**定义（标题 / 表单都在里面），本插件只追加装配动作
#[tokio::test]
async fn declared_config_defines_the_entry_form() {
    let fake = Arc::new(FakeRegistry::new(vec![entry(
        "web",
        "web_factory",
        false,
        true,
    )]));
    let p = plugin_with(fake);
    let ctx = ctx_with_configs().await;

    let node = stat(&p, &ctx, "web").await;
    assert_eq!(
        node.title, "网络工具",
        "标题取自配置声明（优先于插件元数据的名字）"
    );
    let d = definition_of(&node);
    assert_eq!(d.binding, "option", "沿用拥有者的定义，而非合成的概览");
    // 拥有者声明的动作照旧在（`save`），装配动作追加在其后
    assert_eq!(d.actions[0].id, "save");
    assert_eq!(d.actions.len(), 4, "保存 + 启用 / 停用 / 卸载");
}

/// ctx 没挂收集器时，条目详情向容器**补一次广播**再取声明（回归：详情页只显示只读概览）
///
/// 条目详情走 `vdfs.read`（注册表动词），不是资源树根 list——容器的配置广播只挂在
/// 根动作上。本插件因此自己在缺收集器时挂一张表、带根上的 `vdfs.read` 标记转发容器，
/// 声明写回那张表后条目就能拿到拥有者的配置定义，而不是只读概览。
#[tokio::test]
async fn entry_detail_scans_container_for_declarations_when_ctx_lacks_visitor() {
    let fake = Arc::new(
        FakeRegistry::new(vec![entry("web", "web_factory", false, true)])
            .with_declarations(&["web"]),
    );
    let p = plugin_with(fake);

    // 普通 ctx（没有 CONFIGURABLE_VISITOR）——正是前端详情页的真实形态
    let node = stat(&p, &vctx(), "web").await;
    assert_eq!(
        node.title, "web 的配置",
        "标题取自广播回来的配置声明，而不是只读概览"
    );
    let d = definition_of(&node);
    assert_eq!(
        d.binding, "option",
        "条目应沿用拥有者的定义，而非合成的概览"
    );
}

/// 配置声明缺失时条目照样列得出——声明通道是增益，缺了只是少一份表单定义
#[tokio::test]
async fn missing_declaration_falls_back_to_the_overview() {
    let fake = Arc::new(FakeRegistry::new(vec![entry(
        "web",
        "web_factory",
        false,
        true,
    )]));
    let p = plugin_with(fake);

    let node = stat(&p, &vctx(), "web").await;
    assert_eq!(node.title, "web 的名字", "回落链第二级：插件元数据的名字");
    assert_eq!(definition_of(&node).binding, "info");
}

// ==================== 装配动作 ====================

/// 三个装配动作恒在定义里（只靠条件显隐），卸载用真实动作键
///
/// 条件恒在而不是按状态增删：定义是节点的一部分，而状态一变调用方只重读正文、
/// 不重新取节点——按状态增删会让按钮停在旧状态上（停用之后连「启用」都不出现）。
#[tokio::test]
async fn entry_actions_cover_enable_disable_and_uninstall() {
    let fake = Arc::new(FakeRegistry::new(vec![entry(
        "alpha",
        "alpha_factory",
        false,
        true,
    )]));
    let p = plugin_with(fake);

    let d = definition_of(&stat(&p, &vctx(), "alpha").await);
    let ids: Vec<&str> = d.actions.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            plugin_registry::enable::ACTION_KEY,
            plugin_registry::disable::ACTION_KEY,
            vdfs_delete::ACTION_KEY
        ],
        "卸载用真实动作键声明——既换了文案，也顶掉了兜底那一个"
    );

    assert_eq!(
        action_of(&d, plugin_registry::enable::ACTION_KEY).when,
        Some(cond_equals(PLUGIN_KEY_ENABLED, Value::Bool(false)))
    );
    assert_eq!(
        action_of(&d, plugin_registry::disable::ACTION_KEY).when,
        Some(cond_all(vec![
            cond_equals(PLUGIN_KEY_ENABLED, Value::Bool(true)),
            cond_equals(PLUGIN_KEY_CAN_DISABLE, Value::Bool(true)),
        ]))
    );
    assert_eq!(
        action_of(&d, vdfs_delete::ACTION_KEY).when,
        Some(cond_equals(PLUGIN_KEY_REQUIRED, Value::Bool(false)))
    );
    assert_eq!(action_of(&d, vdfs_delete::ACTION_KEY).label, "卸载");
}

/// 读条目叠投影键：装配态因此能被 `DetailAction.when` 求值（定义只认表单模型）
#[tokio::test]
async fn read_injects_projection_keys() {
    let fake = Arc::new(FakeRegistry::new(vec![entry(
        "alpha",
        "alpha_factory",
        false,
        true,
    )]));
    let p = plugin_with(fake);

    let m = read_model(&p, &vctx(), "alpha").await;
    assert_eq!(m[PLUGIN_KEY_NAME], Value::String("alpha".to_string()));
    assert_eq!(
        m[PLUGIN_KEY_PROVIDER],
        Value::String("alpha_factory".to_string())
    );
    assert_eq!(m[PLUGIN_KEY_ENABLED], Value::Bool(true));
    assert_eq!(m[PLUGIN_KEY_REQUIRED], Value::Bool(false));
    assert_eq!(m[PLUGIN_KEY_CAN_DISABLE], Value::Bool(true));
    assert_eq!(m[PLUGIN_KEY_VERSION], Value::String("1.0.0".to_string()));
    assert_eq!(
        m[PLUGIN_KEY_MOUNT_ERROR],
        Value::String(String::new()),
        "没失败过的条目投影为空串"
    );
}

/// 装配失败的条目：原因随投影键进模型，概览里多出排在最前的「装配失败原因」字段。
///
/// 此前原因只在列表卡片描述与日志里——用户点开条目看到的是一张与成功插件无异的
/// 概览，「为什么装不上」在详情页无处可寻。
#[tokio::test]
async fn failed_entry_shows_the_reason_in_the_overview() {
    let fake = Arc::new(FakeRegistry::new(vec![failed_entry(
        "gamma",
        "本构建没有工厂 gone_factory（未注册）",
    )]));
    let p = plugin_with(fake);

    let m = read_model(&p, &vctx(), "gamma").await;
    assert_eq!(
        m[PLUGIN_KEY_MOUNT_ERROR],
        Value::String("本构建没有工厂 gone_factory（未注册）".to_string())
    );

    let d = definition_of(&stat(&p, &vctx(), "gamma").await);
    let fields: Vec<(&str, &str)> = d
        .sections
        .iter()
        .flat_map(|s| s.fields.iter())
        .map(|f| (f.key.as_str(), f.label.as_str()))
        .collect();
    assert_eq!(
        fields.first().map(|(k, l)| (*k, *l)),
        Some((PLUGIN_KEY_MOUNT_ERROR, "装配失败原因")),
        "失败原因排在概览最前"
    );
    assert_eq!(fields.len(), 4, "三个概览字段 + 失败原因");
}

/// 配置正文照常转发：条目不是第二种东西，它就是那份配置在管理页里的入口
#[tokio::test]
async fn read_forwards_the_owners_config_text() {
    let fake = Arc::new(
        FakeRegistry::new(vec![entry("alpha", "alpha_factory", false, true)]).with_config(
            "alpha/PLUGIN.yml",
            r#"{"plugin_provider": "alpha_factory", "mode": "fast"}"#,
        ),
    );
    let p = plugin_with(fake);

    let m = read_model(&p, &vctx(), "alpha").await;
    assert_eq!(
        m["mode"],
        Value::String("fast".to_string()),
        "拥有者的字段原样带出"
    );
    assert_eq!(m[PLUGIN_KEY_ENABLED], Value::Bool(true), "投影键叠在其上");
}

/// 界面底座插件：可停用与否由**投影键**表达，删除与否由必需位表达
///
/// 插件管理插件自己就是底座（`undisablable_plugins()` 里有它，见本 crate 的装配声明）：它必需、不可停用、
/// 因而两个破坏性动作都不出现——但定义里**恒在**，只是条件不成立。
#[tokio::test]
async fn undisablable_required_plugin_hides_both_destructive_actions() {
    let fake = Arc::new(FakeRegistry::new(vec![entry(
        PLUGIN_ID_MANAGER,
        PLUGIN_ID_MANAGER,
        true,
        true,
    )]));
    let p = plugin_with(fake);

    let m = read_model(&p, &vctx(), PLUGIN_ID_MANAGER).await;
    assert_eq!(m[PLUGIN_KEY_REQUIRED], Value::Bool(true));
    assert_eq!(m[PLUGIN_KEY_CAN_DISABLE], Value::Bool(false));

    // 条件对这份模型求值：停用与卸载都不显示（`holds` 的判据见 `schemas/detail.rs`）
    let d = definition_of(&stat(&p, &vctx(), PLUGIN_ID_MANAGER).await);
    let disable = action_of(&d, plugin_registry::disable::ACTION_KEY)
        .when
        .clone()
        .unwrap();
    let delete = action_of(&d, vdfs_delete::ACTION_KEY).when.clone().unwrap();
    assert!(!disable.holds(&m), "底座插件不可停用");
    assert!(!delete.holds(&m), "必需插件不可删除");
}

/// 停用：插件名进**载荷**（注册表是根上的视图，停用的插件在资源树里没有位置）。
///
/// 载荷要进**两个桶**：入站动作的请求体按 `from_parts` 落在动作标识桶（空对象也
/// 是一个值），读方 `payload::<T>()` 优先读它——只写通用体桶时容器读到的仍是
/// 那份空载荷，表现为点「停用」报「请在载荷里给出插件名」（实测回归）。
#[tokio::test]
async fn disable_forwards_the_plugin_name_in_the_payload() {
    let fake = Arc::new(FakeRegistry::new(vec![entry(
        "beta",
        "beta_factory",
        false,
        true,
    )]));
    let p = plugin_with(Arc::clone(&fake));

    let ctx = caller_ctx(Some(VdfsCaller::Manager));
    // 线上形状：动作为 plugin.disable 时，入站请求体 {} 落在动作桶里
    ctx.set_raw(
        plugin_registry::disable::ACTION_KEY,
        Arc::new(serde_json::json!({})),
    );

    vdfs(&p, &ctx, "beta", plugin_registry::disable::ACTION_KEY)
        .await
        .unwrap();

    let acts = fake.acts.lock().unwrap();
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0].0, plugin_registry::disable::ACTION_KEY);
    for bucket in [&acts[0].1, &acts[0].2] {
        assert_eq!(
            bucket.as_ref().expect("两个桶都应带载荷")[plugin_registry::NAME_FIELD],
            Value::String("beta".to_string()),
            "动作桶必须被覆盖成带插件名的载荷（读方首选它）"
        );
    }
}

/// 卸载：转发容器的 `vdfs.delete(<插件名>)`——「删掉这个目录」与「卸载这个插件」是一件事
#[tokio::test]
async fn uninstall_forwards_delete_to_the_container() {
    let fake = Arc::new(FakeRegistry::new(vec![entry(
        "beta",
        "beta_factory",
        false,
        true,
    )]));
    let p = plugin_with(Arc::clone(&fake));

    let resp = vdfs(
        &p,
        &caller_ctx(Some(VdfsCaller::Manager)),
        "beta",
        vdfs_delete::ACTION_KEY,
    )
    .await
    .unwrap();
    assert!(matches!(resp, PluginPayload::Empty), "卸载回空载荷");
    assert_eq!(*fake.deletes.lock().unwrap(), vec!["beta".to_string()]);
}

/// 安装：转发到**容器根上的写**，新插件的名字由容器生成并经回包交回
#[tokio::test]
async fn install_forwards_write_to_the_container_root() {
    let fake = Arc::new(FakeRegistry::new(Vec::new()));
    let p = plugin_with(Arc::clone(&fake));

    let content = VdfsContent::text(r#"{"provider": "telegram"}"#).with_create();
    let w = payload_as::<vdfs_write::Response>(
        vdfs(
            &p,
            &caller_ctx(Some(VdfsCaller::Manager)),
            "",
            vdfs_write::Request { content },
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(w.name.as_deref(), Some("telegram"));

    let writes = fake.writes.lock().unwrap();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0, "", "安装落在容器根上");
    assert!(writes[0].1.contains("telegram"), "表单值原样转过去");
}

// ==================== 配置型插件的入口（归属 ui_prefs） ====================

/// 入口是叶子：归属 ui_prefs、无状态、不接受新建与列目录
#[tokio::test]
async fn ui_entry_is_leaf_belonging_to_ui_prefs() {
    let p = plugin_without_registry();
    let s = stat(&p, &vctx(), "appearance").await;
    assert!(!s.is_dir(), "入口是叶子文档");
    assert_eq!(
        s.seg(),
        Some(TEST_PREFS_OWNER),
        "节点归属界面偏好入口（由它自报的角色给出）"
    );
    assert_eq!(s.status, VDFS_STATUS_NONE, "静态入口没有「运行中」可言");
    assert_eq!(s.access, VdfsAccess::READ_WRITE, "有后端正文，可读写");
    assert_eq!(s.title, "界面");
    let desc = s.description.unwrap_or_default();
    for kw in ["外观", "主题", "字体", "提示音"] {
        assert!(desc.contains(kw), "自述要带用户会搜的词「{kw}」：{desc}");
    }
    // 叶子没有子项面：读一次照样给自述，只是不给 `children`（不是报错）。
    let leaf = symbio_plugin_api::vdfs_list_items(
        vdfs(
            &p,
            &vctx(),
            "appearance",
            vdfs_read::Request::children_only(),
        )
        .await
        .expect("读叶子不是错误"),
    )
    .unwrap();
    assert!(leaf.is_empty(), "入口是叶子，没有子项");

    // 「关于」已移出插件列表：直接寻址不再命中专属入口（无容器时如实报错，
    // 而不是像旧版那样返回一张静态「关于」节点）。
    assert!(vdfs(&p, &vctx(), "about", vdfs_read::ACTION_KEY)
        .await
        .is_err());
}

/// 界面入口的读写转发到界面偏好插件的配置文档
#[tokio::test]
async fn appearance_read_write_forward_to_ui_prefs() {
    // 转发路径 = `<界面偏好入口的挂载名>/PLUGIN.yml`，挂载名由那条声明给出（夹具自带）。
    let config_path = format!("{TEST_PREFS_OWNER}/PLUGIN.yml");
    let fake =
        Arc::new(FakeRegistry::new(vec![]).with_config(&config_path, "{\"theme\":\"dark\"}"));
    let p = plugin_with(fake.clone());

    let resp = vdfs(&p, &vctx(), "appearance", vdfs_read::ACTION_KEY)
        .await
        .unwrap();
    let text = symbio_plugin_api::vdfs_body_of(resp)
        .unwrap()
        .as_text()
        .unwrap_or_default()
        .to_string();
    assert!(text.contains("\"dark\""), "读回的是 ui_prefs 的权威配置");

    vdfs(
        &p,
        &caller_ctx(Some(VdfsCaller::Manager)),
        "appearance",
        vdfs_write::Request {
            content: VdfsContent::text("{\"theme\":\"light\"}"),
        },
    )
    .await
    .unwrap();
    let writes = fake.writes.lock().unwrap();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0, config_path, "写落在界面偏好入口的配置文档");
    assert!(!writes[0].1.is_empty());
}

/// 未知条目：`NotFound`（区分「不存在」与「不可读写」）
#[tokio::test]
async fn unknown_entry_is_not_found() {
    let fake = Arc::new(FakeRegistry::new(vec![entry(
        "alpha",
        "alpha_factory",
        false,
        true,
    )]));
    let p = plugin_with(fake);

    let err = vdfs(&p, &vctx(), "nope", vdfs_read::ACTION_KEY)
        .await
        .unwrap_err();
    assert!(
        matches!(plugin_error_as_vdfs(err), VdfsError::NotFound(_)),
        "未知条目报 NotFound"
    );
    // 多段路径在本子树里没有对应的东西：如实报未知，而不是硬拆首段
    let err = vdfs(&p, &vctx(), "alpha/inner", vdfs_read::ACTION_KEY)
        .await
        .unwrap_err();
    assert!(matches!(plugin_error_as_vdfs(err), VdfsError::NotFound(_)));
}

// ==================== 无容器可回 ====================

/// 未装配（取不到容器）时：注册表类操作如实报错，界面分区的静态节点照常可用
#[tokio::test]
async fn missing_container_view_reports_internal_but_sections_still_work() {
    let p = plugin_without_registry();

    let err = vdfs(&p, &vctx(), "", vdfs_read::Request::children_only())
        .await
        .unwrap_err();
    assert!(
        matches!(plugin_error_as_vdfs(err), VdfsError::Internal(_)),
        "取不到容器视图是内部状态问题，不是「路径不对」"
    );

    assert_eq!(
        stat(&p, &vctx(), "appearance").await.seg(),
        Some(TEST_PREFS_OWNER)
    );
}

// ==================== 配置声明通道 ====================

/// 造一份带可配置声明的请求 ctx（声明通常由容器在广播中收集，这里直接给）
async fn ctx_with_configs() -> Arc<dyn PluginInvokeRequest> {
    use symbio_plugin_api::collectors::DefaultToolVisitor;
    use symbio_plugin_api::testkit::capability_entry_of;
    use symbio_plugin_api::{
        CapabilityRow, PluginConfigFile, PluginDir, Registry, CONFIGURABLE_VISITOR,
    };

    let visitor: Arc<dyn Registry> = Arc::new(DefaultToolVisitor::new());
    visitor
        .put(CapabilityRow::configurable(capability_entry_of(
            &PluginConfigFile::new(
                PluginDir::at(std::env::temp_dir(), "web"),
                "网络工具",
                DetailDefinition::form("配置", Vec::new()),
            ),
        )))
        .await;

    let host: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    host.set(CONFIGURABLE_VISITOR, visitor);
    host
}

// ==================== 插件市场 ====================

// 市场候选来自**装配声明的投影**（`optional_plugins()`），而声明是链接事实：本 crate 的
// 测试二进制只链接自己，兄弟插件的 optional 声明不会进来。判机制的用例因此自带声明
// （见文件末尾夹具），而不是借真实插件的名字——否则用例是否成立取决于「那个兄弟 crate
// 恰好被链接」，是一条看不见的前提。

/// 候选判据一、二：声明可选、当前未装配（按挂载实例，不按目录存在）
#[test]
fn market_candidates_are_optional_and_unmounted() {
    // mounted = true ⇒ 已在装配中（即便目录是旧版残留，也不该重复出现在市场）
    let entries = vec![entry(MARKET_MOUNTED, MARKET_MOUNTED, false, true)];
    let candidates = market_candidates(&entries, |_| true);

    assert!(
        !candidates.iter().any(|c| c["name"] == MARKET_MOUNTED),
        "已装配的可选插件不在候选里"
    );
    assert!(
        candidates
            .iter()
            .any(|c| c["name"] == MARKET_FREE && c["source"] == "builtin"),
        "未安装的可选插件应在候选里"
    );
    assert!(
        !candidates.iter().any(|c| c["name"] == MARKET_CORE),
        "核心插件不进市场"
    );
}

/// 候选判据三：本构建没链接的工厂不渲染（否则是一个点了没反应的按钮）
#[test]
fn market_candidates_exclude_unlinked_factories() {
    let entries: Vec<PluginEntry> = Vec::new();
    let candidates = market_candidates(&entries, |id| id != MARKET_FREE);
    assert!(!candidates.iter().any(|c| c["name"] == MARKET_FREE));
    assert!(candidates.iter().any(|c| c["name"] == MARKET_STALE));
}

/// 历史 homedir 残留的可选插件目录（没挂上、不在跑）仍要出现在市场：
/// 从市场安装走的是容器 `install`，它只按实例表判重，会重新启用这份目录。
#[test]
fn market_offers_optional_plugin_with_stale_directory() {
    let entries = vec![entry(MARKET_STALE, MARKET_STALE, false, false)]; // enabled/mounted = false
    let candidates = market_candidates(&entries, |_| true);
    assert!(
        candidates.iter().any(|c| c["name"] == MARKET_STALE),
        "残留目录不等于已装配，市场必须能把它列出来供重新安装"
    );
}

/// 根写安装：带上 `create` 意图（草稿保存走同一条通道，容器只认带 create 的根写）
#[tokio::test]
async fn install_forwards_create_intent() {
    let fake = Arc::new(FakeRegistry::new(vec![]));
    let p = plugin_with(fake.clone());
    let content = VdfsContent::text(r#"{"provider": "slo"}"#).with_create();

    vdfs(
        &p,
        &caller_ctx(Some(VdfsCaller::Manager)),
        "",
        vdfs_write::Request { content },
    )
    .await
    .unwrap();

    assert_eq!(
        fake.writes_create.lock().unwrap().as_slice(),
        &[true],
        "容器只接受带 create 意图的根写"
    );
}

/// 管理门面自身也拒绝模型与缺失主体；不能只依赖下游容器兜底。
#[tokio::test]
async fn manager_mutations_require_a_trusted_manager() {
    let fake = Arc::new(FakeRegistry::new(vec![entry(
        "beta",
        "beta_factory",
        false,
        true,
    )]));
    let p = plugin_with(fake.clone());
    for caller in [None, Some(VdfsCaller::Model)] {
        let ctx = caller_ctx(caller);
        // 安装（容器根上的写）
        let err = vdfs(
            &p,
            &ctx,
            "",
            vdfs_write::Request {
                content: VdfsContent::text("{}").with_create(),
            },
        )
        .await
        .unwrap_err();
        assert!(
            matches!(plugin_error_as_vdfs(err), VdfsError::Forbidden(_)),
            "caller={caller:?} 的安装必须被门面拒绝"
        );
        // 卸载
        let err = vdfs(&p, &ctx, "beta", vdfs_delete::ACTION_KEY)
            .await
            .unwrap_err();
        assert!(matches!(plugin_error_as_vdfs(err), VdfsError::Forbidden(_)));
        // 停用动作
        let err = vdfs(&p, &ctx, "beta", plugin_registry::disable::ACTION_KEY)
            .await
            .unwrap_err();
        assert!(matches!(plugin_error_as_vdfs(err), VdfsError::Forbidden(_)));
        // 配置写（appearance 入口）
        let err = vdfs(
            &p,
            &ctx,
            "appearance",
            vdfs_write::Request {
                content: VdfsContent::text("{}"),
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(plugin_error_as_vdfs(err), VdfsError::Forbidden(_)));
    }
    assert!(fake.acts.lock().unwrap().is_empty());
    assert!(fake.deletes.lock().unwrap().is_empty());
    assert!(fake.writes.lock().unwrap().is_empty());
}

// ==================== 装配声明夹具 ====================
//
// 市场候选 = 装配声明里 `optional` 的那批。本 crate 的测试二进制只链接自己，所以夹具
// 自带三条可选、一条核心。名字与装配序都取测试专用值，不与真实插件目录撞车。

const MARKET_MOUNTED: &str = "market_mounted";
const MARKET_FREE: &str = "market_free";
const MARKET_STALE: &str = "market_stale";
const MARKET_CORE: &str = "market_core";

symbio_plugin_api::submit_plugin_decl!(id: MARKET_MOUNTED, order: 9101, optional);
symbio_plugin_api::submit_plugin_decl!(id: MARKET_FREE, order: 9102, optional);
symbio_plugin_api::submit_plugin_decl!(id: MARKET_STALE, order: 9103, optional);
symbio_plugin_api::submit_plugin_decl!(id: MARKET_CORE, order: 9104);

// ==================== 装配声明夹具 ====================
//
// 「界面偏好入口」是**链接事实**：本 crate 的测试二进制只链接自己，兄弟插件的声明不会
// 进来。判「普通条目被专属入口取代」的用例因此自带一条声明——名字取测试专用值，不借
// 真实插件的名字：借了，用例成立与否就取决于「那个兄弟 crate 恰好被链接」，是一条看不见
// 的前提。装配序取大值，排在真实插件之后。
const TEST_PREFS_OWNER: &str = "test_prefs_owner";

symbio_plugin_api::submit_plugin_decl!(id: TEST_PREFS_OWNER, order: 9201, roles: [PrefsOwner]);
