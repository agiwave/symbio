//! `plugin.rs` 的单元测试（model Provider 的 VDFS 行为与启动加载）。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`，见 `CONTRIBUTING.md`）：
//! `plugin.rs` 只保留生产代码，测试全部放本文件。

use super::*;
use crate::model_providers::ModelPricing;
use crate::round::ModelUsage;
use crate::PLUGIN_ID_MODEL;
use symbio_plugin_api::{
    action_call, payload_as, IntoPayload, PluginInvokeRequest, PluginInvokeResponse, PluginPayload,
};

fn caller_ctx(caller: Option<symbio_plugin_api::VdfsCaller>) -> Arc<dyn PluginInvokeRequest> {
    let ctx: Arc<dyn PluginInvokeRequest> =
        Arc::new(symbio_plugin_api::PluginSimpleRequest::new(None, None));
    if let Some(caller) = caller {
        ctx.set(symbio_plugin_api::VDFS_CALLER, caller);
    }
    ctx
}

fn manager_ctx() -> Arc<dyn PluginInvokeRequest> {
    caller_ctx(Some(symbio_plugin_api::VdfsCaller::Manager))
}

/// 以「地址 + Action」发起一次 vdfs 子调用（与生产侧 `action_call` 助手同通道）。
async fn vdfs(
    plugin: &ModelPlugin,
    ctx: &Arc<dyn PluginInvokeRequest>,
    path: &str,
    payload: impl IntoPayload,
) -> PluginInvokeResponse<PluginPayload> {
    let plugin: Arc<dyn symbio_plugin_api::Plugin> = Arc::new(plugin.clone());
    action_call(&plugin, path, payload, ctx).await
}

/// 路径末段才是 id：`<根>/model/<id>.model` 与裸 `<id>` 同解
#[test]
fn id_of_strips_presentation_extension() {
    assert_eq!(ModelPlugin::id_of("openai-1"), "openai-1");
    assert_eq!(ModelPlugin::id_of("openai-1.model"), "openai-1");
    assert_eq!(ModelPlugin::id_of("a/b/openai-1.model"), "openai-1");
}

#[test]
fn config_adr_is_owner_produced_and_only_owner_parses_it() {
    assert_eq!(
        config_adr("openai-1"),
        symbio_platform::vap_addr!("model/openai-1")
    );
    assert_eq!(
        config_id_of(symbio_platform::vap_addr!("model/openai-1")),
        Some("openai-1".to_string())
    );
    assert_eq!(config_id_of("openai-1"), None);
    assert_eq!(
        config_id_of(symbio_platform::vap_addr!("sandbox/openai-1")),
        None
    );
    assert_eq!(
        config_id_of(symbio_platform::vap_addr!("model/openai-1/extra")),
        None
    );
}

/// 新建的最小清单必须带 `skip_validation`：此时用户还没填 key / base，
/// 走连接校验必然失败（新建态不该被校验挡住）。
#[test]
fn new_manifest_skips_validation() {
    let v = ModelPlugin::default().new_manifest("p1", "p1");
    assert_eq!(v.get("id").and_then(|x| x.as_str()), Some("p1"));
    assert_eq!(
        v.get("skip_validation").and_then(|x| x.as_bool()),
        Some(true)
    );
}

fn sample() -> ModelProviderConfig {
    ModelProviderConfig {
        id: "openai-1".into(),
        name: "我的 OpenAI".into(),
        provider: "openai".into(),
        api_base: "https://api.openai.com/v1".into(),
        model: "gpt-4o".into(),
        ..Default::default()
    }
}

/// `sample()` 的 JSON 形态（落盘原文 / 前端下发的 manifest 都是这个形状）
fn sample_value() -> Value {
    serde_json::to_value(sample()).unwrap()
}

/// 呈现差异（标题 / 副标题 / 状态 / 详情定义）都落在节点上，
/// 且 `ext = form` 时 `schema` 必须随节点下发——否则前端渲染不出表单。
#[test]
fn node_carries_presentation_differential() {
    let n = node_of(&sample(), Some(123));
    assert_eq!(n.name, "openai-1");
    assert_eq!(n.title, "我的 OpenAI");
    assert_eq!(n.seg(), Some(PLUGIN_ID_MODEL));
    assert_eq!(n.ext.as_deref(), Some(VDFS_EXT_FORM));
    assert_eq!(n.status, VDFS_STATUS_ACTIVE);
    assert_eq!(n.description.as_deref(), Some("gpt-4o"));
    assert_eq!(n.updated_at, Some(123));
    assert!(n.schema.is_some(), "详情定义必须随节点下发");
    // 停用态映射成 disabled（机制只看 status 字符串，不看 kind）
    let mut off = sample();
    off.enabled = false;
    assert_eq!(node_of(&off, None).status, VDFS_STATUS_DISABLED);
}

