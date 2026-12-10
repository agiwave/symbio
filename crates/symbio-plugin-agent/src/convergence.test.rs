//! `orchestrator::broadcast` 的单元测试。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`，见 `CONTRIBUTING.md`）：
//! `broadcast.rs` 只保留生产代码，测试全部放本文件。
//!
//! 运行态结局的广播出口（`emit_agent_state`）。

use super::*;
use crate::config::AgentConfig;
use crate::plugin::{AgentPlugin, OUTCOME_ABORTED};
use crate::plugin::{OUTCOME_COMPLETED, OUTCOME_FAILED};
use crate::types::Agent;
use std::sync::Arc;
use symbio_plugin_api::PluginDir;
use tokio::task::JoinSet;
/// 造一条已入库的事件（只给 `waits_for_user` 用：kind / payload / seq）。
fn at(seq: u64, kind: &str, payload: serde_json::Value) -> Event {
    let mut event = Event::pending(
        format!("e-{seq}"),
        kind,
        Entity::Scope,
        Verb::Asserted,
        symbio_plugin_api::PRINCIPAL_MAIN,
    );
    event.payload = payload;
    event.seq = Some(symbio_platform::kernel::event::Seq::new(seq));
    event
}

fn card(seq: u64, call_id: &str) -> Event {
    at(
        seq,
        EVENT_ARTIFACT_ADDED,
        serde_json::json!({ "needs_user_action": true, "tool_call_id": call_id }),
    )
}

fn answer(seq: u64, call_id: &str) -> Event {
    at(
        seq,
        EVENT_USER_ANSWER,
        serde_json::json!({ "call_id": call_id, "kind": "approve" }),
    )
}

fn granted(seq: u64, call_id: &str) -> Event {
    at(
        seq,
        EVENT_AUTHZ_GRANTED,
        serde_json::json!({ "id": call_id, "basis": "approved" }),
    )
}

/// 卡在、答未到 ⇒ 仍在等。
#[test]
fn card_without_decision_keeps_waiting() {
    assert!(waits_for_user(&[card(1, "c1")]));
}

/// 答复在卡**之后** ⇒ 已答；答复在卡之前（上一轮）⇒ 仍在等。
#[test]
fn answer_resolves_only_when_it_follows_the_card() {
    assert!(!waits_for_user(&[card(1, "c1"), answer(2, "c1")]));
    assert!(waits_for_user(&[answer(1, "c1"), card(2, "c1")]));
}

/// 批准结论与答复同权：批准之后不再算「停在卡片上」。
#[test]
fn approved_card_is_resolved() {
    assert!(!waits_for_user(&[card(1, "c1"), granted(2, "c1")]));
}

/// 别的调用的答复不能替这张卡结账。
#[test]
fn answer_for_another_call_does_not_resolve() {
    assert!(waits_for_user(&[card(1, "c1"), answer(2, "c2")]));
}

/// 每例独占存储根。
fn fixture() -> (tempfile::TempDir, AgentPlugin) {
    let dir = tempfile::tempdir().expect("临时目录创建失败");
    let plugin = AgentPlugin::new(
        None,
        AgentConfig::default(),
        PluginDir::at(dir.path(), "agent"),
    );
    (dir, plugin)
}
/// 中止与正常结束必须是**不同**的结局，且都经同一个出口产出。
///
/// 回归：两处置不同的结局会让 UI 在窗口期内显示"已完成"，提示音也可能选错音色。
#[tokio::test]
async fn aborted_and_completed_outcomes_are_distinct() {
    let (_dir, p) = fixture();
    let aid = "s-outcome";
    p.get_store()
        .await
        .unwrap()
        .save_agent(&Agent::new(aid))
        .await
        .unwrap();
    let state = Arc::new(ActiveAgentState::with_agent_id(aid.into()));

    p.convergence
        .emit_agent_state(
            &state,
            AgentStateChange::Finished {
                outcome: OUTCOME_ABORTED,
                error: None,
            },
        )
        .await;
    {
        let inner = state.inner.read().await;
        assert_eq!(inner.last_outcome.as_deref(), Some(OUTCOME_ABORTED));
        assert!(!inner.is_working(), "中止后必须收敛为空闲");
    }

    p.convergence
        .emit_agent_state(
            &state,
            AgentStateChange::Finished {
                outcome: OUTCOME_COMPLETED,
                error: None,
            },
        )
        .await;
    assert_eq!(
        state.inner.read().await.last_outcome.as_deref(),
        Some(OUTCOME_COMPLETED),
        "两个结局不得坍缩成同一个值——坍缩后中止会被当成正常完成"
    );
}

/// 终态收束与「下一轮等待」的顺序：`finish_turn` 落闲后，`begin_when_idle`
/// 才能占轮——终态先落、下一轮后开，后一轮的 Working 不可能越过它。
///
/// 旧机制下这里靠「阻塞 sink」钉住「终态帧投递完成前不得释放轮次」；投递现在是
/// 直投总线（本测试进程无声明 ⇒ 静默），帧投递不再是可观测的阻塞点，因此本例
/// 只钉**轮次顺序**这一条不依赖投递的判据。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finished_state_precedes_any_reserved_round() {
    let (_dir, p) = fixture();
    let aid = "s-order";
    p.get_store()
        .await
        .unwrap()
        .save_agent(&Agent::new(aid))
        .await
        .unwrap();
    let state = Arc::new(ActiveAgentState::with_agent_id(aid.into()));
    p.convergence
        .active
        .agents
        .write()
        .await
        .insert(aid.into(), Arc::clone(&state));
    state.begin_turn().await;

    let mut tasks = JoinSet::new();
    let finish_state = Arc::clone(&state);
    let convergence = p.convergence.clone();
    tasks.spawn(async move {
        convergence
            .emit_agent_state(
                &finish_state,
                AgentStateChange::Finished {
                    outcome: OUTCOME_FAILED,
                    error: Some("失败".into()),
                },
            )
            .await;
        "finished"
    });

    // 终态收束后 `is_working` 落闲 ⇒ `begin_when_idle` 才能占下一轮
    let next_state = Arc::clone(&state);
    tasks.spawn(async move {
        next_state.begin_when_idle().await;
        "next"
    });

    let mut labels = Vec::new();
    while let Some(result) =
        tokio::time::timeout(std::time::Duration::from_secs(1), tasks.join_next())
            .await
            .expect("round transition timeout")
    {
        labels.push(result.expect("transition task"));
    }
    assert_eq!(labels, ["finished", "next"]);
    assert!(
        state.inner.read().await.is_working(),
        "终态先落闲，下一轮才占得着轮次——占不到就永久卡住"
    );
    // 下一轮占轮会按契约清掉上一轮结局——该清理由下一轮负责，不在此处断言
    // （「不同结局不坍缩」由 `aborted_and_completed_outcomes_are_distinct` 钉住）。

    let convergence = p.convergence.clone();
    let working_state = Arc::clone(&state);
    tasks.spawn(async move {
        convergence
            .emit_agent_state(&working_state, AgentStateChange::Working)
            .await;
        "working"
    });
    while let Some(result) =
        tokio::time::timeout(std::time::Duration::from_secs(1), tasks.join_next())
            .await
            .expect("working transition timeout")
    {
        labels.push(result.expect("working task"));
    }
    assert_eq!(labels, ["finished", "next", "working"]);
    state.finish_turn(OUTCOME_COMPLETED, None).await;
}
