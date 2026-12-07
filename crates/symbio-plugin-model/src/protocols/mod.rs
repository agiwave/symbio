//! MODEL 协议模块 —— 协议契约（model 插件私有）。
//!
//! `trait ModelProtocol`（协议适配钩子）是 model 插件的**私有抽象**：
//! 钩子签名全部收 `&ModelProviderConfig`（持久化配置 schema），由
//! `bound_provider::BoundProvider` 绑定配置与协议后实现 core 的纯
//! `ModelProvider` trait。core 不承载任何协议抽象——插件外部只见
//! `dyn ModelProvider`。
//!
//! 本模块同时承载：
//! - `ModelProtocolEvent`：协议适配器产出的**统一事件方言**——它是
//!   [`sse::SseLineParser::parse_line`] 的返回类型，由 `super::stream` 的流循环消费
//! - `MODEL_PROTOCOL_*` 注册常量（插件内部实现细节，不外泄）
//! - `resolve_protocol_id`：`api_protocol` 值 → 注册 id 的校验（未登记即 `None`，不兜底）
//! - 各协议实现（openai_chat / openai_responses / anthropic_messages / gemini_api）
//!   与 OpenAI 兼容网关的上下文探测（context_probe）
//! - [`sse`]：`SseLineParser` / `SsePartialLineExtractor` 行解析契约
//!   （2026-09-26 由 `symbio_plugin_api::llm::sse` 迁入，理由见该文件文档头）
//!
//! 协议的连通性验证统一为 `ModelProtocol::ping` 直调。

mod anthropic_messages;
mod context_probe;
mod gemini_api;
pub(crate) mod openai_chat;
mod openai_responses;
mod partial_json;
mod profile;
mod sse;

pub(crate) use sse::utf8_chunk;
pub use sse::{SseLineParser, SsePartialLineExtractor};

use std::collections::BTreeMap;

use crate::round::{ModelFinishReason, ModelUsage};
use async_trait::async_trait;
use reqwest::header::HeaderMap;
use serde_json::Value;
use symbio_plugin_api::chat_node::ChatNode;
use symbio_plugin_api::{CapabilityMeta, PluginError};

use super::model_providers::ModelProviderConfig;

// ============ Model 协议 id ============

/// Anthropic Messages 协议
pub const MODEL_PROTOCOL_ANTHROPIC_MESSAGES: &str = "anthropic_messages";
/// OpenAI Chat Completions 协议
pub const MODEL_PROTOCOL_OPENAI_CHAT: &str = "openai_chat";
/// OpenAI Responses 协议
pub const MODEL_PROTOCOL_OPENAI_RESPONSES: &str = "openai_responses";
/// Gemini API 协议
pub const MODEL_PROTOCOL_GEMINI_API: &str = "gemini_api";

/// 校验用户配置的 `api_protocol` 是否为注册 id。
///
/// 只认四个完整注册 id（`openai_responses` / `openai_chat` /
/// `anthropic_messages` / `gemini_api`）——与配置参考 RE-001 的合法值一致。
/// 未发布产品、无存量配置需兼容（SP-003 §6），短别名一律不认。
///
/// **未识别值返回 `None`，不兜底**。兜底 `openai_chat` 会把「配了 anthropic 却发
/// OpenAI 请求体」伪装成一次可用的配置：错误不在保存时报，而要等运行期的 4xx / 空流
/// 才暴露，且症状指不到协议解析这一层。判据方向与
/// `CapabilityRiskLevel::from_name`
/// 一致——**宁可报错，不静默放宽**。
pub fn resolve_protocol_id(api_protocol: &str) -> Option<&'static str> {
    match api_protocol {
        MODEL_PROTOCOL_OPENAI_RESPONSES => Some(MODEL_PROTOCOL_OPENAI_RESPONSES),
        MODEL_PROTOCOL_OPENAI_CHAT => Some(MODEL_PROTOCOL_OPENAI_CHAT),
        MODEL_PROTOCOL_ANTHROPIC_MESSAGES => Some(MODEL_PROTOCOL_ANTHROPIC_MESSAGES),
        MODEL_PROTOCOL_GEMINI_API => Some(MODEL_PROTOCOL_GEMINI_API),
        _ => None,
    }
}

