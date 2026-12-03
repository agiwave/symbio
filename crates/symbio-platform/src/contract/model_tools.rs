//! 模型侧工具投影的请求契约（`model.project_tools`）。
//!
//! agent 在轮首把**本暴露视图**（候选能力的内部身份）经这条契约交给 model，
//! 取回 `{ exposed, aliases, collisions }` 原样落 `agent.config`。名单是输入，
//! 响应形状归投影方（model）解释，本契约只锁请求。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 请求模型插件做一次工具投影：候选能力的内部身份清单。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectToolsRequest {
    /// 候选能力的内部身份（wire 别名与碰撞组由投影方给出）。
    #[serde(default)]
    pub names: Vec<String>,
}

impl ActionRequest for ProjectToolsRequest {
    const ACTION_KEY: &'static str = "model.project_tools";
}
