//! 一次会话轮次：**入队 → 收实时面 → 取最终答复**——telegram 调用会话的唯一路径。
//!
//! ## 为什么不是 `agent/chat/send`
//!
//! 那条路由的 `message` 分支只是「入队」的一层薄包装，回包**恒为**
//! `{"status":"accepted"}`，不是 `agent_chat::Response`。本插件曾按后者解析回包
//! （`payload.get::<agent_chat::Response>()`），于是 `full_text` 恒空、用户永远
//! 收到「无响应」——而 `if let Ok(..)` 把反序列化失败吞掉了，全程没有任何报错。
//! 同一缺陷在 2026-09-22 修过一次（设计文档
//! §4.9），后随实时面下沉 VDFS而回归。
//!
//! 现在走**地址面**，答复从**实时面**取回——与 `cli` 和 `agent_run` 的转播桥
//! 同一条通道（「会话实时面只有一条」）：
//!
//! ```text
//! vdfs/root                    → 根地址（唯一的「不给地址」入口）
//! vdfs/write <会话>            → 建会话 / 落运行选项（一次写就是 upsert）
//! 订阅总线 + vdfs/watch        → 开实时面（两步缺一不可，且**先于入队**以免丢首帧）
//! vdfs/write <会话>/inbox      → 用户消息入队
//! 收帧 …… 会话节点离开 working  → 本轮结束的唯一判据
//! ```
//!
//! ## 运行选项为什么写成会话 metadata
//!
//! 收件箱入队走的是 `agent_chat::Request::default()`——**地址写入不承载运行选项**
//! 因此「telegram 统一走 auto 模式」这条通道策略只能先落成**会话属性**，
//! 而不是随每条消息携带。落法与 `cli` 的 `ensure_agent` 同款：一次带 `create`
//! 意图的 `vdfs/write` 同时覆盖「新建会话」与「改元数据」两种情形。
//!
//! ## 为什么没有与另两个消费方共用一份
//!
//! | 消费方 | 拿帧做什么 |
//! |---|---|
//! | `apps/cli/src/client.rs` | 逐帧**渲染**（增量 / 状态提示 / 重同步） |
//! | owner 插件的转发位 | **翻译并转发**进父会话视图（锚定 / 改角色） |
//! | 本文件 | **只攒最终正文**——不渲染、不翻译、不转发 |
//!
//! 三者共有的只是上面那段协议舞步；帧语义各不相同，抽成一份反而要把三种行为
//! 参数化。因此这里只保留「收 → 攒 → 取最后一条已完成的助手正文」。

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use symbio_plugin_api::chat_node::{ChatNode, NodeRole, NodeStatus};
use symbio_plugin_api::routes::ROUTE_EVENT_BUS_SUBSCRIBE;
use symbio_plugin_api::PLUGIN_ID_AGENT;
use symbio_plugin_api::{
    event_bus_resync_of, event_bus_vdfs_change_of, IntoPayload, Plugin, PluginFrame,
    PluginInvokeRequest, PluginInvokeRequestExt, PluginPayload, VdfsChange, VdfsContent, VdfsNode,
    EVENT_BUS_KIND_VDFS, VDFS_STATUS_FAILED, VDFS_STATUS_WORKING, WORKDIR,
};
use symbio_plugin_api::{message_of_node, SEG_MESSAGES};
use tokio::sync::mpsc;

/// 等待一轮结束的上限。与 `apps/cli/src/client.rs` 的 `ROUND_TIMEOUT` 同量级：一轮里
/// 可能有长工具调用（构建 / 测试），超时是**兜底**，不是预期路径。
const ROUND_TIMEOUT: Duration = Duration::from_secs(900);

use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_root;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_unwatch;
use symbio_plugin_api::vdfs_watch;
use symbio_plugin_api::vdfs_write;
/// 收件箱段名（地址契约 `<会话>/inbox` 的一段）。
///
/// 名字住 `plugin-api` 的词汇面：跨插件共用的地址段只有一个住处。
/// 拼错表现为「消息进不去队列」，不会静默错乱。
use symbio_plugin_api::vocab::SEG_INBOX;

/// telegram 通道的会话工作目录。接入的是无人值守通道，进程的工作目录就是它的
/// 会话根——与旧实现 `sub_ctx.set(WORKDIR, ".")` 逐字一致。
const CHANNEL_WORKDIR: &str = ".";

