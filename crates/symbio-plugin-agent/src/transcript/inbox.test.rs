//! `transcript/inbox.rs` 的单元测试（入队 / 取消 / 清空 / 忙则排队 / 抢占落格）。
//!
//! ## 这里**不**测"跑一轮"
//!
//! 真跑一轮要整棵树（能力收集 + 模型 provider），那是 e2e 的活（`e2e/cases/t15-*.mjs`）。
//! 本文件锁的是队列本身的规则：顺序、身份、两种取消的分界与**忙则排队**—— 的
//! 核心承诺。抢占（挂起在跑任务）的判定面已删，不在本文件判。

use super::*;
use crate::plugin::AgentConfig;
use symbio_platform::sdk::chat::agent_chat;

/// 身份写 `principal`夹具模仿的是**落库面**的消息，`role` 只是读侧残留格。
fn principal_for(role: cm::NodeRole) -> symbio_platform::kernel::chat::principal::Principal {
    use symbio_platform::kernel::chat::principal::Principal;
    match role {
        cm::NodeRole::User => Principal::from_adr(symbio_plugin_api::PRINCIPAL_USER),
        cm::NodeRole::Assistant => Principal::from_adr(symbio_plugin_api::PRINCIPAL_MAIN),
        cm::NodeRole::Tool => Principal::from_adr(symbio_plugin_api::join_addr(
            symbio_plugin_api::VAP_SCHEME,
            "legacy/unknown",
        )),
        cm::NodeRole::System => Principal::from_adr(symbio_plugin_api::join_addr(
            symbio_plugin_api::VAP_SCHEME,
            "system/local",
        )),
    }
}

fn plugin() -> Arc<AgentPlugin> {
    Arc::new(AgentPlugin::new(
        None,
        AgentConfig::default(),
        crate::test_dir(),
    ))
}

fn user_message(text: &str) -> cm::ChatNode {
    cm::ChatNode {
        principal: Some(principal_for(cm::NodeRole::User)),
        msg_type: Some(cm::NodeKind::Body),
        content: Some(cm::MessageContent::Text(text.to_string())),
        ..Default::default()
    }
}

#[tokio::test]
async fn enqueue_preserves_fifo_order_and_address_identity() {
    let p = plugin();
    p.enqueue_inbox(
        "s1",
        None,
        user_message("第一条"),
        agent_chat::Request::default(),
        None,
    )
    .await;
    let second = p
        .enqueue_inbox(
            "s1",
            Some("i2".to_string()),
            user_message("第二条"),
            agent_chat::Request::default(),
            None,
        )
        .await;

    // 具名条目：**地址末段即身份**——条目 id 与消息 id 是同一个值，
    // 两处各生成一个会让"按地址取消息"在两套 id 之间对不上
    assert_eq!(second.id, "i2");
    assert_eq!(second.message.id, "i2");

    let items = p.inbox_items("s1").await;
    assert_eq!(items.len(), 2);
    assert_eq!(
        items
            .iter()
            .map(|i| i.message.content.clone().unwrap().to_text())
            .collect::<Vec<_>>(),
        vec!["第一条".to_string(), "第二条".to_string()],
        "入队顺序就是消费顺序（FIFO）"
    );
    // 未具名的那条：id 由 provider 生成，且与消息 id 一致
    assert_eq!(items[0].id, items[0].message.id);
    assert!(!items[0].id.is_empty());
}

#[tokio::test]
async fn cancel_and_clear_only_affect_queued_items() {
    let p = plugin();
    for (id, text) in [("i1", "一"), ("i2", "二"), ("i3", "三")] {
        p.enqueue_inbox(
            "s1",
            Some(id.to_string()),
            user_message(text),
            agent_chat::Request::default(),
            None,
        )
        .await;
    }

    assert!(p.cancel_inbox_item("s1", "i2").await, "排队中的条目可取消");
    assert!(
        !p.cancel_inbox_item("s1", "i2").await,
        "取消两次是两次动作：第二次找不到（调用方据此报 NotFound，不静默成功）"
    );
    assert!(
        !p.cancel_inbox_item("s1", "nope").await,
        "不存在的条目同样报找不到"
    );

    let ids: Vec<String> = p
        .inbox_items("s1")
        .await
        .iter()
        .map(|i| i.id.clone())
        .collect();
    assert_eq!(ids, vec!["i1".to_string(), "i3".to_string()]);

    let cleared = p.clear_inbox("s1").await;
    assert_eq!(cleared, vec!["i1".to_string(), "i3".to_string()]);
    assert!(p.inbox_items("s1").await.is_empty());
}