/// 清单缺 `id` 时以磁盘段名补全；写入时地址身份覆盖请求中的旧 id
#[test]
fn config_of_falls_back_to_the_path_segment() {
    let bare = serde_json::json!({
        "provider": "openai",
        "api_base": "https://api.openai.com/v1",
        "model": "gpt-4o",
    })
    .to_string();
    let p = config_of("seg-1", &bare).expect("补 id 后应解析成功");
    assert_eq!(p.id, "seg-1");
    // `name` 的 serde 缺省是 "Default"；显式空串才回落磁盘段名
    assert_eq!(p.name, "Default");
    let blank = serde_json::json!({
        "provider": "openai",
        "api_base": "https://api.openai.com/v1",
        "api_key": null,
        "model": "gpt-4o",
        "name": "",
    })
    .to_string();
    assert_eq!(config_of("seg-2", &blank).unwrap().name, "seg-2");
    let full = serde_json::to_string(&sample()).unwrap();
    assert_eq!(config_of("other", &full).unwrap().id, "other");
    assert_eq!(config_of("other", &full).unwrap().name, "我的 OpenAI");
    // 坏清单不是配置：不产出节点（列表宁可少一项）
    assert!(config_of("x", "not json").is_none());
    // 写入路径同样补 id（否则「编辑已有 Provider 保存」必报 missing field `id`）
    assert_eq!(
        with_id(&serde_json::json!({ "provider": "openai" }), "p9")
            .get("id")
            .and_then(|v| v.as_str()),
        Some("p9")
    );
    assert_eq!(
        with_id(&sample_value(), "p9")
            .get("id")
            .and_then(|v| v.as_str()),
        Some("p9"),
        "地址身份覆盖请求中的 id"
    );
}

/// 内存镜像是 `list` 的唯一来源：灌进去的条目才列得出来
#[tokio::test]
async fn list_comes_from_the_memory_mirror() {
    let plugin = ModelPlugin::default();
    let ctx = caller_ctx(None);
    assert!(symbio_plugin_api::vdfs_list_items(
        vdfs(&plugin, &ctx, "", vdfs_read::Request::children_only())
            .await
            .unwrap()
    )
    .unwrap()
    .is_empty());

    plugin
        .entries
        .set("openai-1", serde_json::to_string(&sample()).unwrap());
    // 坏条目降级：列不出来，而不是列一个空壳
    plugin.entries.set("broken", "}}}");
    let nodes: Vec<VdfsNode> = symbio_plugin_api::vdfs_list_items(
        vdfs(&plugin, &ctx, "", vdfs_read::Request::children_only())
            .await
            .unwrap(),
    )
    .unwrap()
    .into_iter()
    .map(|it| it.node)
    .collect();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].name, "openai-1");
    assert_eq!(nodes[0].title, "我的 OpenAI");
    // 叶子资源没有子项；而且这个条目只在内存镜像里（没落物理文件），按地址读
    // 是 NotFound——两条都不是「读出空清单」。
    assert!(
        vdfs(
            &plugin,
            &ctx,
            "openai-1",
            vdfs_read::Request::children_only()
        )
        .await
        .is_err(),
        "叶子资源无子项"
    );
}

/// 「点新建」必须直接进入该类型的详情页（用户第 1 / 2 点）。
///
/// 类型清单里的 `ext` 是**呈现扩展名**（`model`——`id_of` 按它剥地址后缀），
/// 而落成后的节点 `ext = form`。两者不同，所以类型必须显式声明：
///
/// - `node_ext` = 落成后的渲染器键（漏了它，草稿详情页落到 `fallback` 兜底，
///   而不是同一张表单）；
/// - `schema`    = 表单定义（没有它，`form` 渲染器渲染不出任何字段）。
#[tokio::test]
async fn new_type_declares_the_landing_detail() {
    // 「根下可新建类型」挂在**根节点自己的自述**上（不在同步的 `PluginMeta` 上）：
    // 走 key-only `vdfs.read`，与更深层节点同一条通道（`VdfsNode::new_type`）。
    let root = symbio_plugin_api::vdfs_node_of(
        vdfs(
            &ModelPlugin::default(),
            &manager_ctx(),
            "",
            vdfs_read::ACTION_KEY,
        )
        .await
        .unwrap(),
    )
    .expect("根节点自述");
    let t = root.new_type.expect("根下可新建「模型」");
    assert_eq!(t.ext, PLUGIN_ID_MODEL, "呈现扩展名不变：id_of 仍按它剥后缀");
    assert_eq!(
        t.node_ext.as_deref(),
        Some(VDFS_EXT_FORM),
        "草稿必须与落成后用同一个渲染器"
    );
    assert!(t.schema.is_some(), "没有 schema，表单渲染不出任何字段");
}

/// 无名字新建 = 写挂载点目录自身：id 由本插件生成（用户第 3 点）。
///
/// 目录自身没有可覆盖的目标 ⇒ 必须带 `create` 意图；带了就必须**建得出来**，
/// 不能像原先那样一律 `Invalid("不支持在挂载根上写入")`——那会让「点新建 → 在
/// 详情页填好 → 保存」在 model 这一栏永远失败（前端只能停在草稿上）。
#[test]
fn nameless_write_generates_an_id() {
    // 有名字：末段即 id（呈现扩展名由 `id_of` 剥掉）
    assert_eq!(
        ModelPlugin::resolve_id("openai-1.model", false).unwrap(),
        "openai-1"
    );
    // 无名字又没有 create 意图 → 明确报错，而不是静默建一个
    assert!(
        ModelPlugin::resolve_id("", false).is_err(),
        "目录自身没有可覆盖的目标，必须显式表达 create 意图"
    );
    // 无名字 + create → 生成带前缀、定长、安全的 id
    let id = ModelPlugin::resolve_id("", true).unwrap();
    assert!(id.starts_with("model-"), "带类别前缀便于人读：{id}");
    assert_eq!(id.len(), "model-".len() + 8, "随机段定长：{id}");
}