/// 从一行 SSE 文本取出 `data:` 之后的载荷。
///
/// 容忍「那个空格在不在」：规范写的是 `data: `，但网关 / 反代在转发时常把空格
/// 去掉或换成 tab。严格匹配的后果不是报错而是**静默空流**——请求成功、一个字都
/// 没有，连 `[DONE]` 都匹配不上，排查成本极高。
///
/// 行尾的 `\r` 一并去掉：分块边界可能把它留在行里，`serde_json` 会因尾随字符
/// 解析失败。返回 `None` = 这一行不是数据行（空行 / 注释 / `event:` 等）。
pub fn sse_data(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("data:")?;
    let rest = rest.strip_prefix([' ', '\t']).unwrap_or(rest);
    Some(rest.trim_end())
}

/// 从协议错误对象里取**面向用户的一句话**。
///
/// 网关的内联错误帧长这样（AMD Radeon 网关实测）：
/// `{"code":"streaming_error","details":{...},"message":"Upstream stream terminated…"}`。
///
/// 为什么必须提取而不是 `err.to_string()`：整个 error 对象直接当消息会变成一屏
/// JSON 糊在用户脸上（本仓 `http.rs` 的同名纪律：**不回显原始 API JSON**），且
/// `code` 这类机读字段本是给判据用的，不是给人读的。
///
/// 降级顺序：`message` → `code` → 原样 JSON。**最后一级不是摆设**：只认
/// `message` 的旧写法在 `{"error":{"code":"streaming_error"}}` 这种没有
/// `message` 的帧上**一条事件都不发**，网关故障于是伪装成正常空流——
/// 那比报错难看得多（错误被吞，排查无迹）。
pub(crate) fn error_text(err: &Value) -> String {
    for key in ["message", "code"] {
        if let Some(s) = err
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            return s.to_string();
        }
    }
    err.to_string()
}

/// 连接测试（`vdfs.test`）的等待上限：`min(timeout_secs, 120s)`。
///
/// ## 为什么不是固定的 10s
///
/// 固定 10s 会把「本地模型正在加载」误判成网络故障。LM Studio / Ollama / vLLM
/// 上的冷模型首次推理动辄十几秒起步（实测同一端点同一份请求在 2.7s～15.6s 之间
/// 波动），于是连接测试报「Network error」而模型其实完全可用。
///
/// ## 为什么是这两个数
///
/// 下限不设：`timeout_secs` 是用户对同一个端点声明的等待上限，探测没有理由比
/// 正常对话更短。上限 120s 因为前端等待动作回执的预算更大但不无限（见
/// `packages/ui/src/services/adr.ts` 的 `ACTION_TIMEOUT_MS`）：服务端比它更晚
/// 才放弃时，用户只会先看到前端超时。端点根本不应答时由连接超时（10s）先报错。
pub(crate) fn probe_timeout(cfg: &ModelProviderConfig) -> std::time::Duration {
    const CAP: u64 = 120;
    std::time::Duration::from_secs(cfg.timeout_secs.min(CAP))
}