/// `run_inbox_turn` 的上下文是**自己造的**：只带目标会话与工作目录。
///
/// 发起者的 `AGENT_KEY` 刻意不沿用——跨空间写入时那是发起者自己的会话
/// （父会话 → 子智能体空间），沿用会把消息投错会话。这里从**入口**侧验一次：
/// 入队带 `workdir` 时它会出现在条目上（消费者据此还原请求级上下文）。
#[tokio::test]
async fn enqueue_carries_request_params_and_workdir() {
    let p = plugin();
    let params = agent_chat::Request {
        sandbox_adr: Some(symbio_platform::vap_addr!("sandbox/strict").to_string()),
        mode: Some("auto".to_string()),
        risk_level: Some("high".to_string()),
        ..Default::default()
    };
    let item = p
        .enqueue_inbox(
            "s1",
            None,
            user_message("走这一份参数"),
            params,
            Some("C:/w".to_string()),
        )
        .await;
    assert_eq!(
        item.params.sandbox_adr.as_deref(),
        Some(symbio_platform::vap_addr!("sandbox/strict"))
    );
    assert_eq!(item.params.mode.as_deref(), Some("auto"));
    assert_eq!(item.params.risk_level.as_deref(), Some("high"));
    assert_eq!(item.workdir.as_deref(), Some("C:/w"));
    // 与"哪条消息发给哪个 Agent"无关的字段不在条目参数里（各只有一个位置）；
    // 也不再有第二个「绑定档案」字段——会话与智能体已合并成一个身份。
    assert!(item.params.agent_adr.is_none());
    assert!(item.params.message.is_none());
    assert!(item.params.resume.is_none());
}

// ────────────── 补充整合：抽干整队（G-A）──────────────
//
// 抽干与合并的**规则**在单测里钉（本段 + `supplements.test.rs`）；
// 「合并后的那条真的进了下一轮 LLM 请求」由 e2e 钉
// （`e2e/cases/t19-supplements-merge.mjs`）——那要读回请求体才看得见。

/// 建一个带自定义配置的插件（抽干上界 / 总开关都在配置里）。
fn plugin_with(config: AgentConfig) -> Arc<AgentPlugin> {
    Arc::new(AgentPlugin::new(None, config, crate::test_dir()))
}

/// 入队 n 条（id 依次 i1..in），返回 id 列表。
async fn enqueue_n(p: &Arc<AgentPlugin>, n: usize) -> Vec<String> {
    let mut ids = Vec::new();
    for k in 1..=n {
        let id = format!("i{k}");
        p.enqueue_inbox(
            "s1",
            Some(id.clone()),
            user_message(&format!("第 {k} 条")),
            agent_chat::Request::default(),
            None,
        )
        .await;
        ids.push(id);
    }
    ids
}

/// 抽干取的是**整队**（不是一条），且按 FIFO 顺序。
#[tokio::test]
async fn drain_takes_the_whole_queue_in_one_batch() {
    let p = plugin();
    let ids = enqueue_n(&p, 3).await;
    let state = p.active_mgr.get_or_create("s1").await;

    let batch = p.take_inbox_batch_when_idle(&state).await;
    let taken: Vec<String> = batch.iter().map(|i| i.id.clone()).collect();

    assert_eq!(taken, ids, "一趟取走整队，且保持入队顺序");
    assert!(
        p.inbox_items("s1").await.is_empty(),
        "整队已被取走，队列应为空"
    );
}

/// 上界：超过 `supplements_max_per_drain` 的部分**留队**，等下一个抽干点。
#[tokio::test]
async fn drain_is_bounded_by_max_per_drain() {
    let p = plugin_with(AgentConfig {
        supplements_max_per_drain: 2,
        ..AgentConfig::default()
    });
    enqueue_n(&p, 3).await;
    let state = p.active_mgr.get_or_create("s1").await;

    let batch = p.take_inbox_batch_when_idle(&state).await;
    assert_eq!(batch.len(), 2, "一趟至多取上界条");
    assert_eq!(
        p.inbox_items("s1").await.len(),
        1,
        "超出的那条留队，等下一个抽干点"
    );
}