/// `load_from_storage` 的唯一来源是**本插件自己目录**下的条目：
/// 注册表与内存镜像一次填满，显式默认指针来自 PLUGIN.yml，有效默认按启用项回落。
#[tokio::test]
async fn load_fills_registry_and_mirror_from_its_own_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = ModelPlugin::new(
        ModelProvidersConfig::default(),
        PluginDir::at(tmp.path().join("model"), "model"),
    );
    let store = plugin.store();
    let mut stored = sample_value();
    stored["future_extension"] = json!({ "keep": true });
    store
        .write_text("openai-1", &serde_json::to_string_pretty(&stored).unwrap())
        .await
        .unwrap();
    // 坏条目：跳过而不是让整批加载失败
    store.write_text("broken", "}}}").await.unwrap();

    let ctx: std::sync::Arc<dyn symbio_plugin_api::PluginInvokeRequest> =
        std::sync::Arc::new(symbio_plugin_api::PluginSimpleRequest::new(None, None));
    plugin.load_from_storage(&ctx).await;

    assert_eq!(plugin.entries.ids(), vec!["openai-1".to_string()]);
    let providers = plugin.providers.read().await;
    assert_eq!(providers.providers.len(), 1);
    assert!(providers.default_provider_id.is_none());
    assert_eq!(
        providers.resolve(None).map(|provider| provider.id.as_str()),
        Some("openai-1")
    );
}

async fn load_storage(plugin: &ModelPlugin) {
    let ctx: std::sync::Arc<dyn symbio_plugin_api::PluginInvokeRequest> =
        std::sync::Arc::new(symbio_plugin_api::PluginSimpleRequest::new(None, None));
    plugin.load_from_storage(&ctx).await;
}

/// 显式默认指针不会因停用、删除而改写；有效默认与重建后的重启结果一致。
#[tokio::test]
async fn default_fallback_is_stable_across_disable_delete_recreate_and_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = PluginDir::at(tmp.path().join("model"), "model");
    dir.save(&ModelConfig {
        default_provider_id: Some("a-provider".into()),
    })
    .unwrap();
    for id in ["a-provider", "b-provider"] {
        let mut value = sample_value();
        value["id"] = json!(id);
        std::fs::create_dir_all(dir.dir().join(id)).unwrap();
        std::fs::write(
            dir.dir().join(id).join("provider.json"),
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap();
    }
    let config = dir.load::<ModelConfig>().unwrap().unwrap();
    let plugin = ModelPlugin::new(
        ModelProvidersConfig {
            default_provider_id: config.default_provider_id,
            ..Default::default()
        },
        dir.clone(),
    );
    load_storage(&plugin).await;
    let ctx = manager_ctx();

    vdfs(
        &plugin,
        &ctx,
        "a-provider",
        vdfs_write::Request {
            content: VdfsContent::text(
                json!({ "enabled": false, "skip_validation": true }).to_string(),
            ),
        },
    )
    .await
    .unwrap();
    let providers = plugin.providers.read().await;
    assert_eq!(providers.default_provider_id.as_deref(), Some("a-provider"));
    assert_eq!(
        providers.resolve(None).map(|provider| provider.id.as_str()),
        Some("b-provider")
    );
    drop(providers);

    vdfs(
        &plugin,
        &ctx,
        "a-provider",
        vdfs_delete::Request { recursive: false },
    )
    .await
    .unwrap();
    let providers = plugin.providers.read().await;
    assert_eq!(providers.default_provider_id.as_deref(), Some("a-provider"));
    assert_eq!(
        providers.resolve(None).map(|provider| provider.id.as_str()),
        Some("b-provider")
    );
    drop(providers);

    let mut recreated = sample_value();
    recreated["id"] = json!("a-provider");
    recreated["skip_validation"] = json!(true);
    vdfs(
        &plugin,
        &ctx,
        "a-provider",
        vdfs_write::Request {
            content: VdfsContent::text(serde_json::to_string(&recreated).unwrap()),
        },
    )
    .await
    .unwrap();
    let nodes = plugin.mirrored_nodes().await;
    for node in nodes {
        let expected = node.name == "a-provider";
        assert_eq!(node.attributes["is_default"], json!(expected));
    }

    let restarted = ModelPlugin::new(
        ModelProvidersConfig {
            default_provider_id: dir
                .load::<ModelConfig>()
                .unwrap()
                .unwrap()
                .default_provider_id,
            ..Default::default()
        },
        dir.clone(),
    );
    load_storage(&restarted).await;
    let providers = restarted.providers.read().await;
    assert_eq!(providers.default_provider_id.as_deref(), Some("a-provider"));
    assert_eq!(
        providers.resolve(None).map(|provider| provider.id.as_str()),
        Some("a-provider")
    );
    assert_eq!(
        dir.load::<ModelConfig>()
            .unwrap()
            .unwrap()
            .default_provider_id
            .as_deref(),
        Some("a-provider")
    );
}

