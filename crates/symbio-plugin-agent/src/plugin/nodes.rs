//! VDFS **节点构造 / 路径模型 / 消息投影**（自 `plugin.rs` 原样搬移，拆文件不拆行为）。
//!
//! 三组**纯函数**，都不持有 `self`：
//! - **路径模型**：[`VdfsAgentPath`] / [`parse_agent_path`] / [`SEG_MESSAGES`] /
//!   [`SEG_INBOX`] / `message_dir_path`（仅测试，`#[cfg(test)]`）/ [`message_path`] /
//!   [`inbox_item_path`] / [`internal_dirs`]
//!   （会话寻址的另一半——「VDFS 写地址 → 会话 id」——不在此处，见
//!   `agent/paths.rs`：那条规则属**领域层**，而本模块是汇编层的投影）
//! - **节点构造**：[`agent_node`] / [`message_node`] / [`inbox_dir_node`] /
//!   [`inbox_item_node`] / [`transcript_window`] / [`window_params`] /
//!   `MAX_PARENT_STEPS` / `cursor_id`
//! - **消息投影**：`message_label` /
//!   `message_status` / `message_preview` / [`message_text`] / [`ordered`] /
//!   [`overlay_live`] / [`message_of`] / [`agent_content`]
//!
//! 可见性：被 `plugin.rs` / `vdfs_provider.rs` / `plugin.test.rs` 取用的项标
//! `pub(crate)`，由 `plugin.rs` 统一重导出；只在本文件内部使用的保持私有。

use super::*;
use crate::stats_reading::present_message;
use symbio_platform::kernel::chat::chat_node as cm;
use symbio_platform::kernel::vdfs::{
    VdfsAccess, VdfsContent, VdfsError, VdfsNode, VdfsResult, VDFS_EXT_FORM, VDFS_EXT_READING,
    VDFS_STATUS_ACTIVE, VDFS_STATUS_FAILED, VDFS_STATUS_WORKING,
};

/// 会话的**运行态**——非持久化，随进程与当前请求变化。
///
/// 它是「智能体节点状态」的唯一来源：节点 `status` 与 `attributes.outcome` /
/// `attributes.error` 全部由它投影，因此「会话忙不忙 / 上一轮怎么结束的」
/// 在任何消费端都只有一处判据（见 `../docs/105-node-state-streaming.md` §2.3）。
///
/// 为什么不是一个 `is_working: bool` 参数：布尔只能表达两态，而会话需要三态
/// （`working` / `active` / `failed`），且 `failed` 还要带上错误文案。
/// 让调用方各自拼状态串，等于把判据复制到每个调用点。
pub(crate) struct AgentRuntime {
    /// 正在处理一轮交互
    pub working: bool,
    /// 上一轮结局：`completed` / `aborted` / `failed`（`None` = 本进程内尚未跑完过一轮）
    pub outcome: Option<String>,
    /// 上一轮的错误短消息（仅 `outcome == failed` 时有意义）
    pub error: Option<String>,
}

/// 上一轮结局的词表：正常结束 / 用户中止 / 以错误结束。
///
/// 定义在会话自己的协议词表（`super::words`）——智能体节点 `attributes.outcome`
/// 是**跨前端**的线上契约，进程内消费者（CLI）也要按同一批字面量判读，
/// 因此各取用方直接从词表导入，不另立一份。
use super::words::OUTCOME_FAILED;

impl AgentRuntime {
    /// 空闲：没在跑，也没有已知的上一轮结局
    pub(crate) fn idle() -> Self {
        Self {
            working: false,
            outcome: None,
            error: None,
        }
    }

    /// 运行中：新一轮开始，上一轮的结局随之作废（否则失败角标会残留）
    pub(crate) fn working() -> Self {
        Self {
            working: true,
            outcome: None,
            error: None,
        }
    }

    /// 由上一轮结局构造（`failed` 时带错误文案）
    pub(crate) fn finished(outcome: &str, error: Option<String>) -> Self {
        Self {
            working: false,
            outcome: Some(outcome.to_string()),
            error: if outcome == OUTCOME_FAILED {
                error
            } else {
                None
            },
        }
    }

    /// 节点状态：运行中 > 上次失败 > 空闲。
    ///
    /// 顺序有意义——「正在跑」永远压过「上次失败了」：否则重试期间会同时
    /// 显示"处理中"与"错误"。
    fn status(&self) -> &'static str {
        if self.working {
            return VDFS_STATUS_WORKING;
        }
        if self.outcome.as_deref() == Some(OUTCOME_FAILED) {
            return VDFS_STATUS_FAILED;
        }
        VDFS_STATUS_ACTIVE
    }
}

/// 智能体节点：`ext = agent`（前端据此选聊天工作区渲染器）。
///
/// 入参是 [`AgentSummary`] 而非 `Agent`——**清单路径根本不持有消息**，
/// 于是「节点又去碰消息」在类型上就写不出来。标题 / 摘要 / 元信息标签都是
/// 存储层保存时算好的**投影**（`AgentSummary::of`），呈现口径因此单点。
///
/// 另在 `attributes` 上挂载智能体清单所需字段（`message_count` / `metadata` /
/// `meta_tags`，以及 `context_watermark` 那一格读数）——它们是**场景数据**，
/// VDFS 只透传；智能体清单由此可直接用 `vdfs.list` 一次取全。
///
/// ## 访问位 = 「能不能继续对话」的**唯一**表达式
///
/// 活跃会话 `rw`（可读可写）；归档备份 `r`（只读）。
/// 前端据此决定给不给输入框——不再看 `metadata.packed` 这类场景字段：那等于让
/// 同一件事（只读）有两个机制口径，而「有没有写能力」本来就该由访问位回答。
///
/// 运行态由 [`AgentRuntime`] 投影：`status` 是运行态本身，`outcome` / `error`
/// 是它的两个场景属性（消费者据此选提示音音色、渲染会话级错误条）。
pub(crate) fn agent_node(s: &AgentSummary, rt: &AgentRuntime) -> VdfsNode {
    agent_node_with_access(s, rt, !is_packed(&s.metadata))
}

/// **只读**智能体节点（访问位 `r`）：子智能体记录、历史打包会话。
///
/// 与 [`agent_node`] 同一份构造：只读不是另一种节点，只是没有写能力。子智能体
/// 是「父会话派出去的一段执行记录」、历史会话是「归档备份」——两者都不该
/// 再被写入，因此都从这里出节点（判据在 access，不在任何场景字段上）。
pub(crate) fn agent_node_readonly(s: &AgentSummary, rt: &AgentRuntime) -> VdfsNode {
    agent_node_with_access(s, rt, false)
}

