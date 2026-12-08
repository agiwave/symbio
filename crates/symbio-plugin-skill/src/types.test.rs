//! Skill 配置定义 单元测试
//!
//! 对应源文件: `types.rs`。执行能力已移除：配置里只剩编译开关一格，
//! 加载目录与预算旋钮随执行链一并退场。

use super::*;

/// SkillConfig::default() 出厂值：编译开关关
#[test]
fn skill_config_default_values() {
    let cfg = SkillConfig::default();
    assert!(!cfg.skill_compile_enabled, "编译开关出厂关");
}

/// SkillConfig JSON 反序列化使用默认值
#[test]
fn skill_config_deserialize_uses_defaults_for_missing_fields() {
    let cfg: SkillConfig = serde_json::from_str("{}").unwrap();
    assert!(!cfg.skill_compile_enabled);
}

/// SkillConfig 反序列化支持覆盖编译开关
#[test]
fn skill_config_deserialize_overrides_compile_enabled() {
    let cfg: SkillConfig = serde_json::from_str(r#"{"skill_compile_enabled": true}"#).unwrap();
    assert!(cfg.skill_compile_enabled);
}

/// 加载链旋钮退场后，旧配置里的多余键被静默忽略（不报错、不落格）
#[test]
fn legacy_load_keys_are_ignored() {
    let cfg: SkillConfig = serde_json::from_str(
        r#"{
            "skill_dirs": ["a", "b"],
            "max_skills": 5,
            "max_body_chars": 1000,
            "report_token_estimate": false
        }"#,
    )
    .unwrap();
    assert!(!cfg.skill_compile_enabled, "旧键不改变编译开关的出厂值");
}
