//! 会话协议里的**主体地址**。
//!
//! 三个字段各司其职、互相**正交**：
//! - `kind`：**一族**（Person / Agent / Tool / System），编译期闭集，运行期判据读它
//! - `id`：可路由地址 `<namespace>/<name>`——找到主体、调用它、查看它的信息都靠这个地址；
//!   第一段是归属（哪个插件或概念），后续段是归属内的名字
//! - `title`：**显示名**，渲染层用（工具响应节点常带、系统主体常不带）
//!
//! kind 与 id 分家是这条类型的**核心纪律**——过去把 kind 编进 id（`agent:main`）
//! 意味着 id 不再可路由（"谁的 main"没人说得出），加一族就要动判据；kind 独立之后
//! 族判据只读结构体字段（[`PrincipalKind::is_agent`]），字符串可读入口改走
//! `principal_namespace` 的归属段解析，加一族不动判据。

// arch-shape-allow CS-004 tool ×2: 用途=wire 词汇（PrincipalKind::Tool 的序列化词与 legacy 前缀 "tool"）；不是插件引用=这是主体地址协议的既有词汇，与插件目录名无关，内核不因此认识任何插件实现；依据=主体地址协议的 legacy tool 前缀仍在历史事实中出现，删除会让旧日志不可读；登记=2026-11-03
// arch-shape-allow CS-004 agent ×2: 用途=wire 词汇（PrincipalKind::Agent 序列化词、agent 命名空间与 legacy 主体族）；不是插件引用=这些都是主体地址协议词汇，不引用智能体插件实现；依据=历史消息与委派工具名仍需读侧兼容，删除会改变既有主体身份；登记=2026-12-02
// arch-shape-allow CS-004 mcp ×2: 用途=wire 词汇（工具地址的 mcp 命名空间与合成前缀）；不是插件引用=这是工具地址协议段，不调用 MCP 插件实现；依据=既有工具主体地址以 mcp 命名空间路由，读侧必须保持稳定；登记=2026-11-30

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::TOOL_NAMESPACES;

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
    /// 从结构体字段**直接读**，不从 id 反推：协议携带 `Principal` 结构体；只有字符串
    /// 可读的入口（如授权表）改走 `crates/symbio-platform/src/sdk/authz/mod.rs::principal_namespace`
    /// 的归属段解析。
    pub fn is_agent(&self) -> bool {
        matches!(self, PrincipalKind::Agent)
    }
}

/// 会话协议携带的**主体**。
///
/// 三个字段都是**协议字段**（进 wire）：`kind` 是族、`id` 是可路由地址、`title` 是显示名。
/// 序列化形态：
/// ```json
/// "principal": { "kind": "tool", "id": "vdfs/write", "title": "VDFS 写文件" }
/// ```
/// `title` 缺省不出现（`skip_serializing_if = "Option::is_none"`）；`kind` 与 `id` 都在
/// 编译期保证有值（`id` 是非空 `String`，`kind` 是枚举）。
///
/// **读侧兼容**：wire 上 `principal` 值既接受本结构体对象形态，也接受**裸字符串**
/// （历史 `messages.json` 里的 `"agent:main"` / `"user"`，以及未升级的调用方）。
/// 字符串走 [`Principal::from_legacy`]—— 的一次性读侧别名。
/// 序列化始终出对象形态；写侧构造 `Principal` 后不再有第二份表达。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Principal {
    /// 一族（Person / Agent / Tool / System），编译期闭集。
    pub kind: PrincipalKind,
    /// 可路由地址 `<namespace>/<name>`——本结构体唯一的主键。
    pub id: String,
    /// 显示名（渲染层用；与 kind 无关，工具与角色常带，用户与主智能体常不带）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl<'de> Deserialize<'de> for Principal {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        use serde::de::Error;
        let value = Value::deserialize(deserializer)?;
        if let Some(s) = value.as_str() {
            return Ok(Principal::from_legacy(s));
        }
        serde_json::from_value::<PrincipalRep>(value)
            .map(Principal::from)
            .map_err(D::Error::custom)
    }
}

/// Deserialize 内部用的**结构体形态**中转（避免自递归）。
#[derive(Deserialize)]
struct PrincipalRep {
    kind: PrincipalKind,
    id: String,
    #[serde(default)]
    title: Option<String>,
}

impl From<PrincipalRep> for Principal {
    fn from(r: PrincipalRep) -> Self {
        Principal {
            kind: r.kind,
            id: r.id,
            title: r.title,
        }
    }
}