fn agent_node_with_access(s: &AgentSummary, rt: &AgentRuntime, writable: bool) -> VdfsNode {
    let mut n = VdfsNode::file(&s.id, s.title.clone(), VdfsAccess::file(writable));
    n.kind = PLUGIN_ID_AGENT.to_string();
    n.ext = Some(EXT_AGENT.to_string());
    n.status = rt.status().to_string();
    n.updated_at = Some(s.updated_at);
    n.description = s.summary.clone();
    let _ = n
        .attributes
        .insert("message_count".to_string(), json!(s.message_count));
    let _ = n
        .attributes
        .insert("metadata".to_string(), s.metadata.clone());
    // 完整地址由 owner 随清单节点给出：外来读者（心跳、渠道桥）只传它，
    // 不拿节点名去猜 `<根>/agent/<id>`。裸 id 仍只是本插件的存储键。
    let _ = n.attributes.insert(
        "agent_adr".to_string(),
        json!(crate::identity::agent_adr(&s.id)),
    );
    let _ = n
        .attributes
        .insert("meta_tags".to_string(), json!(s.meta_tags));
    let _ = n.attributes.insert(
        "has_first_exchange".to_string(),
        json!(s.has_first_exchange),
    );
    // 上一轮结局：只在知道时出现（不写成 null——「还不知道」与「上一轮正常结束」
    // 是两件事，不该在线上形状里混为一谈）
    if let Some(outcome) = &rt.outcome {
        let _ = n.attributes.insert("outcome".to_string(), json!(outcome));
    }
    if let Some(error) = &rt.error {
        let _ = n.attributes.insert("error".to_string(), json!(error));
    }
    // 上下文水位（**读数在这里现算**，存的只是四个 token 数）：前端的水位条因此
    // 与消息上的 `stats` 行同一个口径、同一个渲染器，自己不做一次除法。
    // 没有水位 = 整条属性不出现（「还没记录过」与「水位是 0」是两件事）。
    if let Some(wm) = s.context.as_ref() {
        if let Some(reading) = super::super::stats_reading::context_reading_of(wm) {
            // 序列化在这里不可能失败（行 + 比率都是自有类型）。真失败了说明方言被改坏，
            // 那由 `stats_reading.test.rs` / `nodes.test.rs` 断言，不在交付路径上炸进程：
            // 少这一格属性的后果就是前端整条不渲染，与「还没记录过」同一个诚实形状。
            if let Ok(value) = serde_json::to_value(reading) {
                let _ = n.attributes.insert("context_watermark".to_string(), value);
            }
        }
    }
    n
}

// ==================== 有界列表（vdfs.list 契约载荷） ====================
//
// 「只取一页」不是会话专有需求——任何清单都会有这一天。所以它不是一个新接口，
// 而是 `vdfs.list` 的**契约载荷**：谁传谁生效，不传就与从前逐字节一致
// （消费方与存储侧都不必为它改签名）。

/// 有界窗口参数（`vdfs.list` 契约载荷）：清单按会话条目计、转写按根节点计。
/// `limit`（条数，名义值）与 `before`（游标 = 上一页最后一个条目的地址）。
///
/// 载荷桶缺席（未带 `vdfs_list::Request` 的调用）按全量处理——与访问层转发的
/// `unwrap_or_default` 语义一致。
pub(crate) fn window_params(ctx: &Arc<dyn PluginInvokeRequest>) -> (Option<u32>, Option<String>) {
    let req: vdfs_list::Request = ctx.payload().unwrap_or_default();
    (req.limit, req.before.filter(|cursor| !cursor.is_empty()))
}

/// 沿 `parent_id` 上溯的步数上限（防御成环；正常转写远小于此）
const MAX_PARENT_STEPS: usize = 64;

/// 转写的有界窗口 —— **根节点为计量单位**，且**父节点闭合**。
///
/// ## 为什么计量单位是「根」而不是「条」
///
/// 一个 Turn = 一个根消息 + 它的全部后代（reason / tool_call / 文本分块）。
/// 按条数截断会把 Turn 劈成两半：前端拿到 reason 却拿不到它属于哪一轮，
/// 树就拼不起来。所以 `limit` 是**名义值**——实际返回的条数恒 ≥ `limit`。
///
/// ## 父节点闭合
///
/// 只要某个根被选中，它的**全部**后代都在窗口里；反过来，窗口里不会出现在
/// 窗口外的父节点（否则同样拼不成树）。
///
/// `before` 是上一页最后一条的地址（消息 id 或 `<…>/<id>`）；它会被归到自己的
/// 根，从那个根**往前**再取 `limit` 个根。找不到游标（已删 / 已到末尾）返回空页，
/// 让调用方自然收敛，不报错。
pub(crate) fn transcript_window(
    msgs: &[cm::ChatNode],
    limit: Option<u32>,
    before: Option<&str>,
) -> Vec<cm::ChatNode> {
    // 没给窗口参数 = 全量（前端流式期间要的就是完整列表）
    if limit.is_none() && before.is_none() {
        return msgs.to_vec();
    }

    let index: HashMap<&str, usize> = msgs
        .iter()
        .enumerate()
        .map(|(i, m)| (m.id.as_str(), i))
        .collect();

    // 每条消息的**根**：沿 parent_id 上溯；parent 缺失或不在列表里 ⇒ 自己即根
    let root_of: Vec<usize> = msgs
        .iter()
        .enumerate()
        .map(|(i, _)| {
            let mut cur = i;
            for _ in 0..MAX_PARENT_STEPS {
                let parent = match msgs[cur].parent_id.as_deref() {
                    Some(p) if !p.is_empty() => p,
                    _ => break,
                };
                match index.get(parent) {
                    Some(&pi) if pi != cur => cur = pi,
                    _ => break,
                }
            }
            cur
        })
        .collect();

    // 根的出现顺序（去重，保留首次出现序）
    let mut roots: Vec<usize> = Vec::new();
    let mut seen: std::collections::HashSet<usize> = std::collections::HashSet::new();
    for &r in &root_of {
        if seen.insert(r) {
            roots.push(r);
        }
    }

    let end = match before.and_then(|b| cursor_id(b)).and_then(|b| index.get(b)) {
        Some(&i) => roots
            .iter()
            .position(|&r| r == root_of[i])
            .unwrap_or(roots.len()),
        None => roots.len(),
    };
    let start = match limit {
        Some(n) => end.saturating_sub(n as usize),
        None => 0,
    };

    let keep: std::collections::HashSet<usize> = roots[start..end].iter().copied().collect();
    msgs.iter()
        .zip(&root_of)
        .filter(|(_, r)| keep.contains(r))
        .map(|(m, _)| m.clone())
        .collect()
}

