//! `crates/symbio-plugin-model/src/detail.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;

#[test]
fn definition_covers_model_form_surface() {
    let def = model_detail_definition();
    assert_eq!(def.binding, "upload");
    // 基本分区 7 字段（含模型来源）+ CLI 服务 4 字段 + 本地模型（预留）2 字段
    // + 高级折叠分区 6 字段
    assert_eq!(def.sections[0].fields.len(), 7);
    assert_eq!(def.sections[1].title.as_deref(), Some("CLI 服务"));
    assert_eq!(def.sections[1].fields.len(), 4);
    assert_eq!(def.sections[2].title.as_deref(), Some("本地模型（预留）"));
    assert_eq!(def.sections[2].fields.len(), 2);
    assert_eq!(def.sections[3].title.as_deref(), Some("高级设置"));
    assert!(def.sections[3].collapsed);
    // 高级设置包含最大上下文（max_context_tokens，默认 256k）
    let ctx_field = def.sections[3]
        .fields
        .iter()
        .find(|f| f.key == "max_context_tokens")
        .expect("max_context_tokens field should exist");
    assert_eq!(ctx_field.default, Some(serde_json::json!(262_144)));
    // 预设联动：provider 字段触发，预设含模型候选与协议校正
    let spec = def.presets.as_ref().unwrap();
    assert_eq!(spec.field, "provider");
    assert!(spec.presets.len() >= 20);
    let openai = spec.presets.iter().find(|p| p.value == "openai").unwrap();
    assert_eq!(openai.set["api_base"], "https://api.openai.com/v1");
    assert!(openai.options["api_protocol"].contains(&"openai_responses".to_string()));
    // LM Studio 的 /v1 端点 OpenAI 兼容：默认协议必须是 openai_chat，
    // 选该预设新建时应自动校正到能测通的协议，而非 anthropic_messages。
    let lm = spec.presets.iter().find(|p| p.value == "lmstudio").unwrap();
    assert_eq!(lm.set_always["api_protocol"], "openai_chat");
    let test = def.actions.iter().find(|a| a.id == "vdfs.test").unwrap();
    assert!(test.disabled_when.is_none());
    // 动作：test/save/divider/set-default/delete 全齐
    let ids: Vec<&str> = def.actions.iter().map(|a| a.id.as_str()).collect();
    assert!(
        ids.contains(&"vdfs.test")
            && ids.contains(&"save")
            && ids.contains(&symbio_plugin_api::vdfs_delete::ACTION_KEY)
            && ids.contains(&"model.set_default")
    );
    // 本地模型（预留）只暴露「下载 / 删除文件」，没有引擎启停与加载动作。
    assert!(ids.contains(&"model.download"));
    assert!(ids.contains(&"model.delete_file"));
    assert!(!ids.contains(&"model.load"));
    assert!(!ids.contains(&"model.unload"));
    assert!(!ids.iter().any(|id| id.starts_with("engine.")));
}

/// 分区级显隐：CLI 服务 / 本地模型两分区各随形态出现；字段级条件不再重复声明。
#[test]
fn sections_carry_form_visibility_conditions() {
    let def = model_detail_definition();
    let cli = &def.sections[1];
    assert_eq!(cli.visible_when, Some(stdio_only()));
    // 分区级条件成立后，字段不再逐个重复同一条件
    assert!(cli.fields.iter().all(|f| f.visible_when.is_none()));

    let local = &def.sections[2];
    assert_eq!(local.visible_when, Some(local_only()));
    assert!(local.fields.iter().all(|f| f.visible_when.is_none()));

    // 远程专属分区（基本 / 高级）本身无条件——形态差异落在字段级
    assert!(def.sections[0].visible_when.is_none());
    assert!(def.sections[3].visible_when.is_none());
}

/// CLI 形态隐藏「对 CLI 无意义」的字段：模型名、采样 / 协议 / 计价 / 限流；
/// `max_context_tokens` 例外（stdio 的上下文预算直接读它）。
#[test]
fn stdio_irrelevant_fields_are_hidden() {
    let def = model_detail_definition();
    let by_key = |k: &str| {
        def.sections
            .iter()
            .flat_map(|s| s.fields.iter())
            .find(|f| f.key == k)
            .unwrap_or_else(|| panic!("field {k} should exist"))
            .clone()
    };
    let hidden = |f: &DetailField| f.visible_when.as_ref() == Some(&not_stdio());
    for key in [
        "model",
        "api_protocol",
        "temperature",
        "max_tokens",
        "rate_limit_ms",
        "pricing",
    ] {
        assert!(hidden(&by_key(key)), "{key} should be hidden for stdio");
    }
    assert!(by_key("max_context_tokens").visible_when.is_none());
    // 必填的 model 在 CLI 形态不渲染 ⇒ 后端 validate 的分区 / 字段豁免必须同构，
    // 否则 stdio 新建会被「必填项缺失」拦死（见 platform detail validate）。
    assert!(by_key("model").required);
}

/// 隐藏 ≠ 丢弃：`DetailDefinition::validate` 对不可见分区 / 字段整组豁免。
#[test]
fn validate_skips_fields_in_hidden_sections_and_conditions() {
    let def = model_detail_definition();
    // CLI 形态：不提交 model（隐藏字段），保存不应被必填拦截
    let stdio_value = serde_json::json!({
        "kind": "stdio", "name": "qcli", "cli_family": "qoder",
        "executable": "qoder", "enabled": true,
    });
    assert!(def.validate(&stdio_value).is_ok());
    // 远程形态：model 是必填，缺失要拦
    let http_value = serde_json::json!({
        "kind": "http", "name": "h", "provider": "openai", "enabled": true,
    });
    let err = def.validate(&http_value).unwrap_err();
    assert!(err
        .fields
        .iter()
        .any(|f| f.field == "model" && f.message == "必填项缺失"));
}
