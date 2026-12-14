//! 默认能力收集器 —— [`Registry`] 的内存实现
//!
//! 写入者是全体插件；它归 SDK 而非任何具体插件，也不属于服务实现层。

use super::approval::{GatedExecutor, RiskOf};
use crate::kernel::capability::{CapabilityFamily, CapabilityRow, Registry};
use crate::kernel::plugin::{PluginInvokeRequest, PluginInvokeRequestExt};
use crate::sdk::capability::port::PortExecutor;
use async_trait::async_trait;
use indexmap::IndexMap;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

/// 默认能力管理器：内存注册表实现，一次智能体请求一个实例
///
/// 全部注册通道共用**一张行表**（DE-025 §3）：
/// - `rows`：装全部族，按注册顺序保序。这条顺序就是送给模型的 `tools` 数组顺序：
///   注册序来自能力收集的广播序，写成哈希表时**每起一个进程重洗一次**，而工具面是
///   prompt 里最大的一段（实测 18KB 对正文 1.1KB），换序等于每轮把这段
///   前缀作废——这也是  一度记下「数组顺序每次不同」的根因。
/// - `families`：已登记族 → 首次声明的槽位策略。表按族名过滤（[`Registry::list`]），
///   槽位只用于「同名两套声明」的告警——族身份是名字，不是枚举值。
pub struct DefaultToolVisitor {
    rows: Arc<RwLock<IndexMap<String, Arc<CapabilityRow>>>>,
    families: Arc<RwLock<HashMap<CapabilityFamily, CapabilityFamily>>>,
}

