//! Agent 数据类型：`Agent` 实体 + 标题推导 + 清单投影。
//!
//! 注意与 `crates/symbio-platform/src/sdk/chat/chat_node.rs`（消息级类型）区分：本文件
//! 描述"会话"粒度的持久化实体。`derive_agent_title` 供会话创建时兜底命名，
//! 心跳调度参数（`HeartbeatConfig`）归心跳插件，见其自述文档。

use serde::{Deserialize, Serialize};

pub use symbio_platform::kernel::chat::chat_node::ChatNode;
use symbio_platform::kernel::chat::chat_node::{
    NodeKind, NodeRole, NodeStatus, CHAT_STYLE_TAG_COMPRESSION, CHAT_STYLE_TAG_REASONING,
    CHAT_STYLE_TAG_RUN, CHAT_STYLE_TAG_TOOL,
};

/// 会话列表一行摘要：**最新一条助手回复**的首行（压缩空白、限长 60 字符）。
///
/// 与 [`derive_agent_title`] 分工：标题回答「这是哪个智能体」，摘要回答「聊到哪了」。
/// 列表一行因此读作「智能体名 → 最近的回答」，而不是把用户第一句话当标题。
/// 供智能体节点的 `description` 驱动列表「实时缩略」预览；**清单投影**的一部分
/// （见 [`AgentSummary`]）。
///
/// 折叠口径见 [`latest_assistant_preview`]（含流式期间「无身份按助手折叠」那条）。
pub fn derive_agent_summary(messages: &[ChatNode]) -> Option<String> {
    latest_assistant_preview(messages.iter())
}

/// **最新一条助手回复的首行**（压缩空白、限长 60 字符）——[`derive_agent_summary`]
/// 的折叠实现，单独成函数供**流式进度帧**复用（见 `Transcript::latest_preview`）。
///
/// 提取成独立函数是为了让「持久摘要」与「流式预览」走**同一份折叠**：列表第二行
/// 在流式期间显示的就是它，收束后落盘的 `summary` 也是它——两处口径必然一致，
/// 不会出现「流式期间一个样、收束后另一个样」的跳变。
///
/// 只认**助手**消息：用户刚发的那句已经在标题里了。纯工具调用 / 推理消息没有
/// 正文（`to_text()` 为空），`find` 会继续往前找最近一条**有文本**的回复。
///
/// ## 「无身份」按助手折叠，不是丢弃
///
/// 流式期间图里的助手正文**还没有身份**：增量帧由 `llm_emit_delta`
/// （`symbio-plugin-model/src/stream.rs`）发出，载荷只有 `{id, delta}`；首帧快照
/// 也不带主体（同一文件：「身份不在这里：模型只产出正文，主体由落库点
/// `attributed` / 重建面按会话主体补」）。身份的补齐点在**落库回包**，而落库发生在
/// 一轮收束之后——照 `node_role()` 严格过滤，流式期间就一条都折不出来，列表第二行
/// 会整轮停在上一轮的摘要上。
///
/// 因此这里的判据是「**排除已标明不是助手的**」，与前端流式折叠的缺省口径同源
/// （`stream.rs` 那句「流式帧无 `role`，前端折叠缺省即助手」）。用户发言、工具结果、
/// 系统说明都有明确身份，仍被排除；在途的助手正文因此能被折出。
pub fn latest_assistant_preview<'a>(
    messages: impl DoubleEndedIterator<Item = &'a ChatNode>,
) -> Option<String> {
    const SUMMARY_MAX_CHARS: usize = 60;
    let text = messages
        .rev()
        .filter(|m| {
            !matches!(
                m.node_role(),
                Some(NodeRole::User | NodeRole::Tool | NodeRole::System)
            ) && (m.msg_type.is_none() || m.is_text())
                && !matches!(m.status, Some(NodeStatus::Failed | NodeStatus::Aborted))
                && m.error.is_none()
                && !m
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.get("exclude_from_context"))
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false)
        })
        .filter_map(|m| m.content.as_ref().map(|c| c.to_text()))
        .map(|t| t.trim().to_string())
        .find(|t| !t.is_empty())?;
    let first_line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let mut out = String::new();
    let mut chars = first_line.chars();
    for _ in 0..SUMMARY_MAX_CHARS {
        match chars.next() {
            Some(c) if c.is_whitespace() => {
                if !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            Some(c) => out.push(c),
            None => return Some(out.trim_end().to_string()),
        }
    }
    Some(format!("{}…", out.trim_end()))
}

