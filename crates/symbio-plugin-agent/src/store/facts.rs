//! 事实源端口与它的**投影值**（会话存储的实现段之二）。
//!
//! 分在这里的判据是「这一段错了谁会红」：本文件出错，红的是**读到的事实**——
//! 句柄拿不到（写点当场报真失败）、运行态投影读到旧值（上一轮结局说错话）、
//! 召回漏掉会话（记忆视图少一块）。这与「目录长什么样」（`layout`：错了红的是
//! 会话读不出来 / 整份写坏 / 清单少项）和「条目怎么读写删」（`super`）是三批
//! 不同的观众；混在一处时，一次布局改动会顺手碰坏投影，反之亦然。
//!
//! 三件事的形状（
//! ）：
//!
//! - **句柄只发给引擎写点**，且进程内按会话构造一次（「一写者」，见
//!   `AgentStore::facts` 的文档）；
//! - **读方拿值面**：`fact_source` 交的是契约事实源；跨会话的读经
//!   `recall_snapshots` / `deep_snapshots` 交 `Vec<Event>`，不交路径、不交句柄；
//! - **跨会话的读要预算**：`recall_snapshots` 的名额与字节上限是本文件末尾那几个常量。

use std::collections::BTreeMap;

use serde_json::Value;
use symbio_platform::kernel::event::{Entity, Verb};
use symbio_platform::kernel::store::AppendError;

use super::*;
use symbio_platform::kernel::decl::ring::Gap;
use symbio_platform::kernel::decl::Frozen;

/// 打开事实源并挂装配期冻结表。
///
/// **装载期缺口是硬错**：不许降级成「没有冻结表也照开」——那样写闸会退到
/// 共享词汇面，环的协议事实被 `OffGrid` 静默拒收，工具会重复派发、债务永不收束
/// （t46 的停摆链）。缺口在打开之前换成 `Err`，调用方按会话打不开处理。
pub(super) fn open_fact_store(
    wal: &std::path::Path,
    sealed: Result<Arc<Frozen>, Vec<Gap>>,
) -> Result<EventWalStore, String> {
    let frozen = sealed.map_err(|gaps| {
        // 硬错也要**被人看见**：CLI 没有 tracing 订阅器，宏会退回 `eprintln!`；
        // App 走 tracing。缺口名随正文一起落日志，不只在返回的 `Err` 里。
        let why = format!(
            "声明表装载失败（{} 条缺口），拒绝打开事实源：{gaps:?}",
            gaps.len()
        );
        symbio_plugin_api::plugin_error!("agent", "[Decl] {}", why);
        why
    })?;
    let store =
        EventWalStore::open(wal).map_err(|e| format!("事实源打不开（{}）：{e}", wal.display()))?;
    Ok(store.with_declarations(frozen))
}

impl AgentStore {
    /// 开面播种：把部署级**已裁决**的 `verdict.asserted` 复制进本会话事实流。
    ///
    /// 只在会话尚无事实（`head() == 0`）时执行一次——这是「开面时一致」的全部含义；
    /// 开面之后才被撤销的主体在本会话内仍能动，运行期**不追发**（已知缺口）。
    ///
    /// 跨会话索引只出现在这里（裁决四）：`deep_snapshots` 是既有的部署级读，交的
    /// 是值不交路径；`DriveTarget` / `PortExecContext` / 执行体一概看不到它。
    ///
    /// 复制走 `Store::append` 直落 WAL，不经 `FactSource::append`：播种**不踢驱动**，
    /// 也不参与义务环的 owes / settled（本会话的第一条业务事实落地时才开轮）。
    pub(crate) fn seed_open_verdicts(&self, agent_id: &str) -> Result<(), String> {
        let Some(wal) = self.facts(agent_id)? else {
            return Ok(());
        };
        if Store::head(&*wal).value() != 0 {
            return Ok(());
        }
        for source in deployment_verdicts(&self.deep_snapshots()) {
            let source_seq = source.seq.map(|seq| seq.value()).unwrap_or(0);
            let mut payload = source.payload.clone();
            if let Value::Object(map) = &mut payload {
                // 审计对账点：`produced_by` 保留原引用，载荷里的 `source_seq` 指向
                // 被复制事实的号——不新增信封字段（裁决三）。
                map.insert("source_seq".to_string(), Value::from(source_seq));
            }
            let mut seeded = Event::pending(
                source.event_id.clone(),
                source.kind.clone(),
                source.entity,
                source.verb,
                source.actor.clone(),
            );
            seeded.payload = payload;
            seeded.produced_by = source.produced_by;
            seeded.cost_ms = source.cost_ms;
            match Store::append(&*wal, seeded) {
                Ok(_) | Err(AppendError::Duplicate) => {}
                Err(err) => {
                    return Err(format!("开面播种失败（{}）：{err:?}", source.event_id));
                }
            }
        }
        Ok(())
    }

