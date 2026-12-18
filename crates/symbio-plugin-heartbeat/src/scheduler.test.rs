//! `scheduler` 模块的单元测试。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`，见 `CONTRIBUTING.md`）。
//!
//! 判空闲的算术（[`super::scheduler::due`]）在切片前长在宿主实例的方法里，混着 IO
//! 因此没法单独测；切出来后它是纯函数，本文件逐条钉它的判据与**顺序**。

use super::*;
use symbio_plugin_api::VdfsAccess;

fn hb_meta(enabled: bool, interval: u64, prompt: &str) -> Value {
    json!({
        "heartbeat": {
            "enabled": enabled,
            "interval_seconds": interval,
            "prompt": prompt,
        }
    })
}

fn adr(id: &str) -> String {
    symbio_plugin_api::join_addr(
        symbio_plugin_api::VAP_SCHEME,
        &format!("{PLUGIN_ID_AGENT}/{id}"),
    )
}

fn view(id: &str, metadata: Value, updated_at: Option<i64>, working: bool) -> AgentView {
    AgentView {
        id: id.to_string(),
        agent_adr: adr(id),
        working,
        updated_at,
        metadata,
    }
}

/// 空闲基线取较新者：正常路径 updated_at 推进到回合结束（活动真正结束），
/// 锚点较旧不拖慢触发；异常路径（零写盘退出）锚点较新，防止逐 tick 热循环。
#[test]
fn idle_baseline_takes_newer_of_anchor_and_updated_at() {
    // 无内存锚点（进程重启后）：回退到磁盘侧 updated_at
    assert_eq!(idle_baseline(None, 1_000), 1_000);
    // 正常路径：updated_at（回合最后一次写盘）较新 → 取 updated_at
    assert_eq!(idle_baseline(Some(2_000), 5_000), 5_000);
    // 异常路径：锚点（触发时刻）较新 → 取锚点（防热循环下限）
    assert_eq!(idle_baseline(Some(8_000), 5_000), 8_000);
    // 相等时取任一即可
    assert_eq!(idle_baseline(Some(5_000), 5_000), 5_000);
}

/// 抖动是**确定性**的（同一 id 每次相同）且有界（0..`JITTER_SECS` 秒）。
///
/// 确定性这一半是判据：随机抖动会让同一个智能体在不同 tick 得到不同间隔，
/// 「刚触发过又差一点」与「这次差一点」都是热循环的来源。
///
/// 本测试同时是 `phase_ms` 读注入抖动上限的**唯一合法读点**：`OnceLock` 一旦
/// 被别的测试写入就再也回不去，所以这里不注入、只断言出厂值下的有界性。
#[test]
fn phase_ms_is_deterministic_and_bounded() {
    let upper = jitter_secs() as i64 * 1_000;
    for id in ["s-1", "s-2", "", "智能体/含斜杠的 id"] {
        let p = phase_ms(id);
        assert_eq!(p, phase_ms(id), "同一 id 的抖动必须稳定");
        assert!(p >= 0 && p < upper, "抖动越界: {id} → {p}");
    }
}

/// 节奏注入的解析：只认 `1..=上限` 的整数秒，其余一律退回 `None`（= 出厂值）。
///
/// 注入是加速手段，解析这一格是它的护栏：非数字 / 零 / 负数 / 超上限都不能变成
/// 一个能把生产心跳调没的入口。
#[test]
fn timing_override_parsing_accepts_only_sane_seconds() {
    let os = |s: &str| Some(std::ffi::OsString::from(s));
    // 合法：1..=上限
    assert_eq!(parse_timing_override(os("1"), 60), Some(1));
    assert_eq!(parse_timing_override(os(" 2 "), 60), Some(2));
    assert_eq!(parse_timing_override(os("60"), 60), Some(60));
    // 未设 / 非数字 / 零 / 负数 / 超上限：全部退回出厂
    assert_eq!(parse_timing_override(None, 60), None);
    assert_eq!(parse_timing_override(os("abc"), 60), None);
    assert_eq!(parse_timing_override(os(""), 60), None);
    assert_eq!(parse_timing_override(os("0"), 60), None);
    assert_eq!(parse_timing_override(os("-3"), 60), None);
    assert_eq!(parse_timing_override(os("61"), 60), None);
    assert_eq!(parse_timing_override(os("999999"), 60), None);
}

