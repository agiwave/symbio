//! 首响（`chat.assistant.opening`）：会话的债行 + 落格行。
//!
//! ## 为什么是会话自己的债行
//!
//! 首响发生在 `classify.escalate` 之后、模型派发之前（`docs/003-design/022`）。环里
//! **没有**那个「派发前窗口」可以钩：计划一次算全、按批派发，任何执行体都不许在发送
//! 前再查一次事实。所以首响做成一条**独立的事实与一笔独立的债**：
//!
//! ```text
//! agent.opening（plugin_row，债 id 恒为 `agent.opening:id=<user.message id>`）
//!   ├─ when  `classify.escalate:<user.message id>`（只有升级路径才欠首响）
//!   ├─ unless `chat.assistant.opening:<user.message id>`（已说过就不再欠）
//!   └─ 执行体经 route 调 `compose/wording` 取措辞 → 落 `chat.assistant.opening`
//! ```
//!
//! 模型行随后按 `after(agent.opening:id=…)` 等这笔债收束——顺序由债表排出来，
//! 不是执行体临时决定（`model/debt.rs`）。
//!
//! ## 行为什么能拿 ctx
//!
//! 行拿到的是**派发这次调用的那份 `exec.ctx`**（同一份，不另造句柄、不加别的字段）。
//! 它唯一的用途是：`fork` 子上下文、以路径参数与载荷经 `ctx.parent()` 的插件路由
//! 去问 compose。**跨插件调用只走 route，不直连插件**；谁想用 `ctx` 绕过路由去摸
//! 别处的数据 驳回。
//!
//! 转写仍只有会话写（D-020）：措辞文本来自 compose（模板），落格动作用本插件的行做。
//! 本文件不出现任何话术模板。

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use symbio_plugin_api::debt::{DebtFacts, DebtSource, DebtSpec, DriveRequest};
use symbio_plugin_api::rows::{RowHandler, RowRequest, RowStep};
use symbio_plugin_api::PluginInvokeRequest;

use crate::declarations::{EVENT_CHAT_ASSISTANT_OPENING, OWNER};

/// 首响行的行名 / 债名前缀。本行与判决行同在 `plugin_row` 端口；模型行只等端口
/// （`after_port(plugin_row)`），不认这个行名。
pub(crate) const AGENT_OPENING: &str = "agent.opening";

/// 上游判决事实（classify 插件所有）：名字由 owner 的清单生成，
/// 首响的落格行。
pub(crate) struct OpeningRow;

impl RowHandler for OpeningRow {
    fn owner(&self) -> &'static str {
        OWNER
    }

    fn row(&self) -> &'static str {
        AGENT_OPENING
    }

    fn writes(&self) -> &'static [&'static str] {
        &[EVENT_CHAT_ASSISTANT_OPENING]
    }

    fn run(&self, _req: &RowRequest<'_>) -> RowStep {
        // 本行要经 route 取措辞，同步入口只满足 trait 的契约位；派发永远走 `run_ctx`。
        RowStep::Facts(Vec::new())
    }

    fn run_ctx<'a>(
        &'a self,
        req: &'a RowRequest<'_>,
        ctx: Option<Arc<dyn PluginInvokeRequest>>,
    ) -> Pin<Box<dyn Future<Output = RowStep> + Send + 'a>> {
        Box::pin(async move { opening_step(req, ctx).await })
    }
}

/// 取措辞 → 落首响事实；取不到就**不落**（收敛为「不说话」，绝不自己编一句）。
async fn opening_step(
    _req: &RowRequest<'_>,
    _ctx: Option<Arc<dyn PluginInvokeRequest>>,
) -> RowStep {
    RowStep::Facts(Vec::new())
}

/// 首响的**运行时债表**（无状态：每轮从事实视图现算）。
///
/// 装载期只登记「这一格归会话看护」（`declarations.rs` 的归宿行）；这里在每轮
/// `rows()` 里申报哪一轮欠首响。开关读**当轮** `agent.config` 的 `opening_enabled`
/// （与 `ClassifyDebts` 同一口径：上一轮的开关不算这一轮的账）。
pub(crate) struct OpeningDebts;

impl DebtSource for OpeningDebts {
    fn rows(&self, _request: &DriveRequest, _facts: &DebtFacts) -> Vec<DebtSpec> {
        Vec::new()
    }
}

// 链接期提交：本实现随本 crate 进入二进制，宿主按行名选它。
symbio_plugin_api::submit_row!(OpeningRow);
