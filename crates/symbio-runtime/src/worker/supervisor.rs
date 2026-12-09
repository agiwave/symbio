use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use symbio_platform::kernel::plugin::{
    Plugin, PluginFrame, PluginMessageWire, PluginPayload, PluginSimpleRequest,
};
use symbio_platform::sdk::event_bus::EventBus;
use symbio_platform::sdk::keys::WORKDIR;
use symbio_plugin_api::{
    event_bus_build_envelope, ActionRequest, PluginInvokeRequestExt, SymbioKey, VdfsCaller,
    EVENT_BUS_KIND_SYSTEM, EVENT_BUS_RESYNC_MARKER_TYPE, PLUGIN_ACTION_KEY, PLUGIN_PATH_KEY,
    VDFS_CALLER,
};
use tokio::io::{split, AsyncRead, AsyncWrite, BufReader};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot, watch, Mutex, RwLock as AsyncRwLock};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use super::broker::BrokerRegistry;
use super::container::{self, BrokerTarget, WorkerConfig, WorkerMode};
use super::epoch::EpochRegistry;
use super::event_relay::{is_relayed, mark_relayed};
use super::process::run_worker_with_io;
use super::protocol::{
    read_line, write_line, WorkerLine, CONTROL_CHANNEL_CAPACITY, MAX_LINE_BYTES,
};
use super::{
    BuildId, DurableInbox, InboxRequest, RequestId, WorkerBootstrap, WorkerError, WorkerId,
};
use crate::root_factory::RootFactory;
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_root;
use symbio_plugin_api::vdfs_search;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_tree;
use symbio_plugin_api::vdfs_unwatch;
use symbio_plugin_api::vdfs_watch;
use symbio_plugin_api::vdfs_write;

const WORKER_READY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
const WORKER_SHUTDOWN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// 会话读数动作只读事实源，不碰 worker 的 WAL 写令牌；即使会话存在也留控制面。
///
/// 它们已从 `agent/stats` / `agent/changes` 的 path 路由搬成智能体地址上的动作
/// （`action(<agent_adr>, "agent.stats"|"agent.changes")`）——调用方只需持有 adr，
/// 不必知道读数由哪个插件提供。动作标识与 agent 插件 `actions.rs` 逐字同构；
/// runtime 不依赖 plugin-agent crate，故在此按字面量登记（变更须两处同步）。
const CONTROL_PLANE_AGENT_READ_ACTIONS: &[&str] = &["agent.stats", "agent.changes"];

/// 只读 VDFS 投影永远留控制面：读方一旦派给 worker，就会让长驻读进程长期持有
/// WAL 写令牌，真正要写的进程反而拿到 `NotTheWriter`。
///
/// 新调用信封里 VDFS 调用是资源地址 route + metadata 上的动作标识
/// （`<地址>` + `action`），所以这里收的是**动作标识**而不是 route 名。
const CONTROL_PLANE_VDFS_READS: &[&str] = &[
    vdfs_stat::ACTION_KEY,
    vdfs_read::ACTION_KEY,
    vdfs_list::Request::ACTION_KEY,
    vdfs_tree::Request::ACTION_KEY,
    vdfs_search::Request::ACTION_KEY,
    vdfs_root::ACTION_KEY,
    // watch / unwatch 是变更订阅的**登记**（读投影的观测面，地址可以是挂载点
    // 这类非智能体节点）：登记表住在 vdfs 插件，worker 没有任何角色。
    vdfs_watch::ACTION_KEY,
    vdfs_unwatch::ACTION_KEY,
];

/// 这条调用是不是**资源寻址**：不是 agent 动作路由、不是控制面路由，且 route 非空。
///
/// 判据是「路由的形状与归属」，不是「首段叫什么」——控制面插件的路由前缀在
/// [`CONTROL_PREFIXES`] 里，agent 动作路由在 [`is_worker_agent_route`] 里，剩下的
/// 非空 route 本身就是资源地址。内核因此不需要认识任何一个插件名。
pub(crate) fn is_resource_addr_call(route: &str) -> bool {
    !is_worker_agent_route(route)
        && !CONTROL_PREFIXES
            .iter()
            .any(|prefix| route.starts_with(prefix))
        && !resource_route_addr(route).is_empty()
}

/// `route` 上的**地址**：地址即路由，route 本身就是事实坐标（空 route = 体系根）。
///
/// 不能剥首段：方案形态的地址（`vap://agent/...`）一旦被当作「前缀 + 相对地址」
/// 切开，`vap://` 就会退化成相对路径，地址身份随之丢失。
fn resource_route_addr(route: &str) -> &str {
    route
}

/// 信封 metadata 上的动作标识（[`PLUGIN_ACTION_KEY`] 标记桶的线上形态）。
fn action_of(metadata: &Value) -> Option<&str> {
    metadata.get(PLUGIN_ACTION_KEY).and_then(Value::as_str)
}

/// 本次调用的**资源地址**：地址即 route（空 route = 体系根，没有资源地址）。
///
/// 地址只有一个来源，就是 route 本身；载荷里的 `path` 不参与地址推导。
fn message_target_addr(route: &str) -> Option<String> {
    let addr = resource_route_addr(route);
    (!addr.is_empty()).then(|| addr.to_string())
}

const CONTROL_PREFIXES: &[&str] = &[
    "home/",
    "event_bus/",
    "gateway/",
    "plugin_manager/",
    "sandbox/",
    "ui_prefs/",
    "telegram/",
    "model/",
    "classify/",
    "compose/",
    "hook/",
    "skill/",
    "heartbeat/",
];

pub(crate) fn is_worker_agent_route(path: &str) -> bool {
    path.starts_with("agent/")
}

#[derive(Debug)]
enum Outgoing {
    Request {
        id: RequestId,
        message: PluginMessageWire,
        caller: VdfsCaller,
    },
    Event {
        frame: PluginFrame,
    },
    Line(WorkerLine),
}

struct WorkerState {
    worker: WorkerId,
    /// host 进程内执行体与宿主共享事件总线；它的事件已经直接投递过，不再回灌。
    local: bool,
    sender: mpsc::Sender<Outgoing>,
    pending: Mutex<HashMap<RequestId, oneshot::Sender<Result<Value, String>>>>,
    resync_pending: AtomicBool,
    /// 启动是否完工（就绪 = 启动快照已经拍完）。
    ///
    /// 见 [`wait_ready`]：入队早于快照会让同一条请求既被重放、又被正常投递。
    ready: watch::Sender<bool>,
    stop: CancellationToken,
    done: CancellationToken,
}

