//! 本地模型的加载 / 卸载协议：`engine.start` / `engine.stop` / `engine.load_status`。
//!
//! 调用方是 `model` 插件（用户的「加载 / 卸载模型」动作落在那里），不是人。
//! `engine` 插件拥有进程，`model` 拥有「用哪个模型文件、什么时候加载」的决定，
//! 因此协议只传这两样输入：文件路径与对外模型名。
//!
//! 跨插件面**只回答模型生命周期**：是否已加载、处于哪个阶段、端点是什么。
//! 引擎进程是否托管、子进程句柄、启动时间等属于 `engine` 的内部状态，不出插件；
//! 引擎自己的详情页仍可展示它们。
//!
//! 引擎定义（可执行文件、监听地址）仍归 `engine` 自己的资源；本协议**不**复制
//! 它们，也不传端口——`engine` 用自己的定义启动，回执里带端点。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 当前模型加载到哪一步。`loading` 期间端点可能还不可连接。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoadPhase {
    /// 没有加载任何模型（引擎未运行或已卸载）。
    #[default]
    Idle,
    /// 进程已拉起，正在加载权重 / 等待端口就绪。
    Loading,
    /// 模型可服务。
    Ready,
    /// 本次加载或卸载失败。
    Failed,
}

/// 一次加载 / 卸载动作的结果，也是 `engine.load_status` 的回执。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LoadStatus {
    pub phase: LoadPhase,
    /// 等价于 `phase == Ready`，供调用方直接判「能否接入本轮」。
    pub loaded: bool,
    /// 引擎的 OpenAI 兼容端点。
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// 面向用户的阶段说明（例如「端口尚未就绪」）。
    #[serde(default)]
    pub message: String,
}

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

/// 查询当前模型加载状态；不暴露引擎内部运行状态。
pub mod load_status {
    use super::*;

    /// 动作标识（也是 ctx 载荷桶键）。
    pub const ACTION_KEY: &str = "engine.load_status";

    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    pub struct Request {}

    impl ActionRequest for Request {
        const ACTION_KEY: &'static str = ACTION_KEY;
    }
}
