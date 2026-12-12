//! Skill 详情页定义（definition-driven detail）
//!
//! Skill 条目的持久化形态是 `<目录名>/SKILL.md`（YAML frontmatter + Markdown
//! body，解析在本模块的 [`parse_skill_md`]）。本模块提供：
//! - 表单定义：frontmatter 字段 + body 的完整表单（upload 绑定）；
//! - 双向映射：表单 manifest → SKILL.md（`validate_manifest`，plugin.rs），
//!   SKILL.md → 表单预填（本模块的 [`skill_md_to_config`]，经 `vdfs.read` 下发）。
//!
//! 表单字段键与 frontmatter 键一致（`allowed_tools`/`disable_model_invocation`
//! 保存时映射为行业键 `allowedTools`/`disable-model-invocation`）。
//! BUG-SR6 硬约束（目录名 == frontmatter name）由 `manifest_to_skill_md` 强制。

use symbio_plugin_api::{
    vdfs_delete, DetailAction, DetailCondition, DetailDefinition, DetailField, DetailSection,
};

fn field(key: &str, label: &str, desc: &str, widget: &str) -> DetailField {
    DetailField {
        key: key.into(),
        label: label.into(),
        description: Some(desc.into()),
        widget: widget.into(),
        ..Default::default()
    }
}

/// Skill 详情页定义（纯静态结构，开销可忽略）
pub fn skill_detail_definition() -> DetailDefinition {
    DetailDefinition {
        binding: "upload".into(),
        title_from: vec!["name".into()],
        title_fallback: Some("新建 Skill".into()),
        subtitle_from: vec!["description".into()],
        name_from: vec!["name".into()],
        id_from: vec!["name".into()],
        sections: vec![
            DetailSection {
                title: None,
                collapsed: false,
                visible_when: None,
                fields: vec![
                    DetailField {
                        required: true,
                        placeholder: Some("例如：pdf-extract".into()),
                        ..field(
                            "name",
                            "名称",
                            "即条目目录名（ID），保存时必须与目录名一致",
                            "text",
                        )
                    },
                    DetailField {
                        required: true,
                        rows: Some(3),
                        full_width: true,
                        placeholder: Some("这个 Skill 做什么、何时使用（至少 10 字符）".into()),
                        ..field(
                            "description",
                            "描述",
                            "展示给用户与 LLM 的用途说明",
                            "textarea",
                        )
                    },
                ],
            },
            DetailSection {
                title: Some("触发与调用".into()),
                collapsed: true,
                visible_when: None,
                fields: vec![
                    DetailField {
                        rows: Some(3),
                        full_width: true,
                        ..field(
                            "when_to_use",
                            "何时使用",
                            "面向 LLM 的使用时机补充说明",
                            "textarea",
                        )
                    },
                    DetailField {
                        placeholder: Some("例如：<input_file>".into()),
                        ..field(
                            "argument_hint",
                            "参数提示",
                            "Skill 正文里占位符的说明（供读取者理解需要哪些输入）；留空 = 无占位符",
                            "text",
                        )
                    },
                    DetailField {
                        rows: Some(2),
                        ..field(
                            "allowed_tools",
                            "允许工具",
                            "每行一个工具名；留空 = 不限制",
                            "list",
                        )
                    },
                    DetailField {
                        placeholder: Some("例如：claude-sonnet-4-5".into()),
                        ..field(
                            "model",
                            "指定模型",
                            "Skill 正文建议使用的模型（元数据，供读取者参考）；留空 = 不限定",
                            "text",
                        )
                    },
                    DetailField {
                        default: Some(serde_json::json!(false)),
                        ..field(
                            "disable_model_invocation",
                            "禁止模型自主调用",
                            "标记为仅用户显式触发（元数据）；开启后模型不应自主选用本技能",
                            "toggle",
                        )
                    },
                ],
            },
            DetailSection {
                title: None,
                collapsed: false,
                visible_when: None,
                fields: vec![DetailField {
                    required: true,
                    rows: Some(14),
                    full_width: true,
                    placeholder: Some("Skill 指令正文（Markdown），可含 ${var} 占位符".into()),
                    ..field(
                        "body",
                        "内容（Markdown）",
                        "SKILL.md frontmatter 之后的正文",
                        "textarea",
                    )
                }],
            },
        ],
        presets: None,
        badges: vec![],
        actions: vec![
            DetailAction {
                id: "save".into(),
                label: "保存".into(),
                style: "primary".into(),
                busy_label: Some("保存中…".into()),
                ..Default::default()
            },
            // 「导入整包」：对节点 adr 发 `vdfs.import`——**只在草稿
            // （新建）态**出现：条目名取自包的文件名，落成后无从再导（要换内容
            // 就删掉重导）。它是与「在表单里填」并列的另一条创建路，也是详情页
            // 的一条动作——不是 `new_type` 上的一个字段。
            DetailAction {
                id: symbio_plugin_api::vdfs_import::ACTION_KEY.into(),
                label: "导入整包".into(),
                style: "secondary".into(),
                when: Some(DetailCondition {
                    key: "is_existing".into(),
                    equals: Some(serde_json::json!(false)),
                    ..Default::default()
                }),
                // 载荷是一个本地 zip：使用方先取文件再执行本动作
                pack: Some(symbio_plugin_api::VDFS_EXT_ZIP.into()),
                busy_label: Some("导入中…".into()),
                ..Default::default()
            },
            // 「导出」：对节点 adr 发 `vdfs.export` → provider 的
            // `export_zip`；与「导入整包」互为逆向
            DetailAction {
                id: symbio_plugin_api::vdfs_export::ACTION_KEY.into(),
                label: "导出整包".into(),
                style: "secondary".into(),
                disabled_when: Some(DetailCondition {
                    key: "is_existing".into(),
                    equals: Some(serde_json::json!(false)),
                    ..Default::default()
                }),
                busy_label: Some("打包中…".into()),
                ..Default::default()
            },
            DetailAction {
                id: "divider".into(),
                label: String::new(),
                style: "divider".into(),
                ..Default::default()
            },
            DetailAction {
                id: vdfs_delete::ACTION_KEY.into(),
                label: "删除 Skill".into(),
                style: "icon danger".into(),
                disabled_when: Some(DetailCondition {
                    key: "is_existing".into(),
                    equals: Some(serde_json::json!(false)),
                    ..Default::default()
                }),
                busy_label: Some("删除中…".into()),
                ..Default::default()
            },
        ],
    }
}