    /// 该会话的**唯一事实源句柄**；会话目录不存在 ⇒ `None`。
    ///
    /// 进程内按会话构造一次并缓存：所有引擎写方共享同一实例，`head` 只有一份、
    /// 内部写锁也只有一把。第二个 `WalStore::open` 不存在——这正是
    /// [DE-001 §5](../../../../docs/003-design/001-核心架构.md "DE-001-核心架构")
    /// 的「单写者」。跨进程写者令牌仍由 `WalStore` 自己守（旁挂锁文件）。
    ///
    /// **只发给引擎写点**：能力面拿到的是事实的值（读）或待落的值（写），
    /// 不是这个句柄（ §1）。
    ///
    /// `Ok(None)` = 没有事实源（会话目录不存在）；`Err` = 目录在、事实源
    /// **打不开**——后者是真正的失败，调用方不得当成「没有事实源」静默跳过。
    pub(crate) fn facts(&self, agent_id: &str) -> Result<Option<Arc<EventWalStore>>, String> {
        let mut cache = self.facts.lock().expect("会话事实源表锁中毒");
        if let Some(store) = cache.get(agent_id) {
            return Ok(Some(store.clone()));
        }
        let Some(dir) = self.agent_dir(agent_id) else {
            return Ok(None);
        };
        let wal = dir.join(paths::V2_WAL_FILE);
        // 持锁 open：两个并发 `facts` 若各自 open，后插入者可能是不持令牌的
        // 降级实例，把先前的写者顶掉（跨进程锁是进程级独占，不是句柄级）。
        //
        // 装载期缺口是**硬错**：不许降级成「没有冻结表也照开」——那样写闸
        // 会退到共享词汇面，环的协议事实被 `OffGrid` 静默拒收，工具重复派发、债务
        // 永不收束（t46 的停摆链）。缺口在这里换成会话打不开。
        let store = open_fact_store(&wal, symbio_plugin_api::sealed_declarations())?;
        let store = Arc::new(store);
        cache.insert(agent_id.to_string(), store.clone());
        Ok(Some(store))
    }

    /// **开轮写口的补落一步**：把另一个进程寄存的消息变更落进事实源。
    ///
    /// 生产调用点只有一处——`plugin.rs::fact_source`（会话开面 / 开轮写口），在
    /// `seed_open_verdicts` 之后、本轮事实源构造之前。那正是
    /// [`drain_parked`](crate::message_events::drain_parked) 要求的窗口：令牌句柄建立后、
    /// 本轮其它落格之前、读切片之前（turn 号 / 续写锚 / 幂等键都从那份切片折）。
    ///
    /// 只有持令牌的实例才做（[`EventWalStore::is_writer`]）：降级实例补落不掉，还
    /// 会误清对方正在写的半件。事实源打不开仍是**真失败**（与 [`Self::facts`] 同一口径），
    /// 调用方按开轮失败处理。
    pub(crate) fn drain_parked(&self, agent_id: &str) -> Result<(), String> {
        let Some(store) = self.facts(agent_id)? else {
            return Ok(());
        };
        if store.is_writer() {
            crate::message_events::drain_parked(&store, agent_id);
        }
        Ok(())
    }

