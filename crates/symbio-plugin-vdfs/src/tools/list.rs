//! `vdfs_list` —— 列出目录下的直接子项（**面向 LLM：ignore 过滤 + 目录优先排序**）
//!
//! 本工具通过 [`ToolFs::list`] 访问文件系统，拿到条目列表
//! （[`VdfsItem`] = 地址 + `VdfsNode`）后按名称 glob 做 ignore 过滤，
//! 封装成 `{entries:[{name,type,size,modified}], truncated, count, message}` 形状。
//!
//! 条目地址在本工具里用不上（只报 `name`），所以只取 `item.node`。
//!
//! `VdfsItem`
//!
//! **虚拟目录 `vap://`**：系统资源类别统一挂接在此目录之下；对 `vap://` 列目录
//! 即返回当前可访问的全部类别，无需独立工具。

use super::{tool, ToolFs};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use symbio_plugin_api::{
    missing_caller, port_result, CapabilityMeta, CapabilityRiskLevel, ExecEnv, PluginError,
    PluginInvokeRequest, PortExecContext, PortExecutor, PortInput, PortOutcome, VdfsNode,
};

const MAX_ENTRIES: usize = 2000;

/// 条目**一行说明**的字符上限。
///
/// 80 是「一眼读完、不换行」的经验值：再长模型也会跳过，只是白付字节。
/// 完整说明仍可通过 `vdfs_stat` 读到 `description`。
const DESC_MAX_CHARS: usize = 80;

/// 节点 → 列表条目（**只挑模型要看的字段**）。
///
/// 这一段是 list 的**呈现契约**，单独成函数是为了能直接喂一个构造好的节点去测：
/// 走真实磁盘的用例只能造出「没有 description / contract」的物理节点，回显逻辑
/// 在那里永远测不到。
fn entry_of(n: &VdfsNode) -> Value {
    let mut entry = json!({
        "name": n.name,
        "type": if n.is_dir() { "directory" } else { "file" },
        "size": n.size.unwrap_or(0),
        "modified": n.updated_at.unwrap_or(0),
    });
    // 一行说明：模型列一次目录就知道每一项是干什么的，不必逐项 stat 去猜。
    // 截断是刻意的——这是**发现线索**，不是文档；要看全文用 vdfs_stat。
    if let Some(desc) = n
        .description
        .as_deref()
        .and_then(|d| one_line(d, DESC_MAX_CHARS))
    {
        entry["description"] = json!(desc);
    }
    // 契约**只报有哪几面**，绝不内联正文：list 是每次调用都会走的最热路径，
    // 把最贵的东西放在这里，重复的字节会稀释模型对当前任务的注意力。
    if let Some(contract) = n.contract.as_deref() {
        let faces = contract.faces();
        if !faces.is_empty() {
            entry["contract"] = json!(faces);
        }
    }
    entry
}

/// 把说明压成一行并截断（超长补省略号）。
///
/// 压平换行是必需的一步：目录说明常写成多行小段，原样带进列表会让「一行一个
/// 条目」的结构在读的时候散架。
fn one_line(text: &str, max_chars: usize) -> Option<String> {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    let total = flat.chars().count();
    let mut out: String = flat.chars().take(max_chars).collect();
    if total > max_chars {
        out.push('…');
    }
    Some(out)
}

/// 列目录工具（工具端口执行体）
pub struct ListTool {
    fs: Arc<ToolFs>,
}

impl ListTool {
    pub fn new(fs: Arc<ToolFs>) -> Self {
        Self { fs }
    }

    pub fn meta(&self) -> CapabilityMeta {
        tool(
            "vdfs_list",
            "列出目录下的直接子项（文件与子目录）。每项返回 name / type（directory|file）/ size / modified，可能还带 description（一行说明）与 contract（本节点的契约面名，如 [\"children\",\"body\"]）——要看契约全文用 vdfs_stat。支持 ignore 按名称 glob 过滤（如 ['*.tmp','node_modules']）。系统资源类别挂接在虚拟目录 'vap://' 下——列 'vap://' 可枚举当前可访问的全部类别（如 plugin_manager/agent 等），列 'vap://<类别>/...' 深入具体资源。",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": super::PATH_SHORT },
                    "ignore": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "要忽略的文件/目录名称模式（glob，如 ['*.tmp', 'node_modules']）"
                    }
                },
                "required": ["path"]
            }),
            vec!["{\"path\":\".\",\"ignore\":[\"target\",\"node_modules\"]}", "{\"path\":\"src\"}", "{\"path\":\"vap://\"}"],
            CapabilityRiskLevel::Low,
            // 列举不改变工作目录：不声明任何行为。
            &[],
        )
    }
}

#[async_trait]
impl PortExecutor for ListTool {
    async fn execute(&self, exec: PortExecContext, input: PortInput) -> PortOutcome {
        let Some(ctx) = exec.ctx else {
            return missing_caller();
        };
        let env = ExecEnv::from_request(&*ctx);
        port_result(self.run(input.payload, &env, ctx).await)
    }
}

impl ListTool {
    async fn run(
        &self,
        args: Value,
        _env: &ExecEnv,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> Result<Value, PluginError> {
        let raw = args;
        super::ensure_required(&raw, "path")?;
        let path = raw
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let items = self.fs.list(&ctx, &path).await?;

        // ignore 过滤（按文件名 glob）
        let ignore: Vec<String> = raw
            .get("ignore")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let ignore_globs: Vec<glob::Pattern> = ignore
            .iter()
            .filter_map(|pat| glob::Pattern::new(pat).ok())
            .collect();

        let mut entries: Vec<Value> = Vec::new();
        for it in items {
            let n = &it.node;
            if ignore_globs.iter().any(|g| g.matches(&n.name)) {
                continue;
            }
            entries.push(entry_of(n));
            if entries.len() >= MAX_ENTRIES {
                break;
            }
        }

        // 目录在前、文件在后，各自按名称排序（与 provider 的 list 同一口径）。
        // ⚠️ 判据是 `type` 字符串的字典序的反面：这里**显式比布尔**，不靠
        // "directory" < "file" 这种字面量巧合——一旦呈现形状改名，排序会静默反向。
        let is_dir = |e: &Value| e["type"].as_str() == Some("directory");
        entries.sort_by(|a, b| {
            is_dir(b).cmp(&is_dir(a)).then_with(|| {
                a["name"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["name"].as_str().unwrap_or(""))
            })
        });

        let truncated = entries.len() >= MAX_ENTRIES;
        // 工作目录根在回执里印成 `.`——`/` 已经是文件系统的绝对锚点，
        // 把空地址显示成 `/` 会让模型下一次照着它去列磁盘根。
        let shown = if path.is_empty() { "." } else { path.as_str() };
        // 回执自带账目：条目数按类型分开报。弱模型只会照抄它读到的那一段，
        // 「28 个条目」写在 message 里它就知道自己该说几个；只给一个总数时，
        // 它数了前 17 行便宣布其余的「是第二层」（实测会话 cli1a175d1ea440）。
        let dirs = entries.iter().filter(|e| is_dir(e)).count();
        let files = entries.len() - dirs;
        let message = if entries.is_empty() {
            format!("目录 '{shown}' 为空或无可列举条目。")
        } else {
            format!(
                "已列举 {} 个条目（{dirs} 个目录 + {files} 个文件），全部在第一层。",
                entries.len()
            )
        };

        Ok(json!({
            "entries": entries,
            "truncated": truncated,
            "count": entries.len(),
            "message": message,
        }))
    }
}

#[cfg(test)]
#[path = "list.test.rs"]
mod tests;