impl WorkerState {
    async fn fail_pending(&self, error: &str) {
        let mut pending = self.pending.lock().await;
        for (_, reply) in pending.drain() {
            let _ = reply.send(Err(error.to_string()));
        }
    }
}

/// 等到 worker 完成启动（启动快照已拍完）。
///
/// **入队必须晚于启动快照**：快照里的 `pending` 会被当作「启动前的残留」重放。
/// 而 worker 在等 Ready 之前就已经发布到 `inner.workers`，并发派发能在那一刻
/// 拿到它、把请求写进 `pending`；快照随后把这些**正在正常投递**的请求也收进去，
/// 于是同一条请求被重放和投递各执行一次——先认领的那次赢，输的那次以
/// `worker 读取 失败（…pending…）: 系统找不到指定的文件` 结束，而这正是用户那次
/// 发送的响应（新建会话的第一条消息就被判成失败）。
/// 返回 `false` ⇒ worker 在就绪前已停止。
async fn wait_ready(worker: &WorkerState) -> bool {
    let mut ready = worker.ready.subscribe();
    loop {
        if *ready.borrow() {
            return true;
        }
        tokio::select! {
            _ = worker.stop.cancelled() => return false,
            changed = ready.changed() => {
                if changed.is_err() {
                    return false;
                }
            }
        }
    }
}

async fn send_outgoing(worker: &WorkerState, outgoing: Outgoing) -> Result<(), String> {
    tokio::select! {
        _ = worker.stop.cancelled() => Err("worker 已停止".to_string()),
        result = worker.sender.send(outgoing) => result.map_err(|_| "worker 已退出".to_string()),
    }
}

fn relay_event(worker: &Arc<WorkerState>, frame: PluginFrame) {
    let kind = frame_kind(&frame);
    match worker.sender.try_send(Outgoing::Event { frame }) {
        Ok(()) => {}
        Err(mpsc::error::TrySendError::Closed(_)) => {
            warn!(worker = %worker.worker, "跨 worker 事件投递失败：通道已关闭");
        }
        Err(mpsc::error::TrySendError::Full(_)) => {
            if worker.resync_pending.swap(true, Ordering::SeqCst) {
                return;
            }
            let Some(kind) = kind else {
                worker.resync_pending.store(false, Ordering::SeqCst);
                warn!(worker = %worker.worker, "跨 worker 事件无法补送 resync：缺少频道");
                return;
            };
            warn!(worker = %worker.worker, "跨 worker 事件通道已满，补送 resync");
            let worker = Arc::clone(worker);
            tokio::spawn(async move {
                let marker = PluginFrame::data(event_bus_build_envelope(
                    &kind,
                    None,
                    json!({ "type": EVENT_BUS_RESYNC_MARKER_TYPE }),
                ));
                if let Err(error) = send_outgoing(&worker, Outgoing::Event { frame: marker }).await
                {
                    warn!(%error, worker = %worker.worker, "跨 worker resync 投递失败");
                }
                worker.resync_pending.store(false, Ordering::SeqCst);
            });
        }
    }
}

fn frame_kind(frame: &PluginFrame) -> Option<String> {
    frame
        .value()?
        .get("data")?
        .get("kind")?
        .as_str()
        .map(str::to_string)
}

struct SubagentStart {
    owner: WorkerId,
    cancel: CancellationToken,
    done: oneshot::Receiver<()>,
}

struct SupervisorInner {
    homedir: RwLock<PathBuf>,
    root_factory: Arc<dyn RootFactory>,
    build_id: BuildId,
    config: WorkerConfig,
    workers: Mutex<HashMap<String, Arc<WorkerState>>>,
    subagents: Mutex<HashMap<RequestId, SubagentStart>>,
    subagent_lifecycle: Mutex<CancellationToken>,
    routing: AsyncRwLock<()>,
    spawn_lock: Mutex<()>,
    stopping: AtomicBool,
    serial: AtomicU64,
}

pub struct WorkerSupervisor {
    inner: Arc<SupervisorInner>,
}

impl WorkerSupervisor {
    pub fn new(homedir: PathBuf, root_factory: Arc<dyn RootFactory>) -> Result<Self, WorkerError> {
        let config = WorkerConfig::from_env()?;
        Ok(Self {
            inner: Arc::new(SupervisorInner {
                homedir: RwLock::new(homedir),
                root_factory,
                build_id: build_id()?,
                config,
                workers: Mutex::new(HashMap::new()),
                subagents: Mutex::new(HashMap::new()),
                subagent_lifecycle: Mutex::new(CancellationToken::new()),
                routing: AsyncRwLock::new(()),
                spawn_lock: Mutex::new(()),
                stopping: AtomicBool::new(false),
                serial: AtomicU64::new(0),
            }),
        })
    }

    pub fn agent_for(&self, message: &PluginMessageWire) -> Result<Option<String>, WorkerError> {
        let path = message
            .metadata
            .get(PLUGIN_PATH_KEY)
            .and_then(Value::as_str)
            .unwrap_or_default();
        if CONTROL_PREFIXES
            .iter()
            .any(|prefix| path.starts_with(prefix))
        {
            return Ok(None);
        }
        // 只读动作永远留控制面：读方一旦派给 worker，就会让长驻读进程长期持有 WAL
        // 写令牌，真正要写的进程反而拿到 `NotTheWriter`。判据是动作标识本身。
        if action_of(&message.metadata).is_some_and(|action| {
            CONTROL_PLANE_VDFS_READS.contains(&action)
                || CONTROL_PLANE_AGENT_READ_ACTIONS.contains(&action)
        }) {
            return Ok(None);
        }
        let Some(agent_addr) = agent_for_message(&self.inner, message)? else {
            return Ok(None);
        };
        Ok(Some(agent_addr))
    }

    pub async fn invoke(
        &self,
        message: PluginMessageWire,
        caller: VdfsCaller,
    ) -> Result<Option<PluginMessageWire>, String> {
        let routing = self.inner.routing.read().await;
        ensure_running(&self.inner)?;
        let Some(agent_addr) = self
            .agent_for(&message)
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        let agent_dir = find_agent_dir_by_addr(&self.agent_root(), &agent_addr)
            .ok_or_else(|| format!("会话 {agent_addr} 目录不存在"))?
            .0;
        let worker = get_or_spawn_at(&self.inner, &agent_addr, agent_dir.clone()).await?;
        let id = self.next_request_id();
        let reply_rx = deliver(&agent_addr, agent_dir, &worker, id, message, caller).await?;
        drop(routing);
        let result = reply_rx.await.map_err(|_| "worker 已退出".to_string())??;
        Ok(Some(PluginMessageWire {
            metadata: json!({}),
            payload: result,
        }))
    }

