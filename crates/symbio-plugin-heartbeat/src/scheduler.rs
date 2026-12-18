//! 扫描循环：本插件唯一那条常驻任务
//!
//! 它只回答一个问题——「这个智能体现在该不该开一轮」，判据全在本文件的
//! [`due`] 里（一个不碰 IO 的纯函数，可单测）。循环体只做三件事：取清单、问 `due`、
//! 写一次收件箱。
//!
//! ## 为什么每 tick 重新取清单（不缓存）
//!
//! 空闲判定要的是**磁盘侧的 `updated_at`**，而它是回合内每条消息落盘持续推进的那一格。
//! 缓存清单等于把 `metadata.heartbeat` 抄成第二份 owner——
//! #5 要避免的正是这个形态。代价（每 tick 一次全项目 options 广播）已在
//!  后果段**认下并命名**，当前保持现状。
//!
//! ## 触发失败为什么不写锚点
//!
//! 落格失败（智能体正被写 / 无事实源 / 开档失败）都是**暂时的**：留着原锚点、下一个
//! tick 重试。按整段 `interval_seconds` 推迟等于把一次本可成功的触发白白睡掉。
//! 失败也**不会**压进队列——写路径在入队之前就把它拒了（收件箱是 FIFO，一条永远跑不起来
//! 的队首会把后面的用户消息一起堵死）。

use super::plugin::HeartbeatPlugin;
use super::setting::HeartbeatConfig;
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::PLUGIN_ID_AGENT;
use symbio_plugin_api::{
    action_call, clock_now_ms, plugin_error_as_vdfs, Plugin, PluginInvokeRequest,
    PluginInvokeRequestExt, PluginMessageWire, PluginSimpleRequest, VdfsCaller, VdfsError,
    VdfsNode, VdfsResult, EVENT_TRIGGER_KIND_SCHEDULED, EVENT_TRIGGER_META_KEY, VDFS_CALLER,
    VDFS_STATUS_WORKING,
};

/// 扫描间隔（秒）
const TICK_SECS: u64 = 15;
/// 每次扫描最多触发的智能体数（防止启动瞬间大量旧智能体同时打爆模型服务）
const MAX_PER_TICK: usize = 2;
/// 心跳间隔的确定性抖动上限（秒）：按智能体 id 哈希错峰，避免同间隔智能体同时触发
const JITTER_SECS: u64 = 30;
/// 心跳间隔的出厂下限（秒）：与 `resource.rs` 的校验同源，注入时随 tick 一起收紧
pub(crate) const MIN_INTERVAL_SECS: u64 = 10;

/// 调度节奏的注入旋钮（秒）：`None` = 出厂值（[`TICK_SECS`] / [`JITTER_SECS`]）。
///
/// **为什么存在**：心跳的 e2e 判据是「定时器真的接上、到点真的触发」，它必须真等
/// 一个 tick 才看得见——出厂 15s tick 让两条用例（t36 / t90）各白等 15–30s，
/// 占 e2e 总工作量的两成。旋钮把「等待的粒度」交给测试：e2e 注入小值
/// （tick 1s / jitter 2s），触发时刻随之提前，而**判据一条不变**——「定时器被驱动」
/// 「到点触发」「只开一次」仍由真进程真等待证，只是不必等满出厂粒度。
///
/// 取值只接受 `1..=上限` 的整数秒（`init_timing_overrides_from_env` 另设 4 倍上界，
/// 见该函数注记）；其余（未设 / 非法）= `None` = 出厂值。注入是加速手段，
/// 不得成为把生产节奏调得更慢的入口。
///
/// 在**循环启动时读一次定格**（[`run_scan_loop`] 的 ticker）：运行中途改变量不生效，
/// 也不该生效——扫描周期是进程级属性，不是逐轮可调的参数。
static TICK_OVERRIDE_SECS: OnceLock<Option<u64>> = OnceLock::new();
static JITTER_OVERRIDE_SECS: OnceLock<Option<u64>> = OnceLock::new();
static MIN_INTERVAL_OVERRIDE_SECS: OnceLock<Option<u64>> = OnceLock::new();