/// 是否已经完成一轮真实用户发言 → Agent 非空成功回复。
///
/// 用户附件也算发言；内部触发、压缩快照、纯工具/推理和失败回复不算。
/// 现代回复必须挂在同一用户节点的子树下，不能把别轮的成功回复借给失败轮；
pub(crate) fn has_first_exchange(messages: &[ChatNode]) -> bool {
    messages.iter().any(|user| {
        is_real_user(user)
            && messages.iter().any(|reply| {
                reply.parent_id.as_deref() == Some(user.id.as_str())
                    && reply.msg_type == Some(NodeKind::Body)
                    && reply.status == Some(NodeStatus::Completed)
                    && is_nonempty_assistant_text(reply)
            })
    })
}

fn is_real_user(node: &ChatNode) -> bool {
    node.node_role() == Some(NodeRole::User)
        && !matches!(node.status, Some(NodeStatus::Removed))
        && node.content.is_some()
        && !is_internal_or_compacted(node)
}

fn is_nonempty_assistant_text(node: &ChatNode) -> bool {
    node.node_role() == Some(NodeRole::Assistant)
        && node.error.is_none()
        && node
            .content
            .as_ref()
            .is_some_and(|content| !content.to_text().trim().is_empty())
        && !matches!(
            node.style_tag(),
            Some(
                CHAT_STYLE_TAG_REASONING
                    | CHAT_STYLE_TAG_TOOL
                    | CHAT_STYLE_TAG_COMPRESSION
                    | CHAT_STYLE_TAG_RUN
            )
        )
        && !is_internal_or_compacted(node)
}

fn is_internal_or_compacted(node: &ChatNode) -> bool {
    node.meta.as_ref().is_some_and(|meta| {
        meta.get("trigger").is_some()
            || meta.get("compacted").and_then(serde_json::Value::as_bool) == Some(true)
            || meta
                .get("exclude_from_context")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
    })
}

/// 会话是否已打包归档（`metadata.packed == true`）。
///
/// packed 是「备份」的机制级声明：历史集合的成员判定、详情页的只读呈现，都从
/// 这一个字段推导——不另立第二份「是不是备份」的口径。
pub fn is_packed(metadata: &serde_json::Value) -> bool {
    metadata
        .get("packed")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// 会话的通用元信息标签（工作目录名 + 消息数）。
///
/// 标签由本函数单点产出，挂在 VDFS 节点的 `attributes.meta_tags` 上，保证同一
/// 会话在清单与详情里的呈现一致；前端原样渲染，不含语义。
/// 工作区的**短目录名**（`workdir` 末段；无 workdir = `None`）。
///
/// 「工作区」在呈现层只有这一个名字：智能体清单的标题、清单标签都从它来，
/// 判据因此单点（Windows / POSIX 分隔符都认，尾部分隔符不算一段）。
pub fn workdir_basename(metadata: &serde_json::Value) -> Option<String> {
    let wd = metadata
        .get("workdir")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let base = wd
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(wd);
    (!base.is_empty()).then(|| base.to_string())
}

/// 会话归属的**工作区键**：`workdir` 原值；没有 workdir = 默认工作区。
///
/// 历史页按它筛选已归档的旧 Agent；工作区不再限制活跃数量。
pub fn workspace_key(metadata: &serde_json::Value) -> Option<String> {
    metadata
        .get("workdir")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 某工作区的**归档备份**：`history` 的成员。
///
/// 主清单不再按工作区折叠，历史只收集已打包（`packed`）的旧 Agent；
/// 活跃 Agent 不在这里重复出现。
pub fn archived_workspace_agents(all: &[AgentSummary], workdir: Option<&str>) -> Vec<AgentSummary> {
    all.iter()
        .filter(|s| is_packed(&s.metadata) && workspace_key(&s.metadata).as_deref() == workdir)
        .cloned()
        .collect()
}

pub fn agent_meta_tags(metadata: &serde_json::Value, message_count: usize) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    if is_packed(metadata) {
        tags.push("已归档".to_string());
    }
    if let Some(base) = workdir_basename(metadata) {
        tags.push(base);
    }
    tags.push(format!("{message_count} 条"));
    tags
}

/// 智能体清单项 —— **不含消息**。
///
/// ## 为什么需要它
///
/// 清单（`<根>/agent` 的 `list`）必须**不读** `messages.json`（那正是存储拆分
/// 的全部收益），而清单要显示的字段——标题 / 条数 / 摘要 / 标签——原本**全是从
/// 消息算出来的**。所以这些字段在 `save` 时算好、随元数据落盘：它们是可重算的
/// **投影**，不是第二份真相，计算入口只有 [`AgentSummary::of`] 一个。
///
/// 类型上**不提供** `messages`，是为了让「清单路径又去碰消息」这件事**编译不过**；
/// 返回「messages 为空的 `Agent`」做不到这点。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSummary {
    pub id: String,
    /// `display_title()` 的落盘快照
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub metadata: serde_json::Value,
    pub message_count: usize,
    pub summary: Option<String>,
    pub meta_tags: Vec<String>,
    /// 最近一轮的**上下文水位**（[`latest_context_watermark`] 的原样投影，四个 token 数）。
    ///
    /// 与 `summary` / `meta_tags` 同一族：`save` 时算好、随元数据落盘，清单因此
    /// 不必读消息。存量文件没有这一格 ⇒ `None`（`#[serde(default)]`）。
    /// 这里存的是**数据**；它怎么说（单位、语气、比率）在交付出口现算
    /// （`stats_reading::context_reading_of`），呈现不是事实。
    #[serde(default)]
    pub context: Option<serde_json::Value>,
    /// 是否已经完成一轮真实用户发言 → Agent 非空成功回复。
    #[serde(default)]
    pub has_first_exchange: bool,
}

