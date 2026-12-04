//! 动作：**导出**（把整目录资源打包成一个 zip 随回包 `data` 返回）。
//!
//! 导出是**整目录包**的搬运，不是某个节点内容的读：产物不属于被导出的目录，是它的
//! 快照。因此它是 provider 自持的动作，而不是读。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kernel::plugin::ActionRequest;

/// 动作：导出 `path` 指向的资源目录。
pub const ACTION_KEY: &str = "vdfs.export";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Request {
    /// 动作载荷（可选；形状由 provider 自持）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}