/// telegram 通道的会话模式：无人值守，交互式工具应返回友好错误由 LLM 自行决策，
/// 不产 `user_prompt` 阻塞等用户（与旧实现的 `mode: Some("auto")` 同一意图）。
const CHANNEL_MODE: &str = "auto";

/// 一轮的结局。
///
/// 三态而不是 `Result`：**「本轮以错误结束」与「实时面没接上」是两件事**——前者是
/// 会话跑完给出的结论（用户该看到那句话），后者是本插件自己没接上（该留下运维痕迹）。
/// 压成 `Err(String)` 之后调用方无从区分，只能二选一地把两类原因讲成一种。
pub(super) enum RoundOutcome {
    /// 本轮正常收尾。`text` 是最后一条**已完成**的助手正文（可能为空串）。
    Replied(String),
    /// 本轮以错误结束：`error` 取自会话节点。
    Failed(String),
    /// 地址面 / 实时面本身出错（会话没跑起来）。
    Broken(String),
}

/// 发一条用户消息给智能体，等本轮结束，返回最终答复。
///
/// `router` 是**父容器**（`ctx.parent()`）：`telegram` 与 `agent` 在容器下平级，
/// 只有容器的 `route` 认识绝对地址，且地址分发用的是同一个键——因此这里拼出的
/// `<根>/agent/<id>` 命中的正是 `agent` 插件实例（与 `agent_run` 的
/// `register_subagent` 同一推理）。
pub(super) async fn run_turn(
    router: Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    agent_name: &str, // 渠道绑定的智能体名（外部 chat_id 句柄；本插件域内键）
    text: &str,
) -> RoundOutcome {
    // ── ① 根地址 ──
    // 根叫什么**归 vdfs 插件**，使用方不写死：问一次，之后一律从父地址往下拼
    // （与 `cli` 的 `fetch_root_addr`、`agent_run` 的 `agent_vdfs_addr` 同款）。
    let root = match route_json(&router, ctx, "", "", vdfs_root::ACTION_KEY).await {
        Ok(v) => {
            let p = v
                .get("path")
                .and_then(Value::as_str)
                .map(|s| s.trim_end_matches('/').to_string())
                .filter(|s| !s.is_empty());
            match p {
                Some(p) => p,
                None => return RoundOutcome::Broken(format!("vdfs/root 未返回根地址：{v}")),
            }
        }
        Err(e) => return RoundOutcome::Broken(e),
    };
    let agent_addr = format!("{root}/{PLUGIN_ID_AGENT}/{agent_name}");

    // ── ② 建智能体 / 落运行选项 ──
    // 这一步**不可省**：收件箱的写入要求会话已存在（provider 的 `agent_of`），
    // 而新建会话最自然的写法正是「带 create 意图写一次 metadata」。
    let meta =
        json!({ "metadata": { "mode": CHANNEL_MODE, "workdir": CHANNEL_WORKDIR } }).to_string();
    if let Err(e) = route_json(
        &router,
        ctx,
        &agent_addr,
        &agent_addr,
        vdfs_write::Request {
            content: VdfsContent::text(meta).with_create(),
        },
    )
    .await
    {
        return RoundOutcome::Broken(e);
    }

    // ── ③ 开实时面（**先于入队**，否则首帧会丢）──
    //
    // 与 `cli` / 前端 / `agent_run` 转播桥**同一条路径**：经
    // `event_bus/subscribe` 路由收件——「同进程所以走特权后门」的旧理由随该裁决
    // 撤销（登记表归插件本体，后门不再存在；路由同进程照样建 `PluginChannel`）。
    // 收件端 `bus_rx` 随本函数返回而 drop，投递端 `tx.closed()` 感知后由插件的
    // 清理任务反注册——错误路径同样覆盖，无需手写配对调用。
    let opened = match subscribe_bus_frames(&router, ctx).await {
        Err(e) => Err(e),
        Ok(rx) => route_json(
            &router,
            ctx,
            &agent_addr,
            &agent_addr,
            vdfs_watch::ACTION_KEY,
        )
        .await
        .map(|_| rx),
    };
    let mut bus_rx = match opened {
        Ok(rx) => rx,
        // 订阅失败与开闸失败同一条出口；订阅摘除随收件端 drop 走插件清理
        Err(e) => return RoundOutcome::Broken(e),
    };

    // ── ④ 入队 ──
    // 正文直接是用户消息文本（`parse_inbox_message` 的判别式：不以 `{` 起头即整段
    // 正文），因此不构造 `ChatNode`——身份与缺省由 provider 一侧补齐。
    let queued = route_json(
        &router,
        ctx,
        &format!("{agent_addr}/{SEG_INBOX}"),
        &agent_addr,
        vdfs_write::Request {
            content: VdfsContent::text(text),
        },
    )
    .await;
    if let Err(e) = queued {
        unwatch(&router, ctx, &agent_addr, &agent_addr).await;
        return RoundOutcome::Broken(e);
    }

    // ── ⑤ 收帧直到本轮结束 ──
    let mut acc = Accumulator::default();
    let deadline = Instant::now() + ROUND_TIMEOUT;
    let outcome = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break RoundOutcome::Broken("等待会话响应超时".to_string());
        }
        let frame = match tokio::time::timeout(left, bus_rx.recv()).await {
            // 超时：会话没在本插件的等待窗口内收尾。可能仍在跑（长工具调用），
            // 但调用方需要一个答复，如实报出来比无限等下去好。
            Err(_) => break RoundOutcome::Broken("等待会话响应超时".to_string()),
            Ok(None) => break RoundOutcome::Broken("实时面已关闭".to_string()),
            Ok(Some(f)) => f,
        };

        let Some(change) = event_bus_vdfs_change_of(&frame) else {
            // 非 vdfs 频道的帧（系统事件）不归本面管；背压重同步单独认。
            if is_resync(&frame) {
                if let Some(node) = stat_node(&router, ctx, &agent_addr, &agent_addr).await {
                    if node.status != VDFS_STATUS_WORKING {
                        break finish(&node, acc);
                    }
                }
            }
            continue;
        };

        // ① 会话运行态：**本轮结束的唯一判据**。一轮里根 Turn 会多次定格，只有
        // 会话节点离开 `working` 才是整轮结束。无载荷 = 资源信号（标题 / metadata /
        // 创建），不是运行态 ⇒ 丢弃（回读也只会得到同一个 `status`）。
        if change.path == agent_addr {
            let node = change
                .data
                .clone()
                .and_then(|v| serde_json::from_value::<VdfsNode>(v).ok());
            if let Some(node) = node {
                if node.status != VDFS_STATUS_WORKING {
                    break finish(&node, acc);
                }
            }
            continue;
        }

        // ② 消息节点自身：`<会话>/message/<mid>`——身份在地址末段。
        if let Some(mut m) = message_at(&agent_addr, &change) {
            // 窄增量撞上未知身份（订阅晚于流开始，或中间漏过帧）⇒ 回读基线，
            // 否则前缀会丢。回读是幂等的当前值，与帧到达顺序无关。
            if m.content.is_none() && m.delta.is_some() && !acc.known(&m.id) {
                let rel = format!("{agent_addr}/{SEG_MESSAGES}/{}", m.id);
                if let Some(base) = readback(&router, ctx, &agent_addr, &rel).await {
                    m = base;
                }
            }
            acc.apply(m);
        }
    };

    // ── ⑥ 摘除 vdfs 闸门（总线订阅随收件端 drop 由插件清理任务反注册）──
    unwatch(&router, ctx, &agent_addr, &agent_addr).await;
    outcome
}

