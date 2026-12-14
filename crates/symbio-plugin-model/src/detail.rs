//! Model 详情页定义（definition-driven detail）
//!
//! 完整表达 Model 表单的全部能力：
//! - 提供商预设联动（选中后按 if_empty 填充 api_base / 首个候选模型，
//!   **总是**校正 api_protocol 为该预设支持的首个协议）
//! - 模型 datalist 动态候选（随预设注入）、协议 select 动态选项
//! - API Key 密码显隐、启用开关、高级设置折叠分区
//! - 条件徽标（默认 / 已停用）与动作（校验连接 / 跳过校验保存 /
//!   保存 / 设为默认 / 删除）
//! - 分区级条件显隐：CLI 服务 / 本地模型两分区各随形态出现；模型名与采样、
//!   协议、计价等远程参数对 CLI 形态隐藏（CLI 家族自己决定模型与采样）
//! - id·name 派生回落链（前端 slug 去重，后端 `validate_manifest` 兜底）

use crate::model_providers::{MODEL_KIND_HTTP, MODEL_KIND_STDIO};
use crate::stdio_provider::{CLI_FAMILY_CODEBUDDY, CLI_FAMILY_GENERIC, CLI_FAMILY_QODER};
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_test::ACTION_KEY as VDFS_ACTION_TEST;
use symbio_plugin_api::vocab::COND_CAP_TEST_CONNECTION;
use symbio_plugin_api::{
    DetailAction, DetailBadge, DetailCondition, DetailDefinition, DetailField, DetailOption,
    DetailPreset, DetailPresetSpec, DetailSection,
};

type PresetTuple = (
    &'static str,            // value
    &'static str,            // label
    &'static str,            // api_base
    &'static [&'static str], // models
    &'static [&'static str], // protocols
);

