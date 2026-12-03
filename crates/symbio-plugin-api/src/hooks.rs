use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::routes::ROUTE_HOOK_FIRE;
pub use symbio_platform::contract::hook::HookEvent;
use symbio_platform::contract::hook::HookFireRequest;
use symbio_platform::kernel::plugin::{Plugin, PluginInvokeRequest, PluginInvokeRequestExt};
use symbio_platform::sdk::keys::AGENT_ID;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookOutput {
    pub should_proceed: bool,
    pub context: Option<String>,
    pub block_reason: Option<String>,
}

impl Default for HookOutput {
    fn default() -> Self {
        Self {
            should_proceed: true,
            context: None,
            block_reason: None,
        }
    }
}

/// 钩子**没跑起来**时注入 `context` 的固定标记。
///
/// 钩子是旁路观察者，失败必须留在执行路径上（`should_proceed` 不变、调用点不中断），
/// 但「钩子跑了」与「钩子没跑」不能同形：装配错了挂钩插件的会话，此前看到的是
/// 一切正常——前置拦截静默失效。标记让这件事在返回值、日志与断言里都有名字。
pub const HOOK_UNAVAILABLE_MARKER: &str = "[hook-unavailable]";

/// 触发一次生命周期钩子，返回钩子插件的输出。
///
/// **返回 `HookOutput` 而非 `Result`，是刻意的**：钩子是**旁路观察者**——它的职责是
/// 「被通知到」，不是「否决主流程」。路由失败（没有钩子插件、插件未挂载、插件自己
/// 报错）在函数内部就吞成 `HookOutput::default()`，因此调用点的 `let _ = fire_hook(...)`
/// **丢的不是错误**（没有错误可丢），只是不需要那份输出。
///
/// 触发点只有三处：工具端口执行体在调用前后触发 `PreToolUse` / `PostToolUse`
///（DE-048 ），压缩端口执行体在压缩前触发 `PreCompact`。其余变体没有产者，
/// 它们要通知的事情已经是事实——订阅方读事实，不走第二条通道。各插件共用这一条
/// 路由助手（不是新机制）。
pub async fn fire_hook(
    parent: &Option<Arc<dyn Plugin>>,
    event: HookEvent,
    ctx: Arc<dyn PluginInvokeRequest>,
) -> HookOutput {
    let p = match parent {
        Some(p) => p,
        None => return HookOutput::default(),
    };

    let agent_id = ctx.get(AGENT_ID).unwrap_or_default();

    let hook_ctx = ctx.fork();
    let _ = hook_ctx.set_payload(HookFireRequest {
        agent_id,
        event: event.clone(),
    });

    match p.clone().route(ROUTE_HOOK_FIRE.to_string(), hook_ctx).await {
        Ok(resp) => match resp.get::<HookOutput>() {
            Ok(output) => output,
            // 插件在、但返回的东西不是钩子输出（版本不匹配 / 外部脚本吐了别的帧）：
            // 这与「没有钩子」同形，标记 + 告警把它分开。
            Err(e) => {
                tracing::warn!(
                    "钩子 {} 的输出无法解析：{e}（按未执行处理，不拦截）",
                    event.event_name()
                );
                HookOutput {
                    context: Some(format!(
                        "{HOOK_UNAVAILABLE_MARKER} {} 的输出无法解析：{e}",
                        event.event_name()
                    )),
                    ..Default::default()
                }
            }
        },
        // 插件缺失 / 路由失败：此前静默按「放行」处理，于是「钩子没跑」看起来像
        // 「钩子跑了且放行」。标记 + 告警让降级可观测，判定链保持不变。
        Err(e) => {
            tracing::warn!(
                "钩子 {} 执行失败：{e}（按未执行处理，不拦截）",
                event.event_name()
            );
            HookOutput {
                context: Some(format!(
                    "{HOOK_UNAVAILABLE_MARKER} {} 执行失败：{e}",
                    event.event_name()
                )),
                ..Default::default()
            }
        }
    }
}

impl HookOutput {
    pub fn allow() -> Self {
        Self {
            should_proceed: true,
            context: None,
            block_reason: None,
        }
    }

    pub fn deny(reason: impl Into<String>) -> Self {
        Self {
            should_proceed: false,
            context: None,
            block_reason: Some(reason.into()),
        }
    }

    pub fn with_context(mut self, ctx: impl Into<String>) -> Self {
        self.context = Some(ctx.into());
        self
    }

    pub fn is_blocking(&self) -> bool {
        !self.should_proceed || self.block_reason.is_some()
    }
}

#[cfg(test)]
#[path = "hooks.test.rs"]
mod tests;
