//! 智能体地址上的动作：**一个动作一个模块、一个标识**。
//!
//! 这些动词只服务 agent 自己的转写/收件箱资源，不属于跨插件契约。动作标识不再塞进
//! 通用 `vdfs.action` 信封；每个动作独立拥有 `ACTION_KEY`，线上分发按标识直接命中。
//!
//! 载荷形状由动作自己解释。当前智能体动作都不需要参数（落点由地址给出），`payload`
//! 留给 provider 自持的扩展字段；缺席即 `None`，不静默成空对象。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use symbio_platform::kernel::plugin::ActionRequest;

macro_rules! agent_action {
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

/// 动作：向该智能体发送一条用户消息。落点由智能体地址给出，`text` 是消息正文。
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

agent_action!(abort, "agent.abort", "动作：中止该智能体正在进行的活动。");

/// 动作：把一条开轮事实对应的终答折成消息节点并收束本轮。
pub mod project {
    use super::*;

    /// 动作标识（也是 ctx 载荷桶键）。
    pub const ACTION_KEY: &str = "agent.project";

    /// 请求载荷：要投影哪一轮（开轮事实的 seq）。
    ///
    /// seq 是**开轮事实的身份**；载荷缺席 / 解析不出 / 无 seq ⇒ 拒绝
    /// （fail-closed 与原信封判据一致）。
    #[derive(Debug, Default, Clone, Deserialize)]
    pub struct Request {
        #[serde(default)]
        pub seq: Option<u64>,
    }

    impl ActionRequest for Request {
        const ACTION_KEY: &'static str = ACTION_KEY;
    }
}

/// 动作：读方身份声明，供 `agent.stats` / `agent.changes` 共用的动作桶。
pub mod viewer {
    use super::*;

    /// 动作标识（也是 ctx 载荷桶键）。
    pub const ACTION_KEY: &str = "agent.viewer";

    /// 全可选：不传 = 本机默认；声明了却读不出身份 ⇒ 出口拒绝（fail-closed）。
    #[derive(Debug, Default, Clone, Deserialize)]
    pub struct Request {
        #[serde(default)]
        pub principal: Option<String>,
    }

    impl ActionRequest for Request {
        const ACTION_KEY: &'static str = ACTION_KEY;
    }
}

/// 动作：读该智能体事实源的四列读数（时延 / 兜底 / 成本 / 断点）。
///
/// key-only：载荷就是读方身份声明（`ViewerRequest` 的顶层 `principal`），
/// 由 owner 直接 `ctx.payload::<ViewerRequest>()` 读，本动作不另定义 Request。
pub mod stats {
    /// 动作标识（也是 ctx 载荷桶键）。
    pub const ACTION_KEY: &str = "agent.stats";
}

/// 动作：读该智能体改过哪些文件（artifact.added 的投影）。
/// 与 [`stats`] 同族，key-only，载荷是顶层读方身份声明。
pub mod changes {
    /// 动作标识（也是 ctx 载荷桶键）。
    pub const ACTION_KEY: &str = "agent.changes";
}
agent_action!(
    clear,
    "agent.clear",
    "动作：清空该列表资源（保留容器本身）。"
);
agent_action!(
    list_inbox,
    "agent.list_inbox",
    "动作：在智能体根列出待消费消息，不暴露内部收件箱地址。"
);
agent_action!(
    update_message,
    "agent.update_message",
    "动作：在智能体根改写指定消息；请求载荷携带 message_id 与原消息补丁。"
);
agent_action!(
    truncate,
    "agent.truncate",
    "动作：删除该条目及其之后的全部条目。"
);
agent_action!(
    expand_skeleton,
    "agent.expand_skeleton",
    "动作：惰性重取一条已完成骨架消息的子树。"
);
agent_action!(
    switch_branch,
    "agent.switch_branch",
    "动作：把当前读法切换到另一支候选答复（不开轮）。"
);
agent_action!(
    retry_subtree,
    "agent.retry_subtree",
    "动作：从该轮锚重试另一支（开轮，不改既有节点）。"
);
agent_action!(
    retry_compaction,
    "agent.retry_compaction",
    "动作：重试失败的压缩节点。"
);
agent_action!(answer, "agent.answer", "动作：回答挂起的用户提问。");
agent_action!(approve, "agent.approve", "动作：批准一次待审批的工具调用。");
agent_action!(reject, "agent.reject", "动作：拒绝一次待审批的工具调用。");
agent_action!(retry, "agent.retry", "动作：重试一次失败的工具调用。");
agent_action!(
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