/// 会话节点视图 → 本轮结局。
fn finish(node: &VdfsNode, acc: Accumulator) -> RoundOutcome {
    // 结局从节点属性读：`error` 非空即失败（与 `cli` 的 `turn_end_of` 同一判据）。
    if let Some(err) = node
        .attributes
        .get("error")
        .and_then(Value::as_str)
        .filter(|e| !e.is_empty())
    {
        return RoundOutcome::Failed(err.to_string());
    }
    if node.status == VDFS_STATUS_FAILED {
        return RoundOutcome::Failed("本轮以错误结束".to_string());
    }
    RoundOutcome::Replied(acc.final_text())
}

/// 助手正文的累积器：按消息 id 攒，最终取**最后一条已完成的助手正文**。
///
/// 取「已完成」而不是「最后处理到的文本」：流式片段与推理独白都不该被当成最终
/// 答复（与 `agent_run` 的转播桥同一判据）。`is_reasoning()` 因此不进累积器
/// ——它进的是同一个地址空间，但它是思考过程，不是答复。
#[derive(Default)]
struct Accumulator {
    /// 按消息 id 的助手正文
    text_by_id: HashMap<String, String>,
    /// 正文到达顺序（取「最后一条」的依据）
    order: Vec<String>,
    /// 已进入终态的消息 id
    completed: HashSet<String>,
}