    /// 读侧事件快照：**不取写者令牌**（[`EventWalStore::open_readonly`]）。
    ///
    /// 读路径若走 [`Self::facts`]，会在「本进程只是读」的场合抢到写者令牌，
    /// 把真正要写的另一个进程降级成 `NotTheWriter`（t49 的恢复轮：读回 CLI 先开、
    /// 写入 CLI 后开，后者落 `user.message` 当场失败）。所以读侧用只读开法。
    ///
    /// 本进程已经持写者实例（缓存命中）时直接用那一份：读到的是同一份内存事实，
    /// 不另开句柄，也不改变「一写者」的进程内约定。
    pub(crate) fn read_events(&self, agent_id: &str) -> Result<Vec<Event>, String> {
        let cached = {
            let cache = self.facts.lock().expect("会话事实源表锁中毒");
            cache.get(agent_id).cloned()
        };
        if let Some(store) = cached {
            return Ok(store.range(Seq::new(0)));
        }
        let Some(dir) = self.agent_dir(agent_id) else {
            return Ok(Vec::new());
        };
        let wal = dir.join(paths::V2_WAL_FILE);
        EventWalStore::open_readonly(&wal)
            .map(|store| store.range(Seq::new(0)))
            .map_err(|e| format!("事实源打不开（{}）：{e}", wal.display()))
    }

    /// 控制面读口的事件快照：保留「会话不存在 ⇒ `None`」与「存在但无 WAL ⇒ `Some([])`」的区别。
    ///
    /// `agent/stats` / `agent/changes` / 会话清单运行态都只需要 `range(0)`，不需要
    /// `FactSource` 上的写口。经 `fact_source_bound` 读会 `open` 写句柄并永久缓存，
    /// 抢在会话 worker 前面持有写者令牌 ⇒ worker 落 `user.message` 收到 `NotTheWriter`。
    pub(crate) fn read_events_opt(&self, agent_id: &str) -> Result<Option<Vec<Event>>, String> {
        if self.agent_dir(agent_id).is_none() {
            return Ok(None);
        }
        self.read_events(agent_id).map(Some)
    }

    /// 本会话的**读方主体**：与开轮写事件的 `actor` 同一取值点（`principal_of`）。
    ///
    /// 召回读侧的可见域收放按它收放——判的是读方、不是写方。会话目录/元数据
    /// 缺失时落 `agent/main`（缺省态）：那与写事件的缺省主体一致，不是第二套口径。
    pub(crate) fn agent_principal(&self, agent_id: &str) -> String {
        let agent_id = self
            .agent_dir(agent_id)
            .and_then(|dir| super::layout::read_agent_id(&dir));
        agent_id
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
            .map(|id| symbio_providers::agent::agent_uri(&id))
            .unwrap_or_else(|| symbio_plugin_api::PRINCIPAL_MAIN.to_string())
    }

