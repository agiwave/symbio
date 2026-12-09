//! 会话插件的配置（`<本插件目录>/PLUGIN.yml`）。
//!
//! ## 为什么在插件里，而不是 core
//!
//! 它不住在宿主内核的 `chat` 模块（`crates/symbio-platform/src/kernel/chat/`），不与那里的
//! `agent_chat` / `chat_node` 并列。但两者性质不同：
//!
//! - **协议 schema**（那两个）是**跨插件契约**——agent / local / model 都按同一份
//!   定义拼 WS 帧与 payload，改了会同时影响多方，因此归核心；
//! - **本文件是配置**：全仓引用**只在 `crates/symbio-plugin-agent/` 内**，前端与 CLI 零镜像，
//!   `lib.rs` 也不导出。它描述的是「本插件自己的旋钮」，不是任何跨插件接口。
//!
//! 判据与 `ChatAgent` 契约下沉时同一条（见 `chat_agent.rs` 模块文档）：
//! **核心架构只保留跨插件共享的抽象，不承载单一模块的内部定义。**
//! 与 `work` / owner 插件的 `config.rs` 也因此回到同一形态——每个插件把
//! 「自己的配置」放在自己目录下，配置的定义与它的拥有者不分离。
//!
//! ## 落盘契约不变
//!
//! 搬迁不改 serde：字段名仍是 `PLUGIN.yml` 里的键，`#[serde(default)]` 仍在，
//! 未知键仍被静默忽略。存量配置文件**无需迁移**。

use serde::{Deserialize, Serialize};
use symbio_platform::kernel::chat::chat_node::{ChatNode, NodeRole};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum PresentationTree {
    Flat,
    Grouped,
    Deep,
}

impl PresentationTree {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::Grouped => "grouped",
            Self::Deep => "deep",
        }
    }

    pub const OPTIONS: [(&'static str, &'static str); 3] = [
        ("grouped", "本轮归到响应骨架下（默认）"),
        ("flat", "本轮全部铺平到会话根"),
        ("deep", "子会话挂到发起它的工具卡内（递归嵌套）"),
    ];
}

pub fn flatten_whole_tree(nodes: &mut [ChatNode], mode: PresentationTree) {
    if mode != PresentationTree::Flat {
        return;
    }
    let tool_cards: std::collections::HashSet<String> = nodes
        .iter()
        .filter(|n| n.is_tool_call())
        .map(|n| n.id.clone())
        .collect();
    let run_roots: std::collections::HashSet<String> = nodes
        .iter()
        .filter(|n| n.is_run() || (n.is_text() && n.node_role() == Some(NodeRole::User)))
        .filter(|n| {
            n.parent_id
                .as_deref()
                .map(|p| !tool_cards.contains(p))
                .unwrap_or(true)
        })
        .map(|n| n.id.clone())
        .collect();
    for n in nodes.iter_mut() {
        let p = match n.parent_id.as_deref() {
            Some(p) if run_roots.contains(p) => p.to_string(),
            _ => continue,
        };
        n.parent_id = None;
        let mut meta = n.meta.take().unwrap_or_else(|| serde_json::json!({}));
        if let Some(obj) = meta.as_object_mut() {
            obj.insert("scope_root".to_string(), serde_json::json!(p));
        }
        n.meta = Some(meta);
    }
}