/// 供应商预设表（value, 展示名, 端点, 模型候选, 协议）
const PRESETS: &[PresetTuple] = &[
    (
        "openai",
        "OpenAI",
        "https://api.openai.com/v1",
        &[
            "gpt-4o-mini",
            "gpt-4o",
            "gpt-4-turbo",
            "gpt-3.5-turbo",
            "o1",
            "o1-mini",
            "o3-mini",
        ],
        &["openai_responses", "openai_chat"],
    ),
    (
        "anthropic",
        "Anthropic (Claude)",
        "https://api.anthropic.com/v1",
        &[
            "claude-3-7-sonnet-latest",
            "claude-3-5-sonnet-latest",
            "claude-3-5-haiku-latest",
            "claude-3-opus-latest",
        ],
        &["anthropic_messages"],
    ),
    (
        "gemini",
        "Google Gemini",
        "https://generativelanguage.googleapis.com/v1beta",
        &[
            "gemini-2.5-pro",
            "gemini-2.5-flash",
            "gemini-2.0-pro-exp-02-05",
            "gemini-2.0-flash",
            "gemini-2.0-flash-lite-preview-02-05",
            "gemini-2.0-flash-thinking-exp-01-21",
        ],
        &["gemini_api"],
    ),
    (
        "deepseek",
        "DeepSeek",
        "https://api.deepseek.com/v1",
        &["deepseek-chat", "deepseek-coder", "deepseek-reasoner"],
        &["openai_chat"],
    ),
    (
        "xai",
        "xAI (Grok)",
        "https://api.x.ai/v1",
        &["grok-2-latest", "grok-2-vision-latest"],
        &["openai_chat"],
    ),
    (
        "groq",
        "Groq",
        "https://api.groq.com/openai/v1",
        &[
            "llama-3.3-70b-versatile",
            "llama-3.1-8b-instant",
            "mixtral-8x7b-32768",
        ],
        &["openai_chat"],
    ),
    (
        "siliconflow",
        "硅基流动 (SiliconFlow)",
        "https://api.siliconflow.cn/v1",
        &[
            "deepseek-ai/DeepSeek-R1",
            "deepseek-ai/DeepSeek-V3",
            "Qwen/Qwen2.5-72B-Instruct",
        ],
        &["openai_chat"],
    ),
    (
        "alibaba",
        "阿里云百炼 (Qwen)",
        "https://dashscope.aliyuncs.com/compatible-mode/v1",
        &[
            "qwen-plus",
            "qwen-max",
            "qwen-turbo",
            "qwen2.5-72b-instruct",
        ],
        &["openai_chat"],
    ),
    (
        "tencent",
        "腾讯混元",
        "https://api.hunyuan.cloud.tencent.com/v1",
        &["hunyuan-pro", "hunyuan-standard", "hunyuan-lite"],
        &["openai_chat"],
    ),
    (
        "baidu",
        "百度千帆 (ERNIE)",
        "https://qianfan.baidubce.com/v2",
        &["ernie-4.0-8k-latest", "ernie-3.5-8k", "ernie-speed-128k"],
        &["openai_chat"],
    ),
    (
        "moonshot",
        "月之暗面 (Kimi)",
        "https://api.moonshot.cn/v1",
        &["moonshot-v1-8k", "moonshot-v1-32k", "moonshot-v1-128k"],
        &["openai_chat"],
    ),
    (
        "zhipu",
        "智谱 (GLM)",
        "https://open.bigmodel.cn/api/paas/v4",
        &[
            "glm-4.7-flash",
            "glm-4-plus",
            "glm-4-flash",
            "glm-4",
            "glm-3-turbo",
        ],
        &["openai_chat"],
    ),
    (
        "aiyuanjing",
        "爱媛景 (GLM 兼容)",
        "https://maas-api.ai-yuanjing.com/openapi/compatible-mode/v1",
        &["glm-5", "glm-4-plus", "glm-4"],
        &["openai_chat"],
    ),
    (
        "lmstudio",
        "LM Studio（本地）",
        "http://localhost:1234/v1",
        &[],
        // LM Studio 的 /v1 端点是 OpenAI 兼容实现，默认协议必须是 openai_chat；
        // anthropic_messages（/v1/messages）只是较新版本的可选兼容层，不能当默认，
        // 否则选此预设新建的 Provider 会默认用一个测不通的协议。
        &["openai_chat", "openai_responses", "anthropic_messages"],
    ),
    (
        "local",
        "Ollama（本地）",
        "http://localhost:11434/v1",
        &["llama3", "qwen2", "mistral", "deepseek-coder-v2"],
        &["openai_chat"],
    ),
    (
        "mistral",
        "Mistral",
        "https://api.mistral.ai/v1",
        &[
            "mistral-large-latest",
            "mistral-small-latest",
            "codestral-latest",
            "open-mistral-nemo",
        ],
        &["openai_chat"],
    ),
    (
        "azure",
        "Azure OpenAI",
        "https://<your-resource>.openai.azure.com/openai/v1",
        &[],
        &["openai_chat"],
    ),
    (
        "openrouter",
        "OpenRouter",
        "https://openrouter.ai/api/v1",
        &[
            "openrouter/auto",
            "anthropic/claude-3.5-sonnet",
            "openai/gpt-4o",
            "meta-llama/llama-3.3-70b-instruct",
        ],
        &["openai_chat"],
    ),
    (
        "perplexity",
        "Perplexity",
        "https://api.perplexity.ai",
        &["sonar-pro", "sonar", "sonar-reasoning"],
        &["openai_chat"],
    ),
    (
        "volcengine",
        "火山方舟 (豆包)",
        "https://ark.cn-beijing.volces.com/api/v3",
        &[
            "doubao-seed-1-6-250615",
            "doubao-1-5-pro-32k-250115",
            "doubao-1-5-lite-32k-250115",
        ],
        &["openai_chat"],
    ),
    (
        "spark",
        "讯飞星火",
        "https://spark-api-open.xf-yun.com/v1",
        &["4.0Ultra", "max-32k", "lite"],
        &["openai_chat"],
    ),
    (
        "minimax",
        "MiniMax",
        "https://api.minimax.chat/v1",
        &["MiniMax-Text-01", "abab6.5s-chat"],
        &["openai_chat"],
    ),
    (
        "baichuan",
        "百川智能",
        "https://api.baichuan-ai.com/v1",
        &["Baichuan4", "Baichuan4-Turbo"],
        &["openai_chat"],
    ),
    (
        "step",
        "阶跃星辰 (StepFun)",
        "https://api.stepfun.com/v1",
        &["step-2-16k", "step-1-8k"],
        &["openai_chat"],
    ),
    (
        "cerebras",
        "Cerebras",
        "https://api.cerebras.ai/v1",
        &["llama-3.3-70b", "llama-3.1-8b"],
        &["openai_chat"],
    ),
    (
        "together",
        "Together AI",
        "https://api.together.xyz/v1",
        &[
            "meta-llama/Llama-3.3-70B-Instruct-Turbo",
            "deepseek-ai/DeepSeek-V3",
        ],
        &["openai_chat"],
    ),
    (
        "github",
        "GitHub Models",
        "https://models.github.ai/inference",
        &["gpt-4o", "gpt-4o-mini"],
        &["openai_chat"],
    ),
    (
        "openai_compatible",
        "OpenAI 兼容协议",
        "",
        &[],
        &["openai_chat"],
    ),
    (
        "custom",
        "自定义 (OpenAI 兼容)",
        "",
        &[],
        &[
            "openai_chat",
            "openai_responses",
            "anthropic_messages",
            "gemini_api",
        ],
    ),
];