/// 读一个注入值：仅接受 `1..=上限` 的整数秒，其余（未设 / 非法 / 超上限）= `None`。
fn parse_timing_override(raw: Option<std::ffi::OsString>, upper: u64) -> Option<u64> {
    raw.and_then(|v| v.into_string().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|v| (1..=upper).contains(v))
}

/// 惰性自举：首次消费时读 env 并定格到 OnceLock。
///
/// 扫描周期是进程级属性，首读即定格；之后不再读 env（运行中途改变量不生效，
/// 也不该生效）。非法值退回出厂值。
///
/// 上界取**出厂值的 4 倍**（60s / 120s）而不是任意大：旋钮的语义是「把等待压细」，
/// 允许注入比出厂更慢的节奏等于给生产开了一个把心跳调没的入口。e2e 实际注入
/// tick 1s / jitter 2s，离上界很远。
fn bootstrap_timing_overrides_from_env() {
    let _ = TICK_OVERRIDE_SECS.set(parse_timing_override(
        std::env::var_os("SYMBIO_HEARTBEAT_TICK_SECS"),
        TICK_SECS * 4,
    ));
    let _ = JITTER_OVERRIDE_SECS.set(parse_timing_override(
        std::env::var_os("SYMBIO_HEARTBEAT_JITTER_SECS"),
        JITTER_SECS * 4,
    ));
    let _ = MIN_INTERVAL_OVERRIDE_SECS.set(parse_timing_override(
        std::env::var_os("SYMBIO_HEARTBEAT_MIN_INTERVAL_SECS"),
        MIN_INTERVAL_SECS * 4,
    ));
}

/// 扫描循环的 tick 秒数：注入值优先，否则出厂值。首次消费触发惰性自举。
pub(crate) fn tick_secs() -> u64 {
    bootstrap_timing_overrides_from_env();
    TICK_OVERRIDE_SECS
        .get()
        .copied()
        .unwrap_or(None)
        .unwrap_or(TICK_SECS)
}

/// 抖动上限秒数：注入值优先，否则出厂值。首次消费触发惰性自举。
pub(crate) fn jitter_secs() -> u64 {
    bootstrap_timing_overrides_from_env();
    JITTER_OVERRIDE_SECS
        .get()
        .copied()
        .unwrap_or(None)
        .unwrap_or(JITTER_SECS)
}

/// 间隔下限秒数：注入值优先，否则 `None`（使用方回退到自己的出厂下限）。
/// 首次消费触发惰性自举。
///
/// `resource.rs` 的 `interval_seconds` 校验用它收紧下限——e2e 注入 tick 1s 后，
/// 「低于 10s 无意义」的前提不再成立（1s 间隔配 1s tick 恰是最小可观测粒度）。
/// 生产路径不注入，`None` ⇒ 出厂下限 10s 原样。
pub(crate) fn min_interval_secs() -> Option<u64> {
    bootstrap_timing_overrides_from_env();
    MIN_INTERVAL_OVERRIDE_SECS.get().copied().unwrap_or(None)
}

/// 按智能体 id 派生的确定性抖动（0..[`jitter_secs`] 秒），用于错峰触发。
///
/// 采用确定性哈希而非随机：同一智能体每次求得的抖动稳定，避免不同 tick 间反复抖动；
/// 同时让间隔相同的多个智能体按 id 自然错开，缓解启动惊群。
/// 对早已超时的智能体，抖动相对 `interval_seconds` 可忽略，仍会在首个 tick 触发。
pub(crate) fn phase_ms(agent_id: &str) -> i64 {
    let mut hasher = DefaultHasher::new();
    agent_id.hash(&mut hasher);
    (hasher.finish() % jitter_secs()) as i64 * 1_000
}

