//! 跨智能体的工具授权清单（审批卡第三档「永久放行」的存储形状）。
//!
//! ## 为什么是「工具 → 风险上限」而不是布尔白名单
//!
//! 同一个工具的风险随参数变化（`shell` 是唯一已知例子）：「上次批的是 `git status`」
//! 不能被读成「以后 `rm -rf` 也免问」。上限因此记的是**这一档及以下都不再问**，
//! 高于上限时仍走智能体阈值与审批。
//!
//! ## 为什么住能力域
//!
//! 它的键是能力名、值的能力风险档，读侧是审批闸门（`sdk/collectors`）与授权
//! 级联的记录方（`crates/symbio-providers/src/orchestrator`）——两处隔着插件墙，只有平台共同可见。

use super::CapabilityRiskLevel;
use crate::kernel::plugin::PluginInvokeRequest;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const APPROVAL_GRANT: &str = "approval_grant";

/// 工具授权清单：能力名 → 允许的最高风险档。
///
/// ## 读侧容错是**逐条**的，不是整份
///
/// 手写 `PLUGIN.yml` 里的一个笔误（未知档位 / 空工具名）只丢掉那一行；整份配置
/// 照常加载。整份失败会让一次笔误重置用户的所有智能体配置（`build` 的回退是
/// `AgentConfig::default()`），代价与「那一行授权没生效」不成比例。
///
/// 丢掉的永远是**授权**方向：认不出的值不猜成某一档，因此不可能因为写错一个词
/// 就静默打开某个工具。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApprovalGrants(BTreeMap<String, CapabilityRiskLevel>);

impl ApprovalGrants {
    /// 从 JSON 文本解析（`ctx[APPROVAL_GRANTS]` 的线格式）。
    ///
    /// 非对象 / 非法 JSON ⇒ 空清单（fail-closed：没有授权就没有免问）。
    pub fn parse(json: &str) -> Self {
        serde_json::from_str(json).unwrap_or_default()
    }

    /// 某个能力名当前允许的最高风险档；不在清单里 ⇒ `None`。
    pub fn ceiling(&self, tool: &str) -> Option<CapabilityRiskLevel> {
        self.0.get(tool).copied()
    }

    /// 把某个工具的上限**抬**到 `level`（只抬不降），返回生效后的上限。
    ///
    /// 只抬不降与「本智能体放行」同纪律：一次批准不该顺手收紧已有的授权
    /// （撤销走配置文档本身 决策 5）。
    pub fn raise(
        &mut self,
        tool: impl Into<String>,
        level: CapabilityRiskLevel,
    ) -> CapabilityRiskLevel {
        let entry = self.0.entry(tool.into()).or_insert(level);
        if *entry < level {
            *entry = level;
        }
        *entry
    }

    pub fn revoke(&mut self, tool: &str) -> bool {
        self.0.remove(tool).is_some()
    }

    pub fn capped_at(self, ceiling: CapabilityRiskLevel) -> Self {
        Self(
            self.0
                .into_iter()
                .map(|(tool, level)| (tool, level.min(ceiling)))
                .collect(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn from_wire(raw: BTreeMap<String, Value>) -> Self {
        Self(
            raw.into_iter()
                .filter_map(|(tool, value)| {
                    let tool = tool.trim();
                    if tool.is_empty() {
                        return None;
                    }
                    let level = value.as_str().and_then(CapabilityRiskLevel::parse)?;
                    Some((tool.to_string(), level))
                })
                .collect(),
        )
    }
}

impl Serialize for ApprovalGrants {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // 线上就是一张普通映射：配置文档（手工可编辑）与 ctx 键共用同一个形状。
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ApprovalGrants {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // `null` 与缺席同解（表单可能交回空槽位）。
        let raw = Option::<BTreeMap<String, Value>>::deserialize(deserializer)?;
        Ok(raw.map(Self::from_wire).unwrap_or_default())
    }
}

/// 当前沙箱档案地址的稳定 revision；无关档案变化不使旧绑定失效。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyBinding {
    sandbox_adr: String,
    revision: u64,
}

impl PolicyBinding {
    pub fn new(sandbox_adr: impl Into<String>, revision: u64) -> Self {
        Self {
            sandbox_adr: sandbox_adr.into(),
            revision,
        }
    }

    pub fn sandbox_adr(&self) -> &str {
        &self.sandbox_adr
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
}

/// 宿主为一次已批准调用签发的短期一次性凭据。
#[derive(Debug, Clone)]
pub struct ApprovalGrant {
    inner: Arc<GrantInner>,
}

#[derive(Debug)]
struct GrantInner {
    call_id: String,
    tool: String,
    args: Value,
    principal: Option<String>,
    policy_binding: Option<PolicyBinding>,
    expires_at: SystemTime,
    consumed: AtomicBool,
}

impl ApprovalGrant {
    pub fn issue(
        call_id: impl Into<String>,
        tool: impl Into<String>,
        args: &Value,
        principal: Option<String>,
        policy_binding: Option<PolicyBinding>,
        ttl: Duration,
    ) -> Self {
        let mut bound_args = args.clone();
        if let Some(object) = bound_args.as_object_mut() {
            object.remove("approved");
        }
        Self {
            inner: Arc::new(GrantInner {
                call_id: call_id.into(),
                tool: tool.into(),
                args: bound_args,
                principal,
                policy_binding,
                expires_at: SystemTime::now() + ttl,
                consumed: AtomicBool::new(false),
            }),
        }
    }

    pub fn attach(&self, ctx: &Arc<dyn PluginInvokeRequest>) {
        ctx.set_raw(APPROVAL_GRANT, Arc::new(self.clone()));
    }

    pub fn take(
        ctx: &dyn PluginInvokeRequest,
        call_id: &str,
        tool: &str,
        args: &Value,
        principal: Option<&str>,
        policy_binding: Option<&PolicyBinding>,
    ) -> bool {
        let Some(grant) = ctx
            .get_raw(APPROVAL_GRANT)
            .and_then(|raw| raw.downcast::<ApprovalGrant>().ok())
        else {
            return false;
        };
        let mut bound_args = args.clone();
        if let Some(object) = bound_args.as_object_mut() {
            object.remove("approved");
        }
        let valid = grant.inner.call_id == call_id
            && grant.inner.tool == tool
            && grant.inner.args == bound_args
            && grant.inner.principal.as_deref() == principal
            && grant.inner.policy_binding.as_ref() == policy_binding
            && SystemTime::now() <= grant.inner.expires_at;
        valid
            && grant
                .inner
                .consumed
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }
}

#[cfg(test)]
#[path = "grants.test.rs"]
mod tests;
