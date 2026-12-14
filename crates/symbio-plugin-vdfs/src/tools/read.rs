//! `vdfs_read` —— 读取内容（**面向 LLM：带行号 + 分页**）
//!
//! 工具本身不认识任何地址协议：`path` 交给 [`ToolFs`] → [`UnifiedFs`] →
//! [`crate::protocols`]，由协议层决定读本地文件、虚拟资源还是 http/https URL。
//! 这里只剩「把读到的内容排成带行号的分页正文」这一件呈现工作。
//!
//! 网络分支的 `status` / `content_type` / `truncated` 经 [`ReadOutcome`] 展平回灌，
//! 本地与虚拟分支没有这些字段，序列化时自然消失，老调用方看到的形状不变。

use super::{tool, ToolFs};
use crate::protocols::ReadOutcome;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use symbio_plugin_api::{
    missing_caller, port_result, CapabilityMeta, CapabilityRiskLevel, ExecEnv, PluginError,
    PluginInvokeRequest, PortExecContext, PortExecutor, PortInput, PortOutcome,
};

/// 读文件工具（工具端口执行体）
pub struct ReadTool {
    fs: Arc<ToolFs>,
}

impl ReadTool {
    pub fn new(fs: Arc<ToolFs>) -> Self {
        Self { fs }
    }

    pub fn meta(&self) -> CapabilityMeta {
        tool(
            "vdfs_read",
            "读取内容（带行号、支持分页）。path 可以是本地/虚拟路径，也可以是 http:// 或 https:// URL（只读 GET 抓取网页/接口正文；不支持 POST 等写方法）。文本文件返回 content 字段（含行号与 [行 X-Y，共 N 行] 摘要）；二进制文件（如图片）返回 base64 的 b64 字段且 binary=true。目录没有正文可读——别换一种地址写法重试，改调 vdfs_list（path 原样可用）。",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "路径或 http/https URL，语义见上下文" },
                    "offset": { "type": "integer", "description": "起始行号（从 1 开始，默认 1）" },
                    "limit": { "type": "integer", "description": "返回的最大行数（默认全部）" }
                },
                "required": ["path"]
            }),
            vec![
                "{\"path\":\"README.md\"}",
                "{\"path\":\"src/main.rs\",\"limit\":50}",
                "{\"path\":\"https://example.com\"}",
            ],
            CapabilityRiskLevel::Low,
            // 读不改变工作目录：不声明任何行为（空集是显式的，见 `tools::tool`）。
            &[],
        )
    }
}

#[async_trait]
impl PortExecutor for ReadTool {
    async fn execute(&self, exec: PortExecContext, input: PortInput) -> PortOutcome {
        let Some(ctx) = exec.ctx else {
            return missing_caller();
        };
        let env = ExecEnv::from_request(&*ctx);
        port_result(self.run(input.payload, &env, ctx).await)
    }
}

impl ReadTool {
    async fn run(
        &self,
        args: Value,
        _env: &ExecEnv,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> Result<Value, PluginError> {
        super::ensure_required(&args, "path")?;
        let path = super::path_of(&args);
        let outcome: ReadOutcome = self.fs.read(&ctx, &path).await?;

        // 二进制（图片等）原样透传：VdfsContent 已含 b64 + mime，由多模态链路消费
        if outcome.content.binary {
            return Ok(serde_json::to_value(&outcome.content)?);
        }
        let Some(text) = outcome.content.text.as_deref() else {
            return Ok(serde_json::to_value(&outcome.content)?);
        };

        let lines: Vec<&str> = text.lines().collect();
        let total = lines.len();
        let offset = args
            .get("offset")
            .and_then(|v| v.as_u64())
            .map(|v| (v.max(1) as usize).saturating_sub(1))
            .unwrap_or(0);
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .map(|v| v as usize);
        let start = offset.min(total);
        let end = limit.map(|l| (start + l).min(total)).unwrap_or(total);

        let numbered: String = lines[start..end]
            .iter()
            .enumerate()
            .map(|(i, line)| format!("{}: {}", start + i + 1, line))
            .collect::<Vec<_>>()
            .join("\n");
        let summary = if start > 0 || end < total {
            format!("\n[行 {}-{}，共 {} 行]", start + 1, end, total)
        } else {
            format!("\n[共 {total} 行]")
        };

        let mut result = json!({
            "content": format!("{numbered}{summary}"),
            "path": path,
            "total_lines": total,
        });
        if let Some(status) = outcome.status {
            result["status"] = json!(status);
        }
        if let Some(content_type) = outcome.content_type {
            result["content_type"] = json!(content_type);
        }
        if let Some(truncated) = outcome.truncated {
            result["truncated"] = json!(truncated);
        }
        Ok(result)
    }
}

#[cfg(test)]
#[path = "read.test.rs"]
mod tests;
