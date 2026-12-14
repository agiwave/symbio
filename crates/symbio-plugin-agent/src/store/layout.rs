//! 智能体的**磁盘布局**：目录寻址 + 两种落盘形状 + 同步读件（实现段之三）。
//!
//! 分在这里的判据是「这一段错了谁会红」：本文件出错，红的是**目录与文件本身**——
//! 智能体读不出来、整份写坏（并发交错）、清单少一项、子智能体寻不到址。
//! 全是自由函数、不需要 `&self`：「哪一段依赖实例状态」因此在名字上一眼可辨
//! （`AgentStore::agent_dir` 需要，`dir_for` 不需要）。
//!
//! 布局词汇的**唯一定义在 [`super::paths`]**（子目录名 / 安全段名 / WAL 文件名），
//! 本文件只做「根 + id → 路径」这一段、两种文件的落盘形状，以及围绕它们的
//! 原子写与自愈解析。事实源（WAL）那一头见 [`super::facts`]。
//!
//! ## 形状
//!
//! ```text
//! 顶层智能体：`<根>/<safe_id>/agent.json`     ← 元数据 + 清单投影（小）
//!           `<根>/<safe_id>/v2-events.wal`    ← 消息事实源
//! 消息压缩存档：`<根>/<safe_id>/messages/msg_*.txt`
//! ```
//!
//! ## 为什么元数据与消息要分两个文件
//!
//! 清单只读 `agent.json`，其大小与智能体聊了多久**无关**；消息正文只在真要取转写时
//! 从 WAL 重建。代价是清单字段（标题 / 条数 / 摘要 / 标签）不能现算，必须在 `save`
//! 时算好落盘——它们是**投影**（[`super::types::AgentSummary`]），可重算，不是第二份
//! 真相。性能取舍见 `../docs/106-perf.md`。

//! ## 子智能体嵌套存储（机制约定，见 ../../../../../docs/003-design/009-资源树规范.md）
//!
//! 智能体可派生子智能体：子智能体不是顶层平级条目，而是存放在父智能体目录内的
//! `agents/` 子目录——`<根>/<safe(父)>/agents/<safe(子)>/`。
//!
//! 归属声明与路由规则（调用方无感知）：
//! - **归属声明**：`metadata.parent_agent_adr`（父智能体地址）。save 时据此
//!   路由到嵌套目录（无该元数据 = 顶层智能体）；
//! - **load / delete / agent_dir**：先查顶层，未命中则扫描各智能体目录的
//!   `agents/<id>/`（子智能体可凭自身 id 直接寻址）；
//! - **list_agents_window**：只列顶层（子智能体不出现在顶层清单）；
//!   子智能体清单走 [`AgentStore::list_sub_agents`]；
//! - **级联删除**：删除父智能体 = `remove_dir_all(父目录)`，子智能体随之删除。
//!
//! 子智能体 id 由系统生成，与顶层 id 同一格式约束。

use super::*;
use crate::declarations::{CHAT_VOCAB, MESSAGE_VOCAB};
use symbio_platform::sdk::chat::agent_chat;

/// `<base>/<safe_id>/`
///
/// id→段名的唯一实现在宿主层，经 [`paths::safe_id`] 进入（见模块头）。
pub(super) fn dir_for(base: &Path, agent_id: &str) -> PathBuf {
    paths::agent_dir(base, agent_id)
}

/// `<base>/<safe_id>/agent.json`
pub(super) fn file_for(base: &Path, agent_id: &str) -> PathBuf {
    dir_for(base, agent_id).join(AGENT_FILE)
}

/// 子智能体目录：`<base>/<safe(父)>/agents/<safe(子)>/`
pub(super) fn sub_dir_for(base: &Path, parent_id: &str, agent_id: &str) -> PathBuf {
    let parent = find_nested_dir(base, parent_id).unwrap_or_else(|| dir_for(base, parent_id));
    parent.join(SUB_AGENTS_DIR).join(paths::safe_id(agent_id))
}