/// 骨架的**惰性重取子树**（`expand_skeleton` 动作的读侧）。
///
/// 从 `root` 出发按 `parent_id` 向下遍历其**后代**（**不含 `root` 本身**——它已在本地），
/// 返回窄帧序列：
/// - `depth`：`Some("1")` 只给直接子节点；其余（含 `None` / `"all"`）给整棵子树。
/// - `since_seq`：只回 `seq > since_seq` 的后代（骨架未释放、只想增量补齐的情况）；
///   `seq` 缺失的节点一律给（宁可多给不可漏）。**父闭合由调用方保证**——本函数只按
///   seq 过滤，不保证「回了的节点其父也在结果里」。
///
/// `root` 不在 `msgs` 里 ⇒ 返回空（无从定位子树）。按 `parent_id` BFS，遍历序确定；
/// 环防御用「后代数不超过总节点数」兜底（合法转写是树，不会触顶）。
pub(crate) fn subtree_nodes(
    msgs: &[cm::ChatNode],
    root: &str,
    depth: Option<&str>,
    since_seq: Option<i64>,
) -> Vec<cm::ChatNode> {
    let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut has_root = false;
    for (i, m) in msgs.iter().enumerate() {
        if m.id == root {
            has_root = true;
        }
        if let Some(p) = m.parent_id.as_deref() {
            children.entry(p).or_default().push(i);
        }
    }
    if !has_root {
        return Vec::new();
    }

    let direct_only = depth == Some("1");
    let mut out: Vec<cm::ChatNode> = Vec::new();
    let mut frontier: Vec<usize> = children.get(root).cloned().unwrap_or_default();
    let mut guard = msgs.len() + 1;
    while !frontier.is_empty() && guard > 0 {
        guard -= 1;
        let mut next: Vec<usize> = Vec::new();
        for &i in &frontier {
            let n = &msgs[i];
            let pass = match (n.seq, since_seq) {
                (Some(s), Some(since)) => s > since,
                _ => true,
            };
            if pass {
                out.push(n.clone());
            }
            if !direct_only {
                if let Some(kids) = children.get(n.id.as_str()) {
                    next.extend(kids.iter().copied());
                }
            }
        }
        if direct_only {
            break;
        }
        frontier = next;
    }
    out
}

/// 游标 → 消息 id：游标可以是裸 id，也可以是 `<…>/<id>` 的地址形式
fn cursor_id(before: &str) -> Option<&str> {
    let b = before.trim_end_matches('/');
    match b.rsplit('/').next() {
        Some(id) if !id.is_empty() => Some(id),
        _ => None,
    }
}

// ==================== VDFS：智能体内部寻址 ====================
//
// 会话在 VDFS 上**保持叶子**（`ext = agent`，点击进聊天详情，语义不变）；
// 其内部结构（转写 / 子智能体 / 工作目录树）作为**会话同名目录**挂在会话之下；
// 会话记忆已 归 memory 插件，地址 `<根>/memory/AGENT.md`
//
//   <id>                  → 智能体叶子（聊天详情）
//   <id>/message[/<mid>]   → 转写列表 / 单条消息（**列表项**）
//   <id>/inbox[/<iid>]     → 收件箱（待消费用户消息，写即入队）
//   <id>/subagent[/<sub>]→ 子智能体清单 / 单个子智能体（查看 · 删除）
//   <id>/workdir[/<rel>]   → 工作目录树（文件可查看 / 编辑）
//   <id>/tool_archives[/<f>]→ 工具结果超限存档（只读取回）
//
// **路径段一律 ASCII，中文只出现在 `title`（展示名）上**：地址要能安全地进 URL、
// 命令行、日志与文件名，不受编码 / 输入法 / 大小写折叠的影响。标识由 `kind`
// 承担（见 [`messages_dir_node`]），消费者按 `kind` 发现一段，不把段名写进模板。
//
// 场景实现复用 `workdir` 与子智能体清单——VDFS 是这些能力的**唯一入口**，不再有
// 并行的「容器页」路由。

// 转写路径段 [`SEG_MESSAGES`] 与节点逆投影 [`message_of_node`] 已上移到
// `symbio_platform::kernel::chat::chat_node`——它们描述的是**跨插件契约**
// （agent 的子智能体转播桥也要用），不是本插件的私事。本模块继续按原名使用。
use symbio_plugin_api::SEG_MESSAGES;

/// 转写列表的**展示名**（`title`）。**只影响 UI**，不参与寻址。
pub(crate) const TITLE_MESSAGES: &str = "消息";

/// 转写区段的图标图元（后端自述，前端零字典）。
const ICON_MESSAGES: &str = r#"<path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/>"#;

/// 转写列表目录节点（`list` 与 `stat` 共用同一份形状）。
///
/// `name` = 路径段（[`SEG_MESSAGES`]，ASCII）、`title` = 展示名（[`TITLE_MESSAGES`]）。
/// `kind` 承担对外标识：消费者按它发现这一段，不必把段名写进自己的地址模板
/// （见 `packages/ui/src/services/adrScheme.ts::resolveMessagesSeg`）。
pub(crate) fn messages_dir_node() -> VdfsNode {
    let mut node =
        VdfsNode::dir(SEG_MESSAGES, TITLE_MESSAGES, VdfsAccess::LIST).with_icon(ICON_MESSAGES);
    node.kind = KIND_MESSAGES.to_string();
    // **不进导航**：转写已经在会话正文里显示，左栏再列一段「消息」是同一份数据的
    // 第二个入口。`hidden` 只影响清单（导航），按 `<aid>/message` 的寻址照常，
    // 带 `with_hidden`（`vdfs_list::Request` 契约载荷）的那次 list 也照常看得见。
    node.hidden = true;
    node
}

/// 转写列表本身的 provider 子树内路径（`<id>/message`）。
///
/// 与 [`message_path`] 同源：列表与列表项是同一地址方案的两级。
///
/// **它不再是变更的落点**：变更落在**节点自身**（[`message_path`]），目录只服务
/// `list` 与 `action`（截断 / 清空）。因此本函数只剩测试在用，随测试一起编译。
#[cfg(test)]
pub(crate) fn message_dir_path(agent_id: &str) -> String {
    format!("{agent_id}/{SEG_MESSAGES}")
}

