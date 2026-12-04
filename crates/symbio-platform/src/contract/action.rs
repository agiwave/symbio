//! provider 动作的**回包形状**（机制，不是某个动作）。
//!
//! 动作标识住在各自的动作模块（`vdfs_test` / `vdfs_import` / 插件本地动作），
//! 这里只统一「做完之后怎么回答」：成功与否、给用户的一句话、机器读的 `data`。
//! 回包不携带动作名——动作名是请求的标识，回包由具体动作的返回类型确定。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 动作回包：`ok` / `message` 是**给用户看**的口径，`data` 是**机器读**的载荷。
///
/// `data` 形状随动作而定（导出是 zip 的 `b64`、注册表是 `{"plugins": …}`、截断是
/// 被删条目的 id 列表）。没有机器载荷的动作留 `None`。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Outcome {
    /// 动作是否成功。
    #[serde(default)]
    pub ok: bool,
    /// 给用户看的一句话结果（provider 用自己的语言说清楚发生了什么）。
    #[serde(default)]
    pub message: String,
    /// 机器读的载荷（形状随动作；无载荷动作为 `None`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl Outcome {
    /// 成功回包（无 `data`）。
    pub fn ok(message: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: message.into(),
            data: None,
        }
    }

    /// 成功回包，带机器读载荷。
    pub fn with_data(message: impl Into<String>, data: Value) -> Self {
        Self {
            ok: true,
            message: message.into(),
            data: Some(data),
        }
    }
}