/// **平凡值**：`supplements_enabled = false` ⇒ 一趟只取一条（今天的行为）。
#[tokio::test]
async fn disabled_supplements_take_one_item_per_pass() {
    let p = plugin_with(AgentConfig {
        supplements_enabled: false,
        ..AgentConfig::default()
    });
    enqueue_n(&p, 3).await;
    let state = p.active_mgr.get_or_create("s1").await;

    let batch = p.take_inbox_batch_when_idle(&state).await;
    assert_eq!(batch.len(), 1, "关掉开关后一趟一条，与今天一致");
    assert_eq!(p.inbox_items("s1").await.len(), 2, "其余留队");
}

#[tokio::test]
async fn empty_drain_does_not_reserve_a_turn() {
    let p = plugin();
    let state = p.active_mgr.get_or_create("s1").await;

    assert!(p.take_inbox_batch_when_idle(&state).await.is_empty());
    assert!(
        !state.inner.read().await.is_working(),
        "空队列不得把会话留在忙态"
    );
}

/// 出队与占轮在同一把状态锁里完成：两个消费者竞争时只能有一个拿到条目。
#[tokio::test]
async fn concurrent_front_takers_reserve_only_one_turn() {
    let p = plugin();
    enqueue_n(&p, 2).await;
    let state = p.active_mgr.get_or_create("s1").await;

    let (first, second) = tokio::join!(p.take_inbox_front(&state), p.take_inbox_front(&state));
    assert_eq!(
        [
            first.as_ref().map(|i| i.id.as_str()),
            second.as_ref().map(|i| i.id.as_str())
        ],
        [Some("i1"), None],
        "同一会话不得因两个消费者并发检查而开出两轮"
    );
    assert!(state.inner.read().await.is_working());
    assert_eq!(p.inbox_items("s1").await.len(), 1);
}

/// 订阅**本插件实例**的变更流，收集被通知的地址。
///
/// 抽成函数有两个理由，都不是为了好看：
/// - 与 `plugin/vdfs_provider.test.rs::watch_changes` 同形——同一份手法只留一处定义；
/// - 订阅表是本插件实例的（`AgentPlugin::change_subs`），不是进程级全局总线，
///   因此并行用例互不干扰，也不必按 `agent_id` 过滤。
fn watch_inbox_paths(p: &AgentPlugin) -> Arc<std::sync::Mutex<Vec<String>>> {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = seen.clone();
    p.change_subs.watch(
        "",
        Arc::new(move |c: symbio_platform::kernel::vdfs::VdfsChange| {
            sink.lock().unwrap().push(c.path)
        }),
    );
    seen
}

/// 抽干与删除变更**成对**：每取走一条都要在**它自己的地址**上通知一次。
///
/// 分开写就会出现两种静默不一致：抽了没通知（前端以为条目还在）、
/// 通知了没抽（条目凭空消失）。
#[tokio::test]
async fn drain_notifies_every_taken_item_at_its_own_address() {
    let p = plugin();
    let ids = enqueue_n(&p, 3).await;
    let seen = watch_inbox_paths(&p);

    let state = p.active_mgr.get_or_create("s1").await;
    let batch = p.take_inbox_batch_when_idle(&state).await;
    assert_eq!(batch.len(), 3);

    let paths = seen.lock().unwrap().clone();
    for id in &ids {
        assert!(
            paths.iter().any(|p| p.ends_with(&format!("inbox/{id}"))),
            "条目 {id} 被取走时必须通知它自己的地址，实得 {paths:?}"
        );
    }
}

/// 上界配成 0 时下界兜到 1：不能"一趟取零条"把队列永久卡死。
#[tokio::test]
async fn zero_bound_is_clamped_to_one() {
    let p = plugin_with(AgentConfig {
        supplements_max_per_drain: 0,
        ..AgentConfig::default()
    });
    enqueue_n(&p, 2).await;
    let state = p.active_mgr.get_or_create("s1").await;

    let batch = p.take_inbox_batch_when_idle(&state).await;
    assert_eq!(batch.len(), 1, "上界 0 会让队列永不消费，必须兜到 1");
}