/// 会话配置 —— 本插件的旋钮（字段真源）。
///
/// ## 存储目录
///
/// Agent 存储目录**不是**配置项，而是本插件**自己的目录**（装配期由父插件经
/// `PLUGIN_DIR` 告知）：`<本插件目录>`。
/// 这样 agent 存储始终跟随本实例所在的作用域，顶层时是系统级会话、子智能体下
/// 是子树会话，无需任何全局查找。
///
/// 存储根不可配置：它由父插件在装配期确定。存储只有
/// `store::AgentStore::new` 这一磁盘构造点，不提供按会话切换的存储后端选项。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    /// 最大保存会话轮数（每一轮以一个 User 消息开始）
    #[serde(default = "default_max_messages")]
    pub max_messages: usize,
    /// 上下文会话轮数限制（0 表示不限制，每一轮以一个 User 消息开始）
    #[serde(default = "default_context_messages")]
    pub context_messages: usize,
    /// 写入期工具链裁剪：是否在**落库时**物理删除 `context_messages` 轮之前的
    /// Tool / ToolCall / Reasoning 节点及其存档文件。
    ///
    /// 这是「存储保留事实、压缩只换基」架构原则的**唯一例外**：存在理由仅是控制
    /// 工具密集型会话的磁盘与节点树体积，本开关不影响发给模型的上下文大小
    /// （请求体是事实网格的纯投影，见 ）。
    ///
    /// - `true`（默认）：保持历史行为，超出窗口的工具链在存储层被物理删除，
    ///   前端节点树同样看不到这些历史工具调用；
    /// - `false`：存储严格保留完整原文，工具链裁剪完全交给请求视图层，
    ///   UI 可回看全部历史；此时存储层仅剩 `max_messages` 的 FIFO 轮次淘汰。
    #[serde(default = "default_prune_tool_history")]
    pub prune_tool_history: bool,
    /// 补充整合总开关（J2 平凡值：`false` ⇒ 完全退回"一条消息 = 一轮"）。
    ///
    /// ## 它控制什么
    ///
    /// 用户在会话运行中连续发多条消息时，把队列里的条目**抽干并合并成一条**
    /// 用户消息，作为**同一轮**的输入折进当前工作，而不是一条消息占一轮。
    ///
    /// 两个抽干点（见 `transcript/inbox.rs::drain_inbox_once` 与
    /// `chat_loop.rs` 的轮边界）都受本开关管辖——关掉它，两个点一起失效。
    #[serde(default = "default_supplements_enabled")]
    pub supplements_enabled: bool,
    /// 单次抽干的条目数上限；超出者**留队**，等下一个抽干点再抽。
    ///
    /// ## 为什么必须有上界
    ///
    /// 合并是"把 n 条拼成一条"。没有上界时，一次刷屏（或上游批量写入）会把
    /// 任意多条消息拼成一条巨型用户消息——那不是"整体处理"，那是把上下文一次
    /// 打爆。上界是**护栏**，不是策略：它只决定"这一批最多几条"，不决定合并与否。
    #[serde(default = "default_supplements_max_per_drain")]
    pub supplements_max_per_drain: usize,
    /// 对话面开场白（`Escalate` 首响）总开关（**出厂默认：`false`**）。
    ///
    /// ## 它控制什么
    ///
    /// 判决为 `Escalate`（要派活）时，是否在干活前先写一句根级对话面开场白
    /// （"我先看一下" / "好，我来处理"，见 `compose/templates.rs`）。
    ///
    /// - `true`：本轮干活前说一句开场白（与引入本开关之前逐字一致）；
    /// - `false`：**不写开场白**，本轮照旧进工具循环。
    ///
    /// ## 为什么出厂关
    ///
    /// 那句开场白的历史职责是「点发送后立刻给用户一个动静」，而机制化前端已用
    /// Typing 占位 + 节点自身运行态覆盖了这个需求；留着它只会与执行过程信息抢视线。
    /// 真实答复（`Answered`）不走本开关，因此关掉它不会让任何**答复**消失。
    ///
    /// ## 为什么它是独立的一格
    ///
    /// 它与 `compose_enabled` 不合并：后者关掉会连真实答复一起没了（`Answered` 降级
    /// 进工具循环），而本开关只削掉派活前的那句旁白。判据见 `ChatOrchestrator` 的
    /// 两级独立开关说明。
    #[serde(default = "default_opening_enabled")]
    pub opening_enabled: bool,
    /// 建树策略（`grouped` / `flat`，出厂默认 `grouped` = 今天行为；见 [`PresentationTree`]）。
    ///
    /// 后端组树时决定本轮节点的 `parent_id` 挂哪，前端只按 `parent_id` 插树、
    /// **不知道这个开关存在**——这是该判据的核心：切档前端零代码改动。
    /// 认不出的写法按出厂默认处理（手写 `PLUGIN.yml` 写错不该改变组树），与
    /// `SettingConfig::verbosity` 同一条读侧容错纪律。`deep` 档随子智能体转播桥
    /// 改造在 149-ii 接线。
    #[serde(default = "default_presentation_tree")]
    pub presentation_tree: String,
    /// 系统资源树是否对智能体可见（**出厂默认：`false`**）。
    ///
    /// ## 它控制什么
    ///
    /// 开轮装配系统提示词时，是否把 `vap://` 下挂的系统资源树（两层：根下各目录
    /// 以及各目录里的条目）作为一段合并进去。智能体据此用 `vdfs_list` / `vdfs_read`
    /// 甚至 `vdfs_write` 读取和修改系统资源，而不必依赖某个专门的工具。
    ///
    /// - `true`：系统提示词里多一段「系统内部资源树」；
    /// - `false`：**不注入**，与引入本开关之前逐字一致。
    ///
    /// ## 为什么出厂关
    ///
    /// 资源树把「系统里有什么」摊进每一轮的上下文，是**认知负担**也是**写入口**：
    /// 默认关掉，需要时再开。打开后智能体获得对系统资源的寻址能力，这是有意为之
    /// 的能力，不是缺省行为。
    #[serde(default = "default_resource_tree_enabled")]
    pub resource_tree_enabled: bool,
}