/// 旋钮的语义边界：e2e 注入的小值在 4 倍上界内，比出厂更慢的节奏拒之门外。
///
/// 不写 `OnceLock`（进程级一次性，别的测试可能已读）：`tick_secs` / `jitter_secs`
/// 只是 `OnceLock` 的读壳，「注入 → 优先、非法 → 出厂」这条语义由解析函数钉住。
#[test]
fn timing_override_bounds_match_e2e_usage() {
    // 出厂值本身：未注入时读到的就是常量。
    assert_eq!(TICK_SECS, 15);
    assert_eq!(JITTER_SECS, 30);
    // e2e 实际注入的两个值都在上界内（见 init 的 4 倍上界）。
    assert_eq!(
        parse_timing_override(Some("1".into()), TICK_SECS * 4),
        Some(1)
    );
    assert_eq!(
        parse_timing_override(Some("2".into()), JITTER_SECS * 4),
        Some(2)
    );
    // 比出厂更慢的节奏不是旋钮的语义：超上界即拒。
    assert_eq!(
        parse_timing_override(Some("120".into()), TICK_SECS * 4),
        None
    );
}

/// 判据一：**未启用**什么都不看（配置在前，时间在后的顺序是判据的一部分）。
#[test]
fn due_skips_agents_without_a_enabled_task() {
    let v = view("s", hb_meta(false, 60, "巡检"), Some(0), false);
    assert_eq!(due(&v, None, 1_000_000), None);
}

/// 判据二：启用但**提示词空白**同样不触发——发了等于发一条空消息，
/// 那一轮除了消耗一次模型往返不产出任何事。
#[test]
fn due_skips_an_enabled_task_with_blank_prompt() {
    let v = view("s", hb_meta(true, 60, "   "), Some(0), false);
    assert_eq!(due(&v, None, 1_000_000), None);
}

/// 判据三：**不打断在跑的回合**（provider 读不到运行态时保守报 working，
/// 这一侧因此继承「宁可不触发」）。
#[test]
fn due_never_interrupts_a_working_agent() {
    let v = view("s", hb_meta(true, 60, "巡检"), Some(0), true);
    assert_eq!(due(&v, None, 1_000_000), None);
}

/// `updated_at` 缺失 ⇒ 不触发：「不知道它什么时候活动过」不能读成「它一直空闲」，
/// 否则一个刚建好、尚未落过盘的新智能体会在首个 tick 被开一轮。
#[test]
fn due_does_not_treat_unknown_activity_as_idle() {
    let v = view("s", hb_meta(true, 60, "巡检"), None, false);
    assert_eq!(due(&v, None, 1_000_000), None);
}

/// 时间判据：间隔含按 id 的抖动，边界因此不是 `interval` 而是 `interval + phase_ms`。
#[test]
fn due_fires_once_the_idle_reaches_interval_plus_jitter() {
    let id = "s-due";
    let interval_ms = 60_000 + phase_ms(id);
    let v = view(id, hb_meta(true, 60, "巡检"), Some(0), false);

    assert_eq!(due(&v, None, interval_ms - 1), None, "差一毫秒不该触发");
    assert_eq!(due(&v, None, interval_ms), Some(interval_ms), "到点触发");
}

/// 锚点抬高的正是**基线**：一次触发成功后，下个 tick 不能拿旧 `updated_at` 再触发一次
/// （切片前这条判据写在循环体里，测不到；现在它是 `due` 的一个入参）。
#[test]
fn anchor_raises_the_baseline_so_a_fire_is_not_repeated() {
    let v = view("s", hb_meta(true, 60, "巡检"), Some(0), false);
    // 只看 updated_at 早已超时；锚点是刚才那次触发的时刻，于是还没到下一轮
    assert_eq!(due(&v, Some(50_000), 60_000), None);
    // 再等过 interval + 抖动才重新成立
    let again = 50_000 + 60_000 + phase_ms("s");
    assert_eq!(due(&v, Some(50_000), again), Some(again - 50_000));
}