/// 加载、保存、删除与显式默认动作必须加入同一个资源 mutation lock。
#[tokio::test]
async fn cross_entry_operations_wait_for_the_resource_mutation_lock() {
    use std::time::Duration;
    use tokio::time::timeout;

    let tmp = tempfile::tempdir().unwrap();
    let dir = PluginDir::at(tmp.path().join("model"), "model");
    let plugin = ModelPlugin::new(ModelProvidersConfig::default(), dir);
    for id in ["a-provider", "b-provider"] {
        let mut value = sample_value();
        value["id"] = json!(id);
        plugin
            .store()
            .write_text(id, &serde_json::to_string_pretty(&value).unwrap())
            .await
            .unwrap();
    }
    load_storage(&plugin).await;
    let guard = plugin.store().mutation_guard().await;

    let mut loading = {
        let plugin = plugin.clone();
        tokio::spawn(async move { load_storage(&plugin).await })
    };
    let mut saving = {
        let plugin = plugin.clone();
        let ctx = manager_ctx();
        tokio::spawn(async move {
            vdfs(
                &plugin,
                &ctx,
                "b-provider",
                vdfs_write::Request {
                    content: VdfsContent::text(
                        json!({ "name": "并发保存", "skip_validation": true }).to_string(),
                    ),
                },
            )
            .await
        })
    };
    let mut deleting = {
        let plugin = plugin.clone();
        let ctx = manager_ctx();
        tokio::spawn(async move {
            vdfs(
                &plugin,
                &ctx,
                "a-provider",
                vdfs_delete::Request { recursive: false },
            )
            .await
        })
    };
    let mut setting_default = {
        let plugin = plugin.clone();
        let ctx = manager_ctx();
        tokio::spawn(async move {
            vdfs(
                &plugin,
                &ctx,
                "b-provider",
                crate::actions::set_default::ACTION_KEY,
            )
            .await
        })
    };

    assert!(timeout(Duration::from_millis(50), &mut loading)
        .await
        .is_err());
    assert!(timeout(Duration::from_millis(50), &mut saving)
        .await
        .is_err());
    assert!(timeout(Duration::from_millis(50), &mut deleting)
        .await
        .is_err());
    assert!(timeout(Duration::from_millis(50), &mut setting_default)
        .await
        .is_err());
    drop(guard);
    loading.await.unwrap();
    saving.await.unwrap().unwrap();
    deleting.await.unwrap().unwrap();
    setting_default.await.unwrap().unwrap();
    assert_eq!(
        plugin.providers.read().await.default_provider_id.as_deref(),
        Some("b-provider")
    );
}

/// 编辑保存是补丁：隐藏字段、未知扩展与现有密钥不被空值抹掉。
#[tokio::test]
async fn write_patches_existing_provider_without_erasing_hidden_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = ModelPlugin::new(
        ModelProvidersConfig::default(),
        PluginDir::at(tmp.path().join("model"), "model"),
    );
    let mut stored = sample_value();
    stored["id"] = json!("wrong-old-id");
    stored["api_key"] = json!("test-only-secret");
    stored["timeout_secs"] = json!(17);
    stored["reasoning"] = json!({ "effort": "high" });
    stored["future_extension"] = json!({ "keep": true });
    plugin
        .store()
        .write_text("openai-1", &serde_json::to_string_pretty(&stored).unwrap())
        .await
        .unwrap();

    let response = vdfs(
        &plugin,
        &manager_ctx(),
        "openai-1",
        vdfs_write::Request {
            content: VdfsContent::text(
                json!({
                    "id": "wrong-new-id",
                    "name": "改名",
                    "api_key": null,
                    "skip_validation": true,
                    "is_default": true
                })
                .to_string(),
            ),
        },
    )
    .await
    .unwrap();
    assert!(
        !payload_as::<vdfs_write::Response>(response)
            .unwrap()
            .created
    );

    let saved: Value =
        serde_json::from_str(&plugin.store().read_text("openai-1").await.unwrap()).unwrap();
    assert_eq!(saved["id"], json!("openai-1"));
    assert_eq!(saved["name"], json!("改名"));
    assert_eq!(saved["api_key"], json!("test-only-secret"));
    assert_eq!(saved["timeout_secs"], json!(17));
    assert_eq!(saved["reasoning"], json!({ "effort": "high" }));
    assert_eq!(saved["future_extension"], json!({ "keep": true }));
    assert!(saved.get("skip_validation").is_none());
    assert!(saved.get("is_default").is_none());
}

#[tokio::test]
async fn failed_provider_write_keeps_registry_and_mirror_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = PluginDir::at(tmp.path().join("model"), "model");
    let plugin = ModelPlugin::new(ModelProvidersConfig::default(), dir.clone());
    let original = serde_json::to_string_pretty(&sample_value()).unwrap();
    plugin
        .store()
        .write_text("openai-1", &original)
        .await
        .unwrap();
    let provider: crate::model_providers::ModelProviderConfig =
        serde_json::from_str(&original).unwrap();
    plugin
        .publish_uploaded("openai-1", &provider, &original)
        .await;

    let manifest = dir.dir().join("openai-1").join("provider.json");
    std::fs::remove_file(&manifest).unwrap();
    std::fs::create_dir(&manifest).unwrap();
    let failed = vdfs(
        &plugin,
        &manager_ctx(),
        "openai-1",
        vdfs_write::Request {
            content: VdfsContent::text(
                json!({ "name": "不应发布", "skip_validation": true }).to_string(),
            ),
        },
    )
    .await;

    assert!(failed.is_err());
    assert_eq!(
        plugin.providers.read().await.providers["openai-1"].name,
        "我的 OpenAI"
    );
    assert_eq!(
        plugin.entries.get("openai-1").as_deref(),
        Some(original.as_str())
    );
}

