//! `vdfs_read` —— **读一个地址**：自述、子项、正文一次给齐。
//!
//! ## 为什么只有一个读工具
//!
//! 模型拿到一个地址时并不知道它是「像文档一样有正文」还是「像目录一样有子项」。
//! 分成 `vdfs_stat` / `vdfs_list` / `vdfs_read` 三个工具时，它只能先猜一次、错了再换
//! 一个——这是**每读一个陌生地址平均两次往返**的来源。合并后一次调用就够：
//! 内部先取节点自述（`stat`），再按它的访问位决定给 `children` 还是 `body`。
//!
//! ## 三个面
//!
//! | 面 | 来源 | 什么时候有 |
//! |---|---|---|
//! | `node` | `stat` | 恒有（除非 `parts` 明确不要） |
//! | `children` | `list` | 节点可列（`l` 位） |
//! | `body` | `read` | 节点可读（`r` 位） |
//!
//! **缺省按访问位给齐**：有 `l` 位给 `children`、有 `r` 位给 `body`，`node` 恒给。
//! 这样最常见的两种意图（「看看这里有什么」「读这段内容」）都是零猜测的一次调用；
//! `parts` 用于明确的收窄（例如只想知道类型与访问位：`["node"]`）。
//!
//! `body` 上仍保留行号与分页——那是给模型读代码 / 长文本用的呈现，与合并不冲突。
//!
//! 工具本身不认识任何地址协议：`path` 交给 [`ToolFs`] → [`UnifiedFs`] →
//! [`crate::protocols`]，由协议层决定读本地文件、虚拟资源还是 http/https URL。

use super::{list, tool, ToolFs};
use crate::protocols::ReadOutcome;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use symbio_plugin_api::{
    missing_caller, port_result, CapabilityMeta, CapabilityRiskLevel, ExecEnv, PluginError,
    PluginInvokeRequest, PortExecContext, PortExecutor, PortInput, PortOutcome,
};

/// 可选的三个面。顺序即回包里的呈现顺序。
const FACES: [&str; 3] = ["node", "children", "body"];