impl AgentSummary {
    /// 从完整会话算出投影 —— **唯一**计算入口（`save` 时调用；清单只读结果）。
    pub fn of(s: &Agent) -> Self {
        Self {
            id: s.id.clone(),
            title: s.display_title(),
            created_at: s.created_at,
            updated_at: s.updated_at,
            metadata: s.metadata.clone(),
            message_count: s.messages.len(),
            summary: derive_agent_summary(&s.messages),
            meta_tags: agent_meta_tags(&s.metadata, s.messages.len()),
            context: latest_context_watermark(&s.messages),
            has_first_exchange: has_first_exchange(&s.messages),
        }
    }
}

/// 最近一轮的上下文水位 = 从尾部往前**第一条**带 `meta.context` 的节点载荷。
///
/// 写方是模型执行体的收束轮（`crates/symbio-plugin-model/src/port.rs::context_watermark`，
/// 传 provider 回报的**实测**输入用量）——随终答载荷折进 Turn 骨架，
/// 所以「最后一条带水位的节点」就是**最近一次真实发出去的请求**的那一体积。
///
/// 只认对象形态：`None` 表示「这个会话还没记录过水位」（存量会话 / 还没跑过一轮），
/// 而不是「水位是 0」——下游因此整条不出现这一格，前端不渲染水位条。
pub fn latest_context_watermark(messages: &[ChatNode]) -> Option<serde_json::Value> {
    messages.iter().rev().find_map(|m| {
        m.meta
            .as_ref()
            .and_then(|meta| meta.get("context"))
            .filter(|v| v.is_object())
            .cloned()
    })
}

/// 会话数据
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub messages: Vec<ChatNode>,
    pub created_at: i64,
    pub updated_at: i64,
    pub metadata: serde_json::Value,
}

impl Agent {
    pub fn new(id: impl Into<String>) -> Self {
        let now = symbio_plugin_api::clock_now_ms();
        Self {
            id: id.into(),
            messages: Vec::new(),
            created_at: now,
            updated_at: now,
            metadata: serde_json::json!({}),
        }
    }