/// 解析 SKILL.md →（frontmatter YAML、body）；无 frontmatter 时返回 None。
pub fn parse_skill_md(content: &str) -> Option<(serde_yaml_ng::Value, String)> {
    let content = content.replace("\r\n", "\n");
    let rest = content.strip_prefix("---\n")?;
    let (yaml_str, body) = rest.split_once("\n---")?;
    let yaml = serde_yaml_ng::from_str(yaml_str).ok()?;
    let body = body.strip_prefix('\n').unwrap_or(body);
    Some((yaml, body.trim().to_string()))
}

/// 表单 manifest → SKILL.md 全文（`validate_manifest` 用）。
///
/// 约束（保存时即给出明确错误）：
/// - BUG-SR6：目录名必须 == frontmatter `name`（`id` 为权威）；
/// - BUG-SR7：description 至少 10 字符；
/// - name / description 必填。
pub fn manifest_to_skill_md(
    id: &str,
    manifest: &serde_json::Value,
) -> Result<String, symbio_plugin_api::PluginError> {
    use symbio_plugin_api::PluginError;

    let get_str = |key: &str| -> Option<String> {
        manifest
            .get(key)
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
    };

    let name = get_str("name").unwrap_or_default();
    if name.is_empty() {
        return Err(PluginError::ValidationError(
            "Skill 的 name 不能为空".to_string(),
        ));
    }
    if name != id {
        return Err(PluginError::ValidationError(format!(
            "BUG-SR6: Skill 名称 '{name}' 必须与目录名（ID）'{id}' 一致"
        )));
    }
    let description = get_str("description").unwrap_or_default();
    if description.chars().count() < 10 {
        return Err(PluginError::ValidationError(
            "BUG-SR7: description 至少需要 10 字符（说明 Skill 的用途与使用时机）".to_string(),
        ));
    }

    let mut fm = serde_yaml_ng::Mapping::new();
    let mut insert = |k: &str, v: serde_yaml_ng::Value| {
        fm.insert(serde_yaml_ng::Value::String(k.into()), v);
    };
    insert("name", serde_yaml_ng::Value::String(name));
    insert("description", serde_yaml_ng::Value::String(description));
    if let Some(v) = get_str("when_to_use").filter(|s| !s.is_empty()) {
        insert("when_to_use", serde_yaml_ng::Value::String(v));
    }
    if let Some(v) = get_str("argument_hint").filter(|s| !s.is_empty()) {
        insert("argument_hint", serde_yaml_ng::Value::String(v));
    }
    // 表单 list 控件 → 行业键 allowedTools
    let tools: Vec<String> = manifest
        .get("allowed_tools")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    if !tools.is_empty() {
        insert(
            "allowedTools",
            serde_yaml_ng::Value::Sequence(
                tools
                    .into_iter()
                    .map(serde_yaml_ng::Value::String)
                    .collect(),
            ),
        );
    }
    if let Some(v) = get_str("model").filter(|s| !s.is_empty()) {
        insert("model", serde_yaml_ng::Value::String(v));
    }
    if manifest
        .get("disable_model_invocation")
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        insert("disable-model-invocation", serde_yaml_ng::Value::Bool(true));
    }

    let yaml = serde_yaml_ng::to_string(&serde_yaml_ng::Value::Mapping(fm))
        .map_err(|e| PluginError::InternalError(format!("序列化 frontmatter 失败: {e}")))?;
    let body = get_str("body").unwrap_or_default();

    Ok(format!("---\n{yaml}---\n{body}\n"))
}