/// 读地址工具（工具端口执行体）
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
            "读一个地址：一次给出节点自述（node）、目录的子项（children）或文件的正文（body），不必先猜它是文件还是目录。缺省 node + 按类型的那一面（目录给 children，文件给 body）；parts 可只要其中几面。path 可以是本地/虚拟路径，也可以是 http:// 或 https:// URL（只读 GET）。正文带行号与 [行 X-Y，共 N 行] 摘要；二进制返回 body.b64 且 body.binary=true。node.contract 是该地址的数据契约（children = 接受哪些子节点，body = 正文结构）；某面为 {\"$ref\":\"<地址>\"} 时用本工具读它。",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": super::PATH_SHORT },
                    "parts": {
                        "type": "array",
                        "items": { "type": "string", "enum": FACES },
                        "description": "只要哪几面；缺省 = node + 按类型的那一面（目录 children / 文件 body）"
                    },
                    "offset": { "type": "integer", "description": "正文起始行号（从 1 开始，默认 1）" },
                    "limit": { "type": "integer", "description": "正文返回的最大行数（默认全部）" },
                    "ignore": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "列子项时要忽略的名称 glob（如 ['*.tmp','node_modules']）"
                    }
                },
                "required": ["path"]
            }),
            vec![
                "{\"path\":\"README.md\"}",
                "{\"path\":\"vap://agent/main\"}",
                "{\"path\":\"src/main.rs\",\"offset\":1,\"limit\":50}",
                "{\"path\":\"vap://agent/main/message\",\"parts\":[\"node\"]}",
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

/// `parts` 的解析与校验：未知面名必须报错。
///
/// 静默忽略拼错的面名会让模型以为「要了但没给」——那比直接拒绝更贵，它会再试一次。
fn parts_of(args: &Value) -> Result<Option<Vec<String>>, PluginError> {
    let Some(raw) = args.get("parts") else {
        return Ok(None);
    };
    let Some(arr) = raw.as_array() else {
        return Err(PluginError::ValidationError(
            "parts 必须是数组，如 [\"node\",\"children\"]".to_string(),
        ));
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(name) = item.as_str() else {
            return Err(PluginError::ValidationError(
                "parts 的每一项都必须是字符串".to_string(),
            ));
        };
        if !FACES.contains(&name) {
            return Err(PluginError::ValidationError(format!(
                "parts 里有不认识的字段：{name}（可选：{}）",
                FACES.join(" / ")
            )));
        }
        out.push(name.to_string());
    }
    if out.is_empty() {
        return Err(PluginError::ValidationError(
            "parts 不能为空数组：至少给一面，或整个省略按缺省给".to_string(),
        ));
    }
    Ok(Some(out))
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
        let parts = parts_of(&args)?;

        // 一次自述决定这个地址能做什么——正是模型过去要自己猜的那一步。
        // 它也顺带完成了存在性与访问位校验：不存在 ⇒ 这里就报 NotFound。
        let node = self.fs.stat(&ctx, &path).await?;

        let explicit = |face: &str| -> bool {
            parts
                .as_ref()
                .is_some_and(|list| list.iter().any(|p| p == face))
        };
        // 缺省按**访问位**分面，而不是按名字猜：`l` 位 → children，`r` 位 → body。
        // 这让「看看这里有什么」与「读这段内容」两种最常见意图都不必写参数。
        // 两个位都没有（盲写收件箱那类）时只给 node——自述会说清它只收不发。
        let want_node = parts.is_none() || explicit("node");
        let want_children = if parts.is_some() {
            explicit("children")
        } else {
            node.access.list
        };
        let want_body = if parts.is_some() {
            explicit("body")
        } else {
            !node.access.list && node.access.read
        };

        // 显式点名了一个这个节点给不出的面：明说原因与下一步，不静默返回空。
        // 静默空值会让模型以为「这里什么都没有」，而真相是「你问错了面」。
        if want_children && !node.access.list {
            return Err(PluginError::ValidationError(format!(
                "'{path}' 没有 children 面（不是目录）。它可能有 body：去掉 parts 再读一次，或读它的父目录。"
            )));
        }
        if want_body && !node.access.read {
            return Err(PluginError::ValidationError(format!(
                "'{path}' 没有 body 面（不可读）。它可能有 children：去掉 parts 再读一次，或读它的某个子项。"
            )));
        }

        let mut out = json!({ "path": path });
        if want_node {
            out["node"] = serde_json::to_value(&node)?;
        }

        let mut message = String::new();
        if want_children {
            let items = self.fs.list(&ctx, &path).await?;
            // 工作目录根印成 `.`：`/` 是文件系统的绝对锚点，把空地址印成 `/`
            // 会让模型下一次照着它去列磁盘根。
            let shown = if path.is_empty() { "." } else { path.as_str() };
            let ignore_globs: Vec<glob::Pattern> = args
                .get("ignore")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str())
                        .filter_map(|pat| glob::Pattern::new(pat).ok())
                        .collect()
                })
                .unwrap_or_default();
            let (entries, truncated, receipt) = list::children_of(items, &ignore_globs, shown);
            out["children"] = json!(entries);
            out["truncated"] = json!(truncated);
            message = receipt;
        }
        if want_body {
            let outcome: ReadOutcome = self.fs.read(&ctx, &path).await?;
            out["body"] = body_of(&outcome, &args);
        }
        if !message.is_empty() {
            out["message"] = json!(message);
        }
        Ok(out)
    }
}

/// 正文面：二进制原样透传（多模态链路消费），文本排成带行号的分页。
///
/// `ReadOutcome` 的网络回执（`status` / `content_type` / `truncated`）展平进本面——
/// 它们是**这次读**的属性，不是节点的属性，因此不提到顶层去。
fn body_of(outcome: &ReadOutcome, args: &Value) -> Value {
    let content = &outcome.content;
    if content.binary {
        let mut body = serde_json::to_value(content).unwrap_or_else(|_| json!({}));
        if let Some(status) = outcome.status {
            body["status"] = json!(status);
        }
        if let Some(content_type) = &outcome.content_type {
            body["content_type"] = json!(content_type);
        }
        return body;
    }
    let Some(text) = content.text.as_deref() else {
        return serde_json::to_value(content).unwrap_or_else(|_| json!({}));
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

    let mut body = json!({
        "content": format!("{numbered}{summary}"),
        "total_lines": total,
    });
    if let Some(status) = outcome.status {
        body["status"] = json!(status);
    }
    if let Some(content_type) = &outcome.content_type {
        body["content_type"] = json!(content_type);
    }
    if let Some(truncated) = outcome.truncated {
        body["truncated"] = json!(truncated);
    }
    body
}

#[cfg(test)]
#[path = "read.test.rs"]
mod tests;