fn opt(value: &str, label: &str) -> DetailOption {
    DetailOption {
        value: value.into(),
        label: label.into(),
        description: None,
    }
}

fn preset_from(t: &PresetTuple) -> DetailPreset {
    let (value, label, api_base, models, protocols) = *t;
    let mut set = std::collections::BTreeMap::new();
    set.insert("api_base".to_string(), serde_json::json!(api_base));
    if let Some(first_model) = models.first() {
        set.insert("model".to_string(), serde_json::json!(first_model));
    }
    let mut set_always = std::collections::BTreeMap::new();
    if let Some(first_protocol) = protocols.first() {
        set_always.insert(
            "api_protocol".to_string(),
            serde_json::json!(first_protocol),
        );
    }
    let mut options = std::collections::BTreeMap::new();
    options.insert(
        "model".to_string(),
        models.iter().map(|s| s.to_string()).collect(),
    );
    options.insert(
        "api_protocol".to_string(),
        protocols.iter().map(|s| s.to_string()).collect(),
    );
    DetailPreset {
        value: value.into(),
        label: label.into(),
        set,
        set_always,
        options,
    }
}

fn field(key: &str, label: &str, desc: &str, widget: &str) -> DetailField {
    DetailField {
        key: key.into(),
        label: label.into(),
        description: Some(desc.into()),
        widget: widget.into(),
        ..Default::default()
    }
}

/// 计价的**子定义**（`pricing` 字段的结构化子对象）。
///
/// 单价是**每个 Provider 自己的配置**：同一个模型换一个端点 / 中转，价格就不一样，
/// 所以不能按模型名内置一张价目表（DE-020 的 ）。币种留空 = 不折算金额——表单总会
/// 提交一个对象键，`validate_manifest` 把「空币种 + 零单价」规范化回「未配置」，
/// 不让「没填」冒充「明确免费」。
fn pricing_definition() -> DetailDefinition {
    DetailDefinition {
        binding: "upload".into(),
        title_from: vec!["currency".into()],
        title_fallback: Some("计价".into()),
        sections: vec![DetailSection {
            title: None,
            collapsed: false,
            visible_when: None,
            fields: vec![
                DetailField {
                    min: Some(0.0),
                    step: Some(0.001),
                    placeholder: Some("0.15".into()),
                    ..field(
                        "input_per_million",
                        "输入单价（每百万 token）",
                        "按本 Provider 的实际计费填写；不填 = 不折算金额",
                        "number",
                    )
                },
                DetailField {
                    min: Some(0.0),
                    step: Some(0.001),
                    placeholder: Some("0.60".into()),
                    ..field(
                        "output_per_million",
                        "输出单价（每百万 token）",
                        "按本 Provider 的实际计费填写",
                        "number",
                    )
                },
                DetailField {
                    placeholder: Some("USD / CNY".into()),
                    ..field(
                        "currency",
                        "币种",
                        "ISO 代码（去空白后大写保存）；不同币种分开记账，不换算汇率",
                        "text",
                    )
                },
            ],
        }],
        ..Default::default()
    }
}

/// 「仅远程服务可见」的字段条件（隐藏不等于不保存已填值）。
///
/// 条件组合器只有 AND ⇒ 用「非 stdio 且非 local」表达 http 的补集；
/// 旧值 `remote` 天然通过（宽读兼容，不迁移）。
fn http_only() -> DetailCondition {
    DetailCondition {
        all: vec![
            DetailCondition {
                key: "kind".into(),
                not_equals: Some(serde_json::json!(MODEL_KIND_STDIO)),
                ..Default::default()
            },
            DetailCondition {
                key: "kind".into(),
                // `"local"` 内联：拼写的 const 家在 local 插件（SV-001），见 model_providers。
                not_equals: Some(serde_json::json!("local")),
                ..Default::default()
            },
        ],
        ..Default::default()
    }
}