/// 空闲基线：内存锚点与磁盘侧 `updated_at` 取较新者。
///
/// - 正常路径：回合内的消息落盘持续刷新 `updated_at`，其最终值 ≈ 活动真正结束
///   时刻，空闲时长因此从「智能体无活动之后」起算；
/// - 异常路径：回合零写盘退出时 `updated_at` 停留在回合开始前，触发时写入的
///   锚点（较新）作为下限，防止逐 tick 热循环重触发。
pub(crate) fn idle_baseline(anchor: Option<i64>, updated_at: i64) -> i64 {
    anchor.map_or(updated_at, |a| a.max(updated_at))
}

/// 清单里一个智能体项中**本插件用得上的那五格**。
///
/// 从 [`VdfsNode`] 投影出来的目的只有一个：让 [`due`] 不依赖地址面，从而能被
/// 逐条断言（切片前它长在宿主实例的方法里，判空闲的算术因此没法单独测）。
/// `agent_adr` 是 owner 随节点给出的完整地址：本插件只原样透传，不拿 `id` 拼地址。
pub(crate) struct AgentView {
    pub(crate) id: String,
    pub(crate) agent_adr: String,
    /// 正在工作（`status == working`）：地址面读不到运行态时 provider **保守报 working**
    /// （见 `crates/symbio-plugin-agent/src/plugin/vdfs_provider.rs` 的运行态投影），本片因此继承
    /// 「宁可不触发也不打断在跑的回合」这一侧。
    pub(crate) working: bool,
    pub(crate) updated_at: Option<i64>,
    pub(crate) metadata: Value,
}

impl AgentView {
    pub(crate) fn of(node: &VdfsNode) -> Self {
        Self {
            id: node.name.clone(),
            agent_adr: node
                .attributes
                .get("agent_adr")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            working: node.status == VDFS_STATUS_WORKING,
            updated_at: node.updated_at,
            metadata: node
                .attributes
                .get("metadata")
                .cloned()
                .unwrap_or_else(|| json!({})),
        }
    }

    /// 投影的**自检**：地址面给不出完整地址的那个节点不是智能体项。
    ///
    /// `agent` 挂载根的清单里只有智能体（provider 自己保证），但本插件是按名字取数的
    /// 外来读者——把「不是我认的形状就跳过」写成代码，而不是写成对别人的信任，
    /// 更不拿 `name` 自己拼 `<根>/agent/<id>`。
    ///
    /// 认的是节点自报的**场景语义**（`seg`）加完整地址，不是 `kind`：
    /// `kind` 收敛成形态位（`file` / `dir`）之后，「这是智能体」只挂在 `seg` 上。
    fn is_agent_kind(node: &VdfsNode) -> bool {
        node.seg() == Some(PLUGIN_ID_AGENT)
            && node
                .attributes
                .get("agent_adr")
                .and_then(Value::as_str)
                .is_some_and(|adr| !adr.is_empty())
    }
}

/// 这个智能体现在该不该开一轮：给出 ⇒ 已空闲的毫秒数，`None` = 不该（或判不了）。
///
/// 四条判据的顺序有讲究：前两条是**配置**（没启用就什么都不用看），第三条是
/// **不打断在跑的回合**，第四条才是时间。`updated_at` 缺失时返回 `None`——
/// 「不知道它什么时候活动过」不能读成「它一直空闲」，那会让一个刚建好的智能体在
/// 首个 tick 就被触发。
pub(crate) fn due(view: &AgentView, anchor: Option<i64>, now: i64) -> Option<i64> {
    let hb = HeartbeatConfig::from_metadata(&view.metadata);
    if !hb.enabled || hb.prompt.trim().is_empty() {
        return None;
    }
    if view.working {
        return None;
    }
    let updated_at = view.updated_at?;
    let idle = now - idle_baseline(anchor, updated_at);
    let interval_ms = (hb.interval_seconds as i64) * 1_000 + phase_ms(&view.id);
    (idle >= interval_ms).then_some(idle)
}

