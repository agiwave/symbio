//! 会话作用域：**地址即身份**（`AGENT_KEY`）。
//!
//! 这里只回答一件事——「这一轮跑在哪个会话地址上，那个地址下有哪些可寻址面」。
//! 值类型 [`AgentHome`] 收三格：地址 + 会话数据视图 + 工作区视图。地址是跨插件
//! 唯一的身份表达，视图是该地址上的相对根；插件因此不必取「id」「目录」
//! 「provider」，也不会各自拼物理路径。
//!
//! ## 为什么住 core
//!
//! 写侧是注入通道（宿主装配 / 开轮），读侧是**一堆互不相认的宿主工具**
//! （`web` 的出站工具、`vdfs` 的路径工具）。插件之间互相不可见
//! （判据 `plugin-entry-audit` E-009），所以「作用域长什么样」必须作为共享设施
//! 住 core，与能力收集期错误通道（`capability::error`）同一条归属规则。
//!
//! ## 这里**不**管什么
//!
//! 没有任何 Agent 权限声明（`permissions` glob / 域名白名单）在这一层：声明是
//! Agent 目录 owner 的产物，而那个 owner 已退场，声明面随之没有执行方。`id` 与
//! 物理目录根同样不在这里——要身份读地址，要数据读视图。

use crate::kernel::keys::SymbioKey;
use std::sync::Arc;

// ═══════════════════════════════════════════════════════════════════════════
// 会话作用域：地址即身份（AGENT_KEY）
// ═══════════════════════════════════════════════════════════════════════════

/// 会话作用域的上下文值：**VAP 地址** + 该地址下的两个存储视图。
///
/// 「哪个会话」「它的数据在哪」「工作区在哪」描述的是同一件事：这个会话在地址
/// 空间里的位置。本类型把它们收成一份——地址是身份，视图是它在该地址上的可寻址
/// 面，于是插件不必再分别取「id」「目录」「provider」，也不会各自拼物理路径。
///
/// - [`Self::addr`] 是**对外身份**，形如 `<scheme>://<会话插件段>/<名>`；别的插件
///   拿它寻址，不需要一个单独的「目录」或「provider」键，也不需要解析它里面的段。
/// - [`Self::store`] 是该地址树的根视图（实现 `Plugin`，答 vdfs 动作）；没有会话
///   目录时为空：作用域不存在是正常降级，不是故障。
/// - [`Self::work_store`] 是 `work/` 段的工作区视图，相对根是 workdir 本身——读方
///   因此不必知道段名。
#[derive(Clone)]
pub struct AgentHome {
    addr: String,
    store: Option<Arc<dyn crate::kernel::plugin::Plugin>>,
    work: Option<Arc<dyn crate::kernel::plugin::Plugin>>,
}

impl AgentHome {
    pub fn new(
        addr: impl Into<String>,
        store: Option<Arc<dyn crate::kernel::plugin::Plugin>>,
    ) -> Self {
        Self {
            addr: addr.into(),
            store,
            work: None,
        }
    }

    /// 带工作区视图的构造：`store` 是智能体地址树（含 `work/` 段），`work` 是工作区
    /// 自己的相对根（地址相对 workdir，消费方不必自己拼段名）。
    pub fn with_work(
        addr: impl Into<String>,
        store: Option<Arc<dyn crate::kernel::plugin::Plugin>>,
        work: Option<Arc<dyn crate::kernel::plugin::Plugin>>,
    ) -> Self {
        Self {
            addr: addr.into(),
            store,
            work,
        }
    }

    /// 会话的 VAP 地址（`<scheme>://agent/<id>`）——跨插件可见的唯一身份。
    pub fn addr(&self) -> &str {
        &self.addr
    }

    /// 该地址下的存储视图（会话数据根）；无会话目录时为 `None`（作用域不存在）。
    pub fn store(&self) -> Option<Arc<dyn crate::kernel::plugin::Plugin>> {
        self.store.clone()
    }

    /// 工作区视图（相对根 = workdir）；没选工作区时为 `None`。
    ///
    /// 它与 [`Self::store`] 是同一智能体地址树上的两个根，但地址都按**各自的相对根**
    /// 给——读工作区的插件不必知道 `work/` 这一段叫什么。
    pub fn work_store(&self) -> Option<Arc<dyn crate::kernel::plugin::Plugin>> {
        self.work.clone()
    }
}

/// 智能体地址里工作区的段名：`<scheme>://agent/<id>/work/**` 解析到工作区根。
///
/// 工作区不再是独立的上下文键——它就是智能体地址下的这一段。读者（memory /
/// setting / tool）拼相对地址时只认这一个常量，不各自写 `"work"`。
pub const AGENT_WORK_SEGMENT: &str = "work";

/// 会话作用域 Key —— **键与值同住**（值是 [`AgentHome`]，本域类型）。
///
/// 进程内专用：值里带存储视图（trait object），没有进程外形态。线上表达（URI）
/// 由 [`AgentHome::addr`] 给出，跨进程链路由 route 的地址参数承载。
pub struct AgentKeyKey;
impl SymbioKey for AgentKeyKey {
    type Value = AgentHome;
    const WIRE: bool = false;
    fn name(&self) -> &'static str {
        "agent_key"
    }
    fn parse(&self, _s: &str) -> Option<Self::Value> {
        None
    }
    fn format(&self, v: &Self::Value) -> String {
        v.addr().to_string()
    }
}
pub const AGENT_KEY: AgentKeyKey = AgentKeyKey;

/// 线上字段名：客户端在请求 `metadata` 里用它声明「这次请求属于哪个会话」——
/// 值是**完整地址**（`<方案>://agent/<名>`）。
///
/// 这是**信封字段**，不是插件的会话身份——插件一律读 [`AGENT_KEY`]。外部协议保留
/// 它，因为客户端只可能报一个地址，报不了「地址 + 视图」。
pub const AGENT_URI_FIELD: &str = "agent_uri";

/// 智能体**地址**的上下文键：值与线上字段同名同形（`<方案>://agent/<名>`）。
///
/// 存在理由是入站展开这一段（宿主把 `metadata.agent_uri` 装进 ctx 再展开成会话
/// 作用域）。**插件不读它**：门面不转出类型，插件只认 [`AGENT_KEY`] /
/// `AGENT_PRINCIPAL` 里的地址。
pub struct AgentUriKey;
impl SymbioKey for AgentUriKey {
    type Value = String;

    fn name(&self) -> &'static str {
        AGENT_URI_FIELD
    }

    fn parse(&self, s: &str) -> Option<Self::Value> {
        Some(s.to_string())
    }

    fn format(&self, v: &Self::Value) -> String {
        v.clone()
    }
}
/// 智能体地址键的唯一实例。
pub const AGENT_URI: AgentUriKey = AgentUriKey;

/// 读会话作用域（无会话 ⇒ `None`）。
pub fn agent_home_of(ctx: &dyn crate::kernel::plugin::PluginInvokeRequest) -> Option<AgentHome> {
    use crate::kernel::plugin::PluginInvokeRequestExt;
    ctx.get(AGENT_KEY)
}