impl Accumulator {
    fn known(&self, mid: &str) -> bool {
        self.text_by_id.contains_key(mid)
    }

    fn apply(&mut self, m: ChatNode) {
        let mid = m.id.clone();

        // 删除优先：`status = removed` 是消息词汇里的删除语义，本地索引与父视图
        // 同步移除——身份改写、正文累积对已删节点没有意义。
        if m.status == Some(NodeStatus::Removed) {
            self.text_by_id.remove(&mid);
            self.order.retain(|x| x != &mid);
            self.completed.remove(&mid);
            return;
        }

        if m.node_role() == Some(NodeRole::Assistant) && (m.is_text() || m.msg_type.is_none()) {
            if let Some(delta) = m.delta.as_deref() {
                // 纯增量：追加。身份未知时也照收——回读兜底在帧循环里，
                // 走到这里说明基线已拿不到，攒下来的部分仍好过丢掉整条。
                self.text_by_id
                    .entry(mid.clone())
                    .or_default()
                    .push_str(delta);
                if !self.order.contains(&mid) {
                    self.order.push(mid.clone());
                }
            } else if let Some(content) = m.content.as_ref() {
                // 全量帧：整条替换。
                if !self.text_by_id.contains_key(&mid) {
                    self.order.push(mid.clone());
                }
                self.text_by_id.insert(mid.clone(), content.to_text());
            }
            // 既无 `delta` 又无 `content`（纯状态帧）⇒ 正文一个字都不动。
        }

        if matches!(
            m.status,
            Some(NodeStatus::Completed) | Some(NodeStatus::Failed) | Some(NodeStatus::Aborted)
        ) {
            self.completed.insert(mid);
        }
    }

    /// 最后一条**已完成**的助手正文；一条都没有时退化为最后一条正文。
    fn final_text(&self) -> String {
        self.order
            .iter()
            .rev()
            .find(|id| self.completed.contains(*id))
            .or(self.order.last())
            .and_then(|id| self.text_by_id.get(id).cloned())
            .unwrap_or_default()
    }
}

/// 一条变更是否落在**某条消息节点自身**的地址上（`<会话>/message/<mid>`）。
///
/// 判据是**地址形状**，不是「路径等于某个目录」：会话容器的统一形状是
/// `<会话>/<集合段>/<项 id>`，本函数只认「消息」那一段的**项**——集合目录本身、
/// 更深的层级、别的集合段（收件箱 / 记忆 / 工作目录）都不认（与 `agent_run` 的
/// 转播桥同一判据，理由见那里：按地址形状认人才能推广到第二类集合）。
fn message_at(agent_addr: &str, change: &VdfsChange) -> Option<ChatNode> {
    let prefix = format!("{agent_addr}/{SEG_MESSAGES}/");
    let mid = change.path.strip_prefix(&prefix)?;
    if mid.is_empty() || mid.contains('/') {
        return None;
    }
    let mut m = serde_json::from_value::<ChatNode>(change.data.clone()?).ok()?;
    // 地址即身份（载荷里的 `id` 只是同一事实的复述，以地址为准）。
    m.id = mid.to_string();
    Some(m)
}

/// 回读一个消息节点的**基线**：`stat` 给身份与状态，`read` 给正文。
///
/// 两者都是幂等的当前值，因此这次回读与帧到达顺序无关——这正是它敢做兜底的原因。
/// 逆投影走 `message_of_node`（与 agent 侧拼节点成对演进的那一份），不自己拼
/// `ChatNode`：拼错了不会报错，只会让某条消息悄悄少一截。
async fn readback(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    agent_addr: &str,
    rel: &str,
) -> Option<ChatNode> {
    let node: VdfsNode = serde_json::from_value(
        route_json(router, ctx, rel, agent_addr, vdfs_stat::ACTION_KEY)
            .await
            .ok()?,
    )
    .ok()?;
    let content: VdfsContent = serde_json::from_value(
        route_json(router, ctx, rel, agent_addr, vdfs_read::ACTION_KEY)
            .await
            .ok()?,
    )
    .ok()?;
    message_of_node(&node, content.text?)
}

/// 回读一个节点的**视图**（背压重同步后重读运行态用）。
async fn stat_node(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    agent_addr: &str,
    addr: &str,
) -> Option<VdfsNode> {
    serde_json::from_value(
        route_json(router, ctx, addr, agent_addr, vdfs_stat::ACTION_KEY)
            .await
            .ok()?,
    )
    .ok()
}

