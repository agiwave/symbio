//! Session 数据类型：`Session` 实体 + 标题推导 + 清单投影。
//!
//! 注意与 `crates/symbio-platform/src/sdk/chat/chat_node.rs`（消息级类型）区分：本文件
//! 描述"会话"粒度的持久化实体。`derive_session_title` 供会话创建时兜底命名，
//! 心跳调度参数（`HeartbeatConfig`）归心跳插件，见其自述文档。

use serde::{Deserialize, Serialize};

pub use symbio_platform::kernel::chat::chat_node::ChatNode;
use symbio_platform::kernel::chat::chat_node::{
    NodeKind, NodeRole, NodeStatus, CHAT_STYLE_TAG_COMPRESSION, CHAT_STYLE_TAG_REASONING,
    CHAT_STYLE_TAG_RUN, CHAT_STYLE_TAG_TOOL,
};

/// 会话列表一行摘要：**最新一条助手回复**的首行（压缩空白、限长 60 字符）。
///
/// 与 [`derive_session_title`] 配对：标题 = 用户最后说的话，摘要 = 助手最后的回答。
/// 列表一行因此读作「用户问了什么 → 助手回了什么」，而不是同一句话出现两遍。
/// 供会话节点的 `description` 驱动列表「实时缩略」预览；**清单投影**的一部分
/// （见 [`SessionSummary`]）。
///
/// 只认**助手**消息：用户刚发的那句已经在标题里了。纯工具调用 / 推理消息没有
/// 正文（`to_text()` 为空），`find` 会继续往前找最近一条**有文本**的回复。
pub fn derive_session_summary(messages: &[ChatNode]) -> Option<String> {
    const SUMMARY_MAX_CHARS: usize = 60;
    let text = messages
        .iter()
        .rev()
        .filter(|m| {
            matches!(m.node_role(), Some(NodeRole::Assistant))
                && (m.msg_type.is_none() || m.is_text())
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
/// 旧布局没有 parent/type/status，只能认**相邻**的 rootless user → assistant 文本。
pub(crate) fn has_first_exchange(messages: &[ChatNode]) -> bool {
    messages.iter().any(|user| {
        is_real_user(user)
            && messages.iter().any(|reply| {
                reply.parent_id.as_deref() == Some(user.id.as_str())
                    && reply.msg_type == Some(NodeKind::Body)
                    && reply.status == Some(NodeStatus::Completed)
                    && is_nonempty_assistant_text(reply)
            })
    }) || messages.windows(2).any(|pair| {
        let user = &pair[0];
        let reply = &pair[1];
        is_rootless_legacy_text(user)
            && is_rootless_legacy_text(reply)
            && is_real_user(user)
            && is_nonempty_assistant_text(reply)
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

fn is_rootless_legacy_text(node: &ChatNode) -> bool {
    node.parent_id.is_none() && node.msg_type.is_none() && node.status.is_none()
}

/// 会话是否已打包归档（`metadata.packed == true`，由 `commands::reset_session`
/// 写入）。
///
/// packed 是「备份」的机制级声明：主清单的「一工作区一活跃会话」投影、历史打包
/// 会话目录的成员判定、详情页的只读呈现，全部从这一个字段推导——不另立第二份
/// 「是不是备份」的口径。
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
/// 「工作区」在呈现层只有这一个名字：会话清单的标题、清单标签都从它来，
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
/// 「一个工作区只有一个活跃会话」的判据就是它——同一键只保留最近一条。
pub fn workspace_key(metadata: &serde_json::Value) -> Option<String> {
    metadata
        .get("workdir")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// **工作区清单投影**：只留活跃会话，同一工作区只留最近一条。
///
/// 入参必须按 `updated_at` 降序（存储清单的既有顺序），因此「第一条」就是
/// 「最近的一条」。这是清单**唯一**的政策点：主清单（挂载根的 `list`）从这里出
/// 条目，前端不做任何二次过滤——工作区是后端概念，不该泄漏成前端规则。
///
/// 归档（`packed`）会话不占工作区：它们只在会话内部的 `history` 目录出现。
pub fn active_workspace_sessions(all: Vec<SessionSummary>) -> Vec<SessionSummary> {
    let mut seen: std::collections::HashSet<Option<String>> = std::collections::HashSet::new();
    all.into_iter()
        .filter(|s| {
            if is_packed(&s.metadata) {
                return false;
            }
            seen.insert(workspace_key(&s.metadata))
        })
        .collect()
}

/// 某工作区的**非活跃**会话（归档备份 + 被更新会话顶替的旧会话）：`history` 的成员。
///
/// 与 [`active_workspace_sessions`] 互补：主清单看得见的就不在这里，于是旧会话
/// 不会因为「不是 packed 但已不在清单里」而变得无处可看。
pub fn archived_workspace_sessions(
    all: &[SessionSummary],
    workdir: Option<&str>,
) -> Vec<SessionSummary> {
    let active = active_workspace_sessions(all.to_vec());
    let active_ids: std::collections::HashSet<&str> =
        active.iter().map(|s| s.id.as_str()).collect();
    all.iter()
        .filter(|s| {
            !active_ids.contains(s.id.as_str()) && workspace_key(&s.metadata).as_deref() == workdir
        })
        .cloned()
        .collect()
}

pub fn session_meta_tags(metadata: &serde_json::Value, message_count: usize) -> Vec<String> {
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

/// 会话清单项 —— **不含消息**。
///
/// ## 为什么需要它
///
/// 清单（`<根>/session` 的 `list`）必须**不读** `messages.json`（那正是存储拆分
/// 的全部收益），而清单要显示的字段——标题 / 条数 / 摘要 / 标签——原本**全是从
/// 消息算出来的**。所以这些字段在 `save` 时算好、随元数据落盘：它们是可重算的
/// **投影**，不是第二份真相，计算入口只有 [`SessionSummary::of`] 一个。
///
/// 类型上**不提供** `messages`，是为了让「清单路径又去碰消息」这件事**编译不过**；
/// 返回「messages 为空的 `Session`」做不到这点。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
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

impl SessionSummary {
    /// 从完整会话算出投影 —— **唯一**计算入口（`save` 时调用；清单只读结果）。
    pub fn of(s: &Session) -> Self {
        Self {
            id: s.id.clone(),
            title: s.display_title(),
            created_at: s.created_at,
            updated_at: s.updated_at,
            metadata: s.metadata.clone(),
            message_count: s.messages.len(),
            summary: derive_session_summary(&s.messages),
            meta_tags: session_meta_tags(&s.metadata, s.messages.len()),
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
pub struct Session {
    pub id: String,
    pub messages: Vec<ChatNode>,
    pub created_at: i64,
    pub updated_at: i64,
    pub metadata: serde_json::Value,
}

impl Session {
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

    /// 会话显示名：metadata.title 优先；否则从内容自动生成；再否则回落 id。
    ///
    /// 「从内容生成」= 第一条含文本的用户消息首行（压缩空白、限长），见
    /// [`derive_session_title`]。列表（`vdfs/list`）与本方法共用同一规则，
    /// 保证自动命名会话在任何入口看到的名称一致。
    pub fn display_title(&self) -> String {
        self.metadata
            .get("title")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| derive_session_title(&self.messages))
            .unwrap_or_else(|| "新对话".to_string())
    }

    /// 把使用方给的 JSON 对象浅合并进 `metadata`。
    ///
    /// 只认两个字段（其余字段的取舍由调用方决定）：
    /// - `metadata`：对象 ⇒ 逐键浅合并（未提到的键保持不变）；**不是对象**（或
    ///   `self.metadata` 不是对象）⇒ 整体替换。这条兜底与旧实现逐字一致；
    /// - `title`：字符串 ⇒ 写进 `metadata.title`。**不做空串判定**——空标题是
    ///   "显式清空标题"还是"忽略"由使用方自己决定，本方法只负责忠实写入。
    ///
    /// ## 为什么它是一个方法，而不是就地写几行
    ///
    /// 会话 metadata 只有**一个**写入入口：`VdfsProvider::write`（前端用）；
    /// `VdfsProvider::write`（前端用）。同一份浅合并语义写两遍，迟早分叉——
    /// 而分叉的后果是"前端改名生效、CLI 改名不生效"这类**只在一条路径上出现**
    /// 的行为差异，且没有任何测试会覆盖两条路径的**一致性**。
    ///
    /// 收敛成一处之后，那条路由又于 2026-09-23 整体退役（VDFS 的
    /// 「具名目标 + `create` ⇒ 就地创建」覆盖了它唯一的独有能力），于是本方法
    /// 只剩 `VdfsProvider::write` 一个调用方。**保留它作为方法的理由不变**：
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

    /// 父会话 id（`metadata.parent_session_id`；空/自引用视为无归属）。
    ///
    /// 子会话归属的机制级声明：存储层据此路由嵌套目录（文件后端），
    /// 会话 provider 据此判定「子会话」清单归属。
    pub fn parent_session_id(&self) -> Option<&str> {
        self.metadata
            .get("parent_session_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|p| !p.is_empty() && *p != self.id)
    }
}

/// 从会话消息内容自动生成会话标题（无显式命名时的兜底）。
///
/// 规则：**最后一条**含文本的用户消息 → 首行 → 压缩连续空白 → 限长
/// `SESSION_TITLE_MAX_CHARS` 字符（超长追加省略号）。找不到文本时返回 None。
///
/// 取**最后一条**而非第一条：列表里的会话名该反映「最近在聊什么」，不该被
/// 第一句话永久钉住。显式命名（`metadata.title`）仍然优先——用户自己起的名字
/// 不该被自动派生顶掉（见 [`Session::display_title`]）。
pub(crate) fn derive_session_title(messages: &[ChatNode]) -> Option<String> {
    const SESSION_TITLE_MAX_CHARS: usize = 24;
    for m in messages.iter().rev() {
        if !matches!(
            m.node_role(),
            Some(symbio_platform::kernel::chat::chat_node::NodeRole::User)
        ) {
            continue;
        }
        let text = match &m.content {
            Some(symbio_platform::kernel::chat::chat_node::MessageContent::Text(s)) => s.clone(),
            Some(symbio_platform::kernel::chat::chat_node::MessageContent::Parts(parts)) => parts
                .iter()
                .filter_map(|p| match p {
                    symbio_platform::kernel::chat::chat_node::ContentPart::Text { text } => {
                        Some(text.clone())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" "),
            None => continue,
        };
        // 首行 + 压缩空白 + 限长
        let first_line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
        let mut out = String::new();
        let mut chars = first_line.chars();
        for _ in 0..SESSION_TITLE_MAX_CHARS {
            match chars.next() {
                Some(c) if c.is_whitespace() => {
                    if !out.ends_with(' ') {
                        out.push(' ');
                    }
                }
                Some(c) => out.push(c),
                None => break,
            }
        }
        let truncated = out.trim_end();
        return Some(if chars.next().is_some() {
            format!("{truncated}…")
        } else {
            truncated.to_string()
        });
    }
    None
}

#[cfg(test)]
#[path = "types.test.rs"]
mod tests;
