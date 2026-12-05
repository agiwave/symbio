//! 会话协议里的**主体地址**。
//!
//! 三个字段各司其职、互相**正交**：
//! - `kind`：**一族**（Person / Agent / Tool / System），编译期闭集，运行期判据读它
//! - `principal_adr`：完整可路由地址 `<scheme>://<namespace>/<name>`——找到主体、
//!   调用它、查看它的信息都靠这个地址；第一段是归属（哪个插件或概念），后续段是名字
//! - `title`：**显示名**，渲染层用（工具响应节点常带、系统主体常不带）
//!
//! kind 与地址分家是这条类型的**核心纪律**——过去把 kind 编进 `agent:main`
//! 意味着地址不再可路由（"谁的 main"没人说得出），加一族就要动判据；kind 独立之后
//! 族判据只读结构体字段（[`PrincipalKind::is_agent`]），地址推断只读当前 VAP 地址的
//! 归属段，加一族不动判据。

// arch-shape-allow CS-004 tool ×1: 用途=wire 词汇（PrincipalKind::Tool 的序列化词与工具地址的 legacy 合成段）；不是插件引用=这是主体地址协议的既有词汇，与插件目录名无关，内核不因此认识任何插件实现；依据=工具主体地址使用 tool/legacy 命名空间，构造与序列化必须保持稳定；登记=2026-11-03
// arch-shape-allow CS-004 agent ×2: 用途=wire 词汇（PrincipalKind::Agent 序列化词、agent 命名空间与委派工具合成段）；不是插件引用=这些都是主体地址协议词汇，不引用智能体插件实现；依据=当前主体地址与委派工具名使用这些段；登记=2026-12-02
// arch-shape-allow CS-004 mcp ×1: 用途=wire 词汇（工具地址的 mcp 合成前缀）；不是插件引用=这是工具地址协议段，不调用 MCP 插件实现；依据=既有工具主体地址以 mcp 命名空间路由，构造侧必须保持稳定；登记=2026-11-30

use serde::{Deserialize, Serialize};

use super::{SYNTHETIC_TOOL_NAMESPACES, TOOL_NAMESPACES};

use crate::kernel::vdfs::VAP_SCHEME;

/// **主体族**——四值闭集。
///
/// `role` 已退出协议顶层，`kind` 是主体族的唯一承载点。
/// 因此映射里 `NodeRole::User` ↔ `PrincipalKind::Person`，`Assistant` ↔ `Agent`，
/// `Tool` ↔ `Tool`，`System` ↔ `System`；读侧一次性别名靠这套映射把旧消息里的 role 补进 kind。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PrincipalKind {
    /// 人类主体（本机用户、将来接入的多用户）——今天的 `role = user` 归这一族
    Person,
    /// 智能体一族（本机主智能体、子智能体、对等体、角色行 worker/planner/verifier …）
    Agent,
    /// 工具一族——工具的**响应**节点归属它自己（不是调用它的 agent）
    Tool,
    /// 系统一族（compaction / heartbeat / scheduler 等无 agent 参与的自发事件）
    System,
}

impl PrincipalKind {
    /// 状态词——**与 `serde` 的序列化名逐字一致**（判据在 [`super::chat_node::NodeStatus::as_str`] 同款）。
    pub fn as_str(&self) -> &'static str {
        match self {
            PrincipalKind::Person => "person",
            PrincipalKind::Agent => "agent",
            PrincipalKind::Tool => "tool",
            PrincipalKind::System => "system",
        }
    }

    /// 是否智能体一族——kind 层的族判据，生产面今天没有调用点（基线在案）。
    ///
    /// 从结构体字段**直接读**，不从地址反推：协议携带 `Principal` 结构体；只有字符串
    /// 可读的入口（如授权表）才按地址的归属段解析。
    pub fn is_agent(&self) -> bool {
        matches!(self, PrincipalKind::Agent)
    }
}

