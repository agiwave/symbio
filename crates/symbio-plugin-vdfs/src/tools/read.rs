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
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use symbio_plugin_api::{
    missing_caller, port_result, vdfs_read, CapabilityMeta, CapabilityRiskLevel, ExecEnv,
    PluginError, PluginInvokeRequest, PortExecContext, PortExecutor, PortInput, PortOutcome,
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
            "读一个地址：一次给出节点自述（node）、目录的子项（children）或文件的正文（body），不必先猜它是文件还是目录。缺省 node + 按类型的那一面（目录给 children，文件给 body）；parts 可只要其中几面。path 可以是本地/虚拟路径，也可以是 http:// 或 https:// URL（只读 GET）。正文带行号与 [行 X-Y，共 N 行] 摘要；二进制返回 body.b64 且 body.binary=true。node.schema.contract 是该地址的数据契约（children = 接受哪些子节点，body = 正文结构）；某面为 {\"$ref\":\"<地址>\"} 时用本工具读它。",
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

        // **一次调用**把三面拿齐。存在性与访问位校验也在这一个往返里完成：
        // 不存在 ⇒ 这里就报 NotFound；不可读 ⇒ provider 在 `wants` 为真时报错。
        //
        // 工具层不传 children 窗口参数：`limit` 在本工具里是**正文行数**，
        // 而契约的 `limit` / `before` / `with_hidden` 是子项窗口。子项截断由
        // `list::children_of` 的 `MAX_ENTRIES` 统一做；窗口参数留给前端与内部
        // 调用，不展开成 LLM 工具参数，避免把工具面撑成第二个协议。
        let req = vdfs_read::Request {
            parts: parts
                .as_ref()
                .map(|list| list.iter().map(|n| face_of(n)).collect()),
            ..Default::default()
        };
        let resp = self.fs.inspect(&ctx, &path, &req).await?;

        let want_node = parts
            .as_ref()
            .map(|list| list.iter().any(|n| n == "node"))
            .unwrap_or(true);

        let mut out = json!({ "path": resp.path });
        if want_node {
            out["node"] = serde_json::to_value(&resp.node)?;
        }

        let mut message = String::new();
        if let Some(ch) = resp.children {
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
            let (entries, truncated, receipt) = list::children_of(ch.items, &ignore_globs, shown);
            out["children"] = json!(entries);
            // 两种截断取并集：窗口截断（provider 说还有下一页）与条目上限截断
            // （这一层不把几千条塞进上下文）。对模型是同一句话：还有更多。
            out["truncated"] = json!(truncated || ch.truncated);
            message = receipt;
        }
        if let Some(body) = resp.body {
            out["body"] = body_of(&body, &args);
        }
        if !message.is_empty() {
            out["message"] = json!(message);
        }
        Ok(out)
    }
}

/// 面名 → 契约枚举（`parts_of` 已校验过，这里不会落空）。
fn face_of(name: &str) -> vdfs_read::Face {
    match name {
        "children" => vdfs_read::Face::Children,
        "body" => vdfs_read::Face::Body,
        _ => vdfs_read::Face::Node,
    }
}

/// 正文面：二进制原样透传（多模态链路消费），文本排成带行号的分页。
///
/// `ReadOutcome` 的网络回执（`status` / `content_type` / `truncated`）展平进本面——
/// 它们是**这次读**的属性，不是节点的属性，因此不提到顶层去。
fn body_of(body: &vdfs_read::Body, args: &Value) -> Value {
    let content = &body.content;
    if content.binary {
        let mut out = serde_json::to_value(content).unwrap_or_else(|_| json!({}));
        if let Some(status) = body.status {
            out["status"] = json!(status);
        }
        if let Some(content_type) = &body.content_type {
            out["content_type"] = json!(content_type);
        }
        if let Some(truncated) = body.truncated {
            out["truncated"] = json!(truncated);
        }
        return out;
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

    let mut out = json!({
        "content": format!("{numbered}{summary}"),
        "total_lines": total,
    });
    if let Some(status) = body.status {
        out["status"] = json!(status);
    }
    if let Some(content_type) = &body.content_type {
        out["content_type"] = json!(content_type);
    }
    if let Some(truncated) = body.truncated {
        out["truncated"] = json!(truncated);
    }
    out
}

#[cfg(test)]
#[path = "read.test.rs"]
mod tests;