/// 心跳这一轮要投出去的消息：只声明正文与对账键。
///
/// 消息本体（身份、角色、状态、`meta`）由**收件箱**铸——心跳不拼节点，否则同一类
/// 消息在两处各有一套"谁是作者"的答案。触发声明另走信封 metadata
/// （[`trigger_declaration`]），因为它不是"消息内容"。
///
/// 消息 id 带触发时刻的毫秒（`hb_<智能体>_<毫秒>`）：同一智能体的两次心跳消息因此
/// 天然不同 id（收件箱条目名 = 幂等键）。
pub(crate) fn trigger_request(
    agent_id: &str,
    hb: &HeartbeatConfig,
) -> symbio_plugin_api::message_post::Request {
    symbio_plugin_api::message_post::Request {
        text: hb.prompt.clone(),
        id: Some(format!("hb_{agent_id}_{}", clock_now_ms())),
        ..Default::default()
    }
}

/// 这次触发在事实源里的样子：`{ kind, idle_ms }`。
///
/// 它落成消息的 `meta.trigger`（落库后可见），也决定"开轮前先落四格事实"。
/// 产出方只声明**是不是自主触发、空了多久**；认哪些 `kind` 由 core 的登记表说话。
pub(crate) fn trigger_declaration(idle_ms: i64) -> Value {
    json!({
        "kind": EVENT_TRIGGER_KIND_SCHEDULED,
        "idle_ms": idle_ms,
    })
}

impl HeartbeatPlugin {
    /// 扫描循环主体（由 [`HeartbeatPlugin::start_scan`] 在构造点 spawn，常驻）。
    ///
    /// 每 [`TICK_SECS`] 秒一轮；停机位在**每轮开始前**与**扫描体内每次触发前**各查一次，
    /// 于是 `stop` 之后最多再走完当前这一轮，且此后**一条也不触发**。
    pub(crate) async fn run_scan_loop(self: Arc<Self>) {
        // tick 在循环启动时读一次定格：扫描周期是进程级属性，运行中途不改（见
        // `TICK_OVERRIDE_SECS` 的注记）。
        let tick = tick_secs();
        let mut ticker = tokio::time::interval(Duration::from_secs(tick));
        // 跳过首 tick（interval 首次 tick 立即返回），避免启动瞬间集中触发
        ticker.tick().await;

        symbio_plugin_api::plugin_info!("heartbeat", "扫描循环已启动（间隔 {tick}s）");

        loop {
            let (wake, stopping) = self.stop_gate();
            if stopping {
                break;
            }
            tokio::select! {
                _ = ticker.tick() => {}
                _ = wake => break,
            }
            self.scan_once().await;
        }
    }

    /// 一轮扫描：取清单 → 逐个问 [`due`] → 最多触发 [`MAX_PER_TICK`] 个。
    ///
    /// 清单取不到（容器已释放 / agent 不在本作用域 / 读失败）就**整轮跳过**并记一条
    /// 告警：这不是错误路径而是「本棵子树没有智能体」的常态之一，但它持续发生就该看得见。
    async fn scan_once(&self) {
        let Some(parent) = self.parent_plugin() else {
            return;
        };
        // 经容器取数需要一个宿主态来承载本轮的访客表（`empty()` 在容器转发下当场失败，
        //  裁决三）。这里给的是「无前端智能体、无配置」的那个宿主。
        let req: Arc<dyn PluginInvokeRequest> =
            Arc::new(PluginSimpleRequest::new(self.parent_handle(), None));
        req.set(VDFS_CALLER, VdfsCaller::Manager);
        let now = clock_now_ms();

        let items = match list_agents(&parent, &req).await {
            Ok(items) => items,
            Err(e) => {
                symbio_plugin_api::plugin_warn!("heartbeat", "智能体清单读取失败，本轮跳过: {e:?}");
                return;
            }
        };

        let mut fired = 0usize;
        for item in items {
            if fired >= MAX_PER_TICK {
                break;
            }
            // 停机位可能在扫描途中才置上：此后一条也不触发
            let (wake, stopping) = self.stop_gate();
            drop(wake);
            if stopping {
                break;
            }
            if !AgentView::is_agent_kind(&item.node) {
                continue;
            }
            let view = AgentView::of(&item.node);
            let anchor = self.anchor_of(&view.id).await;
            let Some(idle_ms) = due(&view, anchor, now) else {
                continue;
            };
            if let Err(e) = self.fire_once(&parent, &req, &view, idle_ms).await {
                symbio_plugin_api::plugin_warn!(
                    "heartbeat",
                    "智能体 {} 的心跳本轮未触发（下个 tick 重试）: {e:?}",
                    view.id
                );
                continue;
            }
            // 锚点只在**触发成功**后推进（理由见文件头「触发失败为什么不写锚点」）
            self.mark_fired(&view.id, now).await;
            fired += 1;
            symbio_plugin_api::plugin_info!("heartbeat", "已触发智能体 {} 的心跳任务", view.id);
        }
    }