/// 「仅 CLI 服务可见」的字段条件。
fn stdio_only() -> DetailCondition {
    DetailCondition {
        key: "kind".into(),
        equals: Some(serde_json::json!(MODEL_KIND_STDIO)),
        ..Default::default()
    }
}

/// 「除 CLI 服务外可见」：模型名与采样 / 协议参数只对远程和本地形态有意义——
/// CLI 家族自己决定模型与采样，透传这些参数没有语义。旧值天然通过（宽读兼容）。
fn not_stdio() -> DetailCondition {
    DetailCondition {
        key: "kind".into(),
        not_equals: Some(serde_json::json!(MODEL_KIND_STDIO)),
        ..Default::default()
    }
}

/// 「仅本地模型可见」（含旧值 `local_model`）。
fn local_only() -> DetailCondition {
    DetailCondition {
        all: vec![
            DetailCondition {
                key: "kind".into(),
                not_equals: Some(serde_json::json!(MODEL_KIND_STDIO)),
                ..Default::default()
            },
            DetailCondition {
                key: "kind".into(),
                not_equals: Some(serde_json::json!(MODEL_KIND_HTTP)),
                ..Default::default()
            },
        ],
        ..Default::default()
    }
}

/// 新建 Provider 的默认配置字段（VDFS `write { create }` 用）。
///
/// 取**预设首项**——与新建表单「选中第一个预设」的预填**同源**，因此前端新建
/// 表单与 VDFS `write { create }` 两条链路创建出的初始配置一致。
/// 返回 `(供应商, 端点, 模型, 协议)`。
pub fn default_provider_fields() -> (&'static str, &'static str, &'static str, &'static str) {
    let (provider, _label, base, models, protocols) =
        PRESETS
            .first()
            .copied()
            .unwrap_or(("openai", "OpenAI", "", &[], &[]));
    (
        provider,
        base,
        models.first().copied().unwrap_or(""),
        protocols.first().copied().unwrap_or(""),
    )
}

