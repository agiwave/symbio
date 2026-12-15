//! LLM 工具的统一回执形状——**呈现层，不进契约层**。
//!
//! 五个工具的回包都是「成功标志 + 人读说明 + 机器字段」的固定形状；把字段与
//! 文案收在本模块，工具表只负责调 [`ToolFs`] 与填结果，不再各自手拼 JSON 字符串。

use crate::actions::MAX_SEARCH_RESULTS;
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
    pub success: bool,
    pub path: String,
    pub message: String,
}

impl DeleteReceipt {
    pub fn new(path: &str) -> Self {
        Self {
            success: true,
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
    pub success: bool,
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
            success: true,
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
    pub success: bool,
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
            success: true,
            path: path.to_string(),
            replaced,
            message,
        }
    }

    pub fn into_value(self) -> Result<Value, PluginError> {
        to_value(&self)
    }
}

/// `vdfs_search` 回执：结果列表 + 总计 + 截断提示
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
        if results.len() > MAX_SEARCH_RESULTS {
            truncated = true;
            results.truncate(MAX_SEARCH_RESULTS);
        }
        results.sort();

        let message = if results.is_empty() {
            "未找到匹配的文件。".to_string()
        } else {
            let mut msg = results.join("\n");
            if truncated {
                msg.push_str(&format!(
                    "\n\n[结果已截断：显示前 {MAX_SEARCH_RESULTS} 个匹配]"
                ));
            }
            msg.push_str(&format!("\n\n总计: {} 个文件", results.len()));
            msg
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
            node,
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
