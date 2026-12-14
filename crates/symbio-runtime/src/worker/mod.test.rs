use std::fs::{self, File, OpenOptions};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;
use symbio_platform::kernel::plugin::{PluginFrame, PluginMessageWire};
use symbio_plugin_api::{ActionRequest, VdfsCaller};

use super::protocol::{read_line, write_line, WorkerLine, MAX_LINE_BYTES};
use super::*;

fn build(tag: u8) -> BuildId {
    BuildId::parse(format!("{tag:064x}")).expect("build id")
}

fn worker(epoch: u64, tag: u8) -> WorkerId {
    WorkerId::new("agent-1", Epoch::new(epoch).expect("epoch"), build(tag)).expect("worker id")
}

fn allocate(temp: &std::path::Path, tag: u8) -> WorkerId {
    EpochRegistry::new("agent-1", temp)
        .expect("registry")
        .allocate(build(tag))
        .expect("allocate worker")
}

fn request(id: &str, text: &str) -> InboxRequest {
    InboxRequest::new(id, json!({ "text": text }), json!({}), None).expect("request")
}

#[test]
fn inbox_request_preserves_caller_and_defaults_legacy_records_to_model() {
    let temp = tempfile::tempdir().expect("tempdir");
    let inbox = DurableInbox::new("agent-1", temp.path()).expect("inbox");
    inbox
        .enqueue(request("caller-request", "hello").with_caller(VdfsCaller::Manager))
        .expect("enqueue");
    let recovered = inbox.recover().expect("recover");
    assert_eq!(recovered.pending.len(), 1);
    assert_eq!(recovered.pending[0].request().caller(), VdfsCaller::Manager);

    let mut legacy = serde_json::to_value(request("legacy-request", "hello")).expect("request");
    legacy
        .as_object_mut()
        .expect("request object")
        .remove("caller");
    let legacy: InboxRequest = serde_json::from_value(legacy).expect("legacy request");
    assert_eq!(legacy.caller(), VdfsCaller::Model);
}