use crate::PLUGIN_ID_AGENT;
use symbio_plugin_api::vdfs_list;
/// 智能体内部：**收件箱**的路径段（ASCII，进地址）。
///
/// 收件箱是**待消费的用户消息队列**：往里写一条 = 入队，被消费（跑一轮）时消息
/// 才落库进转写。因此它同时是「跨空间发消息」的入口——子智能体空间没有调用方
/// 替它调 `chat/send`，它的会话由自己消费这个队列而自驱动。
///
/// 与智能体内部其它集合同构：`<aid>/<集合段>/<项 id>`，身份就是末段。
/// 名字住 `plugin-api` 的词汇面，`agent` / `heartbeat` / `telegram` 共用同一常量。
pub(crate) use symbio_plugin_api::vocab::SEG_INBOX;
// 工具结果存档路径段：字面量就写在这里。它是数据目录名（不含 `.` / `/`），
// 不是挂载根名（S-010 不约束），也不另立 const——`tool` 写入端持有 `ARCHIVE_REL_DIR`
// 那一份；两侧各写一份 const 会被 SV-001② 判成同值的两个家。

/// 收件箱的**展示名**（`title`）。只影响 UI，不参与寻址。
pub(crate) const TITLE_INBOX: &str = "收件箱";

/// 收件箱区段的图标图元（信封：还没被消费的那句）。
const ICON_INBOX: &str = r#"<path d="M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z"/><polyline points="22 7 12 13 2 7"/>"#;

/// 收件箱目录节点（`list` 与 `stat` 共用同一份形状）
pub(crate) fn inbox_dir_node() -> VdfsNode {
    let mut node = VdfsNode::dir(SEG_INBOX, TITLE_INBOX, VdfsAccess::LIST).with_icon(ICON_INBOX);
    node.kind = KIND_INBOX.to_string();
    // **不进导航**：收件箱是**内部机制**（待消费的用户消息队列，被消费才落库），
    // 不是用户要浏览的一份资源。隐藏只影响清单：写入 `<aid>/inbox/<iid>` 照常可入队，
    // 带 `with_hidden`（`vdfs_list::Request` 契约载荷）的那次 list 仍看得见。
    node.hidden = true;
    node
}

/// 单条收件箱条目（`<aid>/inbox/<iid>`）的 provider 子树内路径
pub(crate) fn inbox_item_path(agent_id: &str, iid: &str) -> String {
    format!("{agent_id}/{SEG_INBOX}/{iid}")
}

/// 工具结果存档目录的**展示名**（`title`）。只影响 UI，不参与寻址。
pub(crate) const TITLE_TOOL_ARCHIVES: &str = "工具存档";

/// 历史打包会话目录的路径段与展示名（同 `messages` / `inbox` 的配对约定）。
///
/// 旧会话带着 `metadata.packed = true` 归档。它们**仍然按会话寻址**
/// （凭自己的 id 直取），但不再属于
/// 任何工作区的活跃会话；这里给它们一个**只读的集合入口**：同工作区的全部
/// packed 会话，按更新时间倒序。没有输入面——写入 / 删除一律拒绝（备份不是
/// 可以再编辑的东西）。
pub(crate) const SEG_HISTORY: &str = "history";
pub(crate) const TITLE_HISTORY: &str = "历史会话";

/// 历史打包会话目录节点（`list` 与 `stat` 共用同一份形状）。
///
/// **进导航**（不 `hidden`）：它是「进入下一级」之后用户能看到的一段资源，
/// 与转写 / 收件箱那些内部机制段不同。访问位只有 `l`（只读集合）。
pub(crate) fn history_dir_node() -> VdfsNode {
    VdfsNode::dir(SEG_HISTORY, TITLE_HISTORY, VdfsAccess::LIST)
}

// ==================== 智能体自身的两面：定义 / 状态 ====================
//
// 会话在工作区里是「聊天」，但用户也要看它**是什么**、跑得**怎么样**。两面都做成
// 会话同名目录下的普通 VDFS 叶子，而不是给聊天页再加业务面板：
//
// - `<aid>/definition`：`ext = form`，名称由通用详情表单改，前端不认识「重命名」；
// - `<aid>/status`：`ext = reading`，只读读数面板，上下文水位与用量都在这里。
//
// 两面与消息 / 收件箱并列，新增集合不必改导航机制（见 `internal_dirs`）。

/// 定义页（改名）的路径段与展示名。
pub(crate) const SEG_DEFINITION: &str = "definition";
pub(crate) const TITLE_DEFINITION: &str = "基本信息";

/// 状态页的路径段与展示名。
pub(crate) const SEG_STATUS: &str = "status";
pub(crate) const TITLE_STATUS: &str = "状态";

/// 定义页节点：表单渲染器 + 后端声明的字段（`schema`）。
///
/// 三个字段：`title`（名称，会话的身份展示）、`system_prompt_override`（是否覆盖
/// 默认系统提示词）与 `system_prompt`（系统提示词，这个智能体的人设与任务指令）。
/// 系统提示词**不随模型走**——它住在智能体配置里，开轮时装配进系统提示词。其余
/// 运行选项仍走输入区的选项栏。
///
/// ## 为什么「覆盖」是开关而不是「留空即用默认」
///
/// 智能体插件自己有一份默认系统提示词（`<根>/agent/PLUGIN.yml` 的
/// `default_system_prompt`）。若按「留空即用默认」，用户**无法表达**「这个智能体
/// 不要任何 persona」——留空与「用默认」在表单上是同一个值。开关把两种意图分开：
/// 显式关（`false`）⇒ 回落插件级默认；开（`true`）⇒ 用本格（可写任意内容，包括
/// 空串 = 显式不注入）。
///
/// ## 三态：键缺席 ≠ 显式关
///
/// `system_prompt_override` 在 metadata 里是**三态**：键缺席（存量定义没写过这一格）
/// 走向后兼容分支——用智能体自己的 `system_prompt`，**不**回落插件默认；显式 `false`
/// 才回落默认。因此表单的「关」会写入 `false`，与「从没写过」是两件事（判据见
/// `plugin/round.rs`）。
///
/// `system_prompt` 那一格挂 `visible_when`：开关关时整行不渲染，且**不参与保存**
/// （前端 `detailForm/save.ts` 的 `buildValues` 跳过隐藏字段）——因此写口必须按
/// 「键缺席 = 不动那一格」处理，否则关一次开关就会抹掉用户写过的提示词。
pub(crate) fn definition_node() -> VdfsNode {
    let schema = serde_json::json!({
        "binding": "form",
        "title_fallback": TITLE_DEFINITION,
        "sections": [{
            "title": null,
            "collapsed": false,
            "fields": [
                {
                    "key": "title",
                    "label": "名称",
                    "description": "这个智能体在列表与会话头显示的名字",
                    "required": true,
                    "widget": "text"
                },
                {
                    "key": "system_prompt_override",
                    "label": "覆盖默认系统提示词",
                    "description": "开：用下面这一格写的系统提示词；关：回落到智能体插件配置里的默认系统提示词",
                    "widget": "toggle",
                    "default": false
                },
                {
                    "key": "system_prompt",
                    "label": "系统提示词",
                    "description": "这个智能体的人设与任务指令；开轮时装配进系统提示词",
                    "widget": "textarea",
                    "rows": 6,
                    "full_width": true,
                    "visible_when": { "key": "system_prompt_override", "equals": true }
                }
            ]
        }],
        "actions": [{
            "id": "save",
            "label": "保存配置",
            "style": "primary",
            "busy_label": "保存中…"
        }]
    });
    VdfsNode::file(SEG_DEFINITION, TITLE_DEFINITION, VdfsAccess::file(true))
        .with_ext(VDFS_EXT_FORM)
        .with_schema(schema)
}

