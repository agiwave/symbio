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
    /// 中途汇报总开关（**J2 平凡值：`false`**）。
    ///
    /// ## 它控制什么
    ///
    /// 长任务进行中，助手是否在**轮边界**主动说一句进度（`Verdict::Report` ⇒
    /// `compose` 从运行现状组织一句话 ⇒ 一条根级对话面节点）。判定与执行见
    /// `progress.rs`。
    ///
    /// - `true`：静默超过 [`Self::progress_interval_ms`] 时，汇报一次（每轮至多
    ///   [`Self::progress_max_per_turn`] 次）；
    /// - `false`：**不判定**，一次都不汇报——与引入汇报之前逐字一致。
    ///
    /// ## 为什么出厂默认为 `false`
    ///
    /// 机制化前端已经按节点自身呈现「在跑什么 / 跑了多久」（工具子骨架的运行态 +
    /// 已运行秒数）与「还没出声」（Typing 占位），轮边界那句"已完成 N 轮"与执行过程
    /// 信息重复、反而干扰视线。它的历史职责（让用户区分"在干活"与"卡死了"）已由
    /// 前端承担。代价被三个上界钉住（间隔 / 最少轮次 / 每轮次数），要恢复打断式
    /// 汇报把本开关打开即可——判定与措辞的代码路径都在。
    ///
    /// ## 为什么它在 agent 的配置面
    ///
    /// 「什么时候该打断用户」是**编排**的判断（它要读会话状态：静默时长、轮次、
    /// 已汇报次数），不是措辞插件的策略——`compose` 只负责把给它的现状说成人话。
    #[serde(default = "default_progress_enabled")]
    pub progress_enabled: bool,
    /// 汇报的**静默阈值**（毫秒）：距对话线上最近一次动静（用户发言 / 助手说话）
    /// 超过它，才认为"用户等太久了，该说一句"。
    ///
    /// 它同时是措辞里那句"已经 N 分钟了"的来源——**同一个数**，不另算一份。
    #[serde(default = "default_progress_interval_ms")]
    pub progress_interval_ms: u64,
    /// **每轮**汇报次数上限（护栏）：`0` ⇒ 一次都不汇报（与 `progress_enabled`
    /// 同效，但语义不同——前者是"这个特性关掉"，后者是"上界为零"）。
    ///
    /// 上界的理由与 `supplements_max_per_drain` 同一条：判定是"该不该说"，
    /// 上界是"最多说几次"。没有它，一个长时间运行的任务会按间隔反复刷屏。
    #[serde(default = "default_progress_max_per_turn")]
    pub progress_max_per_turn: u32,
    /// 汇报的**最少轮次**：本轮至少走完这么多轮工具，才值得说一句。
    ///
    /// 与 [`Self::progress_interval_ms`] / [`Self::progress_max_per_turn`] 同属
    /// 「什么时候该打断」的三个上界（第一个轮边界就够格 ⇒ `1`）。
    #[serde(default = "default_progress_min_rounds")]
    pub progress_min_rounds: u32,
    /// 汇报债行的**派发租约**（毫秒）。这是策略，不是机制常数：`agent.progress`
    /// 行把它原样交给 `DebtSpec`，本文件是它的唯一 owner。
    #[serde(default = "default_progress_lease_ms")]
    pub progress_lease_ms: u64,
    /// 汇报债行的**最多尝试次数**（含首次）。默认 1：一句旁白重复说比漏说更糟。
    #[serde(default = "default_progress_max_attempts")]
    pub progress_max_attempts: u32,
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
    /// 默认系统提示词（**插件级兜底**，出厂默认：空 = 无兜底）。
    ///
    /// ## 它与智能体自己的系统提示词是什么关系
    ///
    /// 每个智能体在定义页（`<id>/definition`）都可以写自己的系统提示词，那里还有一格
    /// 「覆盖默认系统提示词」开关：
    ///
    /// - 开关**开**（`system_prompt_override: true`）⇒ 用智能体自己写的那份
    ///   （定义页里那一格就是它的编辑处）；
    /// - 开关**显式关**（`system_prompt_override: false`）⇒ 回落到**本格**；
    /// - 开关**缺席**（存量定义里根本没这一键）⇒ 向后兼容分支：用智能体自己的
    ///   提示词，**不**回落本格（否则所有没写过开关的存量定义都会突然换人格）。
    ///
    /// 两者都空 ⇒ 不注入（与引入本格之前逐字一致）。装配点见
    /// `plugin/round.rs` 的 `open_reserved_round`。
    ///
    /// ## 为什么它是「配置项」而不是代码常量
    ///
    /// 默认提示词是**部署期的产品决定**（这个项目的智能体默认该是什么人），不是代码
    /// 行为。把它放在配置里，用户换部署不必改代码；`classify` 那种「内置常量 + 配置
    /// 覆盖」的形态适合策略固定的能力插件，而这里的要求是「插件本身可配置默认提示词」。
    ///
    /// ## 为什么出厂空
    ///
    /// 空 = 没有兜底人格。智能体没写自己的提示词时就不注入任何 persona 段——与引入
    /// 本格之前逐字一致。写一句话进去，它就成了所有「没开覆盖」的智能体的兜底。
    #[serde(default = "default_default_system_prompt")]
    pub default_system_prompt: String,
}