#[test]
fn worker_request_frame_preserves_trusted_caller() {
    let line = WorkerLine::Request {
        id: RequestId::parse("caller-frame").expect("id"),
        worker: worker(1, 1),
        message: PluginMessageWire {
            metadata: json!({ "path": symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/agent-1") }),
            payload: json!({}),
        },
        caller: VdfsCaller::Model,
    };
    let encoded = serde_json::to_string(&line).expect("encode");
    let decoded: WorkerLine = serde_json::from_str(&encoded).expect("decode");
    let WorkerLine::Request { caller, .. } = decoded else {
        panic!("expected request frame");
    };
    assert_eq!(caller, VdfsCaller::Model);
}

#[test]
fn worker_identity_round_trips_and_rejects_invalid_components() {
    let original = worker(7, 3);
    let encoded = serde_json::to_string(&original).expect("serialize worker");
    let decoded: WorkerId = serde_json::from_str(&encoded).expect("deserialize worker");
    assert_eq!(decoded, original);
    assert!(WorkerId::new("", original.epoch(), original.build_id().clone()).is_err());
    assert!(BuildId::parse("not-a-build-id").is_err());
    assert!(RequestId::parse("../request").is_err());
    assert!(serde_json::from_str::<Epoch>("0").is_err());
    // 空取值一律拒绝（不做任何历史字段兼容）。
    assert!(serde_json::from_str::<WorkerId>(
        &json!({
            "agent_addr": "",
            "epoch": 1,
            "build_id": build(1).as_str(),
        })
        .to_string()
    )
    .is_err());
}

#[test]
fn fenced_frames_reject_old_epoch_build_and_agent() {
    let current = worker(9, 4);
    let frame = Fenced::new(current.clone(), json!({ "ok": true }));
    assert_eq!(frame.validate(&current).unwrap(), &json!({ "ok": true }));
    assert!(matches!(
        frame.validate(&worker(8, 4)),
        Err(WorkerError::StaleWorker { .. })
    ));
    assert!(matches!(
        frame.validate(&worker(9, 5)),
        Err(WorkerError::StaleWorker { .. })
    ));
    let other_agent =
        WorkerId::new("agent-2", current.epoch(), current.build_id().clone()).expect("other agent");
    assert!(matches!(
        frame.validate(&other_agent),
        Err(WorkerError::StaleWorker { .. })
    ));
}

#[test]
fn epoch_registry_persists_monotonic_epochs_and_serializes_allocators() {
    let temp = tempfile::tempdir().expect("tempdir");
    let registry = EpochRegistry::new("agent-1", temp.path()).expect("registry");
    let first = registry.allocate(build(1)).expect("first epoch");
    let second = registry.allocate(build(1)).expect("second epoch");
    assert_eq!(first.epoch().value(), 1);
    assert_eq!(second.epoch().value(), 2);

    let reopened = EpochRegistry::new("agent-1", temp.path()).expect("reopened registry");
    assert_eq!(reopened.current().expect("current"), Some(second));

    let worker_dir = temp.path().join("worker");
    let lock = try_exclusive_lock(&worker_dir.join("epoch.lock")).expect("hold epoch lock");
    let agent_dir = temp.path().to_path_buf();
    let (tx, rx) = std::sync::mpsc::channel();
    let allocator = std::thread::spawn(move || {
        let result = EpochRegistry::new("agent-1", agent_dir)
            .expect("registry")
            .allocate(build(1));
        tx.send(result).expect("allocation result");
    });
    assert!(matches!(
        rx.recv_timeout(std::time::Duration::from_millis(100)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));
    drop(lock);
    allocator.join().expect("allocator");
    let third = rx.recv().expect("allocation result").expect("third epoch");
    assert_eq!(third.epoch().value(), 3);
}

#[test]
fn epoch_exhaustion_fails_closed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let registry = EpochRegistry::new("agent-1", temp.path()).expect("registry");
    let max = worker(u64::MAX, 1);
    fs::create_dir_all(temp.path().join("worker")).expect("worker dir");
    fs::write(
        temp.path().join("worker/epoch.json"),
        serde_json::to_vec(&json!({ "version": 1, "worker": max })).expect("epoch record"),
    )
    .expect("write epoch");
    assert!(matches!(
        registry.allocate(build(2)),
        Err(WorkerError::Invalid(message)) if message.contains("耗尽")
    ));
}

#[test]
fn durable_inbox_preserves_fifo_and_deduplicates_request_ids() {
    let temp = tempfile::tempdir().expect("tempdir");
    let inbox = DurableInbox::new("agent-1", temp.path()).expect("inbox");
    let worker = allocate(temp.path(), 1);
    let first = inbox
        .enqueue(request("request-a", "first"))
        .expect("enqueue a");
    let second = inbox
        .enqueue(request("request-b", "second"))
        .expect("enqueue b");
    assert!(first.accept_seq() < second.accept_seq());
    assert_eq!(
        inbox
            .enqueue(request("request-a", "first"))
            .expect("retry a"),
        first
    );
    assert!(matches!(
        inbox.enqueue(request("request-a", "different")),
        Err(WorkerError::RequestConflict(_))
    ));
    assert_eq!(inbox.claim_next(&worker).expect("claim a"), Some(first));
    assert_eq!(inbox.claim_next(&worker).expect("claim b"), Some(second));
    assert_eq!(inbox.claim_next(&worker).expect("empty"), None);
}

#[test]
fn inbox_rejects_stale_epoch_and_build_before_claiming() {
    let temp = tempfile::tempdir().expect("tempdir");
    let inbox = DurableInbox::new("agent-1", temp.path()).expect("inbox");
    let first = allocate(temp.path(), 1);
    let current = allocate(temp.path(), 1);
    inbox
        .enqueue(request("request-a", "first"))
        .expect("enqueue");
    assert!(matches!(
        inbox.claim_next(&first),
        Err(WorkerError::StaleWorker { .. })
    ));
    assert!(matches!(
        inbox.claim_next(&worker(current.epoch().value(), 2)),
        Err(WorkerError::StaleWorker { .. })
    ));
    assert_eq!(
        inbox
            .claim_next(&current)
            .expect("current claim")
            .map(|item| item.id().clone()),
        Some(RequestId::parse("request-a").expect("id"))
    );
}

#[test]
fn concurrent_enqueue_is_idempotent_and_uses_one_acceptance_sequence() {
    let temp = tempfile::tempdir().expect("tempdir");
    let inbox = Arc::new(DurableInbox::new("agent-1", temp.path()).expect("inbox"));
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let temp = temp.path().to_path_buf();
        tasks.push(std::thread::spawn(move || {
            let inbox = DurableInbox::new("agent-1", temp).expect("inbox");
            inbox
                .enqueue(request("request-a", "same"))
                .expect("enqueue")
        }));
    }
    let items: Vec<_> = tasks
        .into_iter()
        .map(|task| task.join().expect("enqueue task"))
        .collect();
    assert!(items.iter().all(|item| item == &items[0]));
    assert_eq!(
        inbox.recover().expect("recover").pending,
        vec![items[0].clone()]
    );
}

#[test]
fn acceptance_sequence_survives_reopen() {
    let temp = tempfile::tempdir().expect("tempdir");
    let first = DurableInbox::new("agent-1", temp.path())
        .expect("inbox")
        .enqueue(request("request-a", "first"))
        .expect("enqueue");
    let second = DurableInbox::new("agent-1", temp.path())
        .expect("inbox")
        .enqueue(request("request-b", "second"))
        .expect("enqueue");
    assert!(first.accept_seq() < second.accept_seq());
}

#[test]
fn crash_recovery_separates_pending_requests_from_interrupted_claims() {
    let temp = tempfile::tempdir().expect("tempdir");
    let inbox = DurableInbox::new("agent-1", temp.path()).expect("inbox");
    let worker = allocate(temp.path(), 1);
    let first = inbox
        .enqueue(request("request-a", "first"))
        .expect("enqueue");
    let second = inbox
        .enqueue(request("request-b", "second"))
        .expect("enqueue");
    assert_eq!(
        inbox.claim_next(&worker).expect("claim a"),
        Some(first.clone())
    );
    std::fs::write(
        temp.path().join("worker/inbox/pending/.request-c.1.staged"),
        b"{partial",
    )
    .expect("staged crash remnant");

    let reopened = DurableInbox::new("agent-1", temp.path()).expect("reopened inbox");
    let snapshot = reopened.recover().expect("recover");
    assert_eq!(snapshot.pending, vec![second]);
    assert_eq!(snapshot.interrupted.len(), 1);
    assert_eq!(snapshot.interrupted[0].worker(), &worker);
    assert_eq!(snapshot.interrupted[0].item(), &first);
}

#[tokio::test]
async fn startup_refuses_ready_until_interrupted_claims_are_reconciled() {
    let temp = tempfile::tempdir().expect("tempdir");
    let inbox = DurableInbox::new("agent-1", temp.path()).expect("inbox");
    let worker = allocate(temp.path(), 1);
    inbox
        .enqueue(request("request-a", "first"))
        .expect("enqueue");
    inbox.claim_next(&worker).expect("claim");
    let recovery = Arc::new(StaticRecovery {
        report: RecoveryReport {
            snapshot: inbox.recover().expect("recover"),
        },
    });
    let result = WorkerStartup::new(
        recovery,
        EpochRegistry::new("agent-1", temp.path()).expect("registry"),
    )
    .ready(worker.clone())
    .await;
    assert!(matches!(
        result,
        Err(WorkerError::RecoveryRequired { interrupted, .. }) if interrupted.len() == 1
    ));
}

#[test]
fn completion_is_worker_fenced_and_idempotent_for_the_owner() {
    let temp = tempfile::tempdir().expect("tempdir");
    let inbox = DurableInbox::new("agent-1", temp.path()).expect("inbox");
    let stale = allocate(temp.path(), 1);
    let current = allocate(temp.path(), 1);
    let item = inbox
        .enqueue(request("request-a", "first"))
        .expect("enqueue");
    assert_eq!(
        inbox.claim_next(&current).expect("claim"),
        Some(item.clone())
    );
    let id = RequestId::parse("request-a").expect("id");
    assert!(matches!(
        inbox.complete(&stale, &id),
        Err(WorkerError::StaleWorker { .. })
    ));
    assert!(matches!(
        inbox.complete(&worker(current.epoch().value(), 2), &id),
        Err(WorkerError::StaleWorker { .. })
    ));
    inbox.complete(&current, &id).expect("complete");
    inbox.complete(&current, &id).expect("idempotent complete");
    assert!(inbox.recover().expect("recover").interrupted.is_empty());
    assert_eq!(
        inbox
            .enqueue(request("request-a", "first"))
            .expect("dedupe receipt"),
        item
    );
}

#[test]
fn reconciliation_records_an_explicit_terminal_outcome_without_replay() {
    let temp = tempfile::tempdir().expect("tempdir");
    let inbox = DurableInbox::new("agent-1", temp.path()).expect("inbox");
    let interrupted = allocate(temp.path(), 1);
    let item = inbox
        .enqueue(request("request-a", "first"))
        .expect("enqueue");
    inbox.claim_next(&interrupted).expect("claim");
    let current = allocate(temp.path(), 1);
    let id = item.id().clone();
    inbox
        .reconcile(
            &current,
            &interrupted,
            &id,
            ReconciliationOutcome::Confirmed,
            Some("external result verified".to_string()),
        )
        .expect("reconcile");
    inbox
        .reconcile(
            &current,
            &interrupted,
            &id,
            ReconciliationOutcome::Confirmed,
            None,
        )
        .expect("idempotent reconcile");
    let snapshot = inbox.recover().expect("recover");
    assert!(snapshot.pending.is_empty());
    assert!(snapshot.interrupted.is_empty());
    assert_eq!(
        inbox
            .enqueue(request("request-a", "first"))
            .expect("dedupe"),
        item
    );
}

#[test]
fn recovery_finishes_an_interrupted_receipt_publication() {
    let temp = tempfile::tempdir().expect("tempdir");
    let inbox = DurableInbox::new("agent-1", temp.path()).expect("inbox");
    let worker = allocate(temp.path(), 1);
    let item = inbox
        .enqueue(request("request-a", "first"))
        .expect("enqueue");
    inbox.claim_next(&worker).expect("claim");
    inbox.complete(&worker, item.id()).expect("complete");
    let target = temp
        .path()
        .join("worker/inbox/completed")
        .join(worker.key())
        .join("request-a.json");
    let source = temp
        .path()
        .join("worker/inbox/claimed")
        .join(worker.key())
        .join("request-a.json");
    let mut receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(&target).expect("receipt")).expect("receipt json");
    receipt["completion"] = serde_json::Value::Null;
    fs::create_dir_all(source.parent().expect("source parent")).expect("claimed dir");
    fs::write(&source, serde_json::to_vec(&receipt).expect("claim record"))
        .expect("simulate interrupted finish");
    let snapshot = inbox.recover().expect("recover");
    assert!(snapshot.interrupted.is_empty());
    assert!(!source.exists());
}

