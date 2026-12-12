//! Model Provider 多实例配置 Schema
//!
//! 设计与定位：
//! - Model Provider 是"供应商 + 模型 + 协议 + 调用参数 + 限流设置"的完整可复用单元
//! - 用户可以同时维护多个 Model Provider（例如 OpenAI、Anthropic、本地 Ollama 等），
//!   每次对话可以选择其中一个使用
//! - 每个 Provider 以 `id` 为键落一份 `<本插件目录>/<id>/provider.json`；
//!   `ModelProvidersConfig` 是它们的**运行期内存视图**（同一批配置 + 一个默认指向）
//! - 运行期契约为 core 的纯 `ModelProvider` trait，由 `bound_provider::BoundProvider`
//!   绑定本配置与协议实现后实现；管理字段（id/name/enabled 等）仅在本层存在

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::round::{ModelSpend, ModelUsage};

fn default_enabled() -> bool {
    true
}

fn default_rate_limit_ms() -> u64 {
    0
}

fn default_provider_name() -> String {
    "Default".to_string()
}

/// 模型来源类型（命名对齐 MCP 传输层惯例，裁决见 DE-066）。
pub const MODEL_KIND_HTTP: &str = "http";
pub const MODEL_KIND_STDIO: &str = "stdio";
// `"local"` 不在这里立常量家：同一拼写已有 `PLUGIN_ID_LOCAL`（symbio-plugin-local），
// SV-001 判一个拼写只许一个 const 家——kind 判型处内联字面量。

/// 旧值宽读：不迁移、不改写磁盘，只在判型时与新值等价（验收断言 5）。
const LEGACY_KIND_REMOTE: &str = "remote";
const LEGACY_KIND_LOCAL_MODEL: &str = "local_model";

fn default_model_kind() -> String {
    MODEL_KIND_HTTP.to_string()
}

/// 推理配置（serde 形态冻结，保持用户配置兼容）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReasoningConfig {
    pub effort: String,
}

/// Token 单价（每个 Provider 自己的价格，**不按模型名猜**）。
///
/// ## 为什么价格是配置，且必须整组出现
///
/// 同一个模型名在不同端点 / 套餐下价格可以完全不同（官方 API、代理、自建、
/// 免费额度）；按名字内置一张价目表，会在用户换端点的那一天静默算错。价格因此
/// 跟着 Provider 条目走，由用户填。三项同属一个对象：输入价、输出价、币种缺一
/// 不可——缺币种的金额没有意义，缺一侧的单价会把该侧用量记成免费。
///
/// ## 缺省 = 不折算，零 = 明确免费
///
/// `ModelProviderConfig.pricing` 缺席 ⇒ 这份配置不产生金额读数（token 照记）；
/// 三项都填 0 ⇒ 每次往返记一条 `amount_nano: 0` 的账。两者在账本上由
/// 「有没有这条记录」分辨，不靠补零冒充（与 `usage` 的「没测量 vs 测到零」同源）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelPricing {
    /// 每 100 万输入 token 的单价（`currency` 计）。
    ///
    /// 缺席 / `null` / 空串都按 0 读：详情页的计价是**可选子表单**，用户不填时
    /// 前端只会提交一个空的 `pricing` 对象；把「没填」变成 `missing field` 错误，
    /// 等于让可选参数阻塞整条保存链路。规范化的「空币种 + 零单价 ⇒ 未配置」在
    /// `ModelPlugin::normalize_pricing` 一处收口。
    #[serde(default, deserialize_with = "de_f64_or_zero")]
    pub input_per_million: f64,
    /// 每 100 万输出 token 的单价（`currency` 计）。
    #[serde(default, deserialize_with = "de_f64_or_zero")]
    pub output_per_million: f64,
    /// 币种代码（如 `USD` / `CNY`）。只作账本分组标签，不做汇率换算。
    #[serde(default, deserialize_with = "de_string_or_empty")]
    pub currency: String,
}

/// 可选数字输入的统一读法：缺席 / `null` / 空串 = 0，数字或数字字符串照读。
///
/// 表单的 `number` widget 在编辑态用空串表示「没填」；这条边界与
/// [`de_opt_u32`] 同源——外部输入（磁盘配置 / 前端表单）的「空」不是类型错误。
fn de_f64_or_zero<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    match Option::<serde_json::Value>::deserialize(deserializer)? {
        None | Some(serde_json::Value::Null) => Ok(0.0),
        Some(serde_json::Value::Number(n)) => n
            .as_f64()
            .ok_or_else(|| Error::custom("单价超出 f64 可表示范围")),
        Some(serde_json::Value::String(s)) if s.trim().is_empty() => Ok(0.0),
        Some(serde_json::Value::String(s)) => s.trim().parse::<f64>().map_err(Error::custom),
        Some(other) => Err(Error::custom(format!("单价必须是数字，得到 {other}"))),
    }
}

