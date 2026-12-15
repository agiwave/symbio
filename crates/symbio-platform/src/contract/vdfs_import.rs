//! 动作：**导入**（把一份 zip 快照写进目标地址；与 `vdfs.export` 互为逆向）。
//!
//! 请求只固定外层 `payload` 桶，桶内形状由 owner 按资源类型解释。整包约定为
//! `{ filename, b64 }`，provider 把它解释为「用这个包建出 / 覆盖本目录下的一份资源」——
//! 具体语义由 provider 自持；调用方按载荷形状识别整包，不按动作名。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kernel::plugin::ActionRequest;

/// 动作：向 `path` 指向的资源目录导入一份快照。
pub const ACTION_KEY: &str = "vdfs.import";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Request {
    /// 动作载荷（可选；形状由 provider 自持）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}