/// SKILL.md → 预填 config（表单字段键；`vdfs.read` 把它作为 JSON 正文下发）
pub fn skill_md_to_config(content: &str) -> Option<serde_json::Value> {
    let (yaml, body) = parse_skill_md(content)?;
    let get_str = |key: &str| -> Option<String> {
        yaml.get(key)
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    };
    let mut cfg = serde_json::Map::new();
    if let Some(v) = get_str("name") {
        cfg.insert("name".into(), serde_json::json!(v));
    }
    if let Some(v) = get_str("description") {
        cfg.insert("description".into(), serde_json::json!(v));
    }
    if let Some(v) = get_str("when_to_use") {
        cfg.insert("when_to_use".into(), serde_json::json!(v));
    }
    if let Some(v) = get_str("argument_hint") {
        cfg.insert("argument_hint".into(), serde_json::json!(v));
    }
    if let Some(v) = yaml.get("allowedTools").and_then(|v| v.as_sequence()) {
        let tools: Vec<String> = v
            .iter()
            .filter_map(|x| x.as_str().map(String::from))
            .collect();
        cfg.insert("allowed_tools".into(), serde_json::json!(tools));
    }
    if let Some(v) = get_str("model") {
        cfg.insert("model".into(), serde_json::json!(v));
    }
    if let Some(v) = yaml
        .get("disable-model-invocation")
        .and_then(|v| v.as_bool())
    {
        cfg.insert("disable_model_invocation".into(), serde_json::json!(v));
    }
    cfg.insert("body".into(), serde_json::json!(body));
    Some(serde_json::Value::Object(cfg))
}

#[cfg(test)]
#[path = "detail.test.rs"]
mod tests;
