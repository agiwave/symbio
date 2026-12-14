//! CLI 本机传输指标：**进程内诊断**，不进任何后端协议。
//!
//! CLI 与浏览器前端的差别只在传输层（进程内直连 vs HTTP/WS）。这层没有连接对象可以
//! 抓包，也没有网关日志可查——「一次智能体到底发了多少趟路由」「帧是不是到了但没被认出来」
//! 在 CLI 上原本只能靠 [`crate::client::route_log_enabled`] 的逐行 stderr 留痕人工数。
//! 本模块把那类问题收成一组单调计数：
//!
//! | 格 | 含义 |
//! | --- | --- |
//! | 路由调用 / 错误 | 出站 `host.invoke` 的次数与传输层失败次数（按路由名分账） |
//! | 错误载荷 | 传输成功但响应里带 `error` 的次数（业务失败，与传输错误分开记） |
//! | 下行帧 | 转发任务看到的帧总数，分「变更 / 其他频道 / 坏帧」 |
//! | resync | 后端明示可能漏帧的次数（在入口记一次，两个消费路径都不重复记） |
//! | 等待超时 | `ask` 等本轮收敛撞上兜底上限的次数 |
//!
//! **为什么不改后端**：这些数全是本端观察——路由名来自本端调用点，帧分类走 core 已有的
//! 解包入口，超时来自本端 `tokio::time::timeout`。没有任何一个新字段要过线上信封，
//! 也没有一条新路由要后端配合。进程退出即清零，不落盘、不上传。
//!
//! 两个读出口：`/transport` 命令随时打一次；`SYMBIO_ROUTE_LOG=1` 时在全局收尾再打一次，
//! 让非交互 / 管道模式也能拿到（stdout 仍是纯正文）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// 一帧的归属（只用于计数，不改变业务分派）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameClass {
    /// `vdfs` 频道的变更帧（含无载荷的资源信号）。
    Change,
    /// 同频道的背压标记。
    Resync,
    /// 别的频道的帧：本端不消费，属正常情况。
    Other,
    /// `vdfs` 信封形状却既解不出变更也不是 resync —— 才是真正的坏帧。
    Bad,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct RouteCounts {
    calls: u64,
    errors: u64,
}

/// 进程内单调计数。所有更新都走 `fetch_add(Relaxed)`：诊断读数不参与任何判据，
/// 不需要跨线程顺序保证；按路由名分账才需要一把锁，出站路由本就是低频操作。
#[derive(Default)]
pub struct TransportMetrics {
    route_calls: AtomicU64,
    route_errors: AtomicU64,
    error_payloads: AtomicU64,
    frames_seen: AtomicU64,
    frames_change: AtomicU64,
    frames_other: AtomicU64,
    frames_bad: AtomicU64,
    resyncs: AtomicU64,
    rounds: AtomicU64,
    timeouts: AtomicU64,
    by_route: Mutex<HashMap<String, RouteCounts>>,
}

impl TransportMetrics {
    pub fn note_route_call(&self, path: &str) {
        self.route_calls.fetch_add(1, Ordering::Relaxed);
        // 锁中毒只可能来自「持锁期间 panic」，这里没有会 panic 的操作；真中毒了也把表取回来，
        // 诊断器自己不该成为进程失败的原因。
        let mut map = self.by_route.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(path.to_string()).or_default().calls += 1;
    }

    pub fn note_route_error(&self, path: &str) {
        self.route_errors.fetch_add(1, Ordering::Relaxed);
        let mut map = self.by_route.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(path.to_string()).or_default().errors += 1;
    }

    pub fn note_error_payload(&self) {
        self.error_payloads.fetch_add(1, Ordering::Relaxed);
    }

    pub fn note_frame(&self, class: FrameClass) {
        self.frames_seen.fetch_add(1, Ordering::Relaxed);
        let cell = match class {
            FrameClass::Change => &self.frames_change,
            FrameClass::Resync => &self.resyncs,
            FrameClass::Other => &self.frames_other,
            FrameClass::Bad => &self.frames_bad,
        };
        cell.fetch_add(1, Ordering::Relaxed);
    }

    pub fn note_round(&self) {
        self.rounds.fetch_add(1, Ordering::Relaxed);
    }

    pub fn note_timeout(&self) {
        self.timeouts.fetch_add(1, Ordering::Relaxed);
    }

    /// 取一份一致快照：先读总量再读分账表，期间的新增会落到下一次快照。
    /// 诊断读数允许这样的小偏差——要的是「哪一类在涨」，不是精确到某一帧的账务。
    pub fn snapshot(&self) -> TransportSnapshot {
        let by_route = {
            let map = self.by_route.lock().unwrap_or_else(|e| e.into_inner());
            let mut rows: Vec<(String, u64, u64)> = map
                .iter()
                .map(|(k, v)| (k.clone(), v.calls, v.errors))
                .collect();
            rows.sort_by(|a, b| a.0.cmp(&b.0));
            rows
        };
        TransportSnapshot {
            route_calls: self.route_calls.load(Ordering::Relaxed),
            route_errors: self.route_errors.load(Ordering::Relaxed),
            error_payloads: self.error_payloads.load(Ordering::Relaxed),
            frames_seen: self.frames_seen.load(Ordering::Relaxed),
            frames_change: self.frames_change.load(Ordering::Relaxed),
            frames_other: self.frames_other.load(Ordering::Relaxed),
            frames_bad: self.frames_bad.load(Ordering::Relaxed),
            resyncs: self.resyncs.load(Ordering::Relaxed),
            rounds: self.rounds.load(Ordering::Relaxed),
            timeouts: self.timeouts.load(Ordering::Relaxed),
            by_route,
        }
    }
}

/// 某一刻的读数。按路由名排序，落 stderr 的文本每次形状一致，便于 `diff` / grep。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportSnapshot {
    pub route_calls: u64,
    pub route_errors: u64,
    pub error_payloads: u64,
    pub frames_seen: u64,
    pub frames_change: u64,
    pub frames_other: u64,
    pub frames_bad: u64,
    pub resyncs: u64,
    pub rounds: u64,
    pub timeouts: u64,
    pub by_route: Vec<(String, u64, u64)>,
}

impl TransportSnapshot {
    pub fn render(&self) -> String {
        let mut out = String::from("── 本机传输（进程内诊断，不涉及后端协议） ──\n");
        out.push_str(&format!(
            "路由调用 {} / 传输错误 {} / 错误载荷 {}\n",
            self.route_calls, self.route_errors, self.error_payloads
        ));
        for (name, calls, errors) in &self.by_route {
            out.push_str(&format!("  {name}：{calls} 次（错误 {errors}）\n"));
        }
        out.push_str(&format!(
            "下行帧 {}（变更 {} / 其他频道 {} / 坏帧 {}）/ resync {}\n",
            self.frames_seen, self.frames_change, self.frames_other, self.frames_bad, self.resyncs
        ));
        out.push_str(&format!(
            "轮次 {} / 等待超时 {}\n",
            self.rounds, self.timeouts
        ));
        out
    }
}

#[cfg(test)]
#[path = "transport_metrics.test.rs"]
mod tests;
