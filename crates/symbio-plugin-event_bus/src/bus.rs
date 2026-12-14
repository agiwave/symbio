//! 事件总线的**投递实现**：帧日志 + 游标订阅。
//!
//! 本插件是「总线」身份的本体：帧日志（追加 / 环形缓冲 / 分配 `seq`）、连接订阅
//! （游标 + 作用域前缀）、扇出投递与重同步兜底都住这里。机制与协议的权威表述见
//! `docs/003-design/064-事件总线帧日志与游标订阅.md`。
//!
//! sdk 一侧只留线上契约（信封 / `kind` 词表 / 解包对）与发布端口
//! （`EventBusPublisher`），本模块在 crate 根经 `submit_object_creator!` 声明进
//! sdk 端口——发布方只认端口，不认表。

use dashmap::DashMap;
use serde_json::{json, Value};
use std::sync::{Arc, LazyLock, Mutex};
use symbio_plugin_api::event_bus_build_envelope;
use symbio_plugin_api::PluginFrame;
use symbio_plugin_api::{EventBusPublisher, EVENT_BUS_RESYNC_MARKER_TYPE};
use tokio::sync::mpsc;

/// 帧日志的环形缓冲容量：超出后最旧帧被丢弃（游标过期 ⇒ 重同步兜底）。
///
/// 容量取「一条智能体一轮完整回复」的量级：流式正文逐帧增量 + 运行态变更，
/// 2048 帧足以覆盖一轮高频回复而不触发重读。
const LOG_CAPACITY: usize = 2048;

/// 一条已入日志的帧（带单调 `seq`）。
#[derive(Clone)]
struct LogFrame {
    seq: u64,
    frame: PluginFrame,
}

/// 帧日志：单调 `seq` + 环形缓冲。
///
/// 发布端追加帧并分配 `seq`；订阅端按游标取帧。缓冲溢出即「最旧帧被丢弃」，
/// 落后太多的游标因此过期——这不是错误，是重同步兜底的触发条件。
struct FrameLog {
    /// 环形缓冲（按 `seq` 升序）
    frames: Vec<LogFrame>,
    /// 下一个待分配的 `seq`（从 1 起）
    next_seq: u64,
}

impl FrameLog {
    fn new() -> Self {
        Self {
            frames: Vec::new(),
            next_seq: 1,
        }
    }

    /// 追加一帧，返回它的 `seq`。缓冲满时丢弃最旧帧。
    fn append(&mut self, frame: PluginFrame) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.frames.push(LogFrame { seq, frame });
        if self.frames.len() > LOG_CAPACITY {
            let overflow = self.frames.len() - LOG_CAPACITY;
            self.frames.drain(0..overflow);
        }
        seq
    }

    /// 缓冲里最旧帧的 `seq`（空缓冲返回 0 表示「无帧」）。
    fn oldest_seq(&self) -> u64 {
        self.frames.first().map(|f| f.seq).unwrap_or(0)
    }

    /// 取游标之后的全部帧（`cursor` 为 0 表示从头取）。
    fn frames_after(&self, cursor: u64) -> Vec<LogFrame> {
        self.frames
            .iter()
            .filter(|f| f.seq > cursor)
            .cloned()
            .collect()
    }
}

/// 一条订阅连接：游标 + 作用域前缀 + 发送端。
struct Subscriber {
    tx: mpsc::Sender<PluginFrame>,
    /// 已投递到的 `seq`（新连接 = 注册时的日志末尾）
    cursor: u64,
    /// 作用域前缀列表（空 = 不限定，收全部业务帧）
    scopes: Vec<String>,
}

impl Subscriber {
    /// 帧路径是否落在任一作用域内（前缀匹配；空前缀 = 命中）。
    fn matches(&self, path: &str) -> bool {
        if self.scopes.is_empty() {
            return true;
        }
        self.scopes.iter().any(|scope| {
            let scope = scope.trim_end_matches('/');
            scope.is_empty() || path == scope || path.starts_with(&format!("{scope}/"))
        })
    }
}

/// 进程级状态：帧日志 + 订阅表。
struct BusState {
    log: Mutex<FrameLog>,
    subscribers: DashMap<String, Arc<Mutex<Subscriber>>>,
}

static STATE: LazyLock<Arc<BusState>> = LazyLock::new(|| {
    Arc::new(BusState {
        log: Mutex::new(FrameLog::new()),
        subscribers: DashMap::new(),
    })
});