    pub async fn invoke_delete(
        &self,
        message: PluginMessageWire,
        root: &Arc<dyn Plugin>,
        caller: VdfsCaller,
    ) -> Result<Option<PluginPayload>, String> {
        let route = message
            .metadata
            .get(PLUGIN_PATH_KEY)
            .and_then(Value::as_str)
            .unwrap_or_default();
        // 「删除会话」的唯一入口是 `vdfs.delete` 动作。必须先拆掉该会话的 worker 树、
        // 再走控制面删除——否则动作会被送进 worker，而删除后 worker 的 epoch 已失效，
        // 回执会变成「会话尚未分配 worker epoch」（此时库里其实已经删掉了）。
        let targeted_addr = message_target_addr(route);
        // 删除目标必须是**智能体节点地址本身**（某目录的 agent_adr 精确命中）。
        if !is_agent_delete(&message.metadata)
            || !targeted_addr
                .as_deref()
                .is_some_and(|addr| agent_addr_in_root(&self.agent_root(), addr))
        {
            return Ok(None);
        }
        let _routing = self.inner.routing.write().await;
        ensure_running(&self.inner)?;
        let agent_addr = agent_for_message(&self.inner, &message)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "删除请求缺少会话归属".to_string())?;
        self.stop_agent_tree(&agent_addr).await;
        let homedir = self
            .inner
            .homedir
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let context = Arc::new(PluginSimpleRequest::from_parts(
            message.payload,
            message.metadata.as_object(),
        ));
        symbio_providers::adopt_inbound_agent(context.as_ref());
        crate::runtime::attach_vdfs_protected_roots(context.as_ref(), &homedir);
        context.set(VDFS_CALLER, caller);
        root.clone()
            .route(route.to_string(), context)
            .await
            .map(Some)
            .map_err(|error| error.to_string())
    }

    pub async fn shutdown(&self) {
        self.inner.stopping.store(true, Ordering::SeqCst);
        let _routing = self.inner.routing.write().await;
        self.stop_workers().await;
    }

    pub async fn set_homedir(&self, homedir: PathBuf) {
        let _routing = self.inner.routing.write().await;
        self.stop_workers().await;
        *self
            .inner
            .homedir
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = homedir;
    }

    async fn stop_workers(&self) {
        let mut lifecycle = self.inner.subagent_lifecycle.lock().await;
        std::mem::replace(&mut *lifecycle, CancellationToken::new()).cancel();
        drop(lifecycle);
        let workers: Vec<_> = self
            .inner
            .workers
            .lock()
            .await
            .drain()
            .map(|(_, worker)| worker)
            .collect();
        stop_worker_states(workers).await;
        let starts: Vec<_> = self.inner.subagents.lock().await.drain().collect();
        for (_, start) in starts {
            start.cancel.cancel();
            if let Err(error) = start.done.await {
                warn!(%error, "子会话启动任务异常退出");
            }
        }
    }

    async fn stop_agent_tree(&self, agent_addr: &str) {
        if find_agent_dir_by_addr(&self.agent_root(), agent_addr).is_none() {
            return;
        }
        // 树内关系只认各会话声明的 parent_agent_adr；目录遍历仅用于读取元数据，
        // 不再把物理嵌套当作父子归属。
        let records: Vec<_> = agent_dirs(&self.agent_root())
            .into_iter()
            .filter_map(|dir| Some((agent_addr_in_file(&dir)?, agent_parent_adr_in_file(&dir))))
            .collect();
        let mut ids = std::collections::HashSet::new();
        ids.insert(agent_addr.to_string());
        loop {
            let before = ids.len();
            for (addr, parent) in &records {
                if parent.as_ref().is_some_and(|parent| ids.contains(parent)) {
                    ids.insert(addr.clone());
                }
            }
            if ids.len() == before {
                break;
            }
        }
        let mut starts = self.inner.subagents.lock().await;
        let (cancelled, remaining): (Vec<_>, Vec<_>) = std::mem::take(&mut *starts)
            .into_iter()
            .partition(|(_, start)| ids.contains(start.owner.agent_addr()));
        *starts = remaining.into_iter().collect();
        drop(starts);
        for (_, start) in cancelled {
            start.cancel.cancel();
            if let Err(error) = start.done.await {
                warn!(%error, "子会话启动任务异常退出");
            }
        }
        let mut workers = self.inner.workers.lock().await;
        let stopped: Vec<_> = workers
            .extract_if(|id, _| ids.contains(id))
            .map(|(_, worker)| worker)
            .collect();
        drop(workers);
        stop_worker_states(stopped).await;
    }
}

async fn stop_worker_states(workers: Vec<Arc<WorkerState>>) {
    let drained = tokio::time::timeout(WORKER_SHUTDOWN_TIMEOUT, async {
        for worker in &workers {
            let shutdown = WorkerLine::Shutdown {
                worker: worker.worker.clone(),
            };
            if let Err(error) = send_outgoing(worker, Outgoing::Line(shutdown)).await {
                debug!(%error, worker = %worker.worker, "worker 退出通道已关闭");
            }
        }
        for worker in &workers {
            worker.done.cancelled().await;
        }
    })
    .await;
    if drained.is_err() {
        warn!("worker 正常退出超时，转为强制停止");
        for worker in &workers {
            worker.stop.cancel();
        }
        for worker in &workers {
            worker.fail_pending("worker 已停止").await;
        }
        for worker in workers {
            worker.done.cancelled().await;
        }
    }
}

fn agent_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        if agent_addr_in_file(&dir).is_some() {
            dirs.push(dir.clone());
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            }
        }
    }
    dirs
}

fn ensure_running(inner: &SupervisorInner) -> Result<(), String> {
    if inner.stopping.load(Ordering::SeqCst) {
        Err("运行时正在关闭".to_string())
    } else {
        Ok(())
    }
}

async fn cancel_subagent(
    inner: &SupervisorInner,
    owner: &WorkerId,
    id: &RequestId,
) -> Result<(), WorkerError> {
    let starts = inner.subagents.lock().await;
    match starts.get(id) {
        Some(start) if &start.owner == owner => {
            start.cancel.cancel();
            Ok(())
        }
        Some(_) => Err(WorkerError::Invalid("子会话取消发送者不匹配".to_string())),
        None => Ok(()),
    }
}

