use super::super::{BuildId, Epoch, InboxRequest};
use super::*;
use crate::worker::event_relay::mark_relayed;
use serde_json::json;
use std::sync::Mutex;
use symbio_platform::kernel::plugin::{PluginInvokeResponse, PluginMeta};
use symbio_plugin_api::SymbioKey;

fn test_launcher() -> (
    Arc<StdioLauncher>,
    Arc<mpsc::Sender<WorkerLine>>,
    mpsc::Receiver<WorkerLine>,
    SubagentReplies,
    WorkerId,
) {
    let (tx, rx) = mpsc::channel(4);
    let tx = Arc::new(tx);
    let pending = Arc::new(StdMutex::new(HashMap::new()));
    let worker = WorkerId::new(
        "parent",
        Epoch::new(1).expect("epoch"),
        BuildId::parse(format!("{:064x}", 1)).expect("build"),
    )
    .expect("worker");
    (
        Arc::new(StdioLauncher {
            tx: Arc::downgrade(&tx),
            pending: Arc::clone(&pending),
            worker: worker.clone(),
        }),
        tx,
        rx,
        pending,
        worker,
    )
}

fn subagent_request() -> SubagentRequest {
    SubagentRequest {
        child_agent_id: "child".to_string(),
        message: PluginMessageWire {
            metadata: json!({ "path": symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "vdfs/write"), "agent_id": "child" }),
            payload: json!({ "path": "agent/child/inbox", "text": "hello" }),
        },
    }
}

fn started_id(line: WorkerLine) -> RequestId {
    let WorkerLine::StartSubagent { id, .. } = line else {
        panic!("expected subagent start");
    };
    id
}

fn cancelled_id(line: WorkerLine) -> (RequestId, WorkerId) {
    let WorkerLine::CancelSubagent { id, worker } = line else {
        panic!("expected subagent cancellation");
    };
    (id, worker)
}

struct LauncherRecovery {
    _launcher: Arc<StdioLauncher>,
}

struct CallerRoot {
    caller: Arc<Mutex<Option<VdfsCaller>>>,
}

#[async_trait]
impl Plugin for CallerRoot {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("caller-root", "caller-root")
    }

    async fn route(
        self: Arc<Self>,
        _path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        *self.caller.lock().unwrap() = ctx.get(VDFS_CALLER);
        Ok(PluginPayload::Empty)
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Ok(PluginPayload::Empty)
    }
}

#[async_trait]
impl WorkerRecovery for LauncherRecovery {
    async fn recover(&self, _worker: &WorkerId) -> Result<RecoveryReport, WorkerError> {
        Ok(RecoveryReport::default())
    }
}

#[test]
fn weak_launcher_output_sender_allows_eof_while_recovery_lease_is_held() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let temp = tempfile::tempdir().expect("tempdir");
        let build = BuildId::parse(format!("{:064x}", 1)).expect("build");
        let worker = EpochRegistry::new("agent-1", temp.path())
            .expect("registry")
            .allocate(build)
            .expect("epoch");
        let (launcher, tx, mut rx, _, _) = test_launcher();
        let writer = tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let recovery: Arc<dyn WorkerRecovery> = Arc::new(LauncherRecovery {
            _launcher: Arc::clone(&launcher),
        });
        let ready = WorkerStartup::new(
            recovery,
            EpochRegistry::new("agent-1", temp.path()).expect("registry"),
        )
        .ready(worker)
        .await
        .expect("ready");
        drop(launcher);
        drop(tx);
        tokio::time::timeout(std::time::Duration::from_secs(1), writer)
            .await
            .expect("writer must observe EOF")
            .expect("writer task");
        drop(ready);
    });
}

#[tokio::test]
async fn worker_route_uses_the_trusted_frame_caller() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (launcher, _tx, _rx, _pending, _worker) = test_launcher();
    let caller = Arc::new(Mutex::new(None));
    let root: Arc<dyn Plugin> = Arc::new(CallerRoot {
        caller: Arc::clone(&caller),
    });
    let message = PluginMessageWire {
        metadata: json!({ "path": symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "vdfs/write"), VDFS_CALLER.name(): "manager" }),
        payload: json!({}),
    };

    route_message(&root, message, VdfsCaller::Model, launcher, temp.path())
        .await
        .expect("route");

    assert_eq!(*caller.lock().unwrap(), Some(VdfsCaller::Model));
}