/// 文本输入的宽容读法：`null` = 空串（`currency` 的空值语义就是「未填写」）。
fn de_string_or_empty<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    match Option::<serde_json::Value>::deserialize(deserializer)? {
        None | Some(serde_json::Value::Null) => Ok(String::new()),
        Some(serde_json::Value::String(s)) => Ok(s),
        Some(other) => Err(Error::custom(format!("币种必须是字符串，得到 {other}"))),
    }
}

/// `max_tokens` 的宽容读法：缺席 / `null` / 空串 = 不限制（`None`）。
///
/// 「不限制」是**缺键**而不是一个哨兵数值：协议层据此决定「省略字段，交给
/// 供应商默认」；只有 Anthropic 这类必填协议才回落到协议档案的缺省值。
fn de_opt_u32<'de, D>(deserializer: D) -> Result<Option<u32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    match Option::<serde_json::Value>::deserialize(deserializer)? {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Number(n)) => n
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .map(Some)
            .ok_or_else(|| Error::custom("max_tokens 必须是 u32 范围内的整数")),
        Some(serde_json::Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(serde_json::Value::String(s)) => {
            s.trim().parse::<u32>().map(Some).map_err(Error::custom)
        }
        Some(other) => Err(Error::custom(format!(
            "max_tokens 必须是整数，得到 {other}"
        ))),
    }
}

impl ModelPricing {
    /// 把一次实测用量折成整数纳单位的金额。
    ///
    /// `None` = 这一次两侧都没测到（没有可折算的用量）：与「价格没配」是两件事，
    /// 但两者都不该写一条零账。只测到一侧时另一侧按 0 token 计（不是按未知计）。
    ///
    /// 浮点只在**这一处**出现：`token × 单价 / 1e6 × 1e9` 一次算完再四舍五入，
    /// 落格之后账是整数。配置来自磁盘（外部输入）：负数 / 非有限值按 0 计，
    /// 不让一笔脏配置产生负账或 `NaN`。
    pub fn charge(&self, usage: ModelUsage) -> Option<ModelSpend> {
        if usage.input.is_none() && usage.output.is_none() {
            return None;
        }
        let input = usage.input.unwrap_or(0) as f64;
        let output = usage.output.unwrap_or(0) as f64;
        let nano =
            input * self.input_per_million * 1000.0 + output * self.output_per_million * 1000.0;
        let amount_nano = if nano.is_finite() && nano > 0.0 {
            nano.round().min(u64::MAX as f64) as u64
        } else {
            0
        };
        Some(ModelSpend {
            amount_nano,
            currency: self.currency.trim().to_uppercase(),
        })
    }
}

/// 单个 Model Provider 配置
///
/// 管理字段（`id` / `name` / `rate_limit_ms` / `enabled`）之外的全部字段
/// 均为模型参数，由协议钩子（`ModelProtocol`，收 `&ModelProviderConfig`）
/// 与 `BoundProvider`（core `ModelProvider` trait 实现）直接读取。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelProviderConfig {
    /// Provider 唯一 ID（注册表 key）
    pub id: String,
    /// 展示名称
    #[serde(default = "default_provider_name")]
    pub name: String,

    /// 模型来源：`http`（远程 API）| `stdio`（拉起本地 CLI 进程）|
    /// `local`（本地推理引擎，**预留**——引擎托管未实现，字段先立好）。
    /// 旧值 `remote` / `local_model` 宽读兼容，不迁移。
    #[serde(default = "default_model_kind")]
    pub kind: String,
    /// 本地模型的下载源（可选）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_model_url: Option<String>,
    /// 本地模型文件路径（下载后自动填写；也允许用户指向已有文件）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_model_path: Option<String>,
    /// 本地模型文件字节数（下载后回填，只作呈现）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_model_size: Option<u64>,

    /// CLI 家族（`stdio` 型）：`qoder` / `codebuddy` / `generic`。
    /// 家族决定旗标映射；`generic` 是「可执行文件 + 附加参数原样执行」。
    #[serde(default = "default_cli_family")]
    pub cli_family: String,
    /// CLI 可执行文件（支持 `~` 展开；Windows 上的 npm 垫片 `.cmd` / `.bat` 自动查找）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub executable: String,
    /// 透传给 CLI 的附加参数（空格分隔，原样追加）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub extra_args: String,
    /// CLI 权限模式。取值集合因家族而异（两家 CLI 各自一套），按文本存、
    /// 按配置原样下发；缺省 `auto`。
    #[serde(default = "default_permission_mode")]
    pub permission_mode: String,

    /// 供应商标识 (openMODEL, anthropic, lmstudio, ollama 等)。
    /// 缺键 = 空串：stdio / local 条目不填提供商，判型与校验各自处理空值。
    #[serde(default)]
    pub provider: String,
    /// 远程端点；本地模型留空，由引擎状态在运行期解析。
    #[serde(default)]
    pub api_base: String,
    pub api_key: Option<String>,
    /// 目标模型名。`stdio` 条目留空（CLI 家族自己决定模型）：表单隐藏该字段后
    /// 保存不提交此键，缺键 = 空串；http 型的必填由表单与 `validate_manifest` 把关。
    #[serde(default)]
    pub model: String,
    #[serde(default = "default_temperature")]
    pub temperature: f64,
    #[serde(default, deserialize_with = "de_opt_u32")]
    pub max_tokens: Option<u32>,
    #[serde(default = "default_max_context_tokens")]
    pub max_context_tokens: u32,
    #[serde(default = "default_reserved_tokens")]
    pub reserved_tokens: u32,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default = "default_api_protocol")]
    pub api_protocol: String,
    #[serde(default = "default_store")]
    pub store: bool,
    pub reasoning: Option<ReasoningConfig>,

    /// Token 单价（可选）。缺席 = 不折算金额；见 [`ModelPricing`] 的「缺省 vs 零」。
    pub pricing: Option<ModelPricing>,

    /// 最小请求间隔（毫秒）；0 表示不限制。
    ///
    /// 执行方是 `BoundProvider` 持有的 `http::RateGate`：每轮 `round_trip` 在发出 POST
    /// 前先过闸，距上次派发不足这个间隔就等到可发送时刻，**不返回限流错误**；等待
    /// 期间中止信号可打断。 删掉的是零调用方的 trait getter（让缺口诚实留在
    /// 字段上），这道闸正是它点明的「独立的一笔」。
    #[serde(default = "default_rate_limit_ms")]
    pub rate_limit_ms: u64,

    /// 是否启用；禁用后无法被选为活动 Provider
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

