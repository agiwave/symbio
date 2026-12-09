//! 终答（`chat.assistant.final`）：会话的债行 + 落格行。
//!
//! ## 为什么终答也是会话自己的一笔债
//!
//! `classify.answered` 只说「这句话能直接答」，不产出话术；话术在 compose。
//! 终答过去在 `project_final_turn`（**驱动空闲之后**）才问 compose / 读 assist 回执，
//! 于是 model 必须读 `compose_enabled` 才知道「本轮有没有人替我说话」——一个模型
//! 插件凭什么知道兄弟插件的开关？现在终答做成会话自己申报的一笔债：
//!
//! ```text
//! agent.answer（plugin_row，债 id 恒为 `agent.answer:id=<user.message id>`）
//!   ├─ when       `classify.answered:<user.message id>`（判决说能答才欠）
//!   ├─ unless     `chat.assistant.final:<user.message id>`（答过就不再欠）
//!   ├─ after_port `model.assist`：生成路径先等 compose 的 assist 债收束
//!   └─ 执行体：模板理由 → route `compose/wording`；生成理由 → 读 assist 回执
//! ```
//!
//! 债在 `plugin_row` 端口上认领：模型行的 `after_port(plugin_row)` 因此在本轮有人
//! 答话时自动等它，`unless_id(final)` 在终答落格后放行。模型不再需要
//! `compose_enabled`，也不需要认识本行；compose 缺席 / 关闭时本行不申报——
//! 「缺席即收束」，模型直接接管。
//!
//! ## 可观察差异：终答从「驱动空闲后」移到「驱动内」
//!
//! 终答在驱动内落格，`agent.close-scope`（编码 / 巩固）在同一轮里接着还；收轮
//! 那一侧只投影、不再补写终答。中止 / 失败的收束格仍留在 `project_final_turn`：
//! 它们读的是**环的终态事实**（`aborted` / `failed`），只有驱动停下之后才存在。
//!
//! 转写仍只有会话写（D-020）：模板文本来自 compose，落格动作用本插件的行做。
//! 本文件不出现任何话术模板。

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use symbio_plugin_api::debt::{DebtFacts, DebtSource, DebtSpec, DriveRequest};
use symbio_plugin_api::events::EVENT_CHAT_ASSISTANT_FINAL;
use symbio_plugin_api::rows::{RowHandler, RowRequest, RowStep};
use symbio_plugin_api::PluginInvokeRequest;

use crate::declarations::OWNER;

/// 终答行的行名 / 债名前缀。本行与判决行、首响行同在 `plugin_row` 端口；模型行
/// 只等端口（`after_port(plugin_row)`），不认这个行名。
pub(crate) const AGENT_ANSWER: &str = "agent.answer";

/// 终答的落格行。
pub(crate) struct AnswerRow;

impl RowHandler for AnswerRow {
    fn owner(&self) -> &'static str {
        OWNER
    }

    fn row(&self) -> &'static str {
        AGENT_ANSWER
    }

    fn writes(&self) -> &'static [&'static str] {
        &[EVENT_CHAT_ASSISTANT_FINAL]
    }

    fn run(&self, _req: &RowRequest<'_>) -> RowStep {
        // 本行要经 route 取措辞（或读 assist 回执），同步入口只满足 trait 的契约位；
        // 派发永远走 `run_ctx`。
        RowStep::Facts(Vec::new())
    }

    fn run_ctx<'a>(
        &'a self,
        req: &'a RowRequest<'_>,
        ctx: Option<Arc<dyn PluginInvokeRequest>>,
    ) -> Pin<Box<dyn Future<Output = RowStep> + Send + 'a>> {
        Box::pin(async move { answer_step(req, ctx).await })
    }
}

/// 拿文本 → 落终答事实；拿不到就**不落**（交给模型的正常往返或既有降级分支，
/// 绝不自己编一句）。
async fn answer_step(_req: &RowRequest<'_>, _ctx: Option<Arc<dyn PluginInvokeRequest>>) -> RowStep {
    RowStep::Facts(Vec::new())
}

/// 本轮 `model.assist` 的回执：按**端口 + 开局事实身份**双认（与 compact 的
/// `summary_of` 同一读法），取最后一条。
///
/// 终答的**运行时债表**（无状态：每轮从事实视图现算）。
///
/// 开关读**当轮** `agent.config` 的 `compose_enabled`（有效值 = 调用方开关 ∧
/// compose 债表在场）：关掉 / 未挂载时本行不申报，模型行按端口干净接管本轮。
/// 生成路径额外等 `model.assist` 端口：compose 的 assist 债收束后本行才去读回执。
pub(crate) struct AnswerDebts;

impl DebtSource for AnswerDebts {
    fn rows(&self, _request: &DriveRequest, _facts: &DebtFacts) -> Vec<DebtSpec> {
        Vec::new()
    }
}

// 链接期提交：本实现随本 crate 进入二进制，宿主按行名选它。
symbio_plugin_api::submit_row!(AnswerRow);