/// 状态页节点：只读读数面板。面板正文由 `vdfs.read` 现算，前端只排版。
pub(crate) fn status_node() -> VdfsNode {
    VdfsNode::file(SEG_STATUS, TITLE_STATUS, VdfsAccess::file(false)).with_ext(VDFS_EXT_READING)
}

/// 工具结果存档目录节点（`list` 与 `stat` 共用同一份形状）。
///
/// 它是**内部机制**（超限工具结果的全文存档，供模型按需取回），不是用户要浏览的
/// 资源，因此 `hidden`——只影响清单；`vdfs_read` 按 `<aid>/tool_archives/<file>`
/// 寻址照常，带 `with_hidden`（`vdfs_list::Request` 契约载荷）的 list 也看得见。
pub(crate) fn tool_archives_dir_node() -> VdfsNode {
    let mut node = VdfsNode::dir("tool_archives", TITLE_TOOL_ARCHIVES, VdfsAccess::LIST);
    node.hidden = true;
    node
}

/// 收件箱写入的**正文** → 一条待消费的用户消息。
///
/// 普通调用只拥有正文：纯文本原样成为消息文本；JSON 对象仅接受 `content` 字段。
/// 身份、角色、类型、状态与 meta 都由宿主生成，写体声明即拒绝，避免调用方伪装消息来源
/// 或自主触发。以 `{` 起头即声明自己是 JSON 对象，解析失败不降级成纯文本。
pub(crate) fn parse_inbox_message(raw: &str) -> VdfsResult<cm::ChatNode> {
    let body = raw.trim();
    if !body.starts_with('{') {
        return Ok(inbox_user_message(cm::MessageContent::Text(
            raw.to_string(),
        )));
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct InboxBody {
        content: cm::MessageContent,
    }
    let input: InboxBody = serde_json::from_str(body).map_err(|e| {
        VdfsError::invalid(format!(
            "收件箱普通写入只接受 content 字段，身份与触发声明由宿主生成：{e}"
        ))
    })?;
    Ok(inbox_user_message(input.content))
}

fn inbox_user_message(content: cm::MessageContent) -> cm::ChatNode {
    cm::ChatNode {
        principal: Some(
            symbio_platform::kernel::chat::principal::Principal::from_adr(
                symbio_plugin_api::PRINCIPAL_USER,
            ),
        ),
        msg_type: Some(cm::NodeKind::Body),
        content: Some(content),
        status: Some(cm::NodeStatus::Completed),
        timestamp: Some(symbio_plugin_api::clock_now_ms()),
        ..Default::default()
    }
}

/// 可信编排的完整消息写体：保留心跳等调度器显式声明的身份与触发 meta。
pub(crate) fn parse_trusted_inbox_message(raw: &str) -> VdfsResult<cm::ChatNode> {
    let body = raw.trim();
    if !body.starts_with('{') {
        return parse_inbox_message(raw);
    }
    let mut value: Value = serde_json::from_str(body).map_err(|e| {
        VdfsError::invalid(format!("收件箱条目需要合法 JSON（ChatNode 字段子集）：{e}"))
    })?;
    let Some(obj) = value.as_object_mut() else {
        return Err(VdfsError::invalid(
            "收件箱条目需要 JSON 对象（ChatNode 字段子集）",
        ));
    };
    obj.entry("id".to_string())
        .or_insert_with(|| Value::String(String::new()));
    let mut message: cm::ChatNode = serde_json::from_value(value).map_err(|e| {
        VdfsError::invalid(format!("收件箱条目需要合法 JSON（ChatNode 字段子集）：{e}"))
    })?;
    if message.principal.is_none() {
        message.principal = Some(
            symbio_platform::kernel::chat::principal::Principal::from_adr(
                symbio_plugin_api::PRINCIPAL_USER,
            ),
        );
    }
    message.msg_type.get_or_insert(cm::NodeKind::Body);
    message.status = Some(cm::NodeStatus::Completed);
    Ok(message)
}

/// 收件箱写体里的**触发声明**（`meta.trigger`）：给出 ⇒ 这次写入在说「这不是一个人发的
/// 消息，是一次自主触发」，返回该次触发已空闲的毫秒数。
///
/// ## 为什么识别在这里，而落格在那里
///
/// 声明的**词汇**是共享的（写方心跳调度插件与读方本写路径分属两个插件，
/// 故键名与 kind 住在 core 的 `event` 域）；声明的**后果**是存储所有者的写窗口纪律
/// （先把事实源那四格落进，落成了才入队）。两者都在这条写路径上收口，见
///  #4 与
///  后果段。
///
/// ## 不认识的 `kind` 报 `Invalid`，而不是当没看见
///
/// 「声明了触发但 kind 拼错」若静默降级成一条普通用户消息，那轮工作就**不再是自主的**
/// ——事实源里少那四格，而没有任何一处会因此变红。`meta` 是自由 JSON，键名拼错编译器
/// 管不到，所以判据只能写在这里。
///
/// ## 认哪些 kind 由**产出方**说了算（DE-025 ）
///
/// 登记表是 `symbio_platform::kernel::event::EVENT_TRIGGER_KINDS`（各插件 `PLUGIN.yml` 的 `trigger_kinds:`
/// 的投影）。本函数只判**成员资格**：加一种触发方式 = 产出方在自己目录里加一行，
/// 这条写路径不动。反过来，把这里写成「等值于某一个 kind」就是把别人的部署事实
/// 抄进 agent——每加一种触发方式都要改会话插件。
pub(crate) fn trigger_declaration(message: &cm::ChatNode) -> VdfsResult<Option<i64>> {
    let Some(trigger) = message
        .meta
        .as_ref()
        .and_then(|m| m.get(symbio_platform::kernel::event::EVENT_TRIGGER_META_KEY))
    else {
        return Ok(None);
    };
    let kind = trigger.get("kind").and_then(Value::as_str).unwrap_or("");
    if !symbio_platform::kernel::event::EVENT_TRIGGER_KINDS.contains(&kind) {
        return Err(VdfsError::invalid(format!(
            "不认识的触发声明 kind：{kind:?}（登记过的：{:?}）",
            symbio_platform::kernel::event::EVENT_TRIGGER_KINDS
        )));
    }
    Ok(Some(
        trigger.get("idle_ms").and_then(Value::as_i64).unwrap_or(0),
    ))
}

/// 收件箱条目 → VDFS 节点。
///
/// 形状**就是消息节点的形状**（[`message_node`]）：条目本来就是一条用户消息，
/// 再造一套"待发消息"的字段只会让同一件事有两种读法。差别只有两处，且都在
/// `kind` / 说明上——`kind = inbox` 让消费者分清"待发"与"已发生"，摘要前缀
/// 让列表里一眼看出这条还没被消费。
pub(crate) fn inbox_item_node(item: &InboxItem) -> VdfsNode {
    let mut n = message_node(&item.message);
    n.kind = KIND_INBOX.to_string();
    n.description = Some(match n.description {
        Some(d) => format!("待消费 · {d}"),
        None => "待消费".to_string(),
    });
    n
}

/// 单条消息的 provider 子树内路径（`<id>/message/<mid>`）。
///
/// 与 [`parse_agent_path`] 互逆，因此与它同处——地址的「拼」与「解」必须同源，
/// 分开写就会在改地址方案时漏改一边。
///
/// ## 它现在同时是**变更的落点**
///
/// 信封的 `path` 恒为**被变更节点自身的地址**（见 `Transcript::emit`）：消息的
/// 实时面与历史面因此共用这一个形状，消费端拿到的 `path` 就是它能直接 `read` /
/// `stat` 的地址——不需要「拿载荷里的 id 反推地址」。
///
/// 会话是**容器**，其下是若干并列的**集合**（消息 / 子智能体 / 记忆 / 工作目录，
/// 后续还会有任务列表、请求队列……）：`<aid>/<集合段>/<项 id>` 是统一形状，
/// 新增一类集合只需在 [`internal_dirs`] 里声明一个段，机制与消费端的判据都不变。
pub(crate) fn message_path(agent_id: &str, mid: &str) -> String {
    format!("{agent_id}/{SEG_MESSAGES}/{mid}")
}

/// 智能体挂载点内的路径解析结果
pub(crate) enum VdfsAgentPath<'a> {
    /// 挂载根 = 智能体清单
    Root,
    /// `<id>`：单个会话（叶子）
    Agent(&'a str),
    /// `<id>/message[/<mid>]`：转写列表 / 单条消息；`mid` 空 = 列表本身
    Messages { id: &'a str, mid: Option<&'a str> },
    /// `<id>/inbox[/<iid>]`：收件箱（待消费的用户消息）/ 单条待消费消息
    Inbox { id: &'a str, iid: Option<&'a str> },
    /// `<id>/subagent`：子智能体清单
    SubAgents(&'a str),
    /// `<id>/subagent/<sub>`：单个子智能体
    SubAgent { id: &'a str, sub: &'a str },
    /// `<id>/workdir[/<rel>]`：工作目录树；`rel` 空 = 工作目录根
    Workdir { id: &'a str, rel: &'a str },
    /// `<id>/tool_archives[/<file>]`工具结果存档（只读取回）；
    /// `rel` 空 = 存档目录根
    ToolArchives { id: &'a str, rel: &'a str },
    /// `<id>/history[/<packed>]`：历史打包会话（只读集合）；
    /// `rel` 空 = 集合目录本身，非空 = 其中一个打包会话（凭自身 id 寻址）
    History { id: &'a str, rel: &'a str },
    /// `<id>/definition`：智能体定义页（通用表单，改名在这里）
    Definition(&'a str),
    /// `<id>/status`：智能体状态页（只读读数）
    Status(&'a str),
}

/// 解析智能体挂载点内的相对路径（首段 = 会话 id，次段 = 内部区段）。
pub(crate) fn parse_agent_path(path: &str) -> VdfsResult<VdfsAgentPath<'_>> {
    let p = path.trim_matches('/');
    if p.is_empty() {
        return Ok(VdfsAgentPath::Root);
    }
    let (id, rest) = match p.split_once('/') {
        Some((id, rest)) => (id, rest),
        None => return Ok(VdfsAgentPath::Agent(p)),
    };
    let (seg, sub) = match rest.split_once('/') {
        Some((seg, sub)) => (seg, Some(sub)),
        None => (rest, None),
    };
    let not_found = || VdfsError::not_found(format!("会话内部不存在该路径：{path}"));
    match seg {
        SEG_MESSAGES => match sub {
            None => Ok(VdfsAgentPath::Messages { id, mid: None }),
            Some(mid) if !mid.is_empty() && !mid.contains('/') => {
                Ok(VdfsAgentPath::Messages { id, mid: Some(mid) })
            }
            Some(_) => Err(VdfsError::not_found(format!(
                "消息是列表项，没有更深层级：{path}"
            ))),
        },
        SEG_INBOX => match sub {
            None => Ok(VdfsAgentPath::Inbox { id, iid: None }),
            Some(iid) if !iid.is_empty() && !iid.contains('/') => {
                Ok(VdfsAgentPath::Inbox { id, iid: Some(iid) })
            }
            Some(_) => Err(VdfsError::not_found(format!(
                "收件箱条目是列表项，没有更深层级：{path}"
            ))),
        },
        super::super::workdir::SEG_SUB_AGENTS => match sub {
            None => Ok(VdfsAgentPath::SubAgents(id)),
            Some(sub) if !sub.is_empty() && !sub.contains('/') => {
                Ok(VdfsAgentPath::SubAgent { id, sub })
            }
            Some(_) => Err(VdfsError::not_found(format!(
                "子会话是叶子节点，没有更深层级：{path}"
            ))),
        },
        super::super::workdir::SEG_WORKDIR => Ok(VdfsAgentPath::Workdir {
            id,
            rel: sub.unwrap_or(""),
        }),
        "tool_archives" => Ok(VdfsAgentPath::ToolArchives {
            id,
            rel: sub.unwrap_or(""),
        }),
        SEG_HISTORY => Ok(VdfsAgentPath::History {
            id,
            rel: sub.unwrap_or(""),
        }),
        SEG_DEFINITION if sub.is_none() => Ok(VdfsAgentPath::Definition(id)),
        SEG_STATUS if sub.is_none() => Ok(VdfsAgentPath::Status(id)),
        _ => Err(not_found()),
    }
}

/// 智能体内部的虚拟子目录（工作目录按会话是否声明 workdir 决定是否出现）。
///
/// 会话记忆已 归 `memory` 插件，地址是 `<根>/memory/AGENT.md`，
/// 不再作为智能体内部集合段出现在这里。
///
/// 每个目录节点各由**自己的段所属模块**构造（[`messages_dir_node`] /
/// [`inbox_dir_node`] / `workdir::sub_agents_dir_node` / `workdir::workdir_dir_node`）：
/// 段名（ASCII，进地址）与展示名（中文，只进 UI）的配对因此与段本身同处，
/// 新增一类集合只需在这里多一项，不必在两处同步改字符串。
pub(crate) fn internal_dirs(has_workdir: bool) -> Vec<VdfsNode> {
    let mut out = vec![
        messages_dir_node(),
        inbox_dir_node(),
        definition_node(),
        status_node(),
        super::super::workdir::sub_agents_dir_node(),
        history_dir_node(),
    ];
    if has_workdir {
        out.push(super::super::workdir::workdir_dir_node());
    }
    out
}

// ==================== VDFS：转写列表项 ====================
//
// 呈现的分工只有一条：**正文进内容，结构进 `attributes`**。
// - `read` 取到的是这条消息的**正文**——流式追加的正是它，因此追加型变更的增量
//   可以直接拼在尾部，消费者无需为每个片段重读整条消息；
// - 角色 / 类型 / 状态 / 顺序 / 归属等**结构字段**放 `attributes`——它们是场景
//   数据，VDFS 只透传，渲染器按 `ext = message` 自行取用。
//
// 消息在 VDFS 上是**只读列表项**：发言由聊天协议承载（一次发言触发一整轮编排，
// 不是一次文件写入），VDFS 只做「读同一份数据」，因此不存在两条写路径。

/// 消息节点的标题：角色（工具调用补上工具名，否则一屏全是「助手」）
fn message_label(m: &cm::ChatNode) -> String {
    let role = match m.node_role() {
        Some(cm::NodeRole::User) => "用户",
        Some(cm::NodeRole::Assistant) => "助手",
        Some(cm::NodeRole::Tool) => "工具",
        Some(cm::NodeRole::System) => "系统",
        None => "消息",
    };
    if m.is_tool_call() {
        match m.tool_name() {
            Some(name) if !name.is_empty() => return format!("{role} · {name}"),
            _ => return format!("{role} · 工具调用"),
        }
    }
    role.to_string()
}

/// 消息状态词——**就是 `NodeStatus` 自己的状态词**（[`cm::NodeStatus::as_str`]）。
///
/// ## 为什么是原样透传
///
/// 节点状态只有一套词汇表，不为场景再造一套。**映射**在这里是有害的：把
/// `Completed` 与「未标注」都映射成 VDFS 的常规状态词 `active`，等于让消费端必须把
/// `active` **猜回** `completed`——一次信息丢失加一次还原，任何一端改口径都会静默错。
/// 原样透传后，智能体节点的 `active`（空闲）与消息的 `completed`（已结束）不再撞名，
/// 它们本来就是两件事。
fn message_status(m: &cm::ChatNode) -> &'static str {
    match m.status.as_ref() {
        Some(s) => s.as_str(),
        // 未标注 = 已结束（流式中的节点一定带 `Streaming`，故 `None` 不可能是"进行中"）
        None => cm::NodeStatus::Completed.as_str(),
    }
}

/// 消息摘要（首行、压空白、限长）——列表里的一行预览
fn message_preview(m: &cm::ChatNode) -> Option<String> {
    let text = m.content.as_ref().map(|c| c.to_text()).unwrap_or_default();
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    const MAX: usize = 60;
    if flat.chars().count() <= MAX {
        return Some(flat);
    }
    Some(format!("{}…", flat.chars().take(MAX).collect::<String>()))
}

/// 单条消息 → VDFS 节点（**列表项**）
pub(crate) fn message_node(m: &cm::ChatNode) -> VdfsNode {
    let mut n = VdfsNode::file(&m.id, message_label(m), VdfsAccess::READ);
    n.ext = Some(EXT_MESSAGE.to_string());
    n.status = message_status(m).to_string();
    n.updated_at = m.timestamp;
    n.description = message_preview(m);
    for (k, v) in [
        // 身份只写 `principal``role` 已退出 wire（[`ChatNode`] 上
        // `skip_serializing`），属性表不再补第二份。`message_of_node` 仍认这条
        // 老属性，服务的是尚未重写的存量节点。
        ("type", json!(m.msg_type)),
        // 工具名等**结构字段**：进程内消费者（子智能体转播 / CLI）靠它还原消息，
        // 节点标题里虽也带工具名，但那是展示文案，不可当数据读。
        //
        // ⚠️ 键名必须是 `tool_name` 而不是 `name`：`VdfsNode` 结构体自身的
        // `name` 字段承载**节点 id**，而 attributes 经 `#[serde(flatten)]`
        // 序列化到顶层——同名键会让 attributes 的值覆盖结构体的 id
        // （文本 / Turn / Reasoning 节点的工具名是 `null`，序列化后节点 id
        // 变成 null，前端按 `node.name` 寻址的整条实时链路随之瘫痪）。
        ("tool_name", json!(m.tool_name())),
        ("parent_id", json!(m.parent_id)),
        // ToolCall 的 wire id（provider 原始 tool_call_id；节点 id 才是本节点的地址）
        ("tool_call_id", json!(m.tool_call_id)),
        ("seq", json!(m.seq)),
        ("error", json!(m.error)),
        ("actions", json!(m.actions)),
        // 谁说的：与 `message_of_node` 成对演进——属性表增字段
        // 不可能只改一边。`null` = 未标身份，反序列化回 `None`。
        ("principal", json!(m.principal)),
    ] {
        let _ = n.attributes.insert(k.to_string(), v);
    }
    let _ = n
        .attributes
        .insert("meta".to_string(), m.meta.clone().unwrap_or(Value::Null));
    n
}

/// 消息正文——**流式追加的正是它**。
///
/// - `Text` / `Reasoning` / `UserPrompt`：纯文本正文；
/// - `Turn` / `ToolCall`（组合节点，本身无正文）：给一份稳定的 JSON 视图，
///   使前端与 LLM 在同一个地址上都能取到完整结构。
pub(crate) fn message_text(m: &cm::ChatNode) -> String {
    if m.is_run() || m.is_tool_call() {
        serde_json::to_string_pretty(m).unwrap_or_default()
    } else {
        m.content.as_ref().map(|c| c.to_text()).unwrap_or_default()
    }
}

/// 转写按 `seq` 升序——`seq` 是唯一权威顺序锚点。
///
/// 稳定排序：缺 `seq` 的（本轮**在途**消息——存储尚未写入、因而还没分配 `seq`）
/// 排在最后并保持原有相对顺序，恰好落在「最新的消息在末尾」，不会被排到历史之前。
///
/// 快路径：存储本就按 `seq` 追加写入，`overlay_live` 也不改动既有顺序，因此
/// **已有序是常态**——此时排序是纯开销（`O(n log n)` 次比较 + 一次可能的整体重排），
/// 而转写的每次读取（`list` / `read` / `stat` 单条）都要过这里。
pub(crate) fn ordered(mut msgs: Vec<cm::ChatNode>) -> Vec<cm::ChatNode> {
    let key = |m: &cm::ChatNode| m.seq.unwrap_or(i64::MAX);
    if !msgs.is_sorted_by_key(key) {
        msgs.sort_by_key(key);
    }
    msgs
}

/// 把本轮**在途**消息叠加到落库转写上。
///
/// 同 id 时在途版本胜出（它是更新的那一份），但 `seq` 例外——顺序锚点只由存储
/// 在写入时分配，在途副本没有，必须从落库版本继承。否则同一条消息会以
/// 「有 seq / 无 seq」两种形态被排到列表的两个位置。
pub(crate) fn overlay_live(
    stored: Vec<cm::ChatNode>,
    live: Vec<cm::ChatNode>,
) -> Vec<cm::ChatNode> {
    let mut out = stored;
    for l in live {
        match out.iter_mut().find(|m| m.id == l.id) {
            Some(s) => {
                let seq = s.seq;
                *s = l;
                s.seq = seq;
            }
            None => {
                // 权威号只属于落库列表：live 侧带**权威号**（低于在途段下界）却不在
                // 列表里，说明那条已被快照换基（压缩 / 截断）取代——旧副本不得复活，
                // 否则它与存储里的同号并列（实测 `seq 未严格递增（3 → 3）`）。
                // 尚无号、或在途段内的，才是存储还没收录的新内容。
                let in_flight = l.seq.is_none_or(crate::transcript::InflightSeq::occupies);
                if in_flight {
                    out.push(l);
                }
            }
        }
    }
    out
}

/// 按 id 取单条消息
pub(crate) fn message_of<'a>(msgs: &'a [cm::ChatNode], mid: &str) -> VdfsResult<&'a cm::ChatNode> {
    msgs.iter()
        .find(|m| m.id == mid)
        .ok_or_else(|| VdfsError::not_found(format!("消息不存在：{mid}")))
}