pub fn default_presentation_tree() -> String {
    PresentationTree::Grouped.as_str().to_string()
}

/// 系统资源树可见性出厂默认：**关闭**。见 [`AgentConfig::resource_tree_enabled`]。
pub fn default_resource_tree_enabled() -> bool {
    false
}

/// 默认系统提示词出厂默认：**空**（无兜底人格）。见 [`AgentConfig::default_system_prompt`]。
pub fn default_default_system_prompt() -> String {
    String::new()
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
pub fn default_progress_enabled() -> bool {
    // 出厂**关闭**：机制化前端已按节点自身呈现「在跑什么 / 跑了多久」（工具子骨架的
    // 运行态 + 已运行秒数）与「还没出声」（Typing 占位），轮边界那句"已完成 N 轮"
    // 与执行过程信息重复、反而干扰。要恢复打断式汇报，把本开关打开即可（代码路径与
    // 判定都在）。
    false
}
/// 对话面开场白（`Escalate` 首响）总开关（**出厂默认：`false`**）。
///
/// 关掉后本轮**照旧干活**，只是不写那句开场白（"我先看一下" / "好，我来处理"）——
/// 它曾是「点发送后立刻有个动静」的唯一手段，而机制化前端的 Typing 占位已接管这个
/// 职责，那句模板旁白于是与执行过程信息重复。真实答复（`Answered`）不受本开关影响。
pub fn default_opening_enabled() -> bool {
    false
}
pub fn default_progress_interval_ms() -> u64 {
    // 60s：短于它的任务本来就快，用户不需要被打断；长于它的才值得说一句。
    60_000
}
pub fn default_progress_max_per_turn() -> u32 {
    // 5 次：一个 10 分钟的任务最多被打断 5 次，间隔已由 `progress_interval_ms` 保证。
    5
}
pub fn default_progress_min_rounds() -> u32 {
    // 1 轮：避免刚开工就汇报；走完第一轮工具才值得说一句。
    1
}
pub fn default_progress_lease_ms() -> u64 {
    // 60s：与其它行债同一个量级；汇报本身是零往返的填表，派发不会久拖。
    60_000
}
pub fn default_progress_max_attempts() -> u32 {
    // 1：汇报不重试，失败即跳过——重复说一句比漏说更糟。
    1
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
            progress_enabled: default_progress_enabled(),
            progress_interval_ms: default_progress_interval_ms(),
            progress_max_per_turn: default_progress_max_per_turn(),
            progress_min_rounds: default_progress_min_rounds(),
            progress_lease_ms: default_progress_lease_ms(),
            progress_max_attempts: default_progress_max_attempts(),
            presentation_tree: default_presentation_tree(),
            resource_tree_enabled: default_resource_tree_enabled(),
            default_system_prompt: default_default_system_prompt(),
        }
    }
}

#[cfg(test)]
#[path = "config.test.rs"]
mod tests;
