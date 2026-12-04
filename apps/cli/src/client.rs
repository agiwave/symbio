//! 进程内 Symbio 客户端。
//!
//! ## 设计要点
//!
//! CLI 与浏览器前端的差别只在「传输层」：浏览器走 HTTP/WS 网关，本 CLI 直接
//! 拿到 `Arc<dyn Plugin>` 根节点在**进程内**调用 `root.route(ctx)`。二者用的是
//! 同一套上下文键（PLUGIN_PATH_KEY / payload / AGENT_KEY / WORKDIR / …），因此不需要任何
//! 协议改动 —— 换传输 = 换「请求 → PluginSimpleRequest」这一层适配。
//!
//! ## 下行通道：事件总线的 `vdfs` 频道
//!
//! 与浏览器前端**同构**（前端 `services/eventBus.ts` 的 `subscribe({ kind: 'vdfs' })`）：
//!
//! ```text
//! vdfs 频道   一条订阅、单一 FIFO、按路径归属
//!             消息（落点 = 节点自身 <aid>/message/<mid>，data = ChatNode）
//!             会话运行态（落点 = 会话叶子 <aid>，data = VdfsNode 视图）
//!             资源信号（无载荷：标题 / metadata 等，与本轮渲染无关，丢弃）
//! ```
//!
//! 归属由信封的 `path` 给出（`<根>/agent/<aid>/…`）：订阅一次覆盖所有会话，
//! 切会话不必重连。单一 FIFO 给出顺序保证：后端在「清在途 → 复位 is_working」
//! **之后**才发运行态帧，「会话离开 working」因此蕴含本轮全部消息帧已在它之前
//! 落地——不需要流内序号，也不需要跨通道推理。
//!
//! **这条推理不成立**：消息与会话运行态分属两条通道时，两者的到达顺序没有
//! 机制保证，「会话报不忙」推不出「本轮消息都已终态」，前端因此挂过一张宽限期复查
//! 的兜底网。根因是把「数据的属性」当成了「传输的属性」——顺序由单一订阅连接给出，
//! 不由帧里的序号给出。
//!
//! 信封没有操作枚举：形状 `{path, data?}`，语义全在 `data` 的字段上
//! （`delta` 追加 / `content` 替换 / `status = removed` 移除）。
//!
//! 旧的 `kind = "agent"` 事件频道（`Status` / `Update` / `Abort` 帧）已废除
//! ——会话运行态由**会话节点**（`status` + `attributes.outcome` / `.error`）承载
//! （见 `crates/symbio-plugin-agent/src/docs/105-node-state-streaming.md`）。

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tokio::sync::mpsc;

use symbio_platform::kernel::chat::chat_node::ChatNode;
use symbio_platform::kernel::keys::SymbioKey;
use symbio_platform::kernel::plugin::{PluginFrame, PluginMessageWire};
use symbio_platform::kernel::vdfs::{
    VdfsChange, VdfsNode, VDFS_STATUS_FAILED, VDFS_STATUS_WORKING,
};
use symbio_runtime::RuntimeHost;
//：线上契约（解包 / 频道词表）按规则 B 迁入 symbio-contract，
// 宿主侧经门面取用（导入路径不变，改的是转发源）。
use symbio_platform::sdk::keys::WORKDIR;
use symbio_plugin_api::{
    event_bus_resync_of, event_bus_vdfs_change_of, ActionRequest, EVENT_BUS_KIND_VDFS,
};
// 读数面板方言：后端下发描述、CLI 只渲染。
//  这三个名字随返回值流动（C-002：插件侧不深引 core 域目录），与浏览器前端
//  `schemas/reading.ts` 是同一份契约的两半。
use symbio_platform::kernel::present::{ReadingPanel, ReadingTone};

use crate::render::Renderer;
use crate::transport_metrics::{FrameClass, TransportMetrics};

/// 单轮等待上限。取一个远大于真实模型耗时的值，只在「后端彻底无响应」时兜底失败。
const ROUND_TIMEOUT: Duration = Duration::from_secs(900);

static SEQ: AtomicU64 = AtomicU64::new(0);

/// 生成本进程内唯一的 id（会话 id / 用户消息 id 共用）。
fn gen_id(prefix: &str) -> String {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{prefix}{millis:x}{n:x}")
}

// 会话域的挂载段名（ASCII）、消息集合段、中止结局词与自动模式词都由
// `crate::protocol` 单点定义：CLI 只持有一份地址/协议词表（M-010）。
use crate::protocol::{AGENT_SEG, MESSAGES_SEG, OUTCOME_ABORTED};

