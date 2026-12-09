//! CLI 对后端协议的**唯一读法**。
//!
//! 同一份协议有两个前端（浏览器 / CLI），机制纪律必须同判据：凡是「后端字段叫什么、
//! 某个形状是什么意思」的知识，只能在这里读一次，别处一律调用本模块。
//! `scripts/audits/mechanism-audit.mjs` 的 M-009 / M-010 守这条边界——散回调用点不会
//! 报错，只会在后端改字段名时**静默错读**，而两个前端从此各有一种读法。
//!
//! ## 新建类型名为什么由 CLI 自持
//!
//! `AGENT_CREATE_EXT` 是 agent owner 在挂载点 `new_type.ext` 上声明的**资源类型词**，
//! 不是地址段，也不用于拼地址。CLI 用它从虚拟根清单里发现可创建会话的挂载目录；
//! 实际创建地址与新智能体地址都来自服务端回执。

use serde_json::Value;
use symbio_platform::kernel::chat::chat_node::{ChatNode, MessageContent, NodeStatus};

/// 智能体挂载点声明的新建资源类型词（`VdfsNewType.ext`）。
pub(crate) const AGENT_CREATE_EXT: &str = "agent";

/// 会话投递动作（`message.post`）。调用地址是完整 `agent_adr`，不是 inbox 内部路径。
///
/// **值来自契约层**，CLI 不抄动作名：抄一份就多一个「后端改了名、CLI 静默发旧词」
/// 的窗口，而那条窗口只在运行期表现为「消息发不进去」。
pub(crate) use symbio_platform::contract::message_post::ACTION_KEY as MESSAGE_POST;

/// 会话读数动作（原 `agent/stats` 路由）：地址 + 动作，调用方只持有 adr。
pub(crate) const AGENT_STATS: &str = "agent.stats";

/// 智能体运行态中「本轮被中止」的 `outcome` 取值。
pub(crate) const OUTCOME_ABORTED: &str = "aborted";

/// 无人值守运行模式（会话 metadata 的 `mode` 取值）。
///
/// 默认值由 `args.rs` 引用本常量，而不是各写一份字面量。
pub(crate) const MODE_AUTO: &str = "auto";

/// 汇报节点的元数据键：该节点只给界面看，不进模型上下文。
///
/// 与产者 `model/message_builder::META_EXCLUDE_FROM_CONTEXT` 是同一个键的两端；
/// 跨插件常量不互引，前端按协议读。
const META_EXCLUDE_FROM_CONTEXT: &str = "exclude_from_context";

/// 交互卡子形态：`meta.prompt.kind`。
const PROMPT_KIND: &str = "kind";

/// 节点元数据的**唯一读取口**。
///
/// 调用方传节点、拿引用；字段解释留在本模块（M-009）。
pub(crate) fn meta_of(node: &ChatNode) -> Option<&Value> {
    node.meta.as_ref()
}

/// 节点是不是**对话面汇报节点**（开场白 / 进度播报）——它给用户看，不进模型对话内容。
///
/// 判据取 `meta.exclude_from_context` 而不是 `meta.surface`：答话节点同样带
/// `surface = "reply"`（见 `chat_loop/compose.rs`），两者只有这个标记不同。
pub(crate) fn is_progress_surface(meta: Option<&Value>) -> bool {
    meta.and_then(|v| v.get(META_EXCLUDE_FROM_CONTEXT))
        .and_then(Value::as_bool)
        == Some(true)
}

/// 一张**等待用户动作**的交互卡（`Interaction` + `WaitingUserAction`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WaitingCard {
    /// 卡片正文（审批要确认什么 / 提问问什么）
    pub text: String,
    pub kind: WaitKind,
    /// 审批卡：要批准的工具名
    pub tool: Option<String>,
    /// 审批卡：该工具的风险等级
    pub risk: Option<String>,
    /// 提问卡：问题个数
    pub questions: usize,
}

/// 交互卡的两种业务形态 + 未标注兜底。
///
/// 取值来自 `meta.prompt.kind`（`confirm` / `question`），与 `ChatNode::derive_actions`
/// 映射「通过/拒绝」还是「回答」的是同一份词表。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitKind {
    Confirm,
    Question,
    Other,
}

impl WaitingCard {
    /// 这张卡缺的是哪种答复——播报里必须说清，否则用户只看到「卡住了」。
    pub(crate) fn missing_answer(&self) -> String {
        match self.kind {
            WaitKind::Confirm => "通过 / 拒绝".to_string(),
            WaitKind::Question if self.questions > 1 => format!("回答 {} 个问题", self.questions),
            WaitKind::Question => "回答".to_string(),
            WaitKind::Other => "用户答复（终端无法推断答复形式）".to_string(),
        }
    }

    /// 卡片的中文名（播报头部）。
    pub(crate) fn label(&self) -> &'static str {
        match self.kind {
            WaitKind::Confirm => "审批卡",
            WaitKind::Question => "提问卡",
            WaitKind::Other => "交互卡",
        }
    }

    /// 卡片正文；空正文给一句可辨认的兜底，而不是让播报出现空白行。
    pub(crate) fn title(&self) -> &str {
        let text = self.text.trim();
        if text.is_empty() {
            "（卡片未带说明）"
        } else {
            text
        }
    }
}

/// 一条节点变更是不是「等待用户动作」的交互卡；是则给出播报所需的事实。
///
/// 判据只用协议谓词：`is_interaction()`（形状）+ `WaitingUserAction`（状态）。
/// **不用 `failure_kind` 猜**——控制流不能建立在启发式上（与 `pending_prompt_from`
/// 同一纪律），而 `meta.prompt.kind` 只决定卡片子形态。
pub(crate) fn waiting_card(node: &ChatNode) -> Option<WaitingCard> {
    if !node.is_interaction() || node.status != Some(NodeStatus::WaitingUserAction) {
        return None;
    }
    let prompt = meta_of(node).and_then(|m| m.get("prompt"));
    let kind = match prompt
        .and_then(|p| p.get(PROMPT_KIND))
        .and_then(Value::as_str)
    {
        Some("confirm") => WaitKind::Confirm,
        Some("question") => WaitKind::Question,
        _ => WaitKind::Other,
    };
    Some(WaitingCard {
        text: node
            .content
            .as_ref()
            .map(MessageContent::to_text)
            .unwrap_or_default(),
        kind,
        tool: prompt
            .and_then(|p| p.get("tool_name"))
            .and_then(Value::as_str)
            .map(str::to_string),
        risk: prompt
            .and_then(|p| p.get("risk_level"))
            .and_then(Value::as_str)
            .map(str::to_string),
        questions: prompt
            .and_then(|p| p.get("questions"))
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0),
    })
}

#[cfg(test)]
#[path = "protocol.test.rs"]
mod tests;