    /// 开一轮 = 向**智能体地址**投递一条 `message.post`（地址决定容器：入队 + 开轮）。
    async fn fire_once(
        &self,
        parent: &Arc<dyn Plugin>,
        req: &Arc<dyn PluginInvokeRequest>,
        view: &AgentView,
        idle_ms: i64,
    ) -> VdfsResult<()> {
        let hb = HeartbeatConfig::from_metadata(&view.metadata);
        let request = trigger_request(&view.id, &hb);
        let trigger = trigger_declaration(idle_ms);
        // 心跳只是控制面调度器：智能体写路径归 worker，直接写本进程的 VDFS 会在 worker
        // 持令牌时拿到 NotTheWriter。先走同一条智能体分发桥；没有运行时（单测）仍用
        // 构造期注入的容器句柄兜底（route + 契约）。
        // 完整地址来自 owner 随清单节点给出的 `agent_adr`，本插件不拿 `view.id` 拼 `<根>/agent/<id>`。
        //
        // 触发声明走**信封 metadata**（`EVENT_TRIGGER_META_KEY`），不进载荷：它是控制面
        // 声明，与 `workdir` / 来源主体同口径（DE-063 §3.1）。
        let mut metadata = json!({ "path": &view.agent_adr });
        metadata[symbio_plugin_api::PLUGIN_ACTION_KEY] =
            json!(symbio_plugin_api::message_post::ACTION_KEY);
        metadata[EVENT_TRIGGER_META_KEY] = trigger.clone();
        let invoke = PluginMessageWire {
            metadata,
            payload: serde_json::to_value(&request)
                .map_err(|e| VdfsError::Internal(e.to_string()))?,
        };
        if let Some(result) = symbio_http::dispatch_agent_invoke(invoke, VdfsCaller::Manager).await
        {
            return result.map(|_| ()).map_err(VdfsError::Internal);
        }
        // 兜底路径不用 `action_call`：它 fork 后只写载荷，而这条调用还要在同一个子上下文上
        // 挂触发声明——先 fork、再挂键、再写载荷，顺序与 `action_call` 一致，只是多一步。
        let sub = req.fork();
        // 触发声明以 `Value` 落在同名键上（与线上 metadata 的非字符串值同形，
        // 收件箱侧按 `Arc<Value>` 取回）。
        sub.set_raw(EVENT_TRIGGER_META_KEY, Arc::new(trigger));
        sub.set_payload(request).map_err(plugin_error_as_vdfs)?;
        parent
            .clone()
            .route(view.agent_adr.clone(), sub)
            .await
            .map_err(plugin_error_as_vdfs)?;
        Ok(())
    }
}

/// 取智能体挂载根的清单（本插件的**唯一**读通道）。
async fn list_agents(
    parent: &Arc<dyn Plugin>,
    req: &Arc<dyn PluginInvokeRequest>,
) -> VdfsResult<Vec<symbio_plugin_api::VdfsItem>> {
    let resp = action_call(
        parent,
        PLUGIN_ID_AGENT,
        vdfs_read::Request::children_only(),
        req,
    )
    .await
    .map_err(plugin_error_as_vdfs)?;
    // 容器在出口统一回答入口信封（条目地址回填、机制动作注入都在那一层），
    // 本处按形状容错解析，不关心拿到的具体是哪种合法形状。
    symbio_plugin_api::vdfs_list_items(resp)
}

#[cfg(test)]
#[path = "scheduler.test.rs"]
mod tests;