/// 留痕开关（`SYMBIO_ROUTE_LOG=1`）：出站 `route` 与**入站变更帧**都打到 stderr。
///
/// CLI 走**进程内**路由，没有前端那层的 `Start routing`
/// （`crates/symbio-plugin-gateway/src/plugin.rs`），于是「一次会话到底发了多少请求」在 CLI
/// 上无处可查——排查多余 IPC 只能靠它。与 `SYMBIO_LOG` 同一套约定：默认关闭，
/// 逐行输出走 stderr（与 stdout 的正文分流，`2>&1 | grep '^\[route\]'` 即可统计）。
///
/// 入站帧（`[frame] path=… data=…`）同样留痕，因为「一条帧都没到」与「帧到了但没被
/// 认出来」在 CLI 上表现**完全一样**（都是正文为空 + 卡到超时），而两者的修法相反：
/// 前者查订阅有没有装上，后者查地址判定。区分它们只能靠这行日志。
fn route_log_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("SYMBIO_ROUTE_LOG")
            .map(|v| !v.is_empty() && v != "0")
            .unwrap_or(false)
    })
}

/// 下行帧。**只有一条通道**：事件总线的 `vdfs` 频道。
///
/// 消息 / 会话运行态 / 资源信号共用这条频道（见模块文档）；单一 FIFO 给出
/// 顺序保证，调用侧不必 `select!` 多条连接，也不必做任何跨通道的顺序推理。
pub enum Frame {
    /// 一条数据变更。会话归属由 `path` 给出（`<根>/agent/<aid>/…`），
    /// 语义全在 `data` 的字段上（信封没有操作枚举）。
    Change(Box<VdfsChange>),
    /// 背压标记：后端明示「你可能漏了变更」。唯一恢复路径是整份重读，
    /// 而 CLI 只做流式输出（已打印的正文不可回收）——留痕即可。
    Resync,
}

/// 总线帧 → [`Frame`]；非 `vdfs` 频道帧返回 `None`。
///
/// 两个入口都在 core：[`event_bus_vdfs_change_of`] 解变更，[`event_bus_resync_of`] 认指令
/// （与产帧方 `event_bus_build_envelope` 同域：**形状改了那边先响）。顺序不可颠倒——
/// resync 标记不是变更（刻意不带 `path`），它靠「解不出变更」与真变更区分。
///
/// 计数与分派同走这一处：解不出变更的帧再判一次「是不是 vdfs 信封」，把别的频道的正常帧
/// 与 vdfs 的坏帧分开——否则「一条帧都没到」与「帧到了但形状变了」在读数里会同形。
fn bus_frame_of(frame: PluginFrame, metrics: &TransportMetrics) -> Option<Frame> {
    if let Some(c) = event_bus_vdfs_change_of(&frame) {
        metrics.note_frame(FrameClass::Change);
        return Some(Frame::Change(Box::new(c)));
    }
    if event_bus_resync_of(&frame, EVENT_BUS_KIND_VDFS) {
        metrics.note_frame(FrameClass::Resync);
        return Some(Frame::Resync);
    }
    let class = if is_vdfs_bus_frame(&frame) {
        FrameClass::Bad
    } else {
        FrameClass::Other
    };
    metrics.note_frame(class);
    None
}

/// 只看信封形状（`data.kind == "vdfs"`），不碰载荷——用于区分「正常丢弃」与「坏帧」。
fn is_vdfs_bus_frame(frame: &PluginFrame) -> bool {
    let PluginFrame::Data(v) = frame else {
        return false;
    };
    v.get("data")
        .and_then(|bus| bus.get("kind"))
        .and_then(Value::as_str)
        == Some(EVENT_BUS_KIND_VDFS)
}

pub struct SymbioClient {
    host: Arc<RuntimeHost>,
    /// `vdfs` 频道的下行帧（见 [`Frame`]）
    events: mpsc::UnboundedReceiver<Frame>,
    /// 当前会话 id
    pub agent_id: String,
    /// 会话工作目录（绝对路径字符串）
    pub workdir: String,
    /// Model Provider id；None = 用系统目录配置的默认 Provider
    pub provider: Option<String>,
    /// 会话运行模式
    pub mode: String,
    /// 可选 Agent 绑定
    pub agent_profile: Option<String>,
    /// VDFS 根地址（启动期经 `vdfs/root` 取回；会话地址从它往下拼）
    root_addr: String,
    /// 本机传输读数（进程内诊断；见 `transport_metrics`）
    metrics: Arc<TransportMetrics>,
    /// 本端运行选项自上次 `ensure_agent` 以来变过 —— 置位则**下一次发送前**
    /// 先补写会话 metadata。见 `switch_provider`。
    ///
    /// 只在「改选项」这条路上置位：启动期与 `switch_agent` 各自已落库一次，
    /// 故初值为 `false`。若初值为 `true`，REPL 的第一轮发送就会凭空多出一趟写入。
    options_dirty: bool,
}