/// `agent.json` 的落盘形状 —— **元数据 + 清单投影**（小，与消息量无关）
///
/// `title` / `message_count` / `summary` / `meta_tags` 是**投影**：由
/// [`AgentSummary::of`] 在保存时算好，清单只读它们、绝不读消息。
/// 三者都带 `#[serde(default)]`，因为它们是后加的——存量文件里没有，
/// 此时由 [`AgentMetaFile::into_summary`] 用内联消息就地补算。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct AgentMetaFile {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    created_at: i64,
    #[serde(default)]
    updated_at: i64,
    #[serde(default)]
    metadata: serde_json::Value,
    #[serde(default)]
    message_count: usize,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    meta_tags: Vec<String>,
    /// 最近一轮的上下文水位（清单投影之一，`save` 时随其余字段一起落盘）。
    /// 后加的字段 ⇒ 存量文件里没有，`#[serde(default)]` 读成 `None`。
    #[serde(default)]
    context: Option<serde_json::Value>,
    #[serde(default)]
    has_first_exchange: bool,
    /// 智能体**地址**（`<方案>://agent/<名>`）：部署域（worker / supervisor）经它把
    /// 目录定位与智能体身份对上——架构层不解析地址，这里由本插件写一次、部署侧只读。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent_adr: Option<String>,
}

impl AgentMetaFile {
    pub(super) fn of(s: &AgentSummary) -> Self {
        Self {
            id: s.id.clone(),
            agent_adr: Some(crate::identity::agent_adr(&s.id)),
            title: s.title.clone(),
            created_at: s.created_at,
            updated_at: s.updated_at,
            metadata: s.metadata.clone(),
            message_count: s.message_count,
            summary: s.summary.clone(),
            meta_tags: s.meta_tags.clone(),
            context: s.context.clone(),
            has_first_exchange: s.has_first_exchange,
        }
    }

    /// 补上消息，得到完整 `Agent`
    pub(super) fn into_agent(self, messages: Vec<ChatNode>) -> Agent {
        Agent {
            id: self.id,
            messages,
            created_at: self.created_at,
            updated_at: self.updated_at,
            metadata: self.metadata,
        }
    }

    /// 清单投影：`save` 时算好，清单只读它、不碰消息。
    ///
    /// `pub(super)`：除清单分发外，**流式进度帧**的视图工厂也要它
    /// （`AgentStore::summary_sync` 同步读 `agent.json` 后折摘要，见 `store/mod.rs`）。
    pub(super) fn into_summary(self) -> AgentSummary {
        let id = self.id.clone();
        let title = if self.title.trim().is_empty() {
            self.metadata
                .get("title")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("智能体 · {}", &id[..id.len().min(4)]))
        } else {
            self.title.clone()
        };
        AgentSummary {
            id,
            title,
            created_at: self.created_at,
            updated_at: self.updated_at,
            metadata: self.metadata,
            message_count: self.message_count,
            summary: self.summary,
            meta_tags: self.meta_tags,
            context: self.context,
            has_first_exchange: self.has_first_exchange,
        }
    }
}

/// 原子写：先落 tmp 再 rename。
///
/// 直接 `fs::write`（O_TRUNC + write）在并发保存交错时会留下「短 JSON + 长旧内容
/// 残留」，产生 trailing characters 损坏；rename 保证磁盘上永远是某一刻的完整版本。
pub(super) async fn atomic_write<T: Serialize>(
    target: &Path,
    value: &T,
) -> Result<(), PluginError> {
    let json = serde_json::to_string(value)
        .map_err(|e| PluginError::InternalError(format!("序列化智能体文件失败: {e}")))?;
    let tmp = tmp_path_for(target);
    tokio::fs::write(&tmp, json)
        .await
        .map_err(|e| PluginError::InternalError(format!("写入智能体临时文件失败: {e}")))?;
    tokio::fs::rename(&tmp, target)
        .await
        .map_err(|e| PluginError::InternalError(format!("替换智能体文件失败: {e}")))
}

/// 解析 agent.json 内容；存在尾部残留时截取首个完整 JSON 自愈
/// （流式反序列化取首个完整对象），完全无法解析时返回 None。
pub(super) fn parse_meta_content(content: &str) -> Option<AgentMetaFile> {
    parse_or_self_heal::<AgentMetaFile>(content)
}

/// 先整体解析，失败则退回「取首个完整对象」自愈
pub(super) fn parse_or_self_heal<T: serde::de::DeserializeOwned>(content: &str) -> Option<T> {
    match serde_json::from_str(content) {
        Ok(v) => Some(v),
        Err(_) => serde_json::Deserializer::from_str(content)
            .into_iter::<T>()
            .next()
            .and_then(Result::ok),
    }
}

/// 读消息——**唯一来源是 `v2-events.wal`**（没有 WAL = 空智能体）。
pub(super) fn load_messages(dir: &Path) -> Vec<ChatNode> {
    rebuild_from_wal_dir(dir).unwrap_or_default()
}