/// 消息的会话归属：返回**归一化智能体地址**（最深命中的目录地址）。
///
/// 定位是纯地址前缀语义：会话目录的身份是 agent 插件写进 agent.json 的
/// `agent_adr` 格，目标地址（route 资源地址 / 声明地址）落在哪个目录的地址域内、
/// 取最深一层（子树下钻同语义）。架构层不解析地址、不取段——「目录 ↔ 会话」
/// 的绑定只存在于元数据里，worker / supervisor 全程以地址为键。
fn agent_for_message(
    inner: &SupervisorInner,
    message: &PluginMessageWire,
) -> Result<Option<String>, WorkerError> {
    let agent_root = inner
        .homedir
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .join("agent");
    let route = message
        .metadata
        .get(PLUGIN_PATH_KEY)
        .and_then(Value::as_str)
        .unwrap_or_default();
    if is_worker_agent_route(route) {
        // agent 动作按**声明地址**归属——线上只传地址，无声明即错误需求。
        let declared = message
            .metadata
            .get(symbio_platform::sdk::agent::AGENT_ADR_FIELD)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| WorkerError::Invalid("请求缺少会话归属".to_string()))?;
        return find_agent_dir_by_addr(&agent_root, &canonical_target(declared))
            .map(|(_, addr)| Some(addr))
            .ok_or_else(|| WorkerError::Invalid(format!("请求会话不存在: {declared}")));
    }
    // 其余**带地址段**的调用是资源寻址：地址在 route 上。判据是「有没有地址段」，
    // 不是「首段叫什么」——控制面路由在 `agent_for` 已按前缀与只读动作滤掉。
    if resource_route_addr(route).is_empty() {
        return Ok(None);
    }
    // 只有 agent 挂载子树内的地址才可能是会话归属；其它挂载（model /
    // plugin_manager / ...）是各自的资源子树，一律控制面（worker 没有角色）。
    let target = canonical_target(resource_route_addr(route));
    let root =
        symbio_platform::sdk::vdfs::declared_addr_root().unwrap_or(symbio_plugin_api::VAP_SCHEME);
    let agent_mount =
        symbio_platform::sdk::vdfs::join_addr(root, symbio_plugin_api::PLUGIN_ID_AGENT);
    if !addr_within(&target, &agent_mount) {
        return Ok(None);
    }
    // 建会话写（create 且目录未定位到）放行。
    let creating = action_of(&message.metadata) == Some(vdfs_write::Request::ACTION_KEY)
        && message
            .payload
            .get("content")
            .and_then(|content| content.get("create"))
            .and_then(Value::as_bool)
            == Some(true);
    match find_agent_dir_by_addr(&agent_root, &target) {
        Some((_, addr)) => Ok(Some(addr)),
        None if creating => Ok(None),
        None => Err(WorkerError::Invalid(format!("请求会话不存在: {target}"))),
    }
}

/// 地址域归属：`addr` 等于 `scope` 或在其之下（段边界对齐）。
fn addr_within(addr: &str, scope: &str) -> bool {
    addr == scope || addr.starts_with(&format!("{scope}/"))
}

/// 目标地址归一：VAP 树内相对形态（`agent/<名>/...`，无根）接到**当前声明的
/// 地址空间根**上（生产根 = 方案前缀形态；路径段根形态的构建里接到该根），
/// 与目录地址同域可比。这是地址代数的形态归一（vdfs 树内路径语义），
/// 不是智能体身份解析。
fn canonical_target(addr: &str) -> String {
    let addr = symbio_platform::kernel::vdfs::vdfs_normalize_path(addr);
    let has_scheme = addr
        .get(..symbio_plugin_api::VAP_SCHEME.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(symbio_plugin_api::VAP_SCHEME));
    if has_scheme {
        return addr;
    }
    let root =
        symbio_platform::sdk::vdfs::declared_addr_root().unwrap_or(symbio_plugin_api::VAP_SCHEME);
    // 已落在声明根之下（route 地址本就带根）→ 原样。
    let root_norm = symbio_platform::kernel::vdfs::vdfs_normalize_path(root);
    if addr == root_norm || addr.starts_with(&format!("{root_norm}/")) {
        return addr;
    }
    // 真相对形态：接到声明根上。
    symbio_platform::sdk::vdfs::join_addr(root, addr.trim_start_matches('/'))
}

/// 按智能体地址定位目录：读各目录 agent.json 的 `agent_adr` 格（agent 插件写入），
/// 归一化后取**最深前缀命中**（子树地址下钻同语义）。返回 (目录, 目录地址)。
///
/// 没声明 `agent_adr` 的目录按**目录名**寻址：内置智能体（如 `assistant`）只有
/// agent.json 而没有地址格，但清单和通讯录都按 `vap://agent/<目录名>` 列出它。
/// 「地址即身份」要求列出来的地址真能投递——这里不认，通讯录就成了死链。
fn find_agent_dir_by_addr(agent_root: &Path, target: &str) -> Option<(PathBuf, String)> {
    let target = symbio_platform::kernel::vdfs::vdfs_normalize_path(target);
    fn walk(dir: &Path, target: &str, best: &mut Option<(PathBuf, String)>) {
        let addr = agent_addr_in_file(dir).or_else(|| {
            let name = dir.file_name()?.to_str()?;
            Some(symbio_plugin_api::join_addr(
                symbio_plugin_api::declared_addr_root()?,
                &format!("agent/{name}"),
            ))
        });
        if let Some(addr) = addr {
            let normalized = symbio_platform::kernel::vdfs::vdfs_normalize_path(&addr);
            if addr_within(target, &normalized) {
                let better = best
                    .as_ref()
                    .map(|(_, b)| normalized.len() > b.len())
                    .unwrap_or(true);
                if better {
                    *best = Some((dir.to_path_buf(), addr));
                }
            }
        }
        let nested = dir.join("agents");
        if let Ok(entries) = std::fs::read_dir(&nested) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, target, best);
                }
            }
        }
    }
    let mut best: Option<(PathBuf, String)> = None;
    if let Ok(entries) = std::fs::read_dir(agent_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, &target, &mut best);
            }
        }
    }
    best
}

/// 删除请求的守门：目标地址必须是**某会话目录的地址本身**（精确命中）。
fn agent_addr_in_root(agent_root: &Path, target: &str) -> bool {
    // 目标先归一到地址空间（相对路径接上声明根），再与目录地址逐字比较。
    let target = canonical_target(target);
    find_agent_dir_by_addr(agent_root, &target).is_some_and(|(_, addr)| {
        symbio_platform::kernel::vdfs::vdfs_normalize_path(&addr) == target
    })
}

/// 是否「删除会话」请求：`vdfs.delete` 是唯一入口。
///
/// 生命周期处理必须先拆 worker 树，再走控制面删除；动作标识直接是删除本身，
/// 不再从通用信封的载荷里猜。
fn is_agent_delete(metadata: &Value) -> bool {
    action_of(metadata) == Some(vdfs_delete::Request::ACTION_KEY)
}

