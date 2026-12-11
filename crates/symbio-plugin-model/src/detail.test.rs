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