/// 清单里的**非智能体项**不参与判定（本插件是按名字取数的外来读者）。
#[test]
fn agent_view_only_accepts_agent_seg_nodes() {
    let mut node = VdfsNode::file("s-1", "智能体", VdfsAccess::READ_WRITE)
        .with_seg(PLUGIN_ID_AGENT)
        .with_attribute("agent_adr", json!(adr("s-1")))
        .with_attribute("metadata", hb_meta(true, 60, "巡检"));
    node.updated_at = Some(1_234);
    assert!(AgentView::is_agent_kind(&node));
    let v = AgentView::of(&node);
    assert_eq!(v.id, "s-1");
    assert_eq!(v.agent_adr, adr("s-1"));
    assert_eq!(v.updated_at, Some(1_234));
    assert!(!v.working, "status 缺席不等于在跑");

    // 别的 seg（挂载根、消息、收件箱）一律跳过
    let other = VdfsNode::dir("inbox", "收件箱", VdfsAccess::LIST).with_seg("inbox");
    assert!(!AgentView::is_agent_kind(&other));

    // owner 没给完整地址的节点不是智能体项：本插件不拿 name 拼地址
    let no_adr = VdfsNode::file("s-2", "智能体", VdfsAccess::READ_WRITE).with_seg(PLUGIN_ID_AGENT);
    assert!(!AgentView::is_agent_kind(&no_adr));
}

/// `status = working` 投影成 `working`（唯一一条会被地址面报的运行态）。
#[test]
fn agent_view_reads_the_working_status() {
    let node = VdfsNode::file("s-1", "智能体", VdfsAccess::READ_WRITE)
        .with_seg(PLUGIN_ID_AGENT)
        .with_attribute("agent_adr", json!(adr("s-1")))
        .with_status(VDFS_STATUS_WORKING);
    assert!(AgentView::of(&node).working);
}

/// metadata 缺席时投影成**空对象**而不是崩溃：`from_metadata` 据此回落默认配置。
#[test]
fn agent_view_tolerates_a_node_without_metadata() {
    let node = VdfsNode::file("s-1", "智能体", VdfsAccess::READ_WRITE)
        .with_seg(PLUGIN_ID_AGENT)
        .with_attribute("agent_adr", json!(adr("s-1")));
    assert_eq!(AgentView::of(&node).metadata, json!({}));
}

/// 触发请求只声明正文与对账键；触发声明是**另一处**（信封 metadata）。
///
/// 消息本体（身份、角色、状态、`meta`）由收件箱铸——心跳不拼节点，否则同一类消息
/// 在两处各有一套"谁是作者"的答案。
#[test]
fn trigger_request_declares_text_and_an_id_only() {
    let hb = HeartbeatConfig {
        enabled: true,
        interval_seconds: 120,
        prompt: "检查待办".to_string(),
        include_history: false,
    };
    let request = trigger_request("s-7", &hb);

    assert_eq!(request.text, "检查待办");
    let id = request.id.clone().unwrap_or_default();
    assert!(
        id.starts_with("hb_s-7_"),
        "id 带触发时刻，两次心跳不同 id: {id}"
    );
    assert!(request.images.is_empty(), "心跳不带图片");
    assert!(
        request.mentions.is_empty() && request.quote.is_none(),
        "智能体地址上没有房间字段"
    );
    assert!(
        request.author_adr.is_none(),
        "作者由宿主注入，心跳不自报身份"
    );
}

/// 触发声明：产出方只说「是不是自主触发、空了多久」，认哪些 `kind` 由 core 登记表说话。
#[test]
fn trigger_declaration_carries_the_schedule() {
    let trigger = trigger_declaration(4_321);
    assert_eq!(
        trigger["kind"].as_str(),
        Some(EVENT_TRIGGER_KIND_SCHEDULED),
        "写死的字面量必须与 core 的词汇同源"
    );
    assert_eq!(trigger["idle_ms"], json!(4_321));
}

/// 请求可被 `serde_json` 序列化：分发桥那一跳传的是 JSON 载荷，序列化失败等于不触发。
#[test]
fn trigger_request_serializes_for_the_dispatch_bridge() {
    let hb = HeartbeatConfig {
        enabled: true,
        interval_seconds: 60,
        prompt: "巡检".to_string(),
        include_history: true,
    };
    let body = serde_json::to_value(trigger_request("s-1", &hb));
    assert!(body.is_ok(), "心跳请求必须能进分发桥的载荷");
}