pub fn default_presentation_tree() -> String {
    PresentationTree::Grouped.as_str().to_string()
}

/// 系统资源树可见性出厂默认：**关闭**。见 [`AgentConfig::resource_tree_enabled`]。
pub fn default_resource_tree_enabled() -> bool {
    false
}

pub fn default_max_messages() -> usize {
    100
}
pub fn default_context_messages() -> usize {
    6
}
pub fn default_prune_tool_history() -> bool {
    true
}
pub fn default_supplements_enabled() -> bool {
    true
}
pub fn default_supplements_max_per_drain() -> usize {
    20
}
/// 对话面开场白（`Escalate` 首响）总开关（**出厂默认：`false`**）。
///
/// 关掉后本轮**照旧干活**，只是不写那句开场白（"我先看一下" / "好，我来处理"）——
/// 它曾是「点发送后立刻有个动静」的唯一手段，而机制化前端的 Typing 占位已接管这个
/// 职责，那句模板旁白于是与执行过程信息重复。真实答复（`Answered`）不受本开关影响。
pub fn default_opening_enabled() -> bool {
    false
}

impl AgentConfig {
    /// 生效的建树策略：认不出的写法按出厂默认 [`PresentationTree::Grouped`] 处理。
    ///
    /// 读侧容错与 `verbosity` 同纪律：手写 `PLUGIN.yml` 写错、或写了尚未生效的档，
    /// 都不该改变组树行为。
    pub fn presentation_tree(&self) -> PresentationTree {
        match self.presentation_tree.trim() {
            "flat" => PresentationTree::Flat,
            "deep" => PresentationTree::Deep,
            _ => PresentationTree::Grouped,
        }
    }
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            max_messages: default_max_messages(),
            context_messages: default_context_messages(),
            prune_tool_history: default_prune_tool_history(),
            supplements_enabled: default_supplements_enabled(),
            supplements_max_per_drain: default_supplements_max_per_drain(),
            opening_enabled: default_opening_enabled(),
            presentation_tree: default_presentation_tree(),
            resource_tree_enabled: default_resource_tree_enabled(),
        }
    }
}

#[cfg(test)]
#[path = "config.test.rs"]
mod tests;