impl WorkerSupervisor {
    fn agent_root(&self) -> PathBuf {
        self.inner
            .homedir
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .join("agent")
    }

    fn next_request_id(&self) -> RequestId {
        let serial = self.inner.serial.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        RequestId::generated('r', &[std::process::id() as u64, nanos as u64, serial])
    }
}

struct DispatchCleanup {
    worker: Arc<WorkerState>,
    id: RequestId,
    inbox: Option<DurableInbox>,
    armed: bool,
}

impl DispatchCleanup {
    fn new(worker: Arc<WorkerState>, id: RequestId, inbox: DurableInbox) -> Self {
        Self {
            worker,
            id,
            inbox: Some(inbox),
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for DispatchCleanup {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let Some(inbox) = self.inbox.take() else {
            return;
        };
        // Drop 不能等待异步锁；取消只撤销 reply 槽，pending 记录交给同步 inbox 清理。
        let worker = Arc::clone(&self.worker);
        let id = self.id.clone();
        tokio::spawn(async move {
            worker.pending.lock().await.remove(&id);
            let _ = inbox.cancel_pending(&id);
        });
    }
}

async fn deliver(
    agent_addr: &str,
    agent_dir: PathBuf,
    worker: &Arc<WorkerState>,
    id: RequestId,
    message: PluginMessageWire,
    caller: VdfsCaller,
) -> Result<oneshot::Receiver<Result<Value, String>>, String> {
    // 进程内执行体：先等启动快照，再入队（理由见 [`wait_ready`]）。子进程 worker
    // 没有跨进程信号可用，保持原行为（宿主只在 Ready 之后才发帧）。
    if worker.local && !wait_ready(worker).await {
        return Err("worker 已停止".to_string());
    }
    let inbox = DurableInbox::new(agent_addr, agent_dir).map_err(|error| error.to_string())?;
    inbox
        .enqueue(
            InboxRequest::new(
                id.as_str(),
                message.metadata.clone(),
                message.payload.clone(),
                message
                    .metadata
                    .get(WORKDIR.name())
                    .and_then(Value::as_str)
                    .map(str::to_string),
            )
            .map_err(|error| error.to_string())?
            .with_caller(caller),
        )
        .map_err(|error| error.to_string())?;
    let (reply_tx, reply_rx) = oneshot::channel();
    worker.pending.lock().await.insert(id.clone(), reply_tx);
    let mut cleanup = DispatchCleanup::new(Arc::clone(worker), id, inbox);
    send_outgoing(
        &cleanup.worker,
        Outgoing::Request {
            id: cleanup.id.clone(),
            message,
            caller,
        },
    )
    .await?;
    cleanup.disarm();
    Ok(reply_rx)
}

async fn get_or_spawn_at(
    inner: &Arc<SupervisorInner>,
    agent_addr: &str,
    agent_dir: PathBuf,
) -> Result<Arc<WorkerState>, String> {
    ensure_running(inner)?;
    if let Some(worker) = inner.workers.lock().await.get(agent_addr) {
        return Ok(Arc::clone(worker));
    }
    let _guard = inner.spawn_lock.lock().await;
    ensure_running(inner)?;
    if let Some(worker) = inner.workers.lock().await.get(agent_addr) {
        return Ok(Arc::clone(worker));
    }
    // 会话键就是地址：epoch 注册、worker 索引、收件箱全按 agent_adr 原样索引。
    let registry = EpochRegistry::new(agent_addr, &agent_dir).map_err(|e| e.to_string())?;
    let worker_id = registry
        .allocate(inner.build_id.clone())
        .map_err(|e| e.to_string())?;
    spawn_worker_erased(inner, &worker_id, agent_addr, agent_dir).await
}

fn spawn_worker_erased<'a>(
    inner: &'a Arc<SupervisorInner>,
    worker: &'a WorkerId,
    agent_addr: &'a str,
    agent_dir: PathBuf,
) -> Pin<Box<dyn Future<Output = Result<Arc<WorkerState>, String>> + Send + 'a>> {
    Box::pin(spawn_worker(inner, worker, agent_addr, agent_dir))
}

