//! 动作：**导入**（把一份 zip 快照写进目标地址；与 `vdfs.export` 互为逆向）。
//!
//! 载荷是一个 zip 的字节（`VdfsContent::b64` 通道），provider 把它解释为「用这个包
//! 建出 / 覆盖本目录下的一份资源」——具体语义由 provider 自持。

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