    /// 会话显示名：metadata.title 优先；否则派生一个**智能体式**的名字。
    ///
    /// 用户自己起的名字永远优先。自动派生的名字取 `principal_adr` 的展示末段
    /// （未绑定则用「智能体」）+ 智能体存储键短码，见 [`derive_agent_title`]；列表（`vdfs.list`）
    /// 与详情共用同一规则，保证任何入口看到的名称一致。会话内容**不参与命名**——
    /// 那是「用户第一句话」而不是这个智能体的名字。
    pub fn display_title(&self) -> String {
        self.metadata
            .get("title")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| derive_agent_title(self))
    }

    /// 把使用方给的 JSON 对象浅合并进 `metadata`。
    ///
    /// 只认两个字段（其余字段的取舍由调用方决定）：
    /// - `metadata`：对象 ⇒ 逐键浅合并（未提到的键保持不变）；**不是对象**（或
    ///   `self.metadata` 不是对象）⇒ 整体替换。这条兜底与旧实现逐字一致；
    /// - `title`：字符串 ⇒ 写进 `metadata.title`。**不做空串判定**——空标题是
    ///   "显式清空标题"还是"忽略"由使用方自己决定，本方法只负责忠实写入。
    ///
    /// 系统提示词**不在这里**：它住智能体目录的 `AGENTS.md`，由定义页写口直接落
    /// 文件（见 `plugin/vdfs_catalog.rs` 与 `plugin/instructions.rs`），不再进 metadata。
    ///
    /// ## 为什么它是一个方法，而不是就地写几行
    ///
    /// 会话 metadata 只有**一个**写入入口：VDFS 写入动作（前端用）。
    /// 同一份浅合并语义写两遍，迟早分叉——
    /// 而分叉的后果是"前端改名生效、CLI 改名不生效"这类**只在一条路径上出现**
    /// 的行为差异，且没有任何测试会覆盖两条路径的**一致性**。
    ///
    /// 收敛成一处之后，那条路由又于 2026-09-23 整体退役（VDFS 的
    /// 「具名目标 + `create` ⇒ 就地创建」覆盖了它唯一的独有能力），于是本方法
    /// 只剩 VDFS 写入动作一个调用方。**保留它作为方法的理由不变**：
    /// 语义要有一个可被指向、可被测试的名字，而不是散在 `write` 的某个分支里。
    pub fn merge_metadata_object(&mut self, incoming: &serde_json::Value) {
        if let Some(new_meta) = incoming.get("metadata") {
            match (self.metadata.as_object_mut(), new_meta.as_object()) {
                (Some(existing), Some(new_obj)) => {
                    for (k, v) in new_obj {
                        existing.insert(k.clone(), v.clone());
                    }
                }
                // 任一侧不是对象 ⇒ 整体替换（旧 `invoke_update` 的兜底分支）
                _ => self.metadata = new_meta.clone(),
            }
        }
        if let Some(title) = incoming.get("title").and_then(|v| v.as_str()) {
            if let Some(obj) = self.metadata.as_object_mut() {
                obj.insert(
                    "title".to_string(),
                    serde_json::Value::String(title.to_string()),
                );
            }
        }
    }

    /// 父智能体地址（`metadata.parent_agent_adr`；空/自引用视为无归属）。
    ///
    /// 这是跨模块的归属事实；存储层在 agent 域内把它换算成父记录键。
    pub fn parent_agent_adr(&self) -> Option<&str> {
        let own_adr = crate::identity::agent_adr(&self.id);
        self.metadata
            .get("parent_agent_adr")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|p| !p.is_empty() && *p != own_adr)
    }
}

/// 自动派生的会话标题（无显式命名时的兜底）：**主体显示名 + 会话短码**。
///
/// 标题要回答「这是哪一个智能体」，不是「用户刚才说了什么」；后者由摘要行承担
/// （见 [`derive_agent_summary`]）。显示名取 `metadata.principal_adr` 的末段，
/// 未绑定则用「智能体」；短码取本会话记录键的前 6 个字符。标题派生是 agent
/// owner 内部对自己主体地址的唯一展示解释点。
pub(crate) fn derive_agent_title(agent: &Agent) -> String {
    const DEFAULT_AGENT_NAME: &str = "智能体";
    const SHORT_ID_CHARS: usize = 6;

    let name = agent
        .metadata
        .get("principal_adr")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.rsplit('/').next().unwrap_or(s))
        .unwrap_or(DEFAULT_AGENT_NAME);
    let short_id: String = agent.id.chars().take(SHORT_ID_CHARS).collect();
    if short_id.is_empty() {
        name.to_string()
    } else {
        format!("{name} · {short_id}")
    }
}

#[cfg(test)]
#[path = "types.test.rs"]
mod tests;
