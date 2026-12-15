//! LLM 工具的统一回执形状——**呈现层，不进契约层**。
//!
//! 各工具的回包都是「机器字段 + 人读说明」的固定形状；把字段与
//! 文案收在本模块，工具表只负责调 [`ToolFs`] 与填结果，不再各自手拼 JSON 字符串。
//!
//! 失败一律走 `PluginError`（调用方拿到错误而不是成功形状），因此回执**不带**
//! 恒为 `true` 的 `success` 死字段：成功即回执本身，失败即错误。
//!
//! `message` 只写一句摘要，**不重复机器字段里的数据**：`vdfs_search` 的结果只在
//! `results` 里出现一次，`message` 只报数量与截断——同一信息两份会让回执 token
//! 翻倍，模型也不会从第二份里多读到什么。

use crate::limits::MAX_SEARCH_RESULTS;
use crate::response::VdfsSearchResult;
use serde::Serialize;
use serde_json::Value;
use symbio_plugin_api::{PluginError, VdfsNode};

fn to_value<T: Serialize>(receipt: &T) -> Result<Value, PluginError> {
    Ok(serde_json::to_value(receipt)?)
}

/// `vdfs_delete` 回执
#[derive(Debug, Serialize)]
pub(crate) struct DeleteReceipt {
    pub path: String,
    pub message: String,
}

impl DeleteReceipt {
    pub fn new(path: &str) -> Self {
        Self {
            path: path.to_string(),
            message: format!("已删除 {path}"),
        }
    }

    pub fn into_value(self) -> Result<Value, PluginError> {
        to_value(&self)
    }
}

/// `vdfs_write` 回执
#[derive(Debug, Serialize)]
pub(crate) struct WriteReceipt {
    pub path: String,
    pub created: bool,
    pub message: String,
}

impl WriteReceipt {
    pub fn new(path: &str, created: bool, is_dir: bool) -> Self {
        let message = if is_dir {
            format!("已创建目录 {path}")
        } else if created {
            format!("已创建文件 {path}")
        } else {
            format!("已覆盖文件 {path}")
        };
        Self {
            path: path.to_string(),
            created,
            message,
        }
    }

    pub fn into_value(self) -> Result<Value, PluginError> {
        to_value(&self)
    }
}

/// `vdfs_edit` 回执
#[derive(Debug, Serialize)]
pub(crate) struct EditReceipt {
    pub path: String,
    pub replaced: usize,
    pub message: String,
}

impl EditReceipt {
    pub fn new(path: &str, replaced: usize, message: Option<&str>) -> Self {
        let message = match message.filter(|m| !m.is_empty()) {
            Some(m) => m.to_string(),
            None if replaced == 0 => format!("已编辑 {path}: 内容已为最新，无需修改"),
            None => format!("已编辑 {path}: 替换了 {replaced} 处"),
        };
        Self {
            path: path.to_string(),
            replaced,
            message,
        }
    }

    pub fn into_value(self) -> Result<Value, PluginError> {
        to_value(&self)
    }
}

/// `vdfs_search` 回执：结果列表 + 截断标志 + 一句摘要。
///
/// 结果只在 `results` 里出现一次；`message` 只报数量与截断状态（见模块文档）。
#[derive(Debug, Serialize)]
pub(crate) struct SearchReceipt {
    pub results: Vec<String>,
    pub truncated: bool,
    pub message: String,
}

impl SearchReceipt {
    pub fn from_result(data: VdfsSearchResult) -> Self {
        let mut results = data.results;
        let mut truncated = data.truncated;
        // 防线：`search_via` 已按上限截断，这里再复核一次，防止别的调用方交来更长清单。
        if results.len() > MAX_SEARCH_RESULTS {
            truncated = true;
            results.truncate(MAX_SEARCH_RESULTS);
        }
        results.sort();
        let count = results.len();
        let message = if count == 0 {
            "未找到匹配的文件。".to_string()
        } else if truncated {
            format!("结果已截断：仅显示前 {count} 个匹配")
        } else {
            format!("匹配 {count} 个")
        };
        Self {
            results,
            truncated,
            message,
        }
    }

    pub fn into_value(self) -> Result<Value, PluginError> {
        to_value(&self)
    }
}

/// LLM 读取路径下的 `node.schema` 投影：**只留机制契约，剥离呈现定义**。
///
/// `schema` 的主体是**呈现定义**（sections / fields / presets / actions / badges
/// ——给前端渲染器的表单布局），机制契约住在 `schema.contract`（给读写方的数据契约，
/// 见资源树规范）。LLM 是读写方，需要的是契约；呈现布局对它的读取决策是噪声，且
/// 同一份会随目录下每个节点重复下发（实测模型表单单份 ~18KB、29 个提供商预设，
/// 19 个模型节点即 ~350KB）。
///
/// 因此：有 `contract` 就只回 `{"contract": …}`；纯呈现节点（无契约）回 `None`。
/// **不碰 `new_type.schema`**——那是「这类资源怎么新建」的字段结构，LLM 新建时
/// 靠它；编辑已有资源的字段结构 LLM 可读 `body` 现有值得知。前端链路
/// （`vdfs-service`）不经过本回执，仍拿完整 schema。
fn project_node_schema_for_llm(mut node: VdfsNode) -> VdfsNode {
    if let Some(schema) = node.schema.as_ref() {
        if let Some(contract) = schema.get("contract") {
            node.schema = Some(serde_json::json!({ "contract": contract }));
            return node;
        }
    }
    node.schema = None;
    node
}

/// `vdfs_read` 回执：`node` 恒有，其余面按访问位给。
///
/// 缺失的面不落键（`skip_serializing_if`）——「没有这个面」与「这个面为空」在
/// 模型侧是两句话，不能压成同一个 `null`。
#[derive(Debug, Serialize)]
pub(crate) struct ReadReceipt {
    pub path: String,
    pub node: VdfsNode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl ReadReceipt {
    pub fn new(path: String, node: VdfsNode) -> Self {
        Self {
            path,
            node: project_node_schema_for_llm(node),
            children: None,
            truncated: None,
            body: None,
            message: None,
        }
    }

    pub fn into_value(self) -> Result<Value, PluginError> {
        to_value(&self)
    }
}

#[cfg(test)]
#[path = "receipt.test.rs"]
mod tests;