/// 登记 / 摘除一条 VDFS 订阅（与 `vdfs/watch` 的引用计数严格配对）。
///
/// 失败只告警不中断：登记的收益是「能收到中间帧」，最坏结果是转播看不到过程——
/// 为此把整轮判失败不成比例（与 `agent_run` 的 `vdfs_watch` 同一处置）。
async fn unwatch(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    agent_addr: &str,
    addr: &str,
) {
    if let Err(e) = route_json(router, ctx, addr, agent_addr, vdfs_unwatch::ACTION_KEY).await {
        symbio_plugin_api::plugin_warn!("telegram", "vdfs/unwatch 摘除失败（{}）: {}", addr, e);
    }
}

/// 帧是否是一条**背压重同步标记**。
///
/// 判别本身住在 core（`event_bus_resync_of`）：它读的是线上字面量，且与产帧方同层——
/// 本插件只声明「vdfs 频道的那一条指令归我」。手写一份判别等于给漂移留一个位置
/// （子智能体转播桥就漏写过，见该函数文档）。
fn is_resync(frame: &PluginFrame) -> bool {
    event_bus_resync_of(frame, EVENT_BUS_KIND_VDFS)
}

/// 经协议路径建立事件总线订阅，交回**收件端**。
///
/// 与 `cli` / 前端 / `agent_run` 转播桥同一条 `event_bus/subscribe` 路由；
/// 首个 `connected` 握手帧由收帧循环按「非 vdfs 变更帧」跳过。
/// 订阅是**纯路由调用**（无动作载荷）：`payload_key()` 为 `None` 正是它的协议形态。
async fn subscribe_bus_frames(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> Result<mpsc::Receiver<PluginFrame>, String> {
    // 订阅是**纯路由调用**（无动作载荷）：`payload_key()` 为 `None` 正是它的协议形态。
    let resp = router
        .clone()
        .route(ROUTE_EVENT_BUS_SUBSCRIBE.to_string(), ctx.fork())
        .await
        .map_err(|e| format!("event_bus/subscribe 调用失败: {e}"))?;
    match resp {
        PluginPayload::Agent(channel) => Ok(channel.rx),
        other => Err(format!("event_bus/subscribe 返回了非会话载荷: {other:?}")),
    }
}

/// 一次 vdfs 动作调用：fork 请求上下文、设 WORKDIR / 会话地址、把动作契约写进
/// 载荷桶、随**资源地址**路由，取回 JSON 载荷。
///
/// 「地址 + Action」协议下地址是 route 的 `path` 参数（容器按 `vdfs/` 前缀转进
/// 访问层），动作标识与负载在 ctx 上——`payload` 因此是 [`IntoPayload`] 的两种
/// 形态之一（动作标识字符串 = key-only 动作；契约请求 = 带负载动作）。
/// 回包统一按 JSON 读：`Empty`（respond_empty 的无形动作回执）视作 `Null`。
async fn route_json(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    addr: &str,
    agent_addr: &str,
    payload: impl IntoPayload,
) -> Result<Value, String> {
    let c = ctx.fork();
    c.set(WORKDIR, CHANNEL_WORKDIR.to_string());
    // 身份是**完整地址**（调用方按运行期根拼好；取根调用传空 = 无会话身份）。
    symbio_providers::attach_agent_identity(c.as_ref(), agent_addr);
    c.set_payload(payload)
        .map_err(|e| format!("构造动作载荷失败: {e}"))?;
    let route_path = format!("vdfs/{addr}");
    let resp = router
        .clone()
        .route(route_path.clone(), c)
        .await
        .map_err(|e| format!("{route_path} 调用失败: {e}"))?;
    let v: Value = match resp {
        // 无形动作（watch / unwatch）的成功回执：按「成功无产物」处理
        PluginPayload::Empty => Value::Null,
        other => other
            .get::<Value>()
            .map_err(|e| format!("{route_path} 响应解析失败: {e}"))?,
    };
    // 失败也可能经**数据载荷**回传（`{"error": …}`）而不表现为传输错误——
    // 照实报出来，否则会退化成「响应解析失败」这种看不出原因的消息（`cli` 的
    // `ensure_agent` 同一处置）。
    if let Some(err) = v.get("error").and_then(Value::as_str) {
        if !err.is_empty() {
            return Err(format!("{route_path} 未成功: {err}"));
        }
    }
    Ok(v)
}

#[cfg(test)]
#[path = "round.test.rs"]
mod tests;
