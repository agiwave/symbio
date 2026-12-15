//! 动作：**连接测试**（模型 / MCP / 技能这类外部资源的连通性自检）。
//!
//! 动作标识由动作自己拥有；地址由调用方经 `route(path)` 给出。VDFS 只透传
//! `(地址, 动作标识, 载荷)`，不解释语义：请求只固定外层 `payload` 桶，桶内由
//! owner 按资源类型解释。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kernel::plugin::ActionRequest;

/// 动作：对 `path` 指向的资源做一次连接测试。
pub const ACTION_KEY: &str = "vdfs.test";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Request {
    /// 动作载荷（可选；形状由 provider 自持）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}
