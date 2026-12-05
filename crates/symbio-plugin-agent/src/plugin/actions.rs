//! 会话地址上的动作：**一个动作一个模块、一个标识**。
//!
//! 这些动词只服务 agent 自己的会话/收件箱资源，不属于跨插件契约。动作标识不再塞进
//! 通用 `vdfs.action` 信封；每个动作独立拥有 `ACTION_KEY`，线上分发按标识直接命中。
//!
//! 载荷形状由动作自己解释。当前会话动作都不需要参数（落点由地址给出），`payload`
//! 留给 provider 自持的扩展字段；缺席即 `None`，不静默成空对象。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use symbio_platform::kernel::plugin::ActionRequest;

macro_rules! session_action {
    ($module:ident, $key:literal, $doc:literal) => {
        #[doc = $doc]
        pub mod $module {
            use super::*;

            /// 动作标识（也是 ctx 载荷桶键）。
            pub const ACTION_KEY: &str = $key;

            #[derive(Debug, Clone, Default, Serialize, Deserialize)]
            pub struct Request {
                /// 动作载荷（可选；形状由动作自持）。
                #[serde(default, skip_serializing_if = "Option::is_none")]
                pub payload: Option<Value>,
            }

            impl ActionRequest for Request {
                const ACTION_KEY: &'static str = ACTION_KEY;
            }
        }
    };
}

/// 动作：向该会话发送一条用户消息。落点由会话地址给出，`text` 是消息正文。
pub mod send {
    use super::*;

    pub const ACTION_KEY: &str = "agent.send";

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct Request {
        pub text: String,
    }

    impl ActionRequest for Request {
        const ACTION_KEY: &'static str = ACTION_KEY;
    }
}

session_action!(abort, "agent.abort", "动作：中止该会话正在进行的活动。");
session_action!(
    clear,
    "agent.clear",
    "动作：清空该列表资源（保留容器本身）。"
);
session_action!(
    list_inbox,
    "agent.list_inbox",
    "动作：在会话根列出待消费消息，不暴露内部收件箱地址。"
);
session_action!(
    update_message,
    "agent.update_message",
    "动作：在会话根改写指定消息；请求载荷携带 message_id 与原消息补丁。"
);
session_action!(
    truncate,
    "agent.truncate",
    "动作：删除该条目及其之后的全部条目。"
);
session_action!(
    expand_skeleton,
    "agent.expand_skeleton",
    "动作：惰性重取一条已完成骨架消息的子树。"
);
session_action!(
    switch_branch,
    "agent.switch_branch",
    "动作：把当前读法切换到另一支候选答复（不开轮）。"
);
session_action!(
    retry_subtree,
    "agent.retry_subtree",
    "动作：从该轮锚重试另一支（开轮，不改既有节点）。"
);
session_action!(
    retry_compaction,
    "agent.retry_compaction",
    "动作：重试失败的压缩节点。"
);
session_action!(answer, "agent.answer", "动作：回答挂起的用户提问。");
session_action!(approve, "agent.approve", "动作：批准一次待审批的工具调用。");
session_action!(reject, "agent.reject", "动作：拒绝一次待审批的工具调用。");
session_action!(retry, "agent.retry", "动作：重试一次失败的工具调用。");
session_action!(
    supply,
    "agent.supply",
    "动作：补齐失败工具调用的参数后重试。"
);

/// 动作标识字符串（域内枚举仍用「动词」做内部分派；线上标识在各自的模块）。
pub(crate) const ABORT: &str = abort::ACTION_KEY;
pub(crate) const CLEAR: &str = clear::ACTION_KEY;
pub(crate) const TRUNCATE: &str = truncate::ACTION_KEY;
pub(crate) const EXPAND_SKELETON: &str = expand_skeleton::ACTION_KEY;
pub(crate) const SWITCH_BRANCH: &str = switch_branch::ACTION_KEY;
pub(crate) const RETRY_SUBTREE: &str = retry_subtree::ACTION_KEY;
pub(crate) const RETRY_COMPACTION: &str = retry_compaction::ACTION_KEY;
pub(crate) const ANSWER: &str = answer::ACTION_KEY;
pub(crate) const APPROVE: &str = approve::ACTION_KEY;
pub(crate) const REJECT: &str = reject::ACTION_KEY;
pub(crate) const RETRY: &str = retry::ACTION_KEY;
pub(crate) const SUPPLY: &str = supply::ACTION_KEY;