#[tokio::test]
async fn save_action_skips_connection_without_persisting_control_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = ModelPlugin::new(
        ModelProvidersConfig::default(),
        PluginDir::at(tmp.path().join("model"), "model"),
    );
    let mut stored = sample_value();
    stored["api_key"] = json!("test-only-secret");
    stored["future_extension"] = json!({ "keep": true });
    plugin
        .store()
        .write_text("openai-1", &serde_json::to_string_pretty(&stored).unwrap())
        .await
        .unwrap();

    let result = payload_as::<symbio_plugin_api::action::Outcome>(
        vdfs(
            &plugin,
            &manager_ctx(),
            "openai-1",
            crate::actions::save::Request {
                payload: Some(json!({
                    "fields": {
                        "name": "离线配置",
                        "api_base": "http://127.0.0.1:1/v1",
                        "api_key": null,
                        "is_default": true
                    },
                    "skip_validation": true
                })),
            },
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert!(result.ok);
    assert_eq!(
        result.data.as_ref().and_then(|d| d.get("adr")),
        Some(&json!(config_adr("openai-1")))
    );

    let saved: Value =
        serde_json::from_str(&plugin.store().read_text("openai-1").await.unwrap()).unwrap();
    assert_eq!(saved["name"], json!("离线配置"));
    assert_eq!(saved["api_key"], json!("test-only-secret"));
    assert_eq!(saved["future_extension"], json!({ "keep": true }));
    assert!(saved.get("skip_validation").is_none());
    assert!(saved.get("is_default").is_none());
    assert_eq!(
        plugin.providers.read().await.providers["openai-1"].name,
        "离线配置"
    );
}

/// 连接测试消费当前草稿；失败结果不改变磁盘配置。
#[tokio::test]
async fn test_action_validates_the_draft_without_saving_it() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = ModelPlugin::new(
        ModelProvidersConfig::default(),
        PluginDir::at(tmp.path().join("model"), "model"),
    );
    let original = serde_json::to_string_pretty(&sample_value()).unwrap();
    plugin
        .store()
        .write_text("openai-1", &original)
        .await
        .unwrap();

    let result = payload_as::<symbio_plugin_api::action::Outcome>(
        vdfs(
            &plugin,
            &manager_ctx(),
            "openai-1",
            vdfs_test::Request {
                payload: Some(json!({ "api_protocol": "not-a-protocol" })),
            },
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert!(!result.ok);
    assert!(result.message.contains("not-a-protocol"));
    assert_eq!(
        plugin.store().read_text("openai-1").await.unwrap(),
        original
    );
}

#[tokio::test]
async fn draft_test_action_validates_without_creating_an_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = ModelPlugin::new(
        ModelProvidersConfig::default(),
        PluginDir::at(tmp.path().join("model"), "model"),
    );
    let mut draft = sample_value();
    draft["api_protocol"] = serde_json::json!("not-a-protocol");

    let result = payload_as::<symbio_plugin_api::action::Outcome>(
        vdfs(
            &plugin,
            &manager_ctx(),
            "",
            vdfs_test::Request {
                payload: Some(draft),
            },
        )
        .await
        .unwrap(),
    )
    .unwrap();

    assert!(!result.ok);
    assert!(result.message.contains("not-a-protocol"));
    assert!(plugin.store().entries().await.unwrap().is_empty());
    assert!(plugin.providers.read().await.providers.is_empty());
}

#[tokio::test]
async fn test_action_reports_tested_model_protocol_and_latency() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut chunk = [0_u8; 1024];
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let read = socket.read(&mut chunk).await.unwrap();
            assert!(read > 0);
            request.extend_from_slice(&chunk[..read]);
        }
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
            )
            .await
            .unwrap();
    });

    let tmp = tempfile::tempdir().unwrap();
    let plugin = ModelPlugin::new(
        ModelProvidersConfig::default(),
        PluginDir::at(tmp.path().join("model"), "model"),
    );
    let mut draft = sample_value();
    draft["api_base"] = json!(format!("http://{addr}/v1"));
    draft["api_protocol"] = json!("openai_chat");
    let result = payload_as::<symbio_plugin_api::action::Outcome>(
        vdfs(
            &plugin,
            &manager_ctx(),
            "",
            vdfs_test::Request {
                payload: Some(draft),
            },
        )
        .await
        .unwrap(),
    )
    .unwrap();

    server.await.unwrap();
    assert!(result.ok, "{}", result.message);
    assert!(result.message.contains("gpt-4o · openai_chat"));
    assert!(result.message.contains("ms"));
    let data = result.data.unwrap();
    assert_eq!(data["model"], json!("gpt-4o"));
    assert_eq!(data["api_protocol"], json!("openai_chat"));
    assert!(data["elapsed_ms"].is_u64());
    assert!(plugin.store().entries().await.unwrap().is_empty());
}

/// 默认动作先持久化再发布；停用项不能成为默认。
#[tokio::test]
async fn set_default_persists_before_publishing_and_rejects_disabled() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = PluginDir::at(tmp.path().join("model"), "model");
    let plugin = ModelPlugin::new(ModelProvidersConfig::default(), dir.clone());
    for id in ["a-provider", "b-provider", "c-provider"] {
        let mut value = sample_value();
        value["id"] = json!(id);
        value["enabled"] = json!(id != "a-provider");
        plugin
            .store()
            .write_text(id, &serde_json::to_string_pretty(&value).unwrap())
            .await
            .unwrap();
    }

    let rejected = vdfs(
        &plugin,
        &manager_ctx(),
        "a-provider",
        crate::actions::set_default::ACTION_KEY,
    )
    .await;
    assert!(rejected.is_err());
    assert!(plugin.providers.read().await.default_provider_id.is_none());

    let result = payload_as::<symbio_plugin_api::action::Outcome>(
        vdfs(
            &plugin,
            &manager_ctx(),
            "b-provider",
            crate::actions::set_default::ACTION_KEY,
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert!(result.ok);
    assert_eq!(
        dir.load::<ModelConfig>()
            .unwrap()
            .unwrap()
            .default_provider_id
            .as_deref(),
        Some("b-provider")
    );
    assert_eq!(
        plugin.providers.read().await.default_provider_id.as_deref(),
        Some("b-provider")
    );

    let config_path = dir.dir().join("PLUGIN.yml");
    std::fs::remove_file(&config_path).unwrap();
    std::fs::create_dir(&config_path).unwrap();
    let failed = vdfs(
        &plugin,
        &manager_ctx(),
        "c-provider",
        crate::actions::set_default::ACTION_KEY,
    )
    .await;
    assert!(failed.is_err());
    assert_eq!(
        plugin.providers.read().await.default_provider_id.as_deref(),
        Some("b-provider")
    );
}

/// 默认标记属于节点状态：切换默认后镜像节点属性必须反映新默认。
///
/// 变更广播是直投总线（`vdfs_notify_change`），provider 不持订阅表；
/// 投递行为由 `symbio-plugin-event_bus` 的 `bus.test.rs` 钉住，
/// 本用例只钉状态语义（默认切换后镜像属性正确）。
#[tokio::test]
async fn set_default_updates_mirrored_nodes() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = ModelPlugin::new(
        ModelProvidersConfig::default(),
        PluginDir::at(tmp.path(), "model"),
    );
    for id in ["a-default", "b-default"] {
        let mut value = sample_value();
        value["id"] = json!(id);
        plugin
            .store()
            .write_text(id, &serde_json::to_string_pretty(&value).unwrap())
            .await
            .unwrap();
    }
    load_storage(&plugin).await;

    let ctx = manager_ctx();
    vdfs(
        &plugin,
        &ctx,
        "b-default",
        crate::actions::set_default::ACTION_KEY,
    )
    .await
    .unwrap();

    for node in plugin.mirrored_nodes().await {
        assert_eq!(
            node.attributes["is_default"],
            json!(node.name == "b-default")
        );
    }
}