fn default_temperature() -> f64 {
    0.7
}
fn default_max_context_tokens() -> u32 {
    // 默认 256k：多数主流模型上下文窗口的保守公共值
    262_144
}
fn default_reserved_tokens() -> u32 {
    4_096
}
fn default_timeout_secs() -> u64 {
    300
}
fn default_api_protocol() -> String {
    "openai_responses".to_string()
}
fn default_store() -> bool {
    false
}
fn default_cli_family() -> String {
    "qoder".to_string()
}
fn default_permission_mode() -> String {
    "auto".to_string()
}

impl Default for ModelProviderConfig {
    fn default() -> Self {
        Self {
            id: "default".to_string(),
            name: default_provider_name(),
            kind: default_model_kind(),
            local_model_url: None,
            local_model_path: None,
            local_model_size: None,
            cli_family: default_cli_family(),
            executable: String::new(),
            extra_args: String::new(),
            permission_mode: default_permission_mode(),
            provider: String::new(),
            api_base: String::new(),
            api_key: None,
            model: String::new(),
            temperature: default_temperature(),
            max_tokens: None,
            max_context_tokens: default_max_context_tokens(),
            reserved_tokens: default_reserved_tokens(),
            timeout_secs: default_timeout_secs(),
            api_protocol: default_api_protocol(),
            store: default_store(),
            reasoning: None,
            pricing: None,
            rate_limit_ms: default_rate_limit_ms(),
            enabled: default_enabled(),
        }
    }
}

/// Model Providers 注册表（多 Provider 容器，运行期内存视图）
#[derive(Debug, Clone, Default)]
pub struct ModelProvidersConfig {
    /// 所有 Provider，key 为 `ModelProviderConfig.id`
    pub providers: HashMap<String, ModelProviderConfig>,
    /// 当前默认 Provider ID
    pub default_provider_id: Option<String>,
}

impl ModelProviderConfig {
    /// 远程 HTTP 服务条目（旧值 `remote` 宽读等价）。
    pub fn is_http(&self) -> bool {
        matches!(self.kind.as_str(), MODEL_KIND_HTTP | LEGACY_KIND_REMOTE)
    }
    /// CLI 服务条目：拉起本地 CLI 进程，stdout 流即应答增量。
    pub fn is_stdio(&self) -> bool {
        self.kind == MODEL_KIND_STDIO
    }
    /// 本地模型条目（旧值 `local_model` 宽读等价）：**预留**，引擎托管未实现。
    pub fn is_local(&self) -> bool {
        matches!(self.kind.as_str(), "local" | LEGACY_KIND_LOCAL_MODEL)
    }
}

impl ModelProvidersConfig {
    /// 解析一个目标 Provider：按 provider_id 查找，未找到或禁用则降级到 default
    pub fn resolve(&self, provider_id: Option<&str>) -> Option<&ModelProviderConfig> {
        if let Some(id) = provider_id {
            if let Some(p) = self.providers.get(id) {
                if p.enabled {
                    return Some(p);
                }
            }
        }
        if let Some(default_id) = &self.default_provider_id {
            if let Some(p) = self.providers.get(default_id) {
                if p.enabled {
                    return Some(p);
                }
            }
        }
        // 兜底：按 id 取首个启用者，重启与运行期结果一致。
        self.providers
            .values()
            .filter(|p| p.enabled)
            .min_by(|left, right| left.id.cmp(&right.id))
    }
}