async fn start_subagent(
    inner: &Arc<SupervisorInner>,
    parent: &WorkerId,
    child_agent_addr: &str,
    message: PluginMessageWire,
    caller: VdfsCaller,
    cancel: &CancellationToken,
    dispatched: &AtomicBool,
) -> Result<(), String> {
    let lifecycle = inner.subagent_lifecycle.lock().await.clone();
    let routing = tokio::select! {
        _ = lifecycle.cancelled() => return Err("子会话启动已取消".to_string()),
        _ = cancel.cancelled() => return Err("子会话启动已取消".to_string()),
        routing = async { inner.routing.read().await } => routing,
    };
    ensure_running(inner)?;
    let agent_root = inner
        .homedir
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .join("agent");
    let (parent_dir, _) = find_agent_dir_by_addr(&agent_root, parent.agent_addr())
        .ok_or_else(|| format!("父会话 {} 目录不存在", parent.agent_addr()))?;
    let registry =
        EpochRegistry::new(parent.agent_addr(), &parent_dir).map_err(|e| e.to_string())?;
    let current = registry
        .current()
        .map_err(|e| e.to_string())?
        .ok_or("父 worker 未登记")?;
    parent
        .validate(&current)
        .map_err(|error| error.to_string())?;

    let (child_dir, _) = find_agent_dir_by_addr(&agent_root, child_agent_addr)
        .ok_or_else(|| format!("子会话 {child_agent_addr} 目录不存在"))?;
    // 归属只认目标自己声明的 parent_agent_adr；物理目录布局是 agent 插件的
    // 存储实现，runtime 不据此推断家庭关系。
    //
    // **两种合法目标**（协作模型见 DE-062）：
    // - 声明了父会话 ⇒ 必须是本 worker 的子智能体（子只归父）；
    // - 没有父声明 ⇒ 平级智能体，谁都可以向它投递（地址即身份，知道地址就是被授权）。
    // 本端口保证的是「目标有 worker 并收到这条消息」，不是「目标归我」——
    // 归属判据在调用侧（`agent_run` 按 metadata 判），这里只挡住跨父注入。
    if let Some(declared_parent) = agent_parent_adr_in_file(&child_dir) {
        if declared_parent != parent.agent_addr() {
            return Err(format!(
                "子会话 {child_agent_addr} 不属于父会话 {}",
                parent.agent_addr()
            ));
        }
    }
    let route = message
        .metadata
        .get(PLUGIN_PATH_KEY)
        .and_then(Value::as_str)
        .unwrap_or_default();
    // 子智能体启动只允许两类动作：vdfs 写面动作（`vdfs.write` 建智能体节点）与
    // 投递动作（`message.post`，DE-063——`agent_run` 的投递走它），或 agent 自己的
    // 启动类动作。地址在 route 上，动作标识在 metadata 上。
    let action = action_of(&message.metadata).unwrap_or_default();
    if resource_route_addr(route).is_empty()
        || !(action == vdfs_write::Request::ACTION_KEY
            || action == symbio_plugin_api::message_post::Request::ACTION_KEY
            || action.starts_with("agent."))
    {
        return Err("子会话启动只允许 vdfs.write / message.post 或 agent.* 动作".to_string());
    }
    // 启动地址与消息声明都必须落在子智能体地址域内——纯地址前缀比对。
    //
    // route 上就是**地址本身**（地址随 route 走），三方（route、
    // 消息声明、子智能体地址）可能有带根 / 不带根两种写法，比对前统一成规范形。
    let canonical = |addr: &str| canonical_target(addr);
    let child_scope = canonical(child_agent_addr);
    if !addr_within(&canonical(route), &child_scope) {
        return Err("子会话启动地址的会话归属不一致".to_string());
    }
    let declared = message
        .metadata
        .get(symbio_platform::sdk::agent::AGENT_ADR_FIELD)
        .and_then(Value::as_str)
        .unwrap_or_default();
    if declared.trim().is_empty() || canonical(declared) != child_scope {
        return Err("子会话启动消息的会话归属不一致".to_string());
    }

    if cancel.is_cancelled() {
        return Err("子会话启动已取消".to_string());
    }
    let handle = get_or_spawn_at(inner, child_agent_addr, child_dir.clone()).await?;
    if cancel.is_cancelled() {
        return Err("子会话启动已取消".to_string());
    }
    let id = RequestId::generated(
        's',
        &[
            std::process::id() as u64,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64,
            inner.serial.fetch_add(1, Ordering::Relaxed),
        ],
    );
    let reply_rx = deliver(child_agent_addr, child_dir, &handle, id, message, caller).await?;
    dispatched.store(true, Ordering::SeqCst);
    drop(routing);
    let _ = tokio::select! {
        _ = cancel.cancelled() => return Err("子会话启动已取消".to_string()),
        result = reply_rx => result.map_err(|_| "子 worker 已退出".to_string())?,
    };
    Ok(())
}

async fn abort_started_subagent(inner: &SupervisorInner, child_agent_addr: &str) {
    let Some(worker) = inner.workers.lock().await.get(child_agent_addr).cloned() else {
        return;
    };
    let agent_root = inner
        .homedir
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .join("agent");
    let Some((agent_dir, _)) = find_agent_dir_by_addr(&agent_root, child_agent_addr) else {
        return;
    };
    let id = RequestId::generated(
        'a',
        &[
            std::process::id() as u64,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64,
            inner.serial.fetch_add(1, Ordering::Relaxed),
        ],
    );
    let message = PluginMessageWire {
        metadata: json!({
            "path": child_agent_addr,
            "action": "agent.abort",
            "agent_adr": child_agent_addr,
        }),
        payload: json!({}),
    };
    let Ok(reply_rx) = deliver(
        child_agent_addr,
        agent_dir,
        &worker,
        id,
        message,
        VdfsCaller::Model,
    )
    .await
    else {
        return;
    };
    match tokio::time::timeout(WORKER_SHUTDOWN_TIMEOUT, reply_rx).await {
        Ok(Ok(Ok(_))) => {}
        Ok(Ok(Err(error))) => warn!(%error, agent = %child_agent_addr, "子会话中止动作失败"),
        Ok(Err(_)) => warn!(agent = %child_agent_addr, "子会话中止回复通道已关闭"),
        Err(_) => warn!(agent = %child_agent_addr, "子会话中止动作超时"),
    }
}

/// 目录的智能体身份：agent 插件写进 agent.json 的 `agent_adr` 格（地址原样，不解析）。
fn agent_addr_in_file(dir: &Path) -> Option<String> {
    agent_meta_value(dir, "agent_adr")
}