/// 列目录之后、读之前被移走的记录是**正常推进**，不是故障。
///
/// 这个窗口真实存在：`recover()` 列表时消息还在 `pending`，读之前 worker 已把
/// 它认领走了（`rename` 到 `claimed`）。硬失败会让新建智能体的第一条消息以
/// `worker 读取 失败（…pending…）` 收场——而这一轮其实已经跑起来了。
#[test]
fn vanished_pending_record_is_skipped_not_an_error() {
    let temp = tempfile::tempdir().expect("tempdir");
    let inbox = DurableInbox::new("agent-1", temp.path()).expect("inbox");
    inbox
        .enqueue(request("request-a", "first"))
        .expect("enqueue");
    let mut listing = temp.path().join("worker/inbox/pending/request-a.json");
    // 模拟「列目录后、读之前被认领走」：快照里的路径已不存在。
    std::fs::remove_file(&listing).expect("模拟认领移走");
    assert!(inbox::read_present_record(&listing)
        .expect("消失的 pending 不是故障")
        .is_none());

    // 内容坏仍算故障（不能连带把损坏记录静默吞掉）。
    listing = temp.path().join("worker/inbox/pending/request-b.json");
    std::fs::write(&listing, b"{not-json").expect("write corrupt record");
    assert!(matches!(
        inbox::read_present_record(&listing),
        Err(WorkerError::Corrupt { .. })
    ));
}

