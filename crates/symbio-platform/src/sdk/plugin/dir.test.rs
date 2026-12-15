//! `crates/symbio-platform/src/sdk/plugin/dir.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;

use crate::contract::vdfs_read;
use crate::contract::vdfs_write;
use crate::kernel::plugin::{
    ActionRequest, IntoPayload, PluginError, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginInvokeResponse, PluginMeta, PluginPayload,
};
use crate::kernel::present::{DetailField, DetailSection};
use crate::kernel::vdfs::VdfsItem;
use crate::sdk::keys::{VdfsCaller, VDFS_CALLER};
use crate::sdk::vdfs::action::{payload_as, respond};
use serde_json::json;

fn definition() -> DetailDefinition {
    let mut port = DetailField {
        key: "port".into(),
        label: "端口".into(),
        widget: "number".into(),
        min: Some(1.0),
        max: Some(65535.0),
        ..Default::default()
    };
    port.required = true;
    DetailDefinition {
        sections: vec![DetailSection {
            title: None,
            collapsed: false,
            visible_when: None,
            fields: vec![port],
        }],
        ..Default::default()
    }
}

fn dir_at(tmp: &Path) -> PluginDir {
    PluginDir::at(tmp, "demo")
}

/// 布局：插件目录 + `PLUGIN.yml`，配置与数据同处一处
#[test]
fn plugin_dir_is_the_plugin_home() {
    let tmp = tempfile::TempDir::new().unwrap();
    let d = dir_at(tmp.path());

    assert_eq!(d.dir(), tmp.path());
    assert_eq!(d.config_path(), tmp.path().join(PLUGIN_FILE));
    assert_eq!(d.name(), "demo");
    assert_eq!(d.provider(), "demo");
}

/// 身份字段与配置字段同处一个文件，但**只有配置**参与反序列化
#[test]
fn identity_fields_are_stripped_and_restored() {
    let tmp = tempfile::TempDir::new().unwrap();
    let d = dir_at(tmp.path()).with_provider("demo_provider");

    #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
    struct C {
        port: u32,
    }

    d.save(&C { port: 8080 }).unwrap();

    // 落盘形态：身份字段在前，配置字段平级
    let text = std::fs::read_to_string(d.config_path()).unwrap();
    assert!(text.contains("plugin_provider: demo_provider"), "{text}");
    assert!(text.contains("plugin_name: demo"), "{text}");
    assert!(text.contains("port: 8080"), "{text}");

    // 读回来只有配置——身份字段不会撞进配置结构
    assert_eq!(d.load::<C>().unwrap(), Some(C { port: 8080 }));
}

/// 文件不存在 → `None`；空文件按「没有配置」处理，不算错误
#[test]
fn missing_and_empty_config_are_both_none() {
    let tmp = tempfile::TempDir::new().unwrap();
    let d = dir_at(tmp.path());

    assert_eq!(d.read_manifest().unwrap(), None);
    assert_eq!(d.load::<Map<String, Value>>().unwrap(), None);

    std::fs::write(d.config_path(), "").unwrap();
    assert_eq!(d.read_manifest().unwrap(), None);
}

/// `ensure_manifest` 只补身份字段，**不覆盖**已有配置
#[test]
fn ensure_never_overwrites_existing_config() {
    let tmp = tempfile::TempDir::new().unwrap();
    let d = dir_at(tmp.path());

    #[derive(serde::Serialize, serde::Deserialize, Default, PartialEq, Debug)]
    struct C {
        #[serde(default)]
        port: u32,
    }

    // 目录都不存在时也能补出来；只有身份字段 → 缺省字段由插件自己的 Default 兜底
    d.ensure_manifest().unwrap();
    let manifest = d.read_manifest().unwrap().unwrap();
    assert_eq!(manifest[PLUGIN_KEY_PROVIDER], json!("demo"));
    assert_eq!(manifest[PLUGIN_KEY_NAME], json!("demo"));
    assert_eq!(d.load::<C>().unwrap(), Some(C::default()));

    d.save(&C { port: 8080 }).unwrap();
    d.ensure_manifest().unwrap();
    assert_eq!(d.load::<C>().unwrap(), Some(C { port: 8080 }));
}