#[tokio::test]
async fn normal_subagent_reply_does_not_emit_a_redundant_cancel() {
    let (launcher, _tx, mut rx, pending, _worker) = test_launcher();
    let task = {
        let launcher = Arc::clone(&launcher);
        tokio::spawn(async move {
            launcher
                .launch(
                    subagent_request(),
                    VdfsCaller::Model,
                    ExecAbortSignal::new(),
                )
                .await
        })
    };
    let id = started_id(rx.recv().await.expect("start line"));
    let reply = pending
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&id)
        .expect("pending reply");
    reply.send(Ok(())).expect("reply");
    task.await.expect("launch task").expect("launch");
    assert!(pending.lock().expect("pending").is_empty());
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn aborted_subagent_launch_cleans_pending_and_requests_cancellation() {
    let (launcher, _tx, mut rx, pending, worker) = test_launcher();
    let abort = ExecAbortSignal::new();
    let task = {
        let launcher = Arc::clone(&launcher);
        let abort = abort.clone();
        tokio::spawn(async move {
            launcher
                .launch(subagent_request(), VdfsCaller::Model, abort)
                .await
        })
    };
    let id = started_id(rx.recv().await.expect("start line"));
    abort.abort();
    let error = task
        .await
        .expect("launch task")
        .expect_err("aborted launch");
    assert!(error.contains("已中止"));
    assert_eq!(
        cancelled_id(rx.recv().await.expect("cancel line")),
        (id, worker)
    );
    assert!(pending.lock().expect("pending").is_empty());
}

#[tokio::test]
async fn dropped_subagent_launch_cleans_pending_and_requests_cancellation() {
    let (launcher, _tx, mut rx, pending, worker) = test_launcher();
    let task = {
        let launcher = Arc::clone(&launcher);
        tokio::spawn(async move {
            launcher
                .launch(
                    subagent_request(),
                    VdfsCaller::Model,
                    ExecAbortSignal::new(),
                )
                .await
        })
    };
    let id = started_id(rx.recv().await.expect("start line"));
    task.abort();
    assert!(task.await.expect_err("dropped launch").is_cancelled());
    assert_eq!(
        cancelled_id(rx.recv().await.expect("cancel line")),
        (id, worker)
    );
    assert!(pending.lock().expect("pending").is_empty());
}

#[tokio::test]
async fn worker_shutdown_fails_pending_subagent_launches() {
    let (launcher, _tx, mut rx, pending, _worker) = test_launcher();
    let task = {
        let launcher = Arc::clone(&launcher);
        tokio::spawn(async move {
            launcher
                .launch(
                    subagent_request(),
                    VdfsCaller::Model,
                    ExecAbortSignal::new(),
                )
                .await
        })
    };
    let _id = started_id(rx.recv().await.expect("start line"));
    launcher.fail_all("worker 已停止");
    let error = task
        .await
        .expect("launch task")
        .expect_err("stopped launch");
    assert!(error.contains("worker 已停止"));
    assert!(pending.lock().expect("pending").is_empty());
    assert!(rx.try_recv().is_err());
}

#[test]
fn production_recovery_abandons_interrupted_work_and_retains_pending_requests() {
    let temp = tempfile::tempdir().expect("tempdir");
    let inbox = DurableInbox::new("agent-1", temp.path()).expect("inbox");
    let interrupted = EpochRegistry::new("agent-1", temp.path())
        .expect("registry")
        .allocate(BuildId::parse(format!("{:064x}", 1)).expect("build"))
        .expect("interrupted epoch");
    inbox
        .enqueue(InboxRequest::new("request-a", json!({}), json!({}), None).expect("request"))
        .expect("enqueue a");
    inbox
        .enqueue(InboxRequest::new("request-b", json!({}), json!({}), None).expect("request"))
        .expect("enqueue b");
    inbox.claim_next(&interrupted).expect("claim a");
    let current = EpochRegistry::new("agent-1", temp.path())
        .expect("registry")
        .allocate(BuildId::parse(format!("{:064x}", 1)).expect("build"))
        .expect("current epoch");

    let recovered = reconcile_interrupted(&inbox, &current, &inbox.recover().expect("recover"))
        .expect("production recovery");
    assert!(recovered.interrupted.is_empty());
    assert_eq!(recovered.pending.len(), 1);
    assert_eq!(recovered.pending[0].id().as_str(), "request-b");
    let receipt: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            temp.path()
                .join("worker/inbox/completed")
                .join(interrupted.key())
                .join("request-a.json"),
        )
        .expect("receipt"),
    )
    .expect("receipt json");
    assert_eq!(receipt["completion"]["outcome"]["reconciled"], "abandoned");
    assert!(inbox.recover().expect("final recovery").pending.len() == 1);
}