#[test]
fn corrupt_pending_record_is_not_silently_dropped() {
    let temp = tempfile::tempdir().expect("tempdir");
    let inbox = DurableInbox::new("agent-1", temp.path()).expect("inbox");
    std::fs::write(
        temp.path().join("worker/inbox/pending/broken.json"),
        b"{not-json",
    )
    .expect("write corrupt record");
    assert!(matches!(inbox.recover(), Err(WorkerError::Corrupt { .. })));
}

#[test]
fn duplicate_acceptance_sequence_blocks_recovery() {
    let temp = tempfile::tempdir().expect("tempdir");
    let inbox = DurableInbox::new("agent-1", temp.path()).expect("inbox");
    inbox
        .enqueue(request("request-a", "first"))
        .expect("enqueue a");
    let pending = temp.path().join("worker/inbox/pending");
    let path = pending.join("request-a.json");
    let mut record: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).expect("record")).expect("record json");
    record["request"]["id"] = json!("request-b");
    fs::write(
        pending.join("request-b.json"),
        serde_json::to_vec(&record).expect("duplicate record"),
    )
    .expect("write duplicate sequence");
    assert!(matches!(inbox.recover(), Err(WorkerError::Corrupt { .. })));
}

#[test]
fn corrupt_completed_receipt_blocks_recovery() {
    let temp = tempfile::tempdir().expect("tempdir");
    let inbox = DurableInbox::new("agent-1", temp.path()).expect("inbox");
    let worker = allocate(temp.path(), 1);
    let item = inbox
        .enqueue(request("request-a", "first"))
        .expect("enqueue");
    inbox.claim_next(&worker).expect("claim");
    inbox.complete(&worker, item.id()).expect("complete");
    std::fs::write(
        temp.path()
            .join("worker/inbox/completed")
            .join(worker.key())
            .join("request-a.json"),
        b"{not-json",
    )
    .expect("corrupt receipt");
    assert!(matches!(inbox.recover(), Err(WorkerError::Corrupt { .. })));
}