/// 节点：真实文件名 + `ext = form` + `rw` + `schema` 即定义
#[test]
fn config_node_is_a_form_document_named_by_the_real_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let f = PluginConfigFile::new(dir_at(tmp.path()), "演示设置", definition());
    let n = f.node();

    assert_eq!(n.name, PLUGIN_FILE, "地址就是真实文件名，不是保留段");
    assert_eq!(n.title, "演示设置");
    assert_eq!(n.ext.as_deref(), Some(VDFS_EXT_FORM));
    assert_eq!(n.access.flags(), "rw");
    assert!(!n.is_dir(), "配置是文件而非目录");
    assert!(
        !n.deletable,
        "配置文档是单例：可写不可删，关掉机制默认的删除入口"
    );
    assert_eq!(
        n.schema.as_ref().unwrap()["sections"][0]["fields"][0]["key"],
        "port"
    );
}

/// 解码即校验：越界 / 缺必填 / 非 JSON 都拦在这里，且是**字段级**错误
#[test]
fn decode_validates_through_the_definition() {
    let tmp = tempfile::TempDir::new().unwrap();
    let f = PluginConfigFile::new(dir_at(tmp.path()), "演示", definition());

    let field_of = |e: VdfsError| match e {
        VdfsError::Invalid(v) => v.fields[0].field.clone(),
        other => panic!("应为字段级校验错误，实得 {other:?}"),
    };

    let bad = VdfsContent::text(r#"{"port": 70000}"#);
    assert_eq!(field_of(f.decode(&bad).unwrap_err()), "port");

    let missing = VdfsContent::text("{}");
    assert_eq!(field_of(f.decode(&missing).unwrap_err()), "port");

    let broken = VdfsContent::text("{oops");
    assert!(f.decode(&broken).is_err());

    let ok = VdfsContent::text(r#"{"port": 8080}"#);
    assert_eq!(f.decode(&ok).unwrap(), json!({ "port": 8080 }));
}

/// 读：配置槽 → JSON 文本内容
#[tokio::test]
async fn read_serializes_the_slot() {
    let tmp = tempfile::TempDir::new().unwrap();
    let f = PluginConfigFile::new(dir_at(tmp.path()), "演示", definition());
    let slot = RwLock::new(json!({ "port": 8080 }));

    let content = f.read(&slot).await.unwrap();
    let text = content.text.unwrap();
    assert!(text.contains("\"port\": 8080"), "应为 pretty JSON：{text}");
    assert_eq!(content.mime.as_deref(), Some("application/json"));
}

/// 写的一条链：**校验 → 落内存 → 落自己的文件**。
///
/// 锁定本方案的要点：落盘**不再经过父插件**——写的就是自己目录里的
/// `PLUGIN.yml`，校验未过则内存与磁盘都不动。
#[tokio::test]
async fn apply_writes_the_plugins_own_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let f = PluginConfigFile::new(dir_at(tmp.path()), "演示", definition());
    let slot = RwLock::new(json!({ "port": 1 }));

    // 校验失败：内存与磁盘都不动
    let bad = VdfsContent::text(r#"{"port": 70000}"#);
    assert!(f.apply(&slot, &bad).await.is_err());
    assert_eq!(*slot.read().await, json!({ "port": 1 }));
    assert!(!f.dir().config_path().exists(), "校验未过不该落盘");

    // 成功：内存生效 + 文件落在自己的目录里
    let resp = f
        .apply(&slot, &VdfsContent::text(r#"{"port": 8080}"#))
        .await
        .unwrap();
    // 内部具名写不经过 VDFS 路由，回执没有生成段。
    assert!(resp.name.is_none());
    assert!(!resp.created, "覆盖已有配置文档不是「新建」");
    assert_eq!(*slot.read().await, json!({ "port": 8080 }));

    let text = std::fs::read_to_string(f.dir().config_path()).unwrap();
    assert!(text.contains("port: 8080"), "{text}");
    assert!(text.contains("plugin_provider: demo"), "{text}");
}

/// 落盘失败不能留下“内存已生效、重启又回退”的半提交。
#[tokio::test]
async fn apply_keeps_the_old_state_when_the_file_cannot_be_replaced() {
    let tmp = tempfile::TempDir::new().unwrap();
    let f = PluginConfigFile::new(dir_at(tmp.path()), "演示", definition());
    let slot = RwLock::new(json!({ "port": 1 }));
    f.dir().save(&json!({ "port": 1 })).unwrap();
    std::fs::remove_file(f.dir().config_path()).unwrap();
    std::fs::create_dir(f.dir().config_path()).unwrap();

    assert!(f
        .apply(&slot, &VdfsContent::text(r#"{"port": 8080}"#))
        .await
        .is_err());
    assert_eq!(*slot.read().await, json!({ "port": 1 }));
    assert!(f.dir().config_path().is_dir(), "失败不能替换原目标");
}

// ==================== 身份 ====================

/// 从未落位过的目录（manifest 里没有身份键）→ 身份全空，消费方按目录名兜底
#[test]
fn identity_is_empty_when_never_seeded() {
    let tmp = tempfile::TempDir::new().unwrap();
    let d = dir_at(tmp.path());

    assert_eq!(d.identity(), PluginIdentity::default());
    assert_eq!(d.identity().title, "", "缺省不是目录名——兜底是消费方的事");
}

/// **出厂身份投影**：装配期把 `PluginMeta` 的身份补进 manifest
///
/// 只补缺失的键——manifest 是权威，用户改过的不被出厂声明覆盖。这条「单向投影」
/// 正是「停用插件也有身份」的来路（停用不构造 ⇒ 装配期不会再投影一次）。
#[test]
fn seed_identity_fills_missing_keys_only() {
    let tmp = tempfile::TempDir::new().unwrap();
    let d = dir_at(tmp.path());
    d.ensure_manifest().unwrap();

    let meta = PluginMeta::new("demo", "演示插件")
        .with_description("一句话说明")
        .with_version("1.2.0")
        .with_author("someone")
        // 图标内容由插件自给：一段 SVG 图元串，严格校验后规范化投影
        .with_icon(r#"<circle cx="12" cy="12" r="10"/>"#);

    // 全缺失 → 全补
    d.seed_identity(&meta).unwrap();
    assert_eq!(
        d.identity(),
        PluginIdentity {
            title: "演示插件".into(),
            description: Some("一句话说明".into()),
            version: Some("1.2.0".into()),
            author: Some("someone".into()),
            icon: Some(r#"<circle cx="12" cy="12" r="10"/>"#.into()),
        }
    );

    // 用户改过标题与描述 → 再投影不覆盖；版本被清掉 → 仍按出厂值补回
    std::fs::write(
        d.config_path(),
        "plugin_provider: demo\nplugin_name: demo\nplugin_title: 我叫别的\nplugin_description: 我自己写的\n",
    )
    .unwrap();
    d.seed_identity(&meta).unwrap();

    let id = d.identity();
    assert_eq!(id.title, "我叫别的", "manifest 是权威，出厂种子不覆盖");
    assert_eq!(id.description.as_deref(), Some("我自己写的"));
    assert_eq!(id.version.as_deref(), Some("1.2.0"), "缺失的键仍被补上");
    assert_eq!(id.author.as_deref(), Some("someone"));
    assert_eq!(
        id.icon.as_deref(),
        Some(r#"<circle cx="12" cy="12" r="10"/>"#),
        "规范化图元内容随投影补齐（含引号，YAML 往返不丢）"
    );
}

/// 键都在时**不碰文件**（无谓写盘会搅乱 mtime，变更通知的消费者只认真实变化）
#[test]
fn seed_identity_is_a_no_op_when_nothing_is_missing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let d = dir_at(tmp.path());
    let meta = PluginMeta::new("demo", "演示").with_version("1.0.0");

    d.seed_identity(&meta).unwrap();
    let before = std::fs::read_to_string(d.config_path()).unwrap();

    d.seed_identity(&meta).unwrap();
    assert_eq!(std::fs::read_to_string(d.config_path()).unwrap(), before);
}

/// ★ 旧清单迁移：`plugin_icon: agent` 是**图标名**不是图元内容。
///
/// 这正是「图标位置空白」的现场：旧值被前端误当成 SVG 包进壳里，渲染出空图。
/// 读身份时按未声明处理；装配期用插件现在自给的图元串覆盖，且迁移幂等。
#[test]
fn seed_identity_migrates_legacy_icon_name_to_svg_content() {
    let tmp = tempfile::TempDir::new().unwrap();
    let d = dir_at(tmp.path());
    std::fs::write(
        d.config_path(),
        "plugin_provider: demo\nplugin_name: demo\nplugin_title: 智能体\nplugin_icon: agent\n",
    )
    .unwrap();

    assert_eq!(
        d.identity().icon,
        None,
        "旧图标名不是 SVG 内容，读身份时按未声明处理"
    );

    let meta = PluginMeta::new("agent", "智能体").with_icon(r#"<path d="M4 12h16"/>"#);
    d.seed_identity(&meta).unwrap();
    assert_eq!(
        d.identity().icon.as_deref(),
        Some(r#"<path d="M4 12h16"/>"#),
        "迁移后的内容来自插件自述，不是旧名字"
    );

    let before = std::fs::read_to_string(d.config_path()).unwrap();
    d.seed_identity(&meta).unwrap();
    assert_eq!(std::fs::read_to_string(d.config_path()).unwrap(), before);
}

/// 已是 SVG 的值（含用户手写）仍是 manifest 权威，出厂声明不得覆盖。
#[test]
fn seed_identity_preserves_declared_svg_icon() {
    let tmp = tempfile::TempDir::new().unwrap();
    let d = dir_at(tmp.path());
    let custom = r#"<circle cx="12" cy="12" r="10"/>"#;
    std::fs::write(
        d.config_path(),
        format!("plugin_provider: demo\nplugin_name: demo\nplugin_icon: '{custom}'\n"),
    )
    .unwrap();

    d.seed_identity(&PluginMeta::new("demo", "演示").with_icon(r#"<path d="M1 1h1"/>"#))
        .unwrap();
    assert_eq!(d.identity().icon.as_deref(), Some(custom));
}

/// 统一收口：合法片段按白名单重建，绝不透传原始属性顺序 / 引号 / 空白。
#[test]
fn svg_icon_is_strictly_normalized() {
    let raw =
        r#" <rect ry='2' x='1' width = "4" height="5" rx = '3' y='2' /> <path d='M1 &amp; 2'/> "#;
    assert_eq!(
        PluginDir::normalize_svg_icon(raw).as_deref(),
        Some(r#"<rect x="1" y="2" width="4" height="5" rx="3" ry="2"/><path d="M1 &amp; 2"/>"#)
    );

    let all_shapes = concat!(
        r#"<path d="M1 1h2"/><circle cx="1" cy="2" r="3"/>"#,
        r#"<ellipse cx="1" cy="2" rx="3" ry="4"/>"#,
        r#"<rect x="1" y="2" width="3" height="4" rx="5" ry="6"/>"#,
        r#"<line x1="1" y1="2" x2="3" y2="4"/>"#,
        r#"<polyline points="1,2 3,4"/><polygon points="1,2 3,4 5,6"/>"#,
    );
    assert_eq!(
        PluginDir::normalize_svg_icon(all_shapes).as_deref(),
        Some(all_shapes)
    );
    assert!(PluginDir::normalize_svg_icon(" \n\t").is_none());
}

#[test]
fn svg_icon_rejects_active_markup_and_non_whitelist_syntax() {
    let rejected = [
        r#"<svg><path d="M1 1"/></svg>"#,
        r#"<svg:path d="M1 1"/>"#,
        r#"<path xmlns="http://www.w3.org/2000/svg" d="M1 1"/>"#,
        r#"<path xlink:href="javascript:alert(1)" d="M1 1"/>"#,
        r#"<script>alert(1)</script>"#,
        r#"<foreignObject><div>xmlns</div></foreignObject>"#,
        r#"<image href="https://example.invalid/x.png"/>"#,
        r##"<use href="#x"/><a href="javascript:alert(1)"/>"##,
        r#"<style>path{fill:red}</style>"#,
        r#"<animate attributeName="href" values="javascript:alert(1)"/>"#,
        r#"<text>not-a-shape</text>"#,
        r#"<path d="M1 1">text</path>"#,
        r#"<!-- hidden --><path d="M1 1"/>"#,
        r#"<path d="M1 1"><![CDATA[x]]></path>"#,
        r#"<!DOCTYPE svg><path d="M1 1"/>"#,
        r#"<?xml version="1.0"?><path d="M1 1"/>"#,
        r#"<path d="M1 1" d="M2 2"/>"#,
        r#"<path d="M1 1" onload="alert(1)"/>"#,
        r#"<path d="M1 1" href="javascript:alert(1)"/>"#,
        r#"<path d="M1 1" src="https://example.invalid/x.png"/>"#,
        r#"<path d="M1 1" style="fill:red" class="x" id="x"/>"#,
        r#"<circle cx="1" cy="1" r="1" width="2"/>"#,
        r#"<path d="M1 1">"#,
        r#"<path></circle>"#,
    ];
    for input in rejected {
        assert!(
            PluginDir::normalize_svg_icon(input).is_none(),
            "非法图标不应通过：{input}"
        );
    }
}

#[test]
fn svg_icon_enforces_size_element_and_depth_limits() {
    assert!(
        PluginDir::normalize_svg_icon(&format!(r#"<path d="{}"/>"#, "é".repeat(9000))).is_none()
    );
    assert!(
        PluginDir::normalize_svg_icon(&"<circle cx=\"1\" cy=\"1\" r=\"1\"/>".repeat(65)).is_none()
    );
    assert!(
        PluginDir::normalize_svg_icon(&"<circle cx=\"1\" cy=\"1\" r=\"1\"/>".repeat(64)).is_some()
    );
    assert!(PluginDir::normalize_svg_icon(
        "<path><circle><rect><line><polyline><polygon/></polyline></line></rect></circle></path>"
    )
    .is_none());
    assert!(PluginDir::normalize_svg_icon(
        "<path><circle><rect><line><polyline/></line></rect></circle></path>"
    )
    .is_none());
    assert!(
        PluginDir::normalize_svg_icon("<path><circle><rect><line/></rect></circle></path>")
            .is_some()
    );
}

/// identity 是运行期发射口：即使 manifest 被手改，也只能拿到规范片段或 `None`。
#[test]
fn identity_normalizes_manifest_icon_and_drops_illegal_values() {
    let tmp = tempfile::TempDir::new().unwrap();
    let d = dir_at(tmp.path());
    let raw = r#"<rect ry='2' x='1' width='4' height='5' rx='3' y='2'/>"#;
    std::fs::write(
        d.config_path(),
        serde_json::json!({ PLUGIN_KEY_ICON: raw }).to_string(),
    )
    .unwrap();
    assert_eq!(
        d.identity().icon.as_deref(),
        Some(r#"<rect x="1" y="2" width="4" height="5" rx="3" ry="2"/>"#)
    );

    for bad in [
        "agent",
        r#"<path onclick="alert(1)"/>"#,
        r#"<svg><path d="M1 1"/></svg>"#,
    ] {
        std::fs::write(
            d.config_path(),
            serde_json::json!({ PLUGIN_KEY_ICON: bad }).to_string(),
        )
        .unwrap();
        assert_eq!(d.identity().icon, None, "非法值按未声明处理：{bad}");
    }
}

/// seed 同时规范化出厂声明与 manifest 旧值；非法出厂声明不会落盘。
#[test]
fn seed_identity_normalizes_both_icon_sources() {
    let tmp = tempfile::TempDir::new().unwrap();
    let d = dir_at(tmp.path());
    let meta = PluginMeta::new("demo", "演示").with_icon(r#"<circle r='10' cy='12' cx='12'/>"#);
    d.seed_identity(&meta).unwrap();
    assert_eq!(
        d.read_manifest().unwrap().unwrap()[PLUGIN_KEY_ICON],
        json!(r#"<circle cx="12" cy="12" r="10"/>"#)
    );

    std::fs::write(
        d.config_path(),
        serde_json::json!({ PLUGIN_KEY_ICON: r#"<path onclick="alert(1)"/>"# }).to_string(),
    )
    .unwrap();
    d.seed_identity(&meta).unwrap();
    assert_eq!(
        d.identity().icon.as_deref(),
        Some(r#"<circle cx="12" cy="12" r="10"/>"#),
        "manifest 非法图标被合法出厂声明替换"
    );

    let other = tempfile::TempDir::new().unwrap();
    let other = dir_at(other.path());
    other
        .seed_identity(&PluginMeta::new("demo", "演示").with_icon("agent"))
        .unwrap();
    assert!(!other
        .read_manifest()
        .unwrap()
        .unwrap()
        .contains_key(PLUGIN_KEY_ICON));
}

/// 插件保存配置的保留键路径也不能把非法图标带回 manifest。
#[test]
fn saving_config_sanitizes_carried_icon() {
    let tmp = tempfile::TempDir::new().unwrap();
    let d = dir_at(tmp.path());
    std::fs::write(
        d.config_path(),
        serde_json::json!({ PLUGIN_KEY_ICON: r#"<path href="javascript:alert(1)"/>"# }).to_string(),
    )
    .unwrap();
    d.save(&json!({ "port": 8080 })).unwrap();
    assert!(!d
        .read_manifest()
        .unwrap()
        .unwrap()
        .contains_key(PLUGIN_KEY_ICON));
}

struct TestConfigMount {
    file: PluginConfigFile,
    config: RwLock<Value>,
}

fn config_mount_at(tmp: &Path) -> TestConfigMount {
    TestConfigMount {
        file: PluginConfigFile::new(dir_at(tmp), "测试配置", definition()),
        config: RwLock::new(json!({ "port": 8080, "api_key": "secret" })),
    }
}

fn config_ctx(caller: Option<VdfsCaller>) -> std::sync::Arc<dyn PluginInvokeRequest> {
    let host: std::sync::Arc<dyn PluginInvokeRequest> =
        std::sync::Arc::new(crate::kernel::plugin::PluginSimpleRequest::new(None, None));
    if let Some(caller) = caller {
        host.set(VDFS_CALLER, caller);
    }
    host
}

/// owner 插件的 route vdfs 四个动作（与 `PluginConfigFile` 文档注释同形）：
/// 元数据分支（list / stat）全开放，正文分支（read / write）要求管理面调用者。
async fn config_mount_dispatch(
    mount: &TestConfigMount,
    ctx: &std::sync::Arc<dyn PluginInvokeRequest>,
    path: &str,
    payload: impl IntoPayload,
) -> PluginInvokeResponse<PluginPayload> {
    let sub = ctx.fork();
    sub.set_payload(payload).unwrap();
    match sub.payload_key().as_deref() {
        // 读一次给齐三面：根给自述 + 子项，配置文件给自述 + 正文。
        Some(vdfs_read::ACTION_KEY) => {
            let req: vdfs_read::Request = sub.payload().unwrap_or_default();
            if path.is_empty() {
                let node = VdfsNode::dir("", "配置", VdfsAccess::LIST);
                let caps = node.access;
                let mut out = vdfs_read::Response::at(String::new(), node);
                if req.wants(vdfs_read::Face::Children, caps) {
                    out.children = Some(vdfs_read::Children::of(vec![VdfsItem::new(
                        mount.file.node(),
                    )]));
                }
                return respond(&out);
            }
            let node = mount.file.node();
            let caps = node.access;
            let mut out = vdfs_read::Response::at(path, node);
            if req.wants(vdfs_read::Face::Body, caps) {
                if sub.get(VDFS_CALLER) != Some(VdfsCaller::Manager) {
                    return Err(VdfsError::Forbidden("配置正文仅管理面可读".into()).into());
                }
                out.body = Some(vdfs_read::Body::of(mount.file.read(&mount.config).await?));
            }
            respond(&out)
        }
        Some(vdfs_write::Request::ACTION_KEY) => {
            if sub.get(VDFS_CALLER) != Some(VdfsCaller::Manager) {
                return Err(VdfsError::Forbidden("配置正文仅管理面可写".into()).into());
            }
            let req: vdfs_write::Request = sub.payload()?;
            respond(&mount.file.apply(&mount.config, &req.content).await?)
        }
        _ => Err(VdfsError::not_found(format!("未知动作：{path}")).into()),
    }
}

#[tokio::test]
async fn config_body_requires_manager_but_metadata_stays_visible() {
    let tmp = tempfile::TempDir::new().unwrap();
    let mount = config_mount_at(tmp.path());

    for caller in [None, Some(VdfsCaller::Model)] {
        let ctx = config_ctx(caller);
        let listed = payload_as::<vdfs_read::Response>(
            config_mount_dispatch(&mount, &ctx, "", vdfs_read::Request::children_only())
                .await
                .unwrap(),
        )
        .unwrap()
        .children
        .expect("根要给子项面")
        .items;
        assert_eq!(listed[0].node.name, PLUGIN_FILE);
        assert!(
            config_mount_dispatch(&mount, &ctx, "", vdfs_read::ACTION_KEY)
                .await
                .is_ok()
        );
        let read = config_mount_dispatch(&mount, &ctx, PLUGIN_FILE, vdfs_read::ACTION_KEY).await;
        assert!(matches!(read, Err(PluginError::Forbidden(_))), "{read:?}");
        let write = config_mount_dispatch(
            &mount,
            &ctx,
            PLUGIN_FILE,
            vdfs_write::Request {
                content: VdfsContent::text(r#"{"port": 1}"#),
            },
        )
        .await;
        assert!(matches!(write, Err(PluginError::Forbidden(_))), "{write:?}");
    }
    assert_eq!(
        *mount.config.read().await,
        json!({ "port": 8080, "api_key": "secret" })
    );

    let manager = config_ctx(Some(VdfsCaller::Manager));
    let content = payload_as::<vdfs_read::Response>(
        config_mount_dispatch(&mount, &manager, PLUGIN_FILE, vdfs_read::ACTION_KEY)
            .await
            .unwrap(),
    )
    .unwrap()
    .body
    .expect("管理面读配置要给正文面")
    .content;
    assert!(content.text.unwrap().contains("secret"));
    let written = payload_as::<vdfs_write::Response>(
        config_mount_dispatch(
            &mount,
            &manager,
            PLUGIN_FILE,
            vdfs_write::Request {
                content: VdfsContent::text(r#"{"port": 9090}"#),
            },
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert!(!written.created);
    assert_eq!(*mount.config.read().await, json!({ "port": 9090 }));
}

/// 插件写自己的配置**不得冲掉身份与装配位**——它们不是配置
///
/// 否则「在设置页保存一次配置」就等于把停用的插件启用了，或把用户改过的标题
/// 还原成出厂值。
#[test]
fn saving_config_preserves_identity_and_enabled() {
    let tmp = tempfile::TempDir::new().unwrap();
    let d = dir_at(tmp.path());

    #[derive(serde::Serialize, serde::Deserialize, Default, PartialEq, Debug)]
    struct C {
        #[serde(default)]
        port: u32,
    }

    d.ensure_manifest().unwrap();
    d.seed_identity(&PluginMeta::new("demo", "演示").with_version("1.2.0"))
        .unwrap();
    d.set_enabled(false).unwrap();

    d.save(&C { port: 8080 }).unwrap();

    assert_eq!(d.identity().title, "演示", "身份随写保留");
    assert_eq!(d.identity().version.as_deref(), Some("1.2.0"));
    assert!(!d.enabled(), "装配位随写保留");
    assert_eq!(d.load::<C>().unwrap(), Some(C { port: 8080 }));
}