/// 从 `<智能体目录>/v2-events.wal` 重建消息列表。
///
/// WAL 不在 / 打不开 ⇒ `None`。只读打开：读路径无写副作用。
pub(super) fn rebuild_from_wal_dir(dir: &Path) -> Option<Vec<ChatNode>> {
    let path = dir.join(crate::paths::V2_WAL_FILE);
    if !path.exists() {
        return None;
    }
    let store = crate::store::EventWalStore::open_readonly(&path).ok()?;
    // `range` 是 `Store` trait 的方法：trait 必须在作用域里（局部引入，
    // 不为一次读取把这个 trait 抬进本文件的顶层导入）。
    use symbio_platform::kernel::store::Store as _;
    let snapshot = store.range(symbio_platform::kernel::event::Seq::new(0));
    Some(crate::rebuild::rebuild(
        &snapshot,
        &CHAT_VOCAB,
        &MESSAGE_VOCAB,
    ))
}

/// 读 `agent.json`（同步；用于 spawn_blocking 里的批量读取）。
pub(super) fn read_meta(dir: &Path) -> Option<AgentMetaFile> {
    let path = dir.join(AGENT_FILE);
    let content = std::fs::read_to_string(&path).ok()?;
    parse_meta_content(&content)
}

/// 智能体运行参数解析后的**结果值**。
///
/// `sandbox_adr` 是前端选项栏呈现的唯一安全选项；`mode` / `risk_level` 是
/// 内部/心跳路径与无沙箱装配的审批回退值，sandbox owner 投影的策略优先。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentParams {
    /// 显式选中的沙箱档案地址；`None` = 由 sandbox owner 决定缺省策略。
    pub sandbox_adr: Option<String>,
    /// 审批回退值（默认 `auto`）。
    pub mode: String,
    /// 阈值回退值（默认 `medium`）。
    pub risk_level: String,
    /// 显式模型配置地址；`None` = 由 model owner 选缺省配置。
    pub model_adr: Option<String>,
}

impl Default for AgentParams {
    fn default() -> Self {
        Self {
            sandbox_adr: None,
            mode: "auto".to_string(),
            risk_level: "medium".to_string(),
            model_adr: None,
        }
    }
}

/// 运行参数的**唯一解析点**：`req > agent.metadata > 默认`。
///
/// - `sandbox_adr` 无默认（缺席 = 由 sandbox owner 决定缺省策略）；
///   `model_adr` 无默认（缺席 = 由 model owner 选缺省配置）；
///   `mode` 默认 `auto`、`risk_level` 默认 `medium`（内部审批回退）；
/// - 空串与非字符串值一律视为缺席——「写了空值」不等于「显式要空」；
/// - 收件箱路径的 `req` 档恒为空：地址写入面不承载运行选项，metadata 是
///   唯一来源；直接调用方带进来的请求级参数仍然优先。
///
/// 解析结果由事实源随 `DriveTarget` 交给驱动，在驱动装配处挂进本轮 ctx——
/// sandbox owner 按 `sandbox_adr` 解析档案并覆盖 `MODE` / `RISK_LEVEL`；没有
/// 沙箱值时保留这里的回退值，审批闸门与模型端口照旧从这两个键读。
pub(crate) fn resolve_agent_params(
    req: &agent_chat::Request,
    metadata: &serde_json::Value,
) -> AgentParams {
    let pick = |req: Option<&str>, key: &str| {
        req.map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .or_else(|| {
                metadata
                    .get(key)
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
            })
    };
    AgentParams {
        sandbox_adr: pick(req.sandbox_adr.as_deref(), "sandbox_adr"),
        mode: pick(req.mode.as_deref(), "mode").unwrap_or_else(|| "auto".to_string()),
        risk_level: pick(req.risk_level.as_deref(), "risk_level")
            .unwrap_or_else(|| "medium".to_string()),
        model_adr: pick(req.model_adr.as_deref(), "model_adr"),
    }
}

/// 从智能体目录解析运行参数（`req` 档为空：地址写入面不承载运行选项，metadata 是来源）。
///
/// 与 [`read_workdir`] / [`read_principal_adr`] 同一读法：只读 `agent.json`。
pub(super) fn read_agent_params(dir: &Path) -> AgentParams {
    let metadata = read_meta(dir).map(|meta| meta.metadata).unwrap_or_default();
    resolve_agent_params(&agent_chat::Request::default(), &metadata)
}