#[tokio::test]
async fn ready_holds_the_worker_lease_without_blocking_inbox_or_epoch_checks() {
    let temp = tempfile::tempdir().expect("tempdir");
    let lock_path = temp.path().join("v2-events.wal.lock");
    let registry = EpochRegistry::new("agent-1", temp.path()).expect("registry");
    let first_worker = registry.allocate(build(1)).expect("first epoch");
    let recovery: Arc<dyn WorkerRecovery> = Arc::new(WalLockRecovery {
        lock_path: lock_path.clone(),
        held: Mutex::new(None),
    });
    let recovery_probe = Arc::clone(&recovery);
    let first = WorkerStartup::new(
        recovery,
        EpochRegistry::new("agent-1", temp.path()).expect("registry"),
    )
    .ready(first_worker.clone())
    .await
    .expect("first worker ready");
    assert_eq!(first.worker(), &first_worker);
    assert_eq!(
        registry.current().expect("current"),
        Some(first_worker.clone())
    );
    let inbox = DurableInbox::new("agent-1", temp.path()).expect("inbox");
    let item = inbox
        .enqueue(request("request-a", "first"))
        .expect("enqueue");
    assert_eq!(
        inbox.claim_next(&first_worker).expect("claim"),
        Some(item.clone())
    );
    inbox.complete(&first_worker, item.id()).expect("complete");
    assert!(matches!(
        recovery_probe.recover(&first_worker).await,
        Err(WorkerError::Busy { path }) if path == lock_path
    ));
    assert!(matches!(
        registry.allocate(build(1)),
        Err(WorkerError::Busy { path }) if path == temp.path().join("worker/worker.lock")
    ));
    drop(recovery_probe);
    drop(first);
    let second_worker = registry.allocate(build(1)).expect("second epoch");
    let recovery: Arc<dyn WorkerRecovery> = Arc::new(WalLockRecovery {
        lock_path,
        held: Mutex::new(None),
    });
    assert!(WorkerStartup::new(
        recovery,
        EpochRegistry::new("agent-1", temp.path()).expect("registry"),
    )
    .ready(second_worker)
    .await
    .is_ok());
}

