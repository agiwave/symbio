//! `engine.start` / `engine.stop`：本地推理引擎的启停协议。
//!
//! 调用方是 `model` 插件（用户的「加载 / 卸载模型」动作落在那里），不是人。
//! `engine` 插件拥有进程，`model` 拥有「用哪个模型文件、什么时候加载」的决定，
//! 因此协议只传这两样输入：文件路径与对外模型名。
//!
//! 引擎定义（可执行文件、监听地址）仍归 `engine` 自己的资源；本协议**不**复制
//! 它们，也不传端口——`engine` 用自己的定义启动，回执里带端点。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 启动引擎并加载指定模型文件。
pub mod start {
    use super::*;

    /// 动作标识（也是 ctx 载荷桶键）。
    pub const ACTION_KEY: &str = "engine.start";

    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    pub struct Request {
        /// 由 `model` 管理的模型文件绝对路径。
        #[serde(default)]
        pub model_path: String,
        /// 对外声明的模型名（`model` 侧 provider 的 `model` 字段）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub model_name: Option<String>,
    }

    impl ActionRequest for Request {
        const ACTION_KEY: &'static str = ACTION_KEY;
    }
}

/// 停止引擎（卸载当前模型）。
pub mod stop {
    use super::*;

    /// 动作标识（也是 ctx 载荷桶键）。
    pub const ACTION_KEY: &str = "engine.stop";

    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    pub struct Request {}

    impl ActionRequest for Request {
        const ACTION_KEY: &'static str = ACTION_KEY;
    }
}