fn agent_parent_adr_in_file(dir: &Path) -> Option<String> {
    let value: Value = serde_json::from_slice(&std::fs::read(dir.join("agent.json")).ok()?).ok()?;
    value
        .get("metadata")?
        .get("parent_agent_adr")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn agent_meta_value(dir: &Path, field: &str) -> Option<String> {
    let value: Value = serde_json::from_slice(&std::fs::read(dir.join("agent.json")).ok()?).ok()?;
    value.get(field).and_then(Value::as_str).map(str::to_string)
}

async fn spawn_worker(
    inner: &Arc<SupervisorInner>,
    worker: &WorkerId,
    agent_addr: &str,
    agent_dir: PathBuf,
) -> Result<Arc<WorkerState>, String> {
    let homedir = inner
        .homedir
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let (mut child, container_runtime, container_cleanup, targets, broker_token) =
        if inner.config.mode == WorkerMode::Container {
            let mut launch = container::prepare_container(
                &inner.config,
                worker.build_id(),
                worker,
                &homedir,
                &agent_dir,
            )
            .await
            .map_err(|e| e.to_string())?;
            let cleanup = Some((inner.config.clone(), launch.name.clone()));
            let token = launch.token.clone();
            let targets = launch.targets.clone();
            let child = launch.spawn().await?;
            let runtime = launch.runtime;
            (Some(child), Some(runtime), cleanup, targets, token)
        } else {
            (None, None, None, HashMap::new(), String::new())
        };

    //：host 落点是进程内执行体；只有 container 仍派生独立进程。
    // 两条路径共用 WorkerLine 帧协议、durable inbox、epoch 与 WAL 租约语义。
    //
    // 就绪信号要穿过 bootstrap 交给进程内执行体（见 [`wait_ready`]），故先建通道。
    let (ready_tx, _) = watch::channel(false);
    let stdin: Box<dyn AsyncWrite + Unpin + Send>;
    let stdout: Box<dyn AsyncRead + Unpin + Send>;
    let mut executor = None;
    if let Some(ref mut child) = child {
        stdin = Box::new(child.stdin.take().ok_or("worker stdin 不可用")?);
        stdout = Box::new(child.stdout.take().ok_or("worker stdout 不可用")?);
    } else {
        let (control, unit) = tokio::io::duplex(MAX_LINE_BYTES);
        let (control_read, control_write) = split(control);
        let (unit_read, unit_write) = split(unit);
        let bootstrap = WorkerBootstrap {
            worker: worker.clone(),
            homedir: homedir.clone(),
            agent_dir: agent_dir.clone(),
            // 进程内执行体能在快照拍完时就放行（早于 `worker_ready` 恢复动作）；
            // 子进程 worker 递不了这个信号，改在 Ready 帧上放行。
            ready: Some(ready_tx.clone()),
        };
        let executor_worker = worker.clone();
        let root_factory = Arc::clone(&inner.root_factory);
        executor = Some(tokio::spawn(async move {
            if let Err(error) =
                run_worker_with_io(bootstrap, root_factory, unit_read, unit_write).await
            {
                warn!(%error, worker = %executor_worker, "host 执行体退出");
            }
        }));
        stdin = Box::new(control_write);
        stdout = Box::new(control_read);
    }
    let child_id = child.as_ref().map(|child| child.id());

    let (sender, outgoing) = mpsc::channel::<Outgoing>(CONTROL_CHANNEL_CAPACITY);
    let stop = CancellationToken::new();
    let state = Arc::new(WorkerState {
        worker: worker.clone(),
        local: child_id.is_none(),
        sender,
        pending: Mutex::new(HashMap::new()),
        resync_pending: AtomicBool::new(false),
        ready: ready_tx,
        stop: stop.clone(),
        done: CancellationToken::new(),
    });
    inner
        .workers
        .lock()
        .await
        .insert(agent_addr.to_string(), Arc::clone(&state));
    let (ready_tx, ready_rx) = oneshot::channel::<Result<(), String>>();

    let writer_worker = worker.clone();
    let writer_stop = stop.clone();
    let brokers = BrokerRegistry::new();
    let (broker_tx, mut broker_rx) = mpsc::channel::<WorkerLine>(CONTROL_CHANNEL_CAPACITY);
    tokio::spawn(async move {
        let mut stdin = stdin;
        let mut outgoing = outgoing;
        loop {
            let out = tokio::select! {
                _ = writer_stop.cancelled() => break,
                out = outgoing.recv() => match out {
                    Some(out) => out,
                    None => break,
                },
                frame = broker_rx.recv() => {
                    let Some(line) = frame else { break };
                    if let Err(error) = write_line(&mut stdin, &line).await {
                        warn!(%error, "worker broker stdin 写入失败");
                        writer_stop.cancel();
                        break;
                    }
                    continue;
                },
            };
            let line = match out {
                Outgoing::Request {
                    id,
                    message,
                    caller,
                } => WorkerLine::Request {
                    id,
                    worker: writer_worker.clone(),
                    message,
                    caller,
                },
                Outgoing::Event { frame } => WorkerLine::DeliverEvent {
                    frame: mark_relayed(frame),
                },
                Outgoing::Line(line) => line,
            };
            let shutdown = matches!(&line, WorkerLine::Shutdown { .. });
            if let Err(error) = write_line(&mut stdin, &line).await {
                warn!(%error, "worker stdin 写入失败");
                writer_stop.cancel();
                break;
            }
            if shutdown {
                break;
            }
        }
    });

    let reader_stop = stop.clone();
    let reader = WorkerReader {
        inner: Arc::clone(inner),
        map_key: agent_addr.to_string(),
        expected: worker.clone(),
        done: state.done.clone(),
        state: state.clone(),
        child,
        stdout,
        executor,
        ready: ready_tx,
        targets,
        broker_token,
        broker_tx,
        brokers,
        container_cleanup,
        container_runtime,
    };
    tokio::spawn(async move { read_worker(reader, reader_stop).await });

    let ready = tokio::time::timeout(WORKER_READY_TIMEOUT, ready_rx).await;
    let error = match ready {
        Ok(Ok(Ok(()))) => {
            match child_id {
                Some(pid) => info!(worker = %worker, pid, "worker 已就绪"),
                None => info!(worker = %worker, "会话执行体已就绪（进程内）"),
            }
            // 启动快照已在执行体里拍完（Ready 晚于它）：此刻起入队才是安全的。
            // 子进程 worker 靠这一下；进程内执行体已在快照处先放行。
            state.ready.send_replace(true);
            return Ok(state);
        }
        Ok(Ok(Err(error))) => error,
        Ok(Err(_)) => "worker 启动失败".to_string(),
        Err(_) => "worker 启动超时".to_string(),
    };
    let mut workers = inner.workers.lock().await;
    if workers
        .get(agent_addr)
        .is_some_and(|current| Arc::ptr_eq(current, &state))
    {
        workers.remove(agent_addr);
    }
    drop(workers);
    stop.cancel();
    state.fail_pending(&error).await;
    if tokio::time::timeout(std::time::Duration::from_secs(5), state.done.cancelled())
        .await
        .is_err()
    {
        warn!(worker = %worker, "worker 启动失败后仍未退出");
    }
    Err(error)
}

struct WorkerReader {
    inner: Arc<SupervisorInner>,
    map_key: String,
    expected: WorkerId,
    done: CancellationToken,
    state: Arc<WorkerState>,
    child: Option<Child>,
    stdout: Box<dyn AsyncRead + Unpin + Send>,
    executor: Option<tokio::task::JoinHandle<()>>,
    ready: oneshot::Sender<Result<(), String>>,
    targets: HashMap<String, BrokerTarget>,
    broker_token: String,
    broker_tx: mpsc::Sender<WorkerLine>,
    brokers: BrokerRegistry,
    container_cleanup: Option<(WorkerConfig, String)>,
    container_runtime: Option<tempfile::TempDir>,
}

async fn read_worker(reader: WorkerReader, stop: CancellationToken) {
    let WorkerReader {
        inner,
        map_key,
        expected,
        done,
        state,
        child,
        stdout,
        executor,
        ready,
        targets,
        broker_token,
        broker_tx,
        brokers,
        container_cleanup,
        container_runtime,
    } = reader;
    let mut ready = Some(ready);
    let mut reader = BufReader::new(stdout);
    let mut failed = None;
    loop {
        tokio::select! {
            _ = stop.cancelled() => break,
            line = read_line(&mut reader) => {
                let line: Result<Option<String>, WorkerError> = line;
                let line = match line {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    Err(error) => {
                        failed = Some(error.to_string());
                        break;
                    }
                };
                let Ok(frame) = serde_json::from_str::<WorkerLine>(&line) else {
                    failed = Some("worker 发出无效帧".to_string());
                    break;
                };
                match frame {
                    WorkerLine::Ready { worker } => {
                        if let Err(error) = worker.validate(&expected) {
                            failed = Some(error.to_string());
                            break;
                        }
                        if let Some(tx) = ready.take() {
                            let _ = tx.send(Ok(()));
                        } else {
                            failed = Some("worker 重复发送 Ready".to_string());
                            break;
                        }
                    }
                    WorkerLine::Response { id, result } => {
                        let reply = state.pending.lock().await.remove(&id);
                        if let Some(tx) = reply {
                            let _ = tx.send(result);
                        }
                    }
                    WorkerLine::Event { frame } => {
                        route_worker_event(&inner, &state, &expected, frame).await;
                    }
                    WorkerLine::StartSubagent {
                        id,
                        child_agent_addr,
                        message,
                        caller,
                    } => {
                        if let Err(error) = ensure_running(&inner) {
                            if let Err(error) = send_outgoing(
                                &state,
                                Outgoing::Line(WorkerLine::SubagentStarted { id, result: Err(error) }),
                            )
                            .await
                            {
                                warn!(%error, "子会话启动拒绝回复投递失败");
                            }
                            continue;
                        }
                        let cancel = CancellationToken::new();
                        let dispatched = Arc::new(AtomicBool::new(false));
                        let (done_tx, done_rx) = oneshot::channel();
                        let parent = expected.clone();
                        inner.subagents.lock().await.insert(id.clone(), SubagentStart {
                            owner: parent.clone(),
                            cancel: cancel.clone(),
                            done: done_rx,
                        });
                        let start_inner = Arc::clone(&inner);
                        let parent_state = Arc::clone(&state);
                        let task_id = id.clone();
                        tokio::spawn(async move {
                            let result = start_subagent(
                                &start_inner,
                                &parent,
                                &child_agent_addr,
                                message,
                                caller,
                                &cancel,
                                &dispatched,
                            )
                            .await;
                            if result.is_err()
                                && cancel.is_cancelled()
                                && dispatched.load(Ordering::SeqCst)
                            {
                                abort_started_subagent(&start_inner, &child_agent_addr).await;
                            }
                            start_inner.subagents.lock().await.remove(&task_id);
                            let _ = done_tx.send(());
                            if let Err(error) = send_outgoing(
                                &parent_state,
                                Outgoing::Line(WorkerLine::SubagentStarted { id, result }),
                            )
                            .await
                            {
                                warn!(%error, "子会话启动回复投递失败");
                            }
                        });
                    }
                    WorkerLine::BrokerOpen { .. } | WorkerLine::BrokerCancel { .. } => {
                        if let Err(error) = brokers.handle(
                            frame,
                            &expected,
                            &targets,
                            broker_tx.clone(),
                            inner.config.max_broker_streams,
                            &broker_token,
                        ).await {
                            failed = Some(error);
                            break;
                        }
                    }
                    WorkerLine::CancelSubagent { id, worker } => {
                        let result = match worker.validate(&expected) {
                            Ok(()) => cancel_subagent(&inner, &expected, &id).await,
                            Err(error) => Err(error),
                        };
                        if let Err(error) = result {
                            failed = Some(error.to_string());
                            break;
                        }
                    }
                    WorkerLine::Request { .. }
                    | WorkerLine::SubagentStarted { .. }
                    | WorkerLine::DeliverEvent { .. }
                    | WorkerLine::Shutdown { .. }
                    | WorkerLine::BrokerHead { .. }
                    | WorkerLine::BrokerData { .. }
                    | WorkerLine::BrokerEnd { .. }
                    | WorkerLine::BrokerError { .. } => {
                        failed = Some("worker 发出方向错误的帧".to_string());
                        break;
                    }
                }
            }
        }
    }
    if let Some(tx) = ready {
        let _ = tx.send(Err(failed
            .clone()
            .unwrap_or_else(|| "worker 提前退出".to_string())));
    }
    let error = failed.unwrap_or_else(|| "worker 已退出".to_string());
    state.fail_pending(&error).await;
    let mut workers = inner.workers.lock().await;
    if workers
        .get(&map_key)
        .is_some_and(|current| Arc::ptr_eq(current, &state))
    {
        workers.remove(&map_key);
    }
    drop(workers);
    stop.cancel();
    brokers.stop().await;
    drop(broker_tx);
    if let Some(mut child) = child {
        if let Err(error) = child.kill().await {
            warn!(%error, "停止 worker 进程失败");
        }
    }
    if let Some(handle) = executor {
        if !handle.is_finished() {
            handle.abort();
        }
        if let Err(error) = handle.await {
            warn!(%error, "host 执行体任务异常退出");
        }
    }
    if let Some((config, name)) = container_cleanup {
        if let Err(error) = container::remove_container(&config, &name).await {
            warn!(%error, container = %name, "清理容器失败，可能仍有挂载与 WAL 锁");
        }
    }
    drop(container_runtime);
    info!(worker = %expected, "worker 已退出");
    done.cancel();
}

async fn route_worker_event(
    inner: &SupervisorInner,
    state: &WorkerState,
    expected: &WorkerId,
    frame: PluginFrame,
) {
    // host 执行体与宿主共用事件总线：插件发布时前端已经收到这一帧，
    // 监督者再投一次会让流式正文叠字。容器 worker 仍需监督者跨进程回灌。
    if !state.local {
        publish_frame(frame.clone());
    }
    let workers: Vec<_> = inner
        .workers
        .lock()
        .await
        .iter()
        .filter(|(id, worker)| expected.agent_addr() != **id && !worker.local)
        .map(|(id, worker)| (id.clone(), Arc::clone(worker)))
        .collect();
    for (_, worker) in workers {
        relay_event(&worker, frame.clone());
    }
}

fn publish_frame(frame: PluginFrame) {
    if is_relayed(&frame) {
        return;
    }
    let is_system = frame
        .value()
        .and_then(|value| value.get("data"))
        .and_then(|bus| bus.get("kind"))
        .and_then(Value::as_str)
        == Some(EVENT_BUS_KIND_SYSTEM);
    if !is_system {
        EventBus::try_publish_frame(frame);
    }
}

fn build_id() -> Result<BuildId, WorkerError> {
    let executable = std::env::current_exe().map_err(|error| WorkerError::Io {
        op: "读取程序路径",
        path: PathBuf::from("<current_exe>"),
        kind: error.kind(),
        message: error.to_string(),
    })?;
    let bytes = std::fs::read(&executable).map_err(|error| WorkerError::Io {
        op: "计算构建指纹",
        path: executable,
        kind: error.kind(),
        message: error.to_string(),
    })?;
    let digest = Sha256::digest(bytes);
    BuildId::parse(format!("{digest:x}"))
}

#[cfg(test)]
#[path = "supervisor.test.rs"]
mod tests;