#[tokio::test]
async fn startup_rejects_a_worker_that_is_not_the_current_epoch() {
    let temp = tempfile::tempdir().expect("tempdir");
    allocate(temp.path(), 1);
    let recovery: Arc<dyn WorkerRecovery> = Arc::new(StaticRecovery {
        report: RecoveryReport::default(),
    });
    assert!(matches!(
        WorkerStartup::new(
            recovery,
            EpochRegistry::new("agent-1", temp.path()).expect("registry"),
        )
        .ready(worker(2, 1))
        .await,
        Err(WorkerError::StaleWorker { .. })
    ));
}

#[test]
fn supervisor_routes_only_existing_agent_scope() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = symbio_platform::sdk::vdfs::declared_addr_root().expect("declared root");
    let addr_of = |name: &str| symbio_plugin_api::join_addr(root, &format!("agent/{name}"));
    let agent_id = "agent-1";
    fs::create_dir_all(temp.path().join("agent").join(agent_id)).expect("agent dir");
    fs::write(
        temp.path().join("agent").join(agent_id).join("agent.json"),
        json!({ "id": agent_id, "agent_adr": addr_of(agent_id), "metadata": {} }).to_string(),
    )
    .expect("agent metadata");
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");

    // agent 动作按声明地址归属
    let agent_call = PluginMessageWire {
        metadata: json!({ "path": "agent/consume", "agent_adr": addr_of(agent_id) }),
        payload: json!({}),
    };
    assert_eq!(
        supervisor.agent_for(&agent_call).expect("route"),
        Some(addr_of(agent_id))
    );

    // vdfs 调用的资源地址就是 route，动作标识在 metadata 上
    let action_call = PluginMessageWire {
        metadata: json!({
            "path": symbio_plugin_api::join_addr(&addr_of(agent_id), "inbox"),
            "action": symbio_plugin_api::vdfs_write::Request::ACTION_KEY,
        }),
        payload: json!({ "content": { "text": "hello" } }),
    };
    assert_eq!(
        supervisor.agent_for(&action_call).expect("route"),
        Some(addr_of(agent_id))
    );

    let control_call = PluginMessageWire {
        metadata: json!({ "path": "home/reload", "agent_adr": addr_of(agent_id) }),
        payload: json!({}),
    };
    assert_eq!(supervisor.agent_for(&control_call).expect("route"), None);

    let nested = temp
        .path()
        .join("agent")
        .join("parent")
        .join("agents")
        .join("child");
    fs::create_dir_all(&nested).expect("nested dir");
    fs::write(
        nested.join("agent.json"),
        json!({
            "id": "child",
            "agent_adr": addr_of("child"),
            "metadata": { "parent_agent_adr": addr_of("parent") }
        })
        .to_string(),
    )
    .expect("nested metadata");
    let nested_call = PluginMessageWire {
        // 子智能体地址就是 route，动作标识在 metadata 上
        metadata: json!({
            "path": symbio_plugin_api::join_addr(&addr_of("child"), "inbox"),
            "action": symbio_plugin_api::vdfs_write::Request::ACTION_KEY,
        }),
        payload: json!({ "content": { "text": "hello" } }),
    };
    assert_eq!(
        supervisor.agent_for(&nested_call).expect("route"),
        Some(addr_of("child"))
    );
}