// panic-allow crates/symbio-plugin-event_bus/src/bus.rs::register_subscriber: 进程级帧日志的不变量：锁只在本文件短临界区内持有，中毒即状态已损坏，继续运行只会错投帧。
/// 注册一条订阅连接（`subscribe` 路由建立连接时调用）。
///
/// `scopes` 是作用域前缀列表；空列表 = 不限定（收全部业务帧）。
/// 游标起于注册时的日志末尾：新连接只收此后的帧。
pub(crate) fn register_subscriber(
    connection_id: String,
    tx: mpsc::Sender<PluginFrame>,
    scopes: Vec<String>,
) {
    // 新连接从日志末尾起读：历史帧是「过去的通知」，按它做出现在的判断会
    // 把已经结束的旧状态当成当前结果（子智能体桥的结束判据就踩过这个坑）。
    // 先放开日志锁再写订阅表——发布路径持订阅表读锁期间会取日志锁，
    // 两处倒置会死锁。
    let cursor = STATE.log.lock().unwrap().next_seq.saturating_sub(1);
    STATE.subscribers.insert(
        connection_id,
        Arc::new(Mutex::new(Subscriber { tx, cursor, scopes })),
    );
}

/// 反注册订阅者（连接清理时调用）。
pub(crate) fn unregister_subscriber(connection_id: &str) {
    STATE.subscribers.remove(connection_id);
}

/// 当前订阅数（`ping` 路由用）。
pub(crate) fn subscriber_count() -> usize {
    STATE.subscribers.len()
}

/// 发布端口的实现——[`EventBusPublisher`] 的唯一实现者。
///
/// 无状态（进程级静态），构造廉价，满足 creator 的隐含契约。
pub struct BusPublisher;

impl EventBusPublisher for BusPublisher {
    /// 投递一帧：入帧日志（分配 `seq`），再按游标扇出给全部订阅连接。
    fn publish(&self, kind: &str, principal: Option<&str>, data: Value) {
        let frame = PluginFrame::data(event_bus_build_envelope(kind, principal, data));
        self.publish_frame(frame);
    }

    fn publish_frame(&self, frame: PluginFrame) {
        let kind = match frame
            .value()
            .and_then(|value| value.get("data"))
            .and_then(|bus| bus.get("kind"))
            .and_then(Value::as_str)
        {
            Some(k) => k.to_string(),
            None => return,
        };
        publish_frame(frame, &kind);
    }
}

/// 帧的 VDFS 路径（`system` 等频道无 path）。
fn frame_path(frame: &PluginFrame) -> Option<String> {
    frame
        .value()
        .and_then(|v| v.get("data"))
        .and_then(|bus| bus.get("data"))
        .and_then(|d| d.get("path"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

// panic-allow crates/symbio-plugin-event_bus/src/bus.rs::publish_frame: 同一进程序列的不变量：日志与订阅锁只在本文件短临界区内取用且无固定倒置，中毒即帧序已损坏，继续运行只会静默错投。
/// 投递一条已经成形的总线帧（跨进程事件回灌用）。
///
/// 先入帧日志（分配 `seq`），再对每条连接从其游标起取帧、按作用域过滤后投递。
pub(crate) fn publish_frame(frame: PluginFrame, kind: &str) {
    // 1. 入帧日志，拿到 seq
    let seq = STATE.log.lock().unwrap().append(frame.clone());

    // 2. 对每条连接扇出（先收集再处理，DashMap 迭代期不删除）
    let mut gone: Vec<String> = Vec::new();
    for entry in STATE.subscribers.iter() {
        let (id, sub_arc) = (entry.key(), entry.value());
        let mut sub = sub_arc.lock().unwrap();
        if sub.tx.is_closed() {
            gone.push(id.clone());
            continue;
        }

        // 游标过期检查：缓冲里已无该游标之后的帧 ⇒ 重同步兜底
        let oldest = STATE.log.lock().unwrap().oldest_seq();
        if sub.cursor > 0 && oldest > 0 && sub.cursor < oldest.saturating_sub(1) {
            let marker = resync_marker(kind);
            let _ = sub.tx.try_send(marker);
            sub.cursor = seq;
            continue;
        }

        // 从游标起取帧，按作用域过滤后投递（只投 seq <= 当前 seq）
        let frames = STATE.log.lock().unwrap().frames_after(sub.cursor);
        for f in frames {
            if f.seq > seq {
                break;
            }
            // 每条帧按自己的路径过滤：补帧时不能拿当前帧的路径套历史帧。
            // system 频道（无 path）恒投递。
            let deliver = frame_path(&f.frame)
                .map(|path| sub.matches(&path))
                .unwrap_or(true);
            if deliver && sub.tx.try_send(f.frame).is_err() {
                break;
            }
            sub.cursor = f.seq;
        }
    }
    for id in gone {
        unregister_subscriber(&id);
    }
}

/// 构造重同步指令帧（`kind` 与触发它的频道一致）。
fn resync_marker(kind: &str) -> PluginFrame {
    PluginFrame::data(event_bus_build_envelope(
        kind,
        None,
        json!({ "type": EVENT_BUS_RESYNC_MARKER_TYPE }),
    ))
}

#[cfg(test)]
#[path = "bus.test.rs"]
mod tests;