impl Principal {
    pub fn new(kind: PrincipalKind, id: impl Into<String>) -> Self {
        Principal {
            kind,
            id: id.into(),
            title: None,
        }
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
    ///
    /// 产出对 [`Principal::from_legacy`] **幂等**（这些 namespace 都读回 Tool 族）。
    pub fn tool_principal(name: &str) -> Principal {
        let name = name.trim();
        if name.is_empty() {
            return Principal::new(
                PrincipalKind::Tool,
                format!("{}legacy/unknown", crate::kernel::vdfs::VAP_SCHEME),
            );
        }
        let id = if name.contains('/') {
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
        Principal::new(
            PrincipalKind::Tool,
            format!("{}{id}", crate::kernel::vdfs::VAP_SCHEME),
        )
    }

    /// 从历史 `principal: String` 一次性映射—— 读侧别名的实现点。
    ///
    /// 旧形态（`agent:xxx` / `user` 裸字面量）与新形态（`<ns>/<name>`）都吃得下：
    /// - 新形态：第一段是 namespace，`agent/*` ⇒ Agent，`person/*` ⇒ Person，
    ///   `vdfs/*` / `web/*` / `local/*` / `mcp/*` / `legacy/*` ⇒ Tool，
    ///   `system/*` ⇒ System；
    ///   未识别 namespace 一律按 Agent 处理（授权表 fail-closed 不因此放松）。
    /// - 旧形态（`kind:name`）：冒号前的 kind 决定族，冒号后的 name 挂到 `agent/` 下
    ///   （`agent:main` ⇒ `{Agent, agent/main}`）。
    /// - 裸 `user` ⇒ `{Person, person/local}`（今天的会话属主）。
    ///
    /// 只在一次性读侧别名里用；新写入点直接构造 `Principal` 结构体，
    /// 不走这条映射（构造即定型）。
    pub fn from_legacy(raw: impl AsRef<str>) -> Principal {
        use crate::kernel::vdfs::{vdfs_strip_vap_scheme, VAP_SCHEME};
        // 地址只有一种形态：进来先剥方案前缀，判族按相对地址的第一段，出场补回前缀。
        let s = vdfs_strip_vap_scheme(raw.as_ref());
        // 新形态：`<ns>/<name>` 已带 namespace。
        if let Some((ns, _)) = s.split_once('/') {
            let kind = match ns {
                "person" => PrincipalKind::Person,
                "system" => PrincipalKind::System,
                // 工具命名空间：vdfs / web / local 是插件归属，mcp / agent 是
                // [`Principal::tool_principal`] 合成的地址形态，legacy 是旧 `tool:x`
                // 的兜底段——都读回 Tool 族，保证构造⇄字符串往返幂等。
                _ if TOOL_NAMESPACES.contains(&ns) => PrincipalKind::Tool,
                "mcp" | "legacy" => PrincipalKind::Tool,
                // agent 与未识别 namespace 都按 Agent——授权表按 id 精确判，
                // 未登记 ⇒ fail-closed，kind 猜宽不放大权限面。
                _ => PrincipalKind::Agent,
            };
            return Principal::new(kind, format!("{VAP_SCHEME}{s}"));
        }
        // 旧形态：`agent:xxx` / `person:xxx` / `tool:xxx` / `system:xxx`（ v1）。
        if let Some((kind_word, name)) = s.split_once(':') {
            let (kind, id) = match kind_word {
                "person" => (PrincipalKind::Person, format!("{VAP_SCHEME}person/{name}")),
                "tool" => (PrincipalKind::Tool, format!("{VAP_SCHEME}legacy/{name}")),
                "system" => (PrincipalKind::System, format!("{VAP_SCHEME}system/{name}")),
                // agent:xxx → agent/xxx（本机部署的 agent 都住在 agent 命名空间）
                _ => (PrincipalKind::Agent, format!("{VAP_SCHEME}agent/{name}")),
            };
            return Principal::new(kind, id);
        }
        // 裸字面量 `user` / 其他未标身份的历史主体地址 → Person。
        if s == "user" {
            // 人的主体地址（`person/local`）：本函数是读侧别名，只做族与形态归一，
            // 不引 sdk 的主体常量（kernel 不得依赖 sdk 模块，V-003）。
            return Principal::new(PrincipalKind::Person, format!("{VAP_SCHEME}person/local"));
        }
        // 兜底：当作 agent 一族挂在 agent 下，判据仍可路由（不静默丢）。
        Principal::new(PrincipalKind::Agent, format!("{VAP_SCHEME}agent/{s}"))
    }
}

// **读侧兼容反序列化**：`Option<Principal>` 字段上的
// 显式标记，语义已由 [`Principal::deserialize`] 的实现给出——`null` / 缺席 ⇒ `None`，
// 字符串 ⇒ `Principal::from_legacy`，对象 ⇒ 正常解构。字段用 `#[serde(default)]` 即可。
//
// 序列化只出对象形态（`skip_serializing_if = "Option::is_none"` 由字段自己带）。
// 本段是**用法规约**（没有对应的本地条目可挂），故用普通注释而非文档注释。

#[cfg(test)]
#[path = "principal.test.rs"]
mod tests;