/// 传输层错误文本：把 reqwest 的**错误链**摊开。
///
/// `reqwest::Error` 的 `Display` 只说「error sending request for url (…)」，真正
/// 的原因（`operation timed out` / `connection refused` / DNS）在 `source()` 里。
/// 只打第一层的后果是超时被读成「连不上服务器」——连接测试因此失去诊断价值。
pub(crate) fn transport_error_text(err: &reqwest::Error) -> String {
    use std::error::Error as _;
    let mut text = format!("Network error: {err}");
    let mut source = err.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// LLM 可见的工具描述：把 `CapabilityMeta.examples` 追加到 description 之后。
///
/// ## 为什么在 model 而不在 core
///
/// 「examples 要送达 LLM」是**协议适配层的组装细节**：core 的 `CapabilityMeta`
/// 只声明 examples 存在，是否拼、以什么措辞拼，由各协议决定——四个协议的请求体
/// 形状本就不同。此前它是 `CapabilityMeta` 上的一个方法，但消费方只有本模块的
/// 四个协议实现，按「依赖方数量」判据下沉到这里。
///
/// 无 examples 时直接返回原 description，零开销。
pub fn description_for_llm(meta: &CapabilityMeta) -> String {
    match &meta.examples {
        Some(exs) if !exs.is_empty() => {
            format!("{}\n\n示例：\n{}", meta.description, exs.join("\n"))
        }
        _ => meta.description.clone(),
    }
}

/// 工具在模型侧的 wire 名：按 canonical 名查装配期别名表，命中用别名、
/// 未命中回退 canonical 名本身（老夹具 / 空别名表兼容）。
///
/// 与 [`description_for_llm`] 同为四个协议共用的装配口径：别名是**描述数据**，
/// 由装配期一次算出、随 `agent.config` 下发；协议侧只读同一份表，不再各自做字符集
/// 投影。线上工具名本就在协议字符集内，故命中值与回退值都等于旧投影结果——请求形状
/// 逐字不变。
pub fn wire_name_for_llm(meta: &CapabilityMeta, aliases: &BTreeMap<String, String>) -> String {
    aliases
        .get(&meta.name)
        .cloned()
        .unwrap_or_else(|| meta.name.clone())
}

/// 标准协议事件 —— 把不同提供商的流解析成**统一方言**。
///
/// ## 依赖方对照表（ 决策 2）
///
/// | 角色 | 谁 |
/// |---|---|
/// | 生产方 | `anthropic_messages` · `gemini_api` · `openai_chat` · `openai_responses`（完整行）；`partial_json::JsonLineExtractor`（未结束行的增量） |
/// | 消费方 | `super::stream::parse_sse_stream`（唯一消费者，把事件折进 `RoundOutput` 并实时下发子节点） |
///
/// **两个角色同处 model 插件**，所以本枚举不进共享层——它是插件内部方言，
/// 不是跨模块契约。对外（agent）可见的只有 `ModelProvider::round_trip` 的返回
/// 类型 `RoundOutput`，协议细节被刻意挡在 trait 之后。
#[derive(Debug, Clone)]
pub enum ModelProtocolEvent {
    /// 文本内容增量
    ContentDelta(String),
    /// 思考/推理过程增量
    ReasoningDelta(String),
    /// 工具调用增量 (index, id, name, arguments_delta)
    ToolCallDelta(usize, Option<String>, Option<String>, Option<String>),
    /// 响应 ID (用于 OpenAI Responses API)
    ResponseId(String),
    /// 错误信息
    Error(String),
    /// 流结束原因（一轮响应最多出现一次）
    Finish(ModelFinishReason),
    /// 用量统计
    Usage(ModelUsage),
}

/// 协议适配钩子 —— model 插件私有契约。
///
/// 钩子签名一律收 `&ModelProviderConfig`（持久化配置 schema），不收
/// `&ModelProvider`（配置 + 协议实例的运行期聚合体）：协议实现只读配置字段，
/// 与绑定方式解耦。
///
/// **行解析在 [`sse`]**：本 trait 以 [`SseLineParser`] 为父 trait，而
/// `super::stream::parse_sse_stream` 只认那个契约（完整行 + 未结束行的增量提取）。
/// 契约与四个协议实现同处本模块，于是「谁实现、谁消费」都在一屏之内；
/// 内核因此不必认识任何协议字段名，也不必承载协议抽象。
#[async_trait]
pub trait ModelProtocol: SseLineParser + Send + Sync {
    /// 请求目标 URL（含路径）
    fn get_api_url(&self, cfg: &ModelProviderConfig) -> String;

    /// 请求头（鉴权 + 协议版本等）
    fn get_headers(&self, cfg: &ModelProviderConfig) -> HeaderMap;

    /// 构造请求体 JSON
    fn prepare_request(
        &self,
        cfg: &ModelProviderConfig,
        system_prompt: &str,
        messages: &[ChatNode],
        tools: &[CapabilityMeta],
        aliases: &BTreeMap<String, String>,
    ) -> Value;

    /// 连通性验证（最小请求探测；默认实现 fail-closed）
    async fn ping(&self, cfg: &ModelProviderConfig) -> Result<(), PluginError> {
        let _ = cfg;
        Err(PluginError::InternalError(
            "protocol does not implement ping".to_string(),
        ))
    }

    /// 探测网关真实可用上下文（尽力而为；None = 不可探测，回退配置值）
    async fn query_context_limit(&self, _cfg: &ModelProviderConfig) -> Option<u32> {
        None
    }
}

#[cfg(test)]
#[path = "mod.test.rs"]
mod tests;