impl SymbioClient {
    /// 启动进程内插件树并订阅事件总线。
    ///
    /// `homedir` 通过 `SYMBIO_HOMEDIR` 环境变量注入 —— 这是 `home` 插件的
    /// `HomedirRegistry` 的最高优先级来源（高于 `~/.symbio_bootstrap` 与默认
    /// `~/.symbio`），因此必须在 `home` 首次读取它之前设置。插件树构造期就会读它
    /// （home 读 `<homedir>/PLUGIN.yml`，并把目录经 `PLUGIN_DIR` 传给子插件），
    /// 所以这里是"最早一刻"。
    pub async fn start(
        homedir: &Path,
        workdir: &Path,
        agent: Option<String>,
        provider: Option<String>,
        mode: String,
        agent_profile: Option<String>,
    ) -> Result<Self, String> {
        std::env::set_var("SYMBIO_HOMEDIR", homedir);
        std::fs::create_dir_all(homedir)
            .map_err(|e| format!("创建系统目录失败 {}: {e}", homedir.display()))?;

        let host = RuntimeHost::create(symbio::init::root_factory()).await?;

        // **一条**下行通道：事件总线的 `vdfs` 频道（消息 + 会话运行态 + 资源信号）。
        //
        // 与前端同构（`services/eventBus.ts` 的 `subscribe({ kind: 'vdfs' })`）。
        // 单一订阅连接 = 单一 FIFO：后端在「清在途 → 复位 is_working」**之后**才发
        // 运行态帧，因此「会话离开 working」蕴含本轮全部消息帧已在它之前落地——
        // 顺序由通道给，不需要流内序号，也不需要跨通道推理。
        //
        // 后端**广播**给全部订阅者，归属由信封的 `path` 给出（`<根>/agent/<aid>/…`）：
        // 订阅一次覆盖所有会话，切会话不必重连。
        let mut stream = host.subscribe().await?;

        // 一个转发任务：解包后送进无界通道，主逻辑只面对 [`Frame`]。
        // 指标与它共享一份句柄：帧分类在入口记一次，两个消费路径（ask / 心跳）都不重复记。
        let metrics = Arc::new(TransportMetrics::default());
        let forward_metrics = Arc::clone(&metrics);
        let (tx, events) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(frame) = stream.rx.recv().await {
                let Some(f) = bus_frame_of(frame, &forward_metrics) else {
                    continue;
                };
                if tx.send(f).is_err() {
                    break;
                }
            }
        });

        let workdir = workdir.to_string_lossy().to_string();
        let agent_id = agent.unwrap_or_else(|| gen_id("cli"));

        let mut client = Self {
            host,
            events,
            agent_id,
            workdir,
            provider,
            mode,
            agent_profile,
            root_addr: String::new(),
            metrics,
            options_dirty: false,
        };
        // 会话初始化要往 `<根>/agent/<id>` 写，因此先把根地址取回来。
        // 根叫什么**归 vdfs 插件**（`fs::VDFS_ADDR_ROOT`），使用方不写死——
        // 与前端同款：启动期问一次，之后一律从父地址往下拼。
        client.root_addr = client.fetch_root_addr().await?;
        // 选项会话化：provider / mode / risk 落在会话 metadata 上。
        // 这里已随会话创建写过一次，故 `options_dirty` 初值为 `false`。
        client.ensure_agent().await?;
        Ok(client)
    }

    /// 取 VDFS 根地址（`vdfs/root` 是唯一「不给地址」的入口）。
    async fn fetch_root_addr(&self) -> Result<String, String> {
        let resp = self
            .route(
                symbio_plugin_api::PLUGIN_ID_VDFS,
                symbio_plugin_api::vdfs_root::ACTION_KEY,
                json!({}),
                None,
                None,
            )
            .await?;
        resp.get("path")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .ok_or_else(|| format!("vdfs.root 未返回根地址：{resp}"))
    }

    /// 路由一次调用。`payload` 走进程内强类型通道（零拷贝），
    /// 因此无需为这些请求类型实现 Serialize。
    ///
    /// 新调用信封：`path` 是 route 路径（vdfs 调用为 `vdfs/<地址>`），`action` 是
    /// metadata 上的动作标识（契约类型的 `ACTION_KEY`；无载荷路由传空串即不落标记）。
    /// `addr` 是本次调用针对的**节点地址**（仅 vdfs 有）。留痕带上它是为了让
    /// 「同一个动作上到底做了哪一件事」在 stderr 里可分辨——`vdfs.write` 同时承担
    /// 「写会话 metadata」与「写收件箱」，只有动作名的痕迹会把两者算成一件。
    async fn route<T: serde::Serialize>(
        &self,
        path: &str,
        action: &str,
        payload: T,
        aid: Option<&str>,
        addr: Option<&str>,
    ) -> Result<Value, String> {
        let label = if action.is_empty() { path } else { action };
        if route_log_enabled() {
            match addr {
                Some(a) => eprintln!("[route] {label} {a}"),
                None => eprintln!("[route] {label}"),
            }
        }
        self.metrics.note_route_call(label);
        let payload = serde_json::to_value(payload).map_err(|error| {
            self.metrics.note_route_error(label);
            format!("构造 {label} 载荷失败: {error}")
        })?;
        let mut metadata = serde_json::Map::new();
        metadata.insert(symbio_plugin_api::PLUGIN_PATH_KEY.to_string(), json!(path));
        if !action.is_empty() {
            metadata.insert(
                symbio_plugin_api::PLUGIN_ACTION_KEY.to_string(),
                json!(action),
            );
        }
        metadata.insert(WORKDIR.name().to_string(), json!(self.workdir));
        if let Some(aid) = aid {
            // 客户端只报「这次请求跑在哪个会话地址上」这一个字段：值是**完整地址**。
            // 地址代数经共享的门面拼装（段名取部署身份），客户端不写字面量。
            metadata.insert(
                symbio_platform::sdk::agent::AGENT_URI_FIELD.to_string(),
                json!(symbio_plugin_api::join_addr(
                    symbio_plugin_api::VAP_SCHEME,
                    &format!("{}/{}", symbio_platform::deploy::PLUGIN_ID_AGENT, aid)
                )),
            );
        }
        let reply = self
            .host
            .invoke(PluginMessageWire {
                metadata: Value::Object(metadata),
                payload,
            })
            .await
            .map_err(|error| {
                self.metrics.note_route_error(label);
                format!("{label} 调用失败: {error}")
            })?;
        reply.get::<Value>().map_err(|error| {
            self.metrics.note_route_error(label);
            format!("{label} 响应解析失败: {error}")
        })
    }

    /// 把会话元数据写入存储（workdir / provider / mode / risk_level）。
    ///
    /// 这些字段是后端 `resolve_agent_params` 的回退来源：会话一旦绑定，
    /// 后续每次发送都不必重复携带（前端也正是这么做的）。
    /// `--workdir` 等 REPL 内改动后需重新调用一次使其落库。
    ///
    /// ## 一次 `vdfs.write` 就是 upsert（旧 `agent/update` 的全部职责）
    ///
    /// 写的是**具名目标** `<根>/agent/<id>`（route = `vdfs/<根>/agent/<id>`，
    /// 动作 `vdfs.write`）且带 `create` 意图，而 VDFS 对这两件事
    /// 的约定正好覆盖旧路由的两种情形（见 `vdfs_write::Request` 的 `create` 位表）：
    ///
    /// - 目标不存在 ⇒ **就地创建**，地址末段就是会话 id —— 这正是 CLI 需要的
    ///   「客户端指定会话 id」；
    /// - 目标已存在 ⇒ 覆盖（浅合并 metadata），`created = false`。
    ///
    /// 因此「新建会话」与「改元数据」是**同一次调用**，不需要先 `stat` 再决定
    /// 写还是建——那条多出来的往返（以及随之而来的竞态）正是旧路由存在的理由，
    /// 现在由 VDFS 的通用语义承担，专用路由已整体退役。
    ///
    /// `switch_agent` 因此也不必区分「切到已有」与「切到新的」：改完 id 重新调用
    /// 本方法即可（`/agent <ID>` 与 `--agent <ID>` 都是「打开或新建」）。
    pub async fn ensure_agent(&self) -> Result<(), String> {
        let mut metadata = serde_json::Map::new();
        metadata.insert("workdir".to_string(), json!(self.workdir));
        metadata.insert("mode".to_string(), json!(self.mode));
        metadata.insert("risk_level".to_string(), json!("medium"));
        if let Some(p) = &self.provider {
            metadata.insert("provider_id".to_string(), json!(p));
        }
        if let Some(a) = &self.agent_profile {
            metadata.insert("agent_id".to_string(), json!(a));
        }

        // 地址拼接只走一份规则（`join_addr`）：根可以是路径段或方案前缀。
        let addr = symbio_plugin_api::join_addr(
            &self.root_addr,
            &format!("{AGENT_SEG}/{}", self.agent_id),
        );
        let resp = self
            .route(
                &format!("vdfs/{addr}"),
                symbio_plugin_api::vdfs_write::Request::ACTION_KEY,
                json!({
                    "content": {
                        "create": true,
                        // 内容体是会话写入的两种字段之一（`metadata` / `title`）——
                        // 与前端选项栏、后端 provider 同一种信封形状
                        "text": json!({ "metadata": Value::Object(metadata) }).to_string(),
                    }
                }),
                None,
                Some(&addr),
            )
            .await?;
        // 失败经数据载荷回传（`{"error": …}`），不表现为传输错误——照实报出来，
        // 否则会退化成「响应解析失败」这种看不出原因的消息。
        if let Some(err) = resp.get("error").and_then(Value::as_str) {
            if !err.is_empty() {
                self.metrics.note_error_payload();
                return Err(format!("会话初始化未成功: {err}"));
            }
        }
        Ok(())
    }

    /// 切会话：更新 id 并重新写入元数据。
    ///
    /// 不需要「换闸门」——订阅是**全会话广播**（归属由信封的 `path` 给出），
    /// 一次订阅覆盖所有会话。切会话因此只剩「改 id + 落元数据」两件事。
    pub async fn switch_agent(&mut self, agent_id: String) -> Result<(), String> {
        self.agent_id = agent_id;
        // 新会话的元数据可能与本端选项不同，落一次并清脏标记
        self.ensure_agent().await?;
        self.options_dirty = false;
        Ok(())
    }

    /// 切换 Provider（下次发送即生效，无需重建连接）。
    ///
    /// 落库推迟到**下一次发送**（`ask` 见 `options_dirty`）：`provider_id` 描述的是
    /// **会话级事实**（这个会话用哪个 provider），
    /// 它的落点是会话 metadata，不是某条消息的写体。置脏而不是立刻写，是为了让
    /// 「开着 REPL 连续切几次」只落最后一次。
    pub fn switch_provider(&mut self, provider: Option<String>) {
        self.provider = provider;
        self.options_dirty = true;
    }

    /// 丢弃本轮开始前残留的事件，避免上一轮的补丁被重复渲染。
    fn drain_stale(&mut self) {
        while self.events.try_recv().is_ok() {}
    }

    /// 发送一条用户消息，并把本轮响应流实时渲染到终端。
    ///
    /// ## 两类变更各司其职（同一条订阅、单一 FIFO）
    ///
    /// 会话是**容器**，其下是若干**并列的集合**（消息 / 子会话 / 记忆 / 工作目录，
    /// 后续还会有任务列表、请求队列……），地址形状统一为 `<aid>/<集合段>/<项 id>`，
    /// **身份就是地址末段**：
    ///
    /// - **消息**（落点 = 那条消息节点自身 `<aid>/message/<mid>`）：`data` 就是那条
    ///   [`ChatNode`]，正文按**字段语义**交渲染器——`delta` 追加、
    ///   `content` 整条替换、`status = removed` 删除，不需要任何折算。
    /// - **会话运行态**（落点 = 会话节点自身 `<aid>`）：**本轮结束的唯一判据**，见下。
    ///
    /// 同一条订阅是**必要条件**：订阅连接是单一 FIFO，后端在「清在途 → 复位
    /// `is_working`」**之后**才发运行态帧，因此「会话离开 working」蕴含本轮
    /// 全部消息帧已交到渲染器手上——顺序是通道给的，不是调度巧合。
    ///
    /// ## 为什么结束判据只能看会话节点
    ///
    /// 一轮请求里模型会多次定格根 Turn 节点（每个工具轮次一次），所以「Turn
    /// 到达终态」只说明**这一轮模型输出**结束，不说明整轮请求结束。真正的终态
    /// 在会话节点上：`status` 离开 `working` 即整轮结束，结局从 `attributes` 读
    /// ——`outcome == aborted` 是中止，`error` 非空是失败。
    ///
    /// 状态是节点的属性，而运行态变更携带**全量节点视图**（幂等、与顺序无关），
    /// 因此丢一帧不会让 CLI 卡在「处理中」——下一帧就把它纠了回来。
    pub async fn ask(&mut self, text: &str, r: &mut Renderer) -> Result<(), String> {
        self.drain_stale();
        r.begin_turn();
        self.metrics.note_round();

        // 本端选项自上次落库以来变过，才先把它们落成会话 metadata。
        //
        // `agent/chat/send` 已随输入面双轨退役，
        // 收件箱写入面**不承载运行选项**。从前「随请求携带 provider / mode /
        // risk」的语义因此改走会话 metadata——而 metadata 本就是这三项的**唯一**写入
        // 落点（ 理由 1：同一件会话级事实有两个 owner 正是双轨期的病）。
        // 从前那条注释写的「即便会话元数据被外部改写，本次发送依然生效」是**刻意**的
        // 调用级覆盖意图；它没有被否决，否决的是把它寄托在消息写体上——覆盖仍在下一次
        // 发送前生效（本段就是），只是落点是会话而不是消息。
        //
        // 于是「改了就落、没改不落」：`ensure_agent` 是同一次相对帧下的 **upsert**，
        // 而每轮都写一遍只会让一轮对话多出一趟与内容无关的写入。
        //
        // 启动期与切会话时已各落一次（见 `connect` / `switch_agent`），故初值为
        // `false`；REPL 内改选项（`switch_provider`）把它置脏。
        if self.options_dirty {
            self.ensure_agent().await?;
            self.options_dirty = false;
        }

        let inbox_addr = symbio_plugin_api::join_addr(&self.agent_addr(), "inbox");
        let resp = self
            .route(
                &format!("vdfs/{inbox_addr}"),
                symbio_plugin_api::vdfs_write::Request::ACTION_KEY,
                json!({
                    "content": {
                        // 正文是**纯文本**：`parse_inbox_message` 的判别式是「不以 `{` 开头」
                        // ⇒ 整段就是消息正文，身份与缺省由 provider 一侧补齐（ 决策 1）。
                        "text": text,
                    }
                }),
                None,
                Some(&inbox_addr),
            )
            .await?;
        // 失败经数据载荷回传（`{"error": …}`），不表现为传输错误——照实报出来，
        // 否则会退化成「响应解析失败」这种看不出原因的消息。
        if let Some(err) = resp.get("error").and_then(Value::as_str) {
            if !err.is_empty() {
                self.metrics.note_error_payload();
                return Err(format!("消息入队未成功: {err}"));
            }
        }

        // 收件箱写路径在 worker 内自行开轮、收轮并投影；CLI 只等事件总线的会话状态收敛，
        // 不在控制面打开同一会话的 WAL（那会与 worker 的写者令牌冲突）。

        // 本轮的业务错误（失败结局的 `error`）。**不预置初值**：循环的每个出口都在
        // 赋值之后 `break`，预置一个 `None` 只会是"赋值了但没人读"的死写。
        let business_error: Option<String>;
        // 上一帧的会话运行态：状态提示只在**迁移**上报（否则一次轮次要喊两遍「处理中」）
        let mut last_status: Option<String> = None;

        loop {
            let next = tokio::time::timeout(ROUND_TIMEOUT, self.events.recv())
                .await
                .map_err(|_| {
                    self.metrics.note_timeout();
                    "等待模型响应超时".to_string()
                })?;
            let Some(frame) = next else {
                return Err("下行连接已关闭".to_string());
            };

            match frame {
                // 后端明示「你可能漏了变更」。
                //
                // 消息正文已打印、不可回收，但**运行态可恢复**——它是一次 `stat`
                // 就能取回的当前值。少了这一步，「漏掉收尾帧」就退化成静默挂起：
                // 会话早已结束，CLI 却一直等到 `ROUND_TIMEOUT` 才报错。
                // 回读一次是**有代价的**，因此它只挂在「后端明示漏帧」这个信号上，
                // 而不是挂在每一帧无载荷的会话变更上（见 `agent_state_of_change`）。
                Frame::Resync => {
                    r.warn("⚠ vdfs 频道背压（后端已重同步），本轮输出可能不完整");
                    if let Some(node) = self.stat_node(&self.agent_addr()).await {
                        if let Some(outcome) = Self::round_end_of(&node) {
                            if node.attributes.get("outcome").and_then(Value::as_str)
                                == Some(OUTCOME_ABORTED)
                            {
                                r.on_abort();
                            }
                            business_error = outcome.err();
                            break;
                        }
                    }
                }
                Frame::Change(change) => {
                    if route_log_enabled() {
                        eprintln!(
                            "[frame] path={:?} data={}",
                            change.path,
                            if change.data.is_some() {
                                "some"
                            } else {
                                "none"
                            }
                        );
                    }
                    // ── 会话运行态：本轮结束的唯一判据 ──
                    // 归属过滤在 `agent_state_of_change` 里按地址完成（`scope`）。
                    if let Some((_sid, node)) = self
                        .agent_state_of_change(&change, Some(&self.agent_id))
                        .await
                    {
                        if node.status == VDFS_STATUS_WORKING {
                            // 只在**迁移**上报一次：运行态是节点属性，同一次「开始工作」
                            // 可能因告警等原因重复下发同一份视图（视图幂等，重复无害）。
                            if last_status.as_deref() != Some(node.status.as_str()) {
                                r.on_status(&node.status);
                            }
                            last_status = Some(node.status.clone());
                            continue;
                        }
                        // 离开 `working` = 本轮结束（中止 / 失败 / 正常收尾三种结局之一，
                        // 由 `outcome` 区分）。此刻本轮全部消息帧**已在它之前落地**——
                        // 单一订阅 FIFO 给出的保证，不是调度巧合。
                        //
                        // 但**先得见过本轮的 `working`**：状态视图会因收尾 / 告警重复
                        // 下发同一份（584 行的幂等假设只对 working 做了）。下一轮 `ask`
                        // 的 `last_status` 还是 `None`，若把上一轮遗留的终态帧当成这轮的
                        // 结束，就会在正文帧之前返回——t4 的 WAL 已有第二轮终答，stdout
                        // 却只有第一轮。Resync 分支不设此限：它靠 `stat` 回读当前状态，
                        // 本来就是漏帧的兜底。
                        if last_status.as_deref() != Some(VDFS_STATUS_WORKING) {
                            continue;
                        }
                        if node.attributes.get("outcome").and_then(Value::as_str)
                            == Some(OUTCOME_ABORTED)
                        {
                            r.on_abort();
                        }
                        business_error = Self::round_end_of(&node).and_then(Result::err);
                        break;
                    }
                    // ── 消息：`data` 就是那条 ChatNode，按字段落地 ──
                    if let Some((aid, message)) = Self::message_of_change(&change) {
                        if aid == self.agent_id {
                            // `delta` 追加 / `content` 整条替换 / `status = removed`
                            // 删除，全在 `on_message` 里按字段落地。
                            r.on_message(&message);
                        }
                    }
                    // 其余资源信号（记忆 / 工作目录 / 插件…）与本轮渲染无关，丢弃。
                }
            }
        }

        r.end_turn();
        match business_error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// 从一条变更中解出**会话运行态**：`(aid, node)`。
    ///
    /// 落点判定：`path` 恰为 `<根>/agent/<aid>`（会话节点自身，后面没有更多段）。
    /// 集合项（`<aid>/<集合段>/<项 id>`）与集合目录都不算——会话节点与它下面的
    /// 东西是两类地址。
    ///
    /// `scope` 决定**认哪些会话**，且这一步只看地址、不看载荷：
    /// - `Some(aid)` ⇒ 只要这一个。不归我的帧**零成本丢弃**。
    /// - `None` ⇒ 认任何会话（心跳守护模式要观察所有会话）。
    ///
    /// ## 无载荷 ⇒ 直接丢弃
    ///
    /// 运行态变更**恒带**全量节点视图（与 `stat` 同源构造），所以「无载荷」只有
    /// 两种来源，而它们都**不需要**回读：
    ///
    /// | 无载荷的来源 | 回读的结果 |
    /// |---|---|
    /// | 资源信号（标题 / metadata / 创建，见 `symbio_platform::sdk::vdfs::changes::vdfs_notify_change`） | 会话还在，`status` 没变 ⇒ 空转 |
    /// | `emit_agent_state` 取不到视图（**唯一原因**：会话已不在） | `stat` 同样 `NotFound` ⇒ 仍然丢弃 |
    ///
    /// 也就是说：那次回读**永远改变不了结论**，却是一笔真实请求——实测每会话一次
    /// （首个用户消息落盘后的自动命名），心跳守护模式下还是「每个会话各一次」。
    /// 兜底改挂在 [`Frame::Resync`] 上：后端**明示**可能漏帧时才回读一次，那才是
    /// 真正需要「重读作用域」的时刻。
    pub async fn agent_state_of_change(
        &self,
        change: &VdfsChange,
        scope: Option<&str>,
    ) -> Option<(String, VdfsNode)> {
        // 前缀同样走 `join_addr`：方案根后不另加斜杠，路径根后需要一段边界。
        let prefix = format!(
            "{}/",
            symbio_plugin_api::join_addr(&self.root_addr, AGENT_SEG)
        );
        let rest = change.path.strip_prefix(&prefix)?;
        let mut segs = rest.split('/');
        let aid = segs.next()?;
        if aid.is_empty() || segs.next().is_some() {
            return None; // 更深层级（集合目录 / 集合项）不是会话节点自身
        }
        if scope.is_some_and(|want| want != aid) {
            return None; // 不归我：地址已足够回答
        }
        let node = serde_json::from_value::<VdfsNode>(change.data.clone()?).ok()?;
        Some((aid.to_string(), node))
    }

    /// 会话节点自身的地址（`<根>/agent/<aid>`）。
    fn agent_addr(&self) -> String {
        symbio_plugin_api::join_addr(&self.root_addr, &format!("{AGENT_SEG}/{}", self.agent_id))
    }

    /// 会话节点视图 → **本轮是否结束**。
    ///
    /// - `None` ⇒ 仍在 `working`（继续等）；
    /// - `Some(Ok(()))` ⇒ 正常 / 中止收尾；
    /// - `Some(Err(e))` ⇒ 以错误结束（`e` 取节点上的 `error`，缺省给一句通用说明）。
    ///
    /// 收成一处是因为它有**两个**触发点：实时面上的收尾帧，与 `Frame::Resync`
    /// 之后的那次回读。两处各写一遍「什么算结束」正是最容易分叉的写法。
    fn round_end_of(node: &VdfsNode) -> Option<Result<(), String>> {
        if node.status == VDFS_STATUS_WORKING {
            return None;
        }
        if node.status != VDFS_STATUS_FAILED {
            return Some(Ok(()));
        }
        Some(Err(node
            .attributes
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| "本轮以错误结束".to_string())))
    }

    /// 从一条变更中解出**消息**：`(aid, ChatNode)`。
    ///
    /// 落点判定：`path` 是那条消息**节点自身** `<根>/agent/<aid>/message/<mid>`——
    /// 形状 `<aid>/<集合段>/<项 id>`，**身份在地址末段**。早先落点是消息**目录**
    /// 而身份在 `data.id`：那样 `path` 的含义随帧类型漂移，消费端必须反推地址，
    /// 且无法推广到第二类集合。无载荷 / 解析失败 ⇒ `None`（资源信号不归消息面管）。
    pub fn message_of_change(change: &VdfsChange) -> Option<(String, ChatNode)> {
        let marker = format!("/{AGENT_SEG}/");
        let rest = change.path.split_once(marker.as_str())?.1;
        let mut segs = rest.split('/');
        let aid = segs.next()?;
        if aid.is_empty() || segs.next()? != MESSAGES_SEG {
            return None;
        }
        // 身份在地址末段：恰为 `<aid>/message/<mid>` 三段，不能再深。
        let mid = segs.next()?;
        if mid.is_empty() || segs.next().is_some() {
            return None;
        }
        let mut message = serde_json::from_value::<ChatNode>(change.data.clone()?).ok()?;
        // 地址即身份（载荷里的 `id` 只是同一事实的复述，以地址为准）。
        message.id = mid.to_string();
        Some((aid.to_string(), message))
    }

    /// 回读一个节点的当前视图（`vdfs.stat`：route = `vdfs/<地址>`，key-only 动作）。
    async fn stat_node(&self, addr: &str) -> Option<VdfsNode> {
        let resp = self
            .route(
                &format!("vdfs/{addr}"),
                symbio_plugin_api::vdfs_stat::ACTION_KEY,
                json!({}),
                None,
                Some(addr),
            )
            .await
            .ok()?;
        serde_json::from_value::<VdfsNode>(resp).ok()
    }

    /// 读取下一条下行帧（心跳守护模式用）。
    ///
    /// 心跳触发的会话与普通对话走同一套编排与发布，守护进程在这里消费即可观察到
    /// 无人值守轮次。守护模式只关心会话运行态（会话叶子上的变更），消息帧在此被
    /// 丢弃——但它**必须被取走**：不取就会把订阅通道塞满（满了后端补 resync，
    /// 代价是消费端整份重读）。返回 `None` 表示下行连接已关闭。
    pub async fn next_frame(&mut self) -> Option<Frame> {
        self.events.recv().await
    }

    /// 查询当前 Provider（用于 REPL 的 `/provider` 状态显示）。
    pub fn provider_label(&self) -> String {
        self.provider
            .clone()
            .unwrap_or_else(|| "default（系统目录配置）".to_string())
    }

    /// `/transport`：把本机传输读数打到 stderr。只读本端计数，不触发任何路由调用。
    pub fn print_transport_metrics(&self) {
        eprint!("{}", self.metrics.snapshot().render());
    }

    /// 全局收尾：先停会话 worker，再对整棵插件树发一次
    /// `stop(PluginStopReason::Shutdown)`。调用点 = `main` 的**唯一出口**。
    ///
    /// `SYMBIO_ROUTE_LOG=1` 时顺带打一次传输读数：非交互 / 管道模式没有 REPL，
    /// 这是拿到同一组诊断数的唯一出口（stdout 仍只含正文）。
    pub async fn shutdown(&self) {
        if route_log_enabled() {
            self.print_transport_metrics();
        }
        if let Err(e) = self.host.shutdown().await {
            eprintln!("收尾运行时失败: {e}");
        }
    }

    /// 读当前会话的读数并打到 stderr（REPL 的 `/stats`）。
    ///
    /// ## 本方法是**渲染器**，不是统计器
    ///
    /// 它只做三件事：调 `agent/stats`、取响应里的 `panel` 描述（
    /// `symbio_platform::kernel::present::ReadingPanel`——与浏览器前端的 `ReadingPanel` 组件吃的是
    /// **同一份**）、按终端排版打出来。**没有任何一个数的含义在这里**：标签、
    /// 单位、精度、语气全由后端排好。
    ///
    /// 这正是「两个前端都是渲染器」的落点：换一个产者（成本、记忆、任何只读
    /// 路由）本方法零改动，浏览器前端同样零改动。
    pub async fn print_stats(&self) -> Result<(), String> {
        let resp = self
            // plugin-entry-allow E-003: CLI 是对外前端（同浏览器面），读数命令直接点名后端路由，非插件间调用
            .route("agent/stats", "", json!({}), Some(&self.agent_id), None)
            .await?;
        let panel: ReadingPanel =
            serde_json::from_value(resp.get("panel").cloned().ok_or_else(|| {
                "agent/stats 响应里没有 panel 字段（后端形状变了？）".to_string()
            })?)
            .map_err(|e| format!("读取读数面板失败: {e}"))?;

        eprintln!("── {} ──", panel.title);
        if let Some(sub) = panel.subtitle.as_deref() {
            eprintln!("   {sub}");
        }
        for sec in &panel.sections {
            if let Some(t) = sec.title.as_deref() {
                eprintln!(" [{t}]");
            }
            for row in &sec.rows {
                // 需留意的行加前缀标记；含义不进来，只按 tone 换符号。
                let mark = match row.tone {
                    ReadingTone::Warn => "! ",
                    ReadingTone::Normal => "  ",
                };
                eprintln!("{mark}{}：{}", row.label, row.value);
                if let Some(hint) = row.hint.as_deref() {
                    eprintln!("    ↳ {hint}");
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "client.test.rs"]
mod tests;