#[test]
fn nested_agent_directory_keeps_identity_and_address() {
    let home = tempfile::tempdir().expect("home");
    let homedir = std::fs::canonicalize(home.path()).expect("canonical home");
    let nested = homedir.join("agent/parent/agents/child");
    std::fs::create_dir_all(&nested).expect("nested dir");
    std::fs::write(nested.join("agent.json"), br#"{"id":"child"}"#).expect("agent metadata");

    resolve_agent_dir(&homedir, &nested, "child").expect("nested");
    assert_eq!(
        agent_address("/vdfs", "child").expect("address"),
        "/vdfs/agent/child"
    );
    assert!(resolve_agent_dir(&homedir, &nested, "parent").is_err());
    assert!(resolve_agent_dir(&homedir, &homedir, "child").is_err());
}

#[tokio::test]
async fn relayed_frames_do_not_stop_local_forwarding() {
    let (input_tx, input_rx) = mpsc::channel(3);
    let (output_tx, mut output_rx) = mpsc::channel(3);
    let stop = CancellationToken::new();
    let task = tokio::spawn(forward_events(input_rx, output_tx, stop.clone()));

    input_tx
        .send(PluginFrame::data(
            json!({ "data": { "kind": "vdfs.changed", "data": { "path": "first" } } }),
        ))
        .await
        .expect("send first");
    input_tx
        .send(mark_relayed(PluginFrame::data(json!({
            "data": { "kind": "vdfs.changed", "data": { "path": "relayed" } }
        }))))
        .await
        .expect("send relayed");
    input_tx
        .send(PluginFrame::data(
            json!({ "data": { "kind": "vdfs.changed", "data": { "path": "last" } } }),
        ))
        .await
        .expect("send last");

    for expected in ["first", "last"] {
        let line = tokio::time::timeout(std::time::Duration::from_secs(1), output_rx.recv())
            .await
            .expect("forward timeout")
            .expect("forward frame");
        let WorkerLine::Event { frame } = line else {
            panic!("expected event");
        };
        assert_eq!(frame.value().unwrap()["data"]["data"]["path"], expected);
    }
    assert!(output_rx.try_recv().is_err());
    stop.cancel();
    task.await.expect("forward task");
}

#[tokio::test]
async fn host_executor_runs_the_worker_protocol_over_duplex_io() {
    use tokio::io::split;

    let temp = tempfile::tempdir().expect("tempdir");
    let homedir = temp.path().to_path_buf();
    let agent_id = "duplex";
    let agent_dir = homedir.join("agent").join(agent_id);
    std::fs::create_dir_all(&agent_dir).expect("agent dir");
    std::fs::write(
        agent_dir.join("agent.json"),
        json!({ "id": agent_id }).to_string(),
    )
    .expect("agent metadata");

    let worker = EpochRegistry::new(agent_id, &agent_dir)
        .expect("registry")
        .allocate(BuildId::parse(format!("{:064x}", 1)).expect("build"))
        .expect("epoch");
    let bootstrap = WorkerBootstrap {
        worker: worker.clone(),
        homedir: homedir.clone(),
        agent_dir: agent_dir.clone(),
    };

    let (control, unit) = tokio::io::duplex(super::super::protocol::MAX_LINE_BYTES);
    let (control_read, mut control_write) = split(control);
    let (unit_read, unit_write) = split(unit);
    let mut control_read = BufReader::new(control_read);

    let executor = tokio::spawn(async move {
        run_worker_with_io(
            bootstrap,
            crate::root_factory::tests::test_root_factory(),
            unit_read,
            unit_write,
        )
        .await
    });

    let ready_line = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        read_line(&mut control_read),
    )
    .await
    .expect("ready timeout")
    .expect("ready line")
    .expect("ready frame");
    let WorkerLine::Ready { worker: ready } =
        serde_json::from_str(&ready_line).expect("ready parse")
    else {
        panic!("expected ready frame");
    };
    assert_eq!(ready, worker);

    let message = PluginMessageWire {
        metadata: json!({ "path": "home/get_homedir" }),
        payload: json!({}),
    };
    let id = RequestId::parse("duplex-1").expect("id");
    let inbox = DurableInbox::new(agent_id, &agent_dir).expect("inbox");
    inbox
        .enqueue(
            InboxRequest::new(
                id.as_str(),
                message.metadata.clone(),
                message.payload.clone(),
                None,
            )
            .expect("inbox request"),
        )
        .expect("enqueue");
    write_line(
        &mut control_write,
        &WorkerLine::Request {
            id: id.clone(),
            worker: worker.clone(),
            message,
            caller: VdfsCaller::Model,
        },
    )
    .await
    .expect("request frame");

    let response_line = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        read_line(&mut control_read),
    )
    .await
    .expect("response timeout")
    .expect("response line")
    .expect("response frame");
    let WorkerLine::Response {
        id: response_id,
        result,
    } = serde_json::from_str(&response_line).expect("response parse")
    else {
        panic!("expected response frame");
    };
    assert_eq!(response_id, id);
    assert!(result.is_ok(), "response failed: {result:?}");

    write_line(
        &mut control_write,
        &WorkerLine::Shutdown {
            worker: worker.clone(),
        },
    )
    .await
    .expect("shutdown frame");
    tokio::time::timeout(std::time::Duration::from_secs(5), executor)
        .await
        .expect("executor shutdown timeout")
        .expect("executor task")
        .expect("executor result");
}