/// 会话协议携带的**主体**。
///
/// 三个字段都是**协议字段**（进 wire）：`kind` 是族、`principal_adr` 是完整可路由地址、
/// `title` 是显示名。序列化形态：
/// ```json
/// "principal": { "kind": "tool", "principal_adr": crate::vap_addr!("vdfs/write"), "title": "VDFS 写文件" }
/// ```
/// `title` 缺省不出现（`skip_serializing_if = "Option::is_none"`）；`kind` 与
/// `principal_adr` 都在编译期保证有值（地址是非空 `String`，`kind` 是枚举）。
///
/// 反序列化只接受上述对象形态，不接受裸字符串，也不读取 `id` 等旧字段。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Principal {
    /// 一族（Person / Agent / Tool / System），编译期闭集。
    pub kind: PrincipalKind,
    /// 完整可路由主体地址——本结构体唯一的主键。
    pub principal_adr: String,
    /// 显示名（渲染层用；与 kind 无关，工具与角色常带，用户与主智能体常不带）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl Principal {
    pub fn new(kind: PrincipalKind, principal_adr: impl Into<String>) -> Self {
        Principal {
            kind,
            principal_adr: principal_adr.into(),
            title: None,
        }
    }

    /// 从**当前完整 VAP 主体地址**构造；非法地址直接失败。
    ///
    /// 只用于地址已由可信生产方保证的内部点。外部声明应使用 [`Self::try_from_adr`]
    /// 并显式拒绝非法值。
    // panic-allow crates/symbio-platform/src/kernel/chat/principal.rs::from_adr: 仅供可信生产方传常量或已校验地址；非法地址是编程错误，fail-fast 比静默降级安全
    pub fn from_adr(principal_adr: impl AsRef<str>) -> Self {
        Self::try_from_adr(principal_adr.as_ref())
            .unwrap_or_else(|| panic!("非法主体地址：{}", principal_adr.as_ref()))
    }

    /// 从**当前完整 VAP 主体地址**推断族属。
    ///
    /// 不裁剪或补全方案前缀、不把相对地址补成 VAP、不识别 `kind:name` 或裸名字。
    /// 地址缺少方案前缀、归属段或名字段时返回 `None`；未登记的归属段按 Agent 处理，
    /// 授权仍由精确地址判据 fail-closed。
    pub fn try_from_adr(principal_adr: impl AsRef<str>) -> Option<Self> {
        let principal_adr = principal_adr.as_ref();
        let rest = principal_adr.strip_prefix(VAP_SCHEME)?;
        let (ns, name) = rest.split_once('/')?;
        if ns.is_empty() || name.is_empty() {
            return None;
        }
        let kind = match ns {
            "person" => PrincipalKind::Person,
            "system" | "scheduler" => PrincipalKind::System,
            _ if TOOL_NAMESPACES.contains(&ns) || SYNTHETIC_TOOL_NAMESPACES.contains(&ns) => {
                PrincipalKind::Tool
            }
            _ => PrincipalKind::Agent,
        };
        Some(Principal::new(kind, principal_adr))
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// 由 **LLM 可见工具名**（wire 形态）构造工具一族的主体。
    ///
    /// 工具的结果节点归**工具自己**（`Tool` 族「工具的响应节点
    /// 归属它自己，不是调用它的 agent」）。地址仍按 `<namespace>/<name>` 规范合成：
    /// - 已带 `/` 段的限定名（`local/todo_write`、`mcp/github/create_issue`）原样；
    /// - MCP 双下划线拼接名（`mcp__server__tool`）⇒ `mcp/server/tool`；
    /// - 首段是归属插件（vdfs / web / local / agent）⇒ `ns/其余`
    ///   （`vdfs_write` → `vdfs/write`，与 `crate::sdk::authz` 登记的主体行逐一对齐）；
    /// - 其余只名工具 ⇒ `legacy/<name>`——地址是合成的，族不变。
    pub fn tool_principal(name: &str) -> Principal {
        let name = name.trim();
        if name.is_empty() {
            return Principal::new(PrincipalKind::Tool, format!("{VAP_SCHEME}legacy/unknown"));
        }
        let principal_adr = if name.contains('/') {
            name.to_string()
        } else if let Some(rest) = name.strip_prefix("mcp__") {
            format!("mcp/{}", rest.replace("__", "/"))
        } else if let Some((head, rest)) = name.split_once('_') {
            // 归属命名空间是**部署事实**（各插件 `PLUGIN.yml` 的 `tool_namespace:`，
            // 见 `TOOL_NAMESPACES`）：加一个带工具的插件 = 在自己目录里写一行，
            // 这里的匹配分支不动。`agent` 不在登记表里——它不是插件，是委派工具名的
            // 合成前缀，与 `mcp` / `legacy` 同属拼接规则的产物。
            if !rest.is_empty() && (TOOL_NAMESPACES.contains(&head) || head == "agent") {
                format!("{head}/{rest}")
            } else {
                format!("legacy/{name}")
            }
        } else {
            format!("legacy/{name}")
        };
        Principal::new(PrincipalKind::Tool, format!("{VAP_SCHEME}{principal_adr}"))
    }
}

#[cfg(test)]
#[path = "principal.test.rs"]
mod tests;