/// 通用读取只返回脱敏投影，磁盘上的执行凭据不被改写。
#[tokio::test]
async fn read_redacts_api_key_without_touching_storage() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = ModelPlugin::new(
        ModelProvidersConfig::default(),
        PluginDir::at(tmp.path().join("model"), "model"),
    );
    let mut stored = sample_value();
    stored["api_key"] = json!("test-only-secret");
    stored["api_base"] = json!("https://user:password@example.com/v1?token=query-secret#fragment");
    stored["future_extension"] = json!({ "keep": true });
    let original = serde_json::to_string_pretty(&stored).unwrap();
    plugin
        .store()
        .write_text("openai-1", &original)
        .await
        .unwrap();

    let content = symbio_plugin_api::vdfs_body_of(
        vdfs(
            &plugin,
            &caller_ctx(Some(symbio_plugin_api::VdfsCaller::Model)),
            "openai-1",
            vdfs_read::ACTION_KEY,
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let projected: Value = serde_json::from_str(content.as_text().unwrap()).unwrap();
    assert_eq!(projected["api_key"], Value::Null);
    assert_eq!(projected["api_base"], json!("https://example.com/v1"));
    assert_eq!(projected["future_extension"], json!({ "keep": true }));
    assert_eq!(
        plugin.store().read_text("openai-1").await.unwrap(),
        original
    );
}

#[tokio::test]
async fn saving_projected_endpoint_preserves_credentials_until_the_url_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = ModelPlugin::new(
        ModelProvidersConfig::default(),
        PluginDir::at(tmp.path().join("model"), "model"),
    );
    let mut stored = sample_value();
    stored["api_key"] = json!("test-only-secret");
    stored["api_base"] = json!("https://user:password@example.com/v1?token=query-secret#fragment");
    plugin
        .store()
        .write_text("openai-1", &serde_json::to_string_pretty(&stored).unwrap())
        .await
        .unwrap();

    let content = symbio_plugin_api::vdfs_body_of(
        vdfs(
            &plugin,
            &caller_ctx(Some(symbio_plugin_api::VdfsCaller::Model)),
            "openai-1",
            vdfs_read::ACTION_KEY,
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let mut projected: Value = serde_json::from_str(content.as_text().unwrap()).unwrap();
    projected["name"] = json!("改名但保留端点凭据");
    projected["skip_validation"] = Value::Bool(true);
    vdfs(
        &plugin,
        &manager_ctx(),
        "openai-1",
        vdfs_write::Request {
            content: VdfsContent::text(projected.to_string()),
        },
    )
    .await
    .unwrap();
    let saved: Value =
        serde_json::from_str(&plugin.store().read_text("openai-1").await.unwrap()).unwrap();
    assert_eq!(saved["api_key"], "test-only-secret");
    assert_eq!(saved["api_base"], stored["api_base"]);

    let mut changed = saved;
    changed["api_base"] = json!("https://new.example/v2");
    changed["skip_validation"] = Value::Bool(true);
    vdfs(
        &plugin,
        &manager_ctx(),
        "openai-1",
        vdfs_write::Request {
            content: VdfsContent::text(changed.to_string()),
        },
    )
    .await
    .unwrap();
    let saved: Value =
        serde_json::from_str(&plugin.store().read_text("openai-1").await.unwrap()).unwrap();
    assert_eq!(saved["api_base"], "https://new.example/v2");
}

#[tokio::test]
async fn provider_mutations_require_a_trusted_manager() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = ModelPlugin::new(
        ModelProvidersConfig::default(),
        PluginDir::at(tmp.path().join("model"), "model"),
    );
    let original = serde_json::to_string_pretty(&sample_value()).unwrap();
    plugin
        .store()
        .write_text("openai-1", &original)
        .await
        .unwrap();

    for caller in [None, Some(symbio_plugin_api::VdfsCaller::Model)] {
        let ctx = caller_ctx(caller);
        let write = vdfs(
            &plugin,
            &ctx,
            "openai-1",
            vdfs_write::Request {
                content: VdfsContent::text(json!({ "name": "未授权" }).to_string()),
            },
        )
        .await;
        assert!(write.is_err(), "管理面 mutation 必须拒绝未授权调用");
        let delete = vdfs(
            &plugin,
            &ctx,
            "openai-1",
            vdfs_delete::Request { recursive: false },
        )
        .await;
        assert!(delete.is_err(), "管理面 mutation 必须拒绝未授权调用");
        let action = vdfs(
            &plugin,
            &ctx,
            "openai-1",
            crate::actions::set_default::ACTION_KEY,
        )
        .await;
        assert!(action.is_err(), "管理面 mutation 必须拒绝未授权调用");
    }
    assert_eq!(
        plugin.store().read_text("openai-1").await.unwrap(),
        original
    );
    assert!(plugin.providers.read().await.default_provider_id.is_none());
}

// ── 计价：规范化与折算 ─────────────────────────────────────────────────

/// 表单总会提交 `pricing` 子对象键：空币种 + 零单价必须规范化回「未配置」。
#[test]
fn empty_pricing_means_not_configured() {
    let mut p = sample();
    p.pricing = Some(ModelPricing {
        input_per_million: 0.0,
        output_per_million: 0.0,
        currency: "  ".into(),
    });
    ModelPlugin::normalize_pricing(&mut p).expect("空计价是「没填」，不是错误");
    assert!(p.pricing.is_none(), "没填不得被记成「明确免费」");
}

/// 回归（用户可见）：新建 Provider 时未填可选的计价，提交的是 `pricing: {}`。
/// 它必须在**反序列化**阶段就被读成「未配置」，而不是 `missing field
/// 'input_per_million'` 把整次保存打回。
#[test]
fn empty_pricing_object_deserializes_as_not_configured() {
    let mut value = serde_json::to_value(sample()).expect("sample 可序列化");
    value["pricing"] = json!({});
    let mut p: ModelProviderConfig =
        serde_json::from_value(value).expect("空 pricing 是合法输入，不是缺字段错误");
    ModelPlugin::normalize_pricing(&mut p).unwrap();
    assert!(p.pricing.is_none(), "空对象 = 没填，不产生金额读数");
}

/// 空串 / `null` 是表单的「没填」形态：单价按 0、币种按空串读。
///
/// 前端已把空数字键省略，但外部配置（手写 `provider.json`、旧版本表单）仍可能
/// 送来空串；这条边界由 deserializer 自己守住，不靠调用方保证。
#[test]
fn pricing_tolerates_empty_strings_and_null() {
    let mut value = serde_json::to_value(sample()).expect("sample 可序列化");
    value["pricing"] = json!({
        "input_per_million": "",
        "output_per_million": null,
        "currency": null
    });
    let mut p: ModelProviderConfig = serde_json::from_value(value).expect("空值按 0 / 空串读");
    ModelPlugin::normalize_pricing(&mut p).unwrap();
    assert!(p.pricing.is_none(), "空币种 + 零单价 = 未配置");
}

/// `max_tokens` 留空 = 不限制：空串 / `null` / 缺键都读成 `None`。
#[test]
fn blank_max_tokens_means_unlimited() {
    for raw in [
        json!({ "max_tokens": "" }),
        json!({ "max_tokens": null }),
        json!({}),
    ] {
        let mut value = serde_json::to_value(sample()).expect("sample 可序列化");
        for (k, v) in raw.as_object().expect("object").clone() {
            value[k] = v;
        }
        let p: ModelProviderConfig = serde_json::from_value(value).expect("空 max_tokens 合法");
        assert_eq!(p.max_tokens, None);
    }
}

/// 币种去空白并大写：台账按币种分桶，`usd` 与 `USD` 必须是同一个桶。
#[test]
fn pricing_currency_is_trimmed_and_uppercased() {
    let mut p = sample();
    p.pricing = Some(ModelPricing {
        input_per_million: 1.5,
        output_per_million: 6.0,
        currency: "  usd ".into(),
    });
    ModelPlugin::normalize_pricing(&mut p).unwrap();
    assert_eq!(p.pricing.unwrap().currency, "USD");
}

/// 填了单价却没有币种：拒绝保存（否则金额没有单位，台账无法分桶）。
#[test]
fn pricing_without_currency_is_rejected() {
    let mut p = sample();
    p.pricing = Some(ModelPricing {
        input_per_million: 1.5,
        output_per_million: 0.0,
        currency: "".into(),
    });
    assert!(ModelPlugin::normalize_pricing(&mut p).is_err());
}

/// 负单价：拒绝保存。
#[test]
fn negative_pricing_is_rejected() {
    let mut p = sample();
    p.pricing = Some(ModelPricing {
        input_per_million: -1.0,
        output_per_million: 0.0,
        currency: "USD".into(),
    });
    assert!(ModelPlugin::normalize_pricing(&mut p).is_err());
}

/// 价格 × 用量在 adapter 边界折成整数纳单位（四舍五入，不留浮点尾数）。
#[test]
fn charge_folds_price_and_usage_into_nano_units() {
    let pricing = ModelPricing {
        input_per_million: 1.5,
        output_per_million: 6.0,
        currency: "usd".into(),
    };
    // 1000 输入 × 1.5/百万 = 0.0015；500 输出 × 6/百万 = 0.003
    let spend = pricing
        .charge(ModelUsage {
            input: Some(1000),
            output: Some(500),
        })
        .expect("有实测用量就有金额");
    assert_eq!(spend.amount_nano, 4_500_000);
    assert_eq!(
        spend.currency, "USD",
        "币种在写出时也归一，存量配置不靠规范化"
    );
}

/// 只用了一侧也要能折算；两侧都没测到 ⇒ `None`（不写零账）。
#[test]
fn charge_needs_at_least_one_measured_side() {
    let pricing = ModelPricing {
        input_per_million: 2.0,
        output_per_million: 10.0,
        currency: "USD".into(),
    };
    assert_eq!(
        pricing
            .charge(ModelUsage {
                input: Some(1_000_000),
                output: None,
            })
            .unwrap()
            .amount_nano,
        2_000_000_000,
        "一百万输入 × 2.0 = 2.0"
    );
    assert!(pricing
        .charge(ModelUsage {
            input: None,
            output: None,
        })
        .is_none());
}

/// 币种非空 + 单价为零 = **明确免费**：返回 `Some(0)`，不是 `None`。
#[test]
fn zero_price_is_a_measured_zero_not_a_missing_entry() {
    let pricing = ModelPricing {
        input_per_million: 0.0,
        output_per_million: 0.0,
        currency: "USD".into(),
    };
    let spend = pricing
        .charge(ModelUsage {
            input: Some(10),
            output: Some(20),
        })
        .expect("明确免费也要记账");
    assert_eq!(spend.amount_nano, 0);
}

/// 本地模型条目（预留）：保存不要求任何连接目标（引擎托管未实现），
/// 节点带 kind 供详情页动作判定；不再有 `loaded` 属性。
#[tokio::test]
async fn local_provider_saves_as_reserved_definition() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = ModelPlugin::new(
        ModelProvidersConfig::default(),
        PluginDir::at(tmp.path().join("model"), "model"),
    );
    let ctx = manager_ctx();
    let resp = vdfs(
        &plugin,
        &ctx,
        "local-1",
        crate::actions::save::Request {
            payload: Some(json!({
                "fields": {
                    "provider": "local",
                    "name": "本地 Qwen",
                    "kind": "local_model",
                    "model": "qwen-local",
                    "local_model_path": "C:/models/qwen.gguf"
                }
            })),
        },
    )
    .await
    .expect("保存本地模型定义");
    assert!(
        payload_as::<symbio_plugin_api::action::Outcome>(resp)
            .expect("回执")
            .ok
    );

    let provider = plugin.config_on_disk("local-1").await.expect("读回");
    // 旧值 `local_model` 宽读等价于 `local`（预留判型）。
    assert!(provider.is_local());

    let nodes = plugin.mirrored_nodes().await;
    let node = nodes.iter().find(|n| n.name == "local-1").expect("节点");
    assert_eq!(node.attributes["kind"], json!("local_model"));
    assert!(node.attributes.get("loaded").is_none());
}