    /// 本会话绑定的智能体作用域（metadata 的 `agent_id`）；未绑定 / 空串 ⇒ `None`。
    ///
    /// 能力收集据此展开子树（`agent/<id>/…` 的 prompt rows 与工具）：作用域是
    /// **会话自己的绑定**，不是请求参数，也不由收集器去猜。
    pub(crate) fn agent_agent_scope(&self, agent_id: &str) -> Option<String> {
        self.agent_dir(agent_id)
            .and_then(|dir| super::layout::read_agent_id(&dir))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    /// 按**部署根**绑定的契约事实源：驱动句柄与执行期出口随事实源一起打开。
    ///
    /// 只读调用方走 [`Self::read_events_opt`]（只读快照，不取写者令牌）；开轮写口必须走本方法，
    /// 把本根的驱动实例与真实转写出口绑上——写口自己不做任何进程级反查。
    ///
    /// `supplements` 只由开轮写口传入（批次边界折叠，见
    /// [`AgentFactSource::fold_supplements`](super::fact_source::AgentFactSource)）；
    /// 只读面传 `None`。
    pub(crate) fn fact_source_bound(
        &self,
        agent_key: &str,
        drive: Option<Arc<dyn symbio_platform::sdk::drive::DriveEntry>>,
        sink: symbio_platform::kernel::exec::ExecEventSink,
        supplements: Option<crate::transcript::supplements::SupplementDrain>,
        abort_signal: Arc<
            std::sync::RwLock<Option<symbio_platform::kernel::exec::ExecAbortSignal>>,
        >,
        port_bindings: Option<Arc<symbio_plugin_api::port::PortBindings>>,
    ) -> Result<Option<Arc<dyn symbio_platform::sdk::plugin::fact_source::FactSource>>, String>
    {
        // 会话目录不存在 = 没跑过 = **没有事实源**（缺省态，不是失败）。
        // 只读面（`agent/changes` 等）必须能回答「这个会话还没有 WAL」，
        // 不能把「还没开幕」报成取不到主体。
        let Some(dir) = self.agent_dir(agent_key) else {
            return Ok(None);
        };
        let workdir = super::layout::read_workdir(&dir);
        // 运行参数与 workdir 同一读法：地址写入面不承载运行选项，metadata 是来源。
        let params = super::layout::read_agent_params(&dir);
        // 主体的唯一来源：会话自己的档案名，这里就近转成**主体地址**（authz 的词汇）——
        // 会话即智能体，主体地址就是 `agent/<档案名>`。取不到时原样传 `None`，不回落。
        //
        // 拒绝点不在「打开」而在「落账」：`AgentFactSource::append` 碰到 `@principal`
        // 而主体为 `None` 时显式失败。打开就要求主体会把**只读面**一起判死——
        // 旧会话 / 载体读不到的会话连读数（`agent/stats`、`agent/changes`）都打不开，
        // 而那两条路径根本不落账。
        let agent_principal = super::layout::read_agent_id(&dir).map(|id| {
            // 空串 = 会话没有独立主体 ⇒ 主体就是 `agent/main`（与 `principal_of` 同一口径）。
            let name = if id.trim().is_empty() {
                "main".to_string()
            } else {
                id.trim().to_string()
            };
            symbio_providers::agent::agent_uri(&name)
        });
        Ok(self.facts(agent_key)?.map(|wal| {
            super::fact_source::AgentFactSource::open(
                wal,
                agent_key.to_string(),
                Some(dir),
                workdir,
                agent_principal,
                params,
                self.agent_scope_cell(agent_key),
                self.source_principal_cell(agent_key),
                abort_signal,
                port_bindings,
                drive,
                sink,
                supplements,
            )
        }))
    }

    /// 顶级会话事实源的召回视图（**新近优先**、名额与字节双预算）。
    ///
    /// 召回只扫平级会话（不含嵌套子会话）——范围裁决在
    /// `memory_events::recall_view` 的文档里；
    /// 本函数只负责「枚举 + 按预算开档 + 交值」，可见域过滤仍在读方。
    ///
    /// `own` = 这份事实源是否调用方自己的会话（按目录名比，同一个根下的两层
    /// 派生可能不同形）——`thread_private` 的收放靠它。
    pub(crate) fn recall_snapshots(&self, self_id: &str) -> Vec<FleetSnapshot> {
        let base = &self.base_dir;
        let own_name = paths::safe_id(self_id);
        let mut files: Vec<(std::time::SystemTime, PathBuf, u64)> = Vec::new();
        if let Ok(dir) = std::fs::read_dir(base) {
            for entry in dir.flatten() {
                let dir = entry.path();
                let wal = dir.join(paths::V2_WAL_FILE);
                let Ok(md) = std::fs::metadata(&wal) else {
                    continue;
                };
                if !md.is_file() || md.len() == 0 {
                    continue;
                }
                if md.len() > RECALL_MAX_FILE_BYTES {
                    symbio_plugin_api::plugin_warn!(
                        "agent",
                        "[memory] 召回跳过超大事实源（{} B > 上限 {} B）：{}",
                        md.len(),
                        RECALL_MAX_FILE_BYTES,
                        wal.display()
                    );
                    continue;
                }
                let mtime = md.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                files.push((mtime, wal, md.len()));
            }
        }
        files.sort_by(|a, b| b.0.cmp(&a.0));

        let mut out = Vec::new();
        let mut bytes = 0u64;
        for (i, (_, wal, len)) in files.into_iter().enumerate() {
            if i >= RECALL_MAX_FILES {
                break;
            }
            if bytes > 0 && bytes + len > RECALL_MAX_TOTAL_BYTES {
                break;
            }
            let own = wal
                .parent()
                .and_then(|d| d.file_name())
                .is_some_and(|n| n.to_string_lossy() == own_name);
            match EventWalStore::open_readonly(&wal) {
                Ok(store) => out.push(FleetSnapshot {
                    own,
                    events: store.range(Seq::new(0)),
                }),
                Err(e) => symbio_plugin_api::plugin_warn!(
                    "agent",
                    "[memory] 召回读取失败（{}）：{e}",
                    wal.display()
                ),
            }
            bytes += len;
        }
        out
    }

    /// 部署级全量快照（含嵌套子会话，任意深度）。
    ///
    /// 统计聚合与淘汰覆盖层共用：两者都要求「所有会话」完整，单个事实源打不开
    /// ⇒ 跳过并出声，不因一个坏会话让整列消失。
    pub(crate) fn deep_snapshots(&self) -> Vec<Vec<Event>> {
        let base = &self.base_dir;
        paths::agent_wals_deep(base)
            .into_iter()
            .filter_map(|wal| match EventWalStore::open_readonly(&wal) {
                Ok(store) => Some(store.range(Seq::new(0))),
                Err(e) => {
                    symbio_plugin_api::plugin_warn!(
                        "agent",
                        "[facts] 部署级扫描跳过打不开的事实源（{}）：{e}",
                        wal.display()
                    );
                    None
                }
            })
            .collect()
    }
}

/// 部署级 `verdict.asserted` 的 last-wins 视图：每对 `(subject, capability)` 只留
/// **时刻最后**的一条（`ts` 定序，同刻按 `seq`、`event_id` 定序，保证双跑一致）。
///
/// 认格子而不是名字：`verdict × asserted` 上只有裁决者说过的话；`change` 认不出
/// （含缺失）⇒ 跳过该条，不猜。默认能力与读侧覆盖层同口径（`assign.work`）。
fn deployment_verdicts(snapshots: &[Vec<Event>]) -> Vec<Event> {
    let mut last: BTreeMap<(String, String), Event> = BTreeMap::new();
    for events in snapshots {
        for event in events {
            if event.entity != Entity::Verdict || event.verb != Verb::Asserted {
                continue;
            }
            let Some(subject) = event.payload.get("subject").and_then(Value::as_str) else {
                continue;
            };
            let capability = event
                .payload
                .get("capability")
                .and_then(Value::as_str)
                .unwrap_or(symbio_plugin_api::vocab::CAP_ASSIGN_WORK);
            match event.payload.get("change").and_then(Value::as_str) {
                Some("revoke") | Some("restore") => {}
                _ => continue,
            }
            let key = (subject.to_string(), capability.to_string());
            let order = verdict_order(event);
            let replace = match last.get(&key) {
                None => true,
                Some(current) => verdict_order(current) < order,
            };
            if replace {
                last.insert(key, event.clone());
            }
        }
    }
    last.into_values().collect()
}

/// 跨会话的「最后」只能按时钟比：各会话 `seq` 是各自的号空间，不可互比。
fn verdict_order(event: &Event) -> (i64, u64, &str) {
    (
        event.ts,
        event.seq.map(|seq| seq.value()).unwrap_or(0),
        event.event_id.as_str(),
    )
}

/// 召回扫描预算：最多看几个会话的事实源 / 单文件字节上限 / 总字节上限。
///
/// 超限 ⇒ 不扫并 `plugin_warn` 记一笔——看不见的文件不假装看得见。
/// 预算属于**读成本策略**，枚举属于存储布局，故两者都住在存储层。
pub(crate) const RECALL_MAX_FILES: usize = 16;
pub(crate) const RECALL_MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
pub(crate) const RECALL_MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
// ── panic 面登记（PN-001…003）─────────────────────────────────────────
// 判据与「登记写在代码旁边」的理由见 `store/mod.rs` 末尾同名区块。
// panic-allow crates/symbio-plugin-agent/src/store/facts.rs::facts: std 锁中毒只在持锁期间 panic 时传播，本仓把这些锁当无中毒用（同一条约定）。改成毒后恢复是行为变更，需单独 ADR。
// panic-allow crates/symbio-plugin-agent/src/store/facts.rs::read_events: 同上——同一张会话事实源表锁，读侧只是取缓存句柄；毒后恢复需单独 ADR。