impl DefaultToolVisitor {
    pub fn new() -> Self {
        Self {
            rows: Arc::new(RwLock::new(IndexMap::new())),
            families: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 登记族声明；同名但槽位策略不同是**登记冲突**，留一条告警再放行。
    async fn record_family(&self, family: CapabilityFamily) {
        let mut families = self.families.write().await;
        match families.get(&family) {
            Some(declared) if declared.is_single() != family.is_single() => {
                crate::sdk::plugin_warn!(
                    "core",
                    "能力族 `{}` 的槽位声明冲突：先登记为 {}，本次为 {}（族身份按名字，冲突以先登记为准）",
                    family.name(),
                    if declared.is_single() { "single" } else { "multi" },
                    if family.is_single() { "single" } else { "multi" }
                );
            }
            Some(_) => {}
            None => {
                families.insert(family, family);
            }
        }
    }
}

impl Default for DefaultToolVisitor {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Registry for DefaultToolVisitor {
    async fn put(&self, row: CapabilityRow) {
        // 表只认行（ ③）：行是纯数据，入表不裹闸、不派生——工具的
        // 注册收口是 [`register_tool`]（一次写两处：装配期容器的端口绑定 +
        // 纯数据的工具行），其余各族直接入表。
        self.record_family(row.family()).await;
        let name = row.name().to_string();
        let family = row.family();
        let mut rows = self.rows.write().await;
        // 跨族同名的覆盖是**记账错误**而不是正常覆盖（表键是全表唯一的名字空间，
        // 见 `Registry::put`）：后写者胜——但静默被顶掉的那一族不会以任何
        // 别的方式表现出来，所以这里留一条告警再覆盖。
        if let Some(old) = rows.get(&name) {
            if old.family() != family {
                crate::sdk::plugin_warn!(
                    "core",
                    "能力表键 `{name}` 跨族同名覆盖：`{}` 行被 `{}` 行顶掉（族不参与键，见 Registry::put）",
                    old.family().name(),
                    family.name()
                );
            }
        }
        // 单槽移交：带生效位的行入表时，同族旧生效行先降位（模型族的「唯一生效者」）。
        // 行是 `Arc`，降位是换一个副本入表（`demote`），不是就地改位——
        // 否则 `list` 与 `get` 的读者会读到「两个生效者」的中间态。
        if row.active() {
            let stale: Vec<(String, Arc<CapabilityRow>)> = rows
                .values()
                .filter(|r| r.family() == family && r.active())
                .map(|r| (r.name().to_string(), Arc::new(r.demote())))
                .collect();
            for (name, demoted) in stale {
                rows.insert(name, demoted);
            }
        }
        // 同名覆盖（保留先注册槽位，IndexMap 语义与机制化之前逐字一致）
        rows.insert(name, Arc::new(row));
    }

    async fn get(&self, name: &str) -> Option<Arc<CapabilityRow>> {
        let rows = self.rows.read().await;
        rows.get(name).cloned()
    }

    async fn list(&self, family: CapabilityFamily) -> Vec<Arc<CapabilityRow>> {
        let rows = self.rows.read().await;
        rows.values()
            .filter(|row| row.family() == family)
            .cloned()
            .collect()
    }
}

/// 工具注册的**唯一收口**（ ③ / ）：一次写两处——
///
/// 1. **端口绑定**：端口名 = `meta.name`（作用域里加前缀），执行体是裹了审批闸的
///    [`GatedExecutor`]（判定是执行的第一段）。派发侧按端口名从装配期容器
///    取到的就是它。
/// 2. **工具行**：纯数据（`CapabilityMeta` 快照），目录装配与读面从这里看工具。
///
/// `risk = None` ⇒ 用静态档（`meta.effective_risk()`）；**风险随参数变化**的工具
/// （shell）传入自己的回答闭包。
///
/// 写入口径只有这一处：`ctx` 上两个槽（`CAPABILITY_VISITOR` / `PORT_BINDINGS`）各自
/// 可以缺席（夹具 / 内部请求），缺席就只写另一半——不造第二份注册事实。
pub async fn register_tool(
    ctx: &Arc<dyn PluginInvokeRequest>,
    meta: crate::kernel::capability::CapabilityMeta,
    risk: Option<RiskOf>,
    executor: Arc<dyn PortExecutor>,
) {
    register_tool_with_facts(ctx, meta, risk, None, executor).await
}

/// 与 [`register_tool`] 同形，但多收一个**工具自声明的事实提取器**。
///
/// 事实提取器是工具侧知识（参数语义只有工具知道），注册收口点只是把它交给闸门；
/// 闸门拿它查沙箱时只认开放 kind 事实，不认识工具名。不声明的工具完全走原路径。
pub async fn register_tool_with_facts(
    ctx: &Arc<dyn PluginInvokeRequest>,
    meta: crate::kernel::capability::CapabilityMeta,
    risk: Option<RiskOf>,
    facts: Option<super::approval::FactsOf>,
    executor: Arc<dyn PortExecutor>,
) {
    register_tool_with_summary(ctx, meta, risk, facts, None, executor).await
}

/// 与 [`register_tool_with_facts`] 同形，但额外接收工具自声明的审批摘要。
pub async fn register_tool_with_summary(
    ctx: &Arc<dyn PluginInvokeRequest>,
    meta: crate::kernel::capability::CapabilityMeta,
    risk: Option<RiskOf>,
    facts: Option<super::approval::FactsOf>,
    approval: Option<super::approval::ApprovalSummary>,
    executor: Arc<dyn PortExecutor>,
) {
    let risk: RiskOf = {
        let m = meta.clone();
        risk.unwrap_or_else(|| Arc::new(move |_| m.effective_risk()))
    };
    register_gated(
        ctx,
        meta,
        risk,
        facts.map(super::approval::FactSource::Sync),
        approval,
        executor,
    )
    .await
}

pub async fn register_tool_with_async_facts(
    ctx: &Arc<dyn PluginInvokeRequest>,
    meta: crate::kernel::capability::CapabilityMeta,
    risk: Option<RiskOf>,
    facts: Option<super::approval::AsyncFactsOf>,
    executor: Arc<dyn PortExecutor>,
) {
    let risk: RiskOf = {
        let m = meta.clone();
        risk.unwrap_or_else(|| Arc::new(move |_| m.effective_risk()))
    };
    register_gated(
        ctx,
        meta,
        risk,
        facts.map(super::approval::FactSource::Async),
        None,
        executor,
    )
    .await
}

async fn register_gated(
    ctx: &Arc<dyn PluginInvokeRequest>,
    meta: crate::kernel::capability::CapabilityMeta,
    risk: RiskOf,
    facts: Option<super::approval::FactSource>,
    approval: Option<super::approval::ApprovalSummary>,
    executor: Arc<dyn PortExecutor>,
) {
    let gated = match facts {
        Some(super::approval::FactSource::Sync(f)) => {
            GatedExecutor::new_with_facts(meta.clone(), risk, f, executor)
        }
        Some(super::approval::FactSource::Async(f)) => {
            GatedExecutor::new_with_async_facts(meta.clone(), risk, f, executor)
        }
        None => GatedExecutor::new(meta.clone(), risk, executor),
    };
    let gated: Arc<dyn PortExecutor> = Arc::new(match approval {
        Some(approval) => gated.with_approval(approval),
        None => gated,
    });
    if let Some(bindings) = ctx.get(crate::sdk::capability::port::PORT_BINDINGS) {
        let port = crate::sdk::capability::port::scoped_port_name(ctx, &meta.name);
        crate::sdk::capability::port::check_port_name(&port);
        let errors = bindings.bind(&[port], "tool", Some(gated));
        for error in errors {
            crate::sdk::capability::capability_report_error(ctx, "tool", error).await;
        }
    }
    if let Some(visitor) = ctx.get(crate::sdk::capability::CAPABILITY_VISITOR) {
        visitor
            .put(crate::kernel::capability::CapabilityRow::tool(meta))
            .await;
    }
}

#[cfg(test)]
#[path = "tool_visitor.test.rs"]
mod tests;