/// 智能体 metadata 里的工作目录（**只读 `agent.json`**，不碰消息）。
///
/// 驱动收口要把它带进工具上下文：`append` 本身不携带运行选项，而智能体 metadata
/// 是 `workdir` 的唯一 owner。
pub(super) fn read_workdir(dir: &Path) -> Option<String> {
    let meta = read_meta(dir)?;
    meta.metadata
        .get("workdir")
        .and_then(|v| v.as_str())
        .map(str::to_string)
}

/// 智能体 metadata 里的 `principal_adr`——**智能体主体地址的唯一来源**。
///
/// 空值（未绑定主体）在这里就折成 `agent/main`：主体格的值必须是完整地址，
/// 下游（驱动 ctx / 事实归属）只读不派生。`None` = metadata 读不到（调用方必须
/// 显式报错，不许回落主体）。
pub(super) fn read_principal_adr(dir: &Path) -> Option<String> {
    let meta = read_meta(dir)?;
    Some(
        meta.metadata
            .get("principal_adr")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|adr| !adr.is_empty())
            .unwrap_or(symbio_plugin_api::PRINCIPAL_MAIN)
            .to_string(),
    )
}

/// 读整个智能体目录 = 元数据 + 消息（同步；嵌套查找的 miss 路径用）。
///
/// 消息同样以 WAL 为准（与 [`load_messages`] 同一条真源纪律），遗留读法是回落。
pub(super) fn read_agent_dir(dir: &Path) -> Option<Agent> {
    let meta = read_meta(dir)?;
    // 没有消息 = 空智能体（不是「不存在」），别把「没有消息」当成「不存在」
    let messages = rebuild_from_wal_dir(dir).unwrap_or_default();
    Some(meta.into_agent(messages))
}

/// 嵌套查找：在任意深度父目录的 `agents/<safe_id>/` 中定位子智能体。
/// 返回前核对元数据身份，避免安全段名碰撞把另一个智能体当成目标。
pub(super) fn find_nested_dir(base: &Path, agent_id: &str) -> Option<PathBuf> {
    fn walk(dir: &Path, agent_id: &str) -> Option<PathBuf> {
        let nested = dir.join(SUB_AGENTS_DIR);
        for child in agent_dirs_under(&nested) {
            if read_meta(&child).is_some_and(|meta| meta.id == agent_id) {
                return Some(child);
            }
            if let Some(found) = walk(&child, agent_id) {
                return Some(found);
            }
        }
        None
    }
    for dir in agent_dirs_under(base) {
        if let Some(found) = walk(&dir, agent_id) {
            return Some(found);
        }
    }
    None
}

/// 列出某目录下所有 `<dir>/<子>/agent.json` 的**摘要**（跳过不可解析项）
///
/// 只读 `agent.json`——这里正是「清单不碰消息」的落点。
pub(super) fn read_summaries_in(dir: &Path) -> Vec<AgentSummary> {
    let mut out = Vec::new();
    for child in agent_dirs_under(dir) {
        if let Some(meta) = read_meta(&child) {
            out.push(meta.into_summary());
        }
    }
    out
}

/// 某目录下所有「含 agent.json 的子目录」
pub(super) fn agent_dirs_under(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join(AGENT_FILE).is_file())
        .collect()
}

/// 清单排序：`updated_at` 降序（唯一清单顺序）
pub(super) fn sort_summaries_desc(summaries: &mut [AgentSummary]) {
    summaries.sort_by_key(|b| std::cmp::Reverse(b.updated_at));
}

/// 原子写的临时文件路径：`<目标名>.<pid>.<单调序号>.tmp`
///
/// tmp 名**每次唯一**。早先它由调用方传固定名（`messages.json.tmp`），两次并发
/// 保存会交错写同一个 tmp：A 写完、B 覆盖同一 tmp，A 的 rename 便把 B 的内容放进
/// A 的目标文件——**rename 的原子性只保证「不写坏」，保证不了「写的是自己那份」**。
///
/// 序号取进程内原子计数（同进程两次写必然不同名），`pid` 兼顾多进程
/// （同一目录被两个实例打开时）。
pub(super) fn tmp_path_for(target: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let mut name = target
        .file_name()
        .map(|s| s.to_os_string())
        .unwrap_or_default();
    name.push(format!(".{}.{n}.tmp", std::process::id()));
    target.with_file_name(name)
}