/// `stdio` / `local` 条目缺 `provider` 键也能保存：表单对这两型隐藏供应商标识，
/// 后端必须把缺键读成空串（serde default）且校验放行（空 provider 只对 http 型报错）。
#[tokio::test]
async fn stdio_and_local_entries_save_without_provider_field() {
    let tmp = tempfile::tempdir().unwrap();
    let plugin = ModelPlugin::new(
        ModelProvidersConfig::default(),
        PluginDir::at(tmp.path().join("model"), "model"),
    );
    let ctx = manager_ctx();
    let resp = vdfs(
        &plugin,
        &ctx,
        "stdio-1",
        crate::actions::save::Request {
            payload: Some(json!({
                "fields": {
                    "kind": "stdio",
                    "cli_family": "generic",
                    "model": "fake-cli"
                },
                "skip_validation": true
            })),
        },
    )
    .await
    .expect("保存 stdio 条目");
    assert!(
        payload_as::<symbio_plugin_api::action::Outcome>(resp)
            .expect("回执")
            .ok
    );
    let stdio = plugin.config_on_disk("stdio-1").await.expect("读回");
    assert!(stdio.provider.is_empty());
    assert!(stdio.is_stdio());

    let resp = vdfs(
        &plugin,
        &ctx,
        "local-1",
        crate::actions::save::Request {
            payload: Some(json!({
                "fields": { "kind": "local", "model": "qwen-local" }
            })),
        },
    )
    .await
    .expect("保存 local 条目");
    assert!(
        payload_as::<symbio_plugin_api::action::Outcome>(resp)
            .expect("回执")
            .ok
    );
    let local = plugin.config_on_disk("local-1").await.expect("读回");
    assert!(local.provider.is_empty());
    assert!(local.is_local());
}

/// 「删除模型文件」不能删除用户指向的插件目录外文件（那只可能是用户的已有文件）。
#[tokio::test]
async fn delete_model_file_refuses_paths_outside_the_plugin_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("keep.gguf");
    std::fs::write(&outside, b"model").unwrap();
    let plugin = ModelPlugin::new(
        ModelProvidersConfig::default(),
        PluginDir::at(tmp.path().join("model"), "model"),
    );
    let ctx = manager_ctx();
    vdfs(
        &plugin,
        &ctx,
        "local-1",
        crate::actions::save::Request {
            payload: Some(json!({
                "fields": {
                    "provider": "local",
                    "kind": "local_model",
                    "model": "qwen-local",
                    "local_model_path": outside.to_string_lossy()
                }
            })),
        },
    )
    .await
    .expect("保存");

    let resp = vdfs(
        &plugin,
        &ctx,
        "local-1",
        crate::actions::delete_file::ACTION_KEY,
    )
    .await
    .expect("删除动作回执");
    let outcome = payload_as::<symbio_plugin_api::action::Outcome>(resp).expect("回执");
    assert!(!outcome.ok, "插件目录外的文件必须拒绝删除");
    assert!(outside.exists(), "拒绝后文件仍在");
}