/// Model 详情页定义（每次构建为纯静态结构，开销可忽略）
pub fn model_detail_definition() -> DetailDefinition {
    let provider_options: Vec<DetailOption> = PRESETS.iter().map(|t| opt(t.0, t.1)).collect();

    DetailDefinition {
        binding: "upload".into(),
        title_from: vec!["name".into(), "model".into()],
        title_fallback: Some("新建 Provider".into()),
        subtitle_from: vec!["provider".into(), "model".into()],
        name_from: vec!["name".into(), "model".into(), "provider".into()],
        id_from: vec!["name".into(), "model".into(), "provider".into()],
        sections: vec![
            DetailSection {
                title: None,
                collapsed: false,
                visible_when: None,
                fields: vec![
                    DetailField {
                        options: vec![
                            opt(MODEL_KIND_HTTP, "远程服务"),
                            opt(MODEL_KIND_STDIO, "CLI 服务"),
                            opt("local", "本地模型（预留）"),
                        ],
                        default: Some(serde_json::json!(MODEL_KIND_HTTP)),
                        ..field(
                            "kind",
                            "模型来源",
                            "远程 = API 直连；CLI = 拉起本地 CLI 进程，stdout 流即应答；\
                             本地 = 预留（引擎托管未实现）",
                            "select",
                        )
                    },
                    DetailField {
                        placeholder: Some("例如：OpenAI GPT-4o".into()),
                        ..field(
                            "name",
                            "名称",
                            "未填写时自动使用模型名称（CLI 服务条目按 ID 生成），无需填写",
                            "text",
                        )
                    },
                    DetailField {
                        options: provider_options,
                        visible_when: Some(http_only()),
                        ..field(
                            "provider",
                            "提供商",
                            "选择一个内置的 Model 提供商预设",
                            "select",
                        )
                    },
                    DetailField {
                        required: true,
                        suggestions_from_preset: true,
                        // CLI 服务由 CLI 家族自己决定模型：隐藏后保存也不提交该键
                        // （`ModelProviderConfig.model` 有 serde default，缺键 = 空串）
                        visible_when: Some(not_stdio()),
                        placeholder: Some("gpt-4o / claude-3-5-sonnet-latest / ...".into()),
                        ..field("model", "模型", "选择或输入目标模型名", "datalist")
                    },
                    DetailField {
                        required: true,
                        visible_when: Some(http_only()),
                        placeholder: Some("https://api.openai.com/v1".into()),
                        ..field(
                            "api_base",
                            "API Base URL",
                            "切换提供商时会自动填入对应端点",
                            "text",
                        )
                    },
                    DetailField {
                        visible_when: Some(http_only()),
                        placeholder: Some("输入 API Key".into()),
                        ..field(
                            "api_key",
                            "API Key",
                            "留空保留现有密钥；新密钥只保存在本机配置文件中",
                            "password"
                        )
                    },
                    DetailField {
                        default: Some(serde_json::json!(true)),
                        ..field(
                            "enabled",
                            "启用",
                            "禁用后该 Provider 在 Model 对话选项中不可选",
                            "toggle",
                        )
                    },
                ],
            },
            DetailSection {
                title: Some("CLI 服务".into()),
                collapsed: false,
                // 分区级显隐：四个字段同进同退，条件在分区上声明一次即可
                visible_when: Some(stdio_only()),
                fields: vec![
                    DetailField {
                        options: vec![
                            opt(CLI_FAMILY_QODER, "Qoder CLI"),
                            opt(CLI_FAMILY_CODEBUDDY, "CodeBuddy CLI"),
                            opt(CLI_FAMILY_GENERIC, "通用（不附加旗标）"),
                        ],
                        default: Some(serde_json::json!(CLI_FAMILY_QODER)),
                        ..field(
                            "cli_family",
                            "CLI 家族",
                            "决定拉起命令的旗标形状；generic 只透传提示词与附加参数",
                            "select",
                        )
                    },
                    DetailField {
                        placeholder: Some("留空 = 按家族自动探测".into()),
                        ..field(
                            "executable",
                            "CLI 可执行文件",
                            "留空时按家族在 PATH 自动探测（qoder 依次试 qoder / qoderclicn）；\
                             也支持 `~` 展开与完整路径，Windows 无扩展名自动找 `.cmd` / `.bat` / `.exe` 垫片",
                            "text",
                        )
                    },
                    DetailField {
                        placeholder: Some("--verbose".into()),
                        ..field(
                            "extra_args",
                            "附加参数",
                            "空格分隔，原样追加到 CLI 命令",
                            "text",
                        )
                    },
                    DetailField {
                        placeholder: Some("auto".into()),
                        default: Some(serde_json::json!("auto")),
                        ..field(
                            "permission_mode",
                            "权限模式",
                            "按配置原样下发；取值集合因 CLI 家族而异",
                            "text",
                        )
                    },
                ],
            },
            DetailSection {
                title: Some("本地模型（预留）".into()),
                collapsed: false,
                visible_when: Some(local_only()),
                fields: vec![
                    DetailField {
                        placeholder: Some("https://…/model.gguf".into()),
                        ..field(
                            "local_model_url",
                            "模型下载地址",
                            "可选：填好后点「下载模型」；也可以直接把已有文件路径填到下一项",
                            "text",
                        )
                    },
                    DetailField {
                        placeholder: Some("~/.symbio/model/<id>/model.gguf".into()),
                        ..field(
                            "local_model_path",
                            "模型文件路径",
                            "下载后自动填写；也允许指向已有 GGUF 文件",
                            "text",
                        )
                    },
                ],
            },
            DetailSection {
                title: Some("高级设置".into()),
                collapsed: true,
                visible_when: None,
                fields: vec![
                    // 采样 / 协议 / 计价 / 限流只对远程与本地形态有意义（CLI 家族
                    // 自己决定模型与采样）；`max_context_tokens` 例外——stdio 的
                    // 上下文预算直接读它，所有形态都显示。
                    DetailField {
                        options_from_preset: true,
                        visible_when: Some(not_stdio()),
                        ..field(
                            "api_protocol",
                            "API 协议",
                            "与该 Provider 通信的协议风格",
                            "select",
                        )
                    },
                    DetailField {
                        min: Some(0.0),
                        max: Some(2.0),
                        step: Some(0.1),
                        default: Some(serde_json::json!(0.7)),
                        visible_when: Some(not_stdio()),
                        ..field(
                            "temperature",
                            "Temperature",
                            "控制输出随机性（0 - 2）",
                            "number",
                        )
                    },
                    DetailField {
                        min: Some(100.0),
                        max: Some(128000.0),
                        placeholder: Some("不限制".into()),
                        visible_when: Some(not_stdio()),
                        ..field(
                            "max_tokens",
                            "Max Tokens",
                            "单次回复最大 token 数；留空 = 不限制（由协议/模型决定，Anthropic 协议必填，缺省 8192）",
                            "number",
                        )
                    },
                    DetailField {
                        min: Some(1024.0),
                        max: Some(10_000_000.0),
                        step: Some(1024.0),
                        placeholder: Some("262144".into()),
                        default: Some(serde_json::json!(262_144)),
                        ..field(
                            "max_context_tokens",
                            "最大上下文 (tokens)",
                            "模型可用的总上下文窗口，默认 256k；运行时智能体会与服务上报的上限取较小值",
                            "number",
                        )
                    },
                    DetailField {
                        min: Some(0.0),
                        step: Some(100.0),
                        placeholder: Some("0".into()),
                        default: Some(serde_json::json!(0)),
                        // RateGate 只在 http 的 BoundProvider 上执行；stdio 条目
                        // 由 CLI 进程自身节奏决定，限流参数没有执行方。
                        visible_when: Some(not_stdio()),
                        ..field(
                            "rate_limit_ms",
                            "请求频率限制（毫秒）",
                            "两次请求之间的最小间隔；0 表示不限制",
                            "number",
                        )
                    },
                    DetailField {
                        form: Some(Box::new(pricing_definition())),
                        // stdio 的用量来自 CLI 自报，计价折算在 CLI 形态无意义
                        visible_when: Some(not_stdio()),
                        ..field(
                            "pricing",
                            "计价（可选）",
                            "按本 Provider 的单价折算金额台账；不填 = 不记账（不是 0 元）",
                            "form",
                        )
                    },
                ],
            },
        ],
        presets: Some(DetailPresetSpec {
            field: "provider".into(),
            fill: "if_empty".into(),
            presets: PRESETS.iter().map(preset_from).collect(),
        }),
        badges: vec![
            DetailBadge {
                when: Some(DetailCondition {
                    key: "is_default".into(),
                    equals: Some(serde_json::json!(true)),
                    ..Default::default()
                }),
                label: "默认".into(),
                style: "default".into(),
            },
            DetailBadge {
                when: Some(DetailCondition {
                    key: "enabled".into(),
                    equals: Some(serde_json::json!(false)),
                    ..Default::default()
                }),
                label: "已停用".into(),
                style: "disabled".into(),
            },
        ],
        actions: vec![
            DetailAction {
                id: VDFS_ACTION_TEST.into(),
                label: "测试连接".into(),
                style: "secondary".into(),
                when: Some(DetailCondition {
                    key: COND_CAP_TEST_CONNECTION.into(),
                    equals: Some(serde_json::json!(true)),
                    ..Default::default()
                }),
                busy_label: Some("校验中…".into()),
                ..Default::default()
            },
            DetailAction {
                id: "save".into(),
                label: "跳过校验保存".into(),
                style: "secondary".into(),
                // 同为 save 的第二形态：显式指定图标区分
                icon: Some("💾".into()),
                payload: Some(serde_json::json!({ "skip_validation": true })),
                ..Default::default()
            },
            DetailAction {
                id: "save".into(),
                label: "保存".into(),
                style: "primary".into(),
                busy_label: Some("保存中…".into()),
                ..Default::default()
            },
            DetailAction {
                id: "model.download".into(),
                label: "下载模型".into(),
                style: "secondary".into(),
                when: Some(local_only()),
                busy_label: Some("下载中…".into()),
                ..Default::default()
            },
            DetailAction {
                id: "model.delete_file".into(),
                label: "删除模型文件".into(),
                style: "icon".into(),
                icon: Some("🗑".into()),
                when: Some(local_only()),
                ..Default::default()
            },
            DetailAction {
                id: "divider".into(),
                label: String::new(),
                style: "divider".into(),
                ..Default::default()
            },
            DetailAction {
                id: "model.set_default".into(),
                label: "设为默认 Provider".into(),
                style: "icon".into(),
                // 动作 id 是契约键（非机制语义 id），图标需显式给出。
                icon: Some("⭐".into()),
                when: Some(DetailCondition {
                    all: vec![
                        DetailCondition {
                            key: "is_default".into(),
                            equals: Some(serde_json::json!(false)),
                            ..Default::default()
                        },
                        DetailCondition {
                            key: "is_existing".into(),
                            equals: Some(serde_json::json!(true)),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                }),
                ..Default::default()
            },
            DetailAction {
                id: vdfs_delete::ACTION_KEY.into(),
                label: "删除 Provider".into(),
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

#[cfg(test)]
#[path = "detail.test.rs"]
mod tests;