#[tokio::test]
async fn worker_lines_round_trip_over_stdio() {
    let current = worker(2, 3);
    let (mut writer, reader) = tokio::io::duplex(4096);
    let mut reader = tokio::io::BufReader::new(reader);
    let line = WorkerLine::Ready {
        worker: current.clone(),
    };
    write_line(&mut writer, &line).await.expect("write line");
    let raw: String = read_line(&mut reader)
        .await
        .expect("read line")
        .expect("line");
    let decoded: WorkerLine = serde_json::from_str(&raw).expect("decode line");
    assert_eq!(
        serde_json::to_value(&decoded).expect("encode decoded"),
        serde_json::to_value(&line).expect("encode original")
    );

    let exact = format!("{}\r\n", "x".repeat(MAX_LINE_BYTES));
    let mut reader = tokio::io::BufReader::new(std::io::Cursor::new(exact.clone()));
    assert_eq!(
        read_line(&mut reader).await.expect("read limit").unwrap(),
        exact
    );
    let oversized = format!("{}\n", "x".repeat(MAX_LINE_BYTES + 1));
    let mut reader = tokio::io::BufReader::new(std::io::Cursor::new(oversized));
    assert!(matches!(
        read_line(&mut reader).await,
        Err(WorkerError::Invalid(message)) if message.contains("长度上限")
    ));
    let oversized_utf8 = format!("{}\n", "é".repeat(MAX_LINE_BYTES / 2 + 1));
    let mut reader = tokio::io::BufReader::new(std::io::Cursor::new(oversized_utf8));
    assert!(matches!(
        read_line(&mut reader).await,
        Err(WorkerError::Invalid(message)) if message.contains("长度上限")
    ));

    let (mut writer, reader) = tokio::io::duplex(1);
    drop(reader);
    assert!(matches!(
        write_line(&mut writer, &json!({ "text": "x".repeat(MAX_LINE_BYTES) })).await,
        Err(WorkerError::Invalid(message)) if message.contains("长度上限")
    ));
}

#[tokio::test]
async fn subagent_and_event_lines_round_trip_over_stdio() {
    let frame = PluginFrame::data(json!({
        "type": "bus_event",
        "data": {
            "kind": "vdfs",
            "agent": "agent-2",
            "data": { "path": "agent/agent-2" }
        }
    }));
    let cases = vec![
        WorkerLine::Event {
            frame: frame.clone(),
        },
        WorkerLine::DeliverEvent {
            frame: frame.clone(),
        },
        WorkerLine::StartSubagent {
            id: RequestId::parse("sub1").expect("id"),
            child_agent_addr: symbio_plugin_api::join_addr(
                symbio_plugin_api::VAP_SCHEME,
                "agent/agent-2",
            ),
            message: PluginMessageWire {
                metadata: json!({ "path": symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/agent-2"), "agent_adr": symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/agent-2") }),
                payload: json!({ "text": "hello" }),
            },
            caller: VdfsCaller::Model,
        },
        WorkerLine::SubagentStarted {
            id: RequestId::parse("sub1").expect("id"),
            result: Ok(()),
        },
        WorkerLine::CancelSubagent {
            id: RequestId::parse("sub1").expect("id"),
            worker: WorkerId::new(
                "agent-1",
                Epoch::new(1).expect("epoch"),
                BuildId::parse(format!("{:064x}", 1)).expect("build"),
            )
            .expect("worker"),
        },
    ];

    for line in cases {
        let (mut writer, reader) = tokio::io::duplex(16 * 1024);
        let mut reader = tokio::io::BufReader::new(reader);
        write_line(&mut writer, &line).await.expect("write line");
        let raw = read_line(&mut reader)
            .await
            .expect("read line")
            .expect("line");
        let decoded: WorkerLine = serde_json::from_str(&raw).expect("decode line");
        assert_eq!(
            serde_json::to_value(&decoded).expect("encode decoded"),
            serde_json::to_value(&line).expect("encode original")
        );
    }
}

struct StaticRecovery {
    report: RecoveryReport,
}

#[async_trait]
impl WorkerRecovery for StaticRecovery {
    async fn recover(&self, _worker: &WorkerId) -> Result<RecoveryReport, WorkerError> {
        Ok(self.report.clone())
    }
}

struct WalLockRecovery {
    lock_path: std::path::PathBuf,
    held: Mutex<Option<File>>,
}

#[async_trait]
impl WorkerRecovery for WalLockRecovery {
    async fn recover(&self, _worker: &WorkerId) -> Result<RecoveryReport, WorkerError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.lock_path)
            .map_err(|error| io_error("打开测试 WAL 锁", &self.lock_path, error))?;
        file.try_lock().map_err(|_| WorkerError::Busy {
            path: self.lock_path.clone(),
        })?;
        *self.held.lock().expect("held lock") = Some(file);
        Ok(RecoveryReport::default())
    }
}