/// 会话内容（转写全文 + 元数据）→ VDFS 文本内容。
///
/// ## `live` 不是可选装饰
///
/// 智能体叶子（`<根>/agent/<id>`）与转写列表（`<id>/message`）是**同一份数据的两个
/// 地址**，必须给出**同一份消息集合**。转写列表经 [`super::vdfs_provider`] 的
/// `transcript_of` 叠加了在途缓冲，因此叶子也必须叠加——否则「读叶子拿历史」与
/// 「按变更拼实时」两条路径会在流式期间分叉：叶子少掉**正在跑的那一轮**。
///
/// 这不是理论风险：前端 `loadMessages` 走的正是叶子（`fetchTranscript` →
/// `readAdr(<agent adr>)`）。只读存储的话，Turn 运行中切走再切回就会看到
/// 「正在跑的消息凭空消失」，直到 `persist_messages` 在每轮结束时落库为止。
pub(crate) fn agent_content(
    agent: &super::super::types::Agent,
    live: Vec<cm::ChatNode>,
    // 事实源全量（只读）：分支标注（`meta.branch`）是**读时投影**，不是存储字段。
    // 存储里的节点列表是增量追加的缓存——旧节点在分支事实落格之前就已入库，只有
    // 从事实重折才会带标注。叶子读是前端与 CLI 的共同出口，投影必须在这里补齐，
    // 否则「同一次读里新支有标注、旧支没有」。
    events: &[symbio_platform::kernel::event::Event],
    // 对账用：会话 id。**与本函数的呈现逻辑无关**——它由调用方
    // （`vdfs_provider` 的两个 Read 分支）在同一个作用域里做过对账后传入，
    // 仅为让"两处是同一份数据的两个地址、对账口径只有一份"这件事在签名上可见。
    _reconcile_with: &str,
    // 建树策略：呈现读侧的投影档位。调用方（`vdfs_provider` 的两个
    // Read 分支）从本插件 `AgentConfig` 取值传入——`grouped` 档下投影即时返回、
    // 形状与今天逐字相同，`flat` 档把本轮响应骨架的直接子节点升根。
    mode: super::super::config::PresentationTree,
) -> VdfsResult<VdfsContent> {
    // 与 `transcript_of` 同一组合（`ordered(overlay_live(..))`），不另立口径：
    // 同 id 在途版本胜出（它更新），顺序锚点仍由存储分配的 `seq` 决定。
    let mut messages = ordered(overlay_live(agent.messages.clone(), live));
    // 分支标注由事实折出（`projection::branch` 的节点树出口，与 `rebuild` 末尾
    // 同一个函数）：存储缓存只保证了「节点还在」，标注必须每次读时重算。
    crate::projections::branch::stamp_branches(
        &mut messages,
        events,
        &crate::declarations::CHAT_VOCAB,
    );
    // 呈现投影（与 `get_messages` 同一函数、同一档位）：按 config-free 口径重建，
    // 从事件 `root_id` 一律重derive 成 grouped，`flat` 档在这里升根 + 打 `scope_root`
    // 记号，令 live↔reload↔呈现三格锁步。`overlay_live`/`ordered` 只按 id 重排/
    // 整条替换、从不改写 `parent_id`，投影叠在其上仍正确。
    crate::config::flatten_whole_tree(&mut messages, mode);
    // 呈现派生：智能体叶子读是前端交互出口，交付前按形状算出 title/icon，
    // 并把压缩 / 记忆那几个数字排成读数行。
    let messages: Vec<cm::ChatNode> = messages.into_iter().map(present_message).collect();
    let payload = json!({
        "id": agent.id,
        "title": agent.display_title(),
        "metadata": agent.metadata,
        "messages": messages,
        "updated_at": agent.updated_at,
    });
    let text = serde_json::to_string_pretty(&payload)
        .map_err(|e| VdfsError::internal(format!("会话序列化失败：{e}")))?;
    Ok(VdfsContent::text(text).with_mime("application/json"))
}

#[cfg(test)]
#[path = "nodes.test.rs"]
mod tests;
