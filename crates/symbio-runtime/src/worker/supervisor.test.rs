use super::*;
use symbio_platform::sdk::vdfs::declared_addr_root;
use tokio::task::JoinSet;

/// 已就绪的 `WorkerState` 就绪通道：这些用例不考启动窗口。
fn ready_channel() -> watch::Sender<bool> {
    watch::channel(true).0
}

/// 测试数据：智能体地址（声明根 + agent 挂载段 + 名）。
fn agent_addr_of(name: &str) -> String {
    let root = declared_addr_root().expect("declared root");
    symbio_plugin_api::join_addr(root, &format!("agent/{name}"))
}

/// 写收件箱的 route：地址即路由（动作标识在 metadata）。
fn vdfs_write_route() -> String {
    agent_addr_of("child")
}

fn write_agent(dir: &Path, id: &str, parent: Option<&str>) {
    std::fs::create_dir_all(dir).expect("agent dir");
    std::fs::write(
        dir.join("agent.json"),
        json!({
            "id": id,
            "agent_adr": agent_addr_of(id),
            "metadata": { "parent_agent_adr": parent.map(agent_addr_of) }
        })
        .to_string(),
    )
    .expect("agent metadata");
}

/// 会话消息夹具：地址随 route 走，动作标识在 metadata 上。
///
/// 旧约定的「地址放载荷 `path` 字段」已淘汰，夹具不再提供那条兜底——被调用方要
/// 显式说明这是哪一类动作。
fn message(route: &str) -> PluginMessageWire {
    PluginMessageWire {
        metadata: json!({
            "path": route,
            "agent_adr": agent_addr_of("child"),
            "action": vdfs_write::Request::ACTION_KEY,
        }),
        payload: json!({ "content": { "text": "hello" } }),
    }
}

/// 子智能体启动用的写消息：地址即 route，动作标识在 metadata 上。
fn write_message(addr: &str) -> PluginMessageWire {
    PluginMessageWire {
        metadata: json!({
            "path": addr,
            "agent_adr": addr,
            "action": vdfs_write::Request::ACTION_KEY,
        }),
        payload: json!({ "content": { "text": "hello" } }),
    }
}

#[tokio::test]
async fn subagent_rejects_a_child_owned_by_another_parent() {
    let temp = tempfile::tempdir().expect("tempdir");
    let agents = temp.path().join("agent");
    let parent_dir = agents.join("parent");
    write_agent(&parent_dir, "parent", None);
    // 即使物理上嵌在另一父目录，归属仍只由显式 parent_agent_adr 决定。
    write_agent(
        &agents.join("stranger").join("agents").join("child"),
        "child",
        Some("other"),
    );
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");
    let parent = EpochRegistry::new(agent_addr_of("parent"), parent_dir)
        .expect("registry")
        .allocate(supervisor.inner.build_id.clone())
        .expect("epoch");

    let error = start_subagent(
        &supervisor.inner,
        &parent,
        &agent_addr_of("child"),
        write_message(&agent_addr_of("child")),
        VdfsCaller::Model,
        &CancellationToken::new(),
        &AtomicBool::new(false),
    )
    .await
    .expect_err("must reject another parent's child");
    assert!(error.contains("不属于父会话"));
}

/// 平级智能体（没有 `parent_agent_adr`）可以接收投递：归属那一关放行。
///
/// 判据取的是**下一关**的拒绝文案——本用例故意给空 route，于是它必然停在
/// 「只允许 vdfs.write / message.post 或 agent.* 动作」。若归属校验仍然拦平级，错误会变成
/// 「缺少父会话地址」，这条断言就红了：用后一关的拒绝证明前一关已过。
#[tokio::test]
async fn subagent_accepts_a_peer_agent_without_declared_parent() {
    let temp = tempfile::tempdir().expect("tempdir");
    let agents = temp.path().join("agent");
    let parent_dir = agents.join("parent");
    write_agent(&parent_dir, "parent", None);
    write_agent(&agents.join("peer"), "peer", None);
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");
    let parent = EpochRegistry::new(agent_addr_of("parent"), parent_dir)
        .expect("registry")
        .allocate(supervisor.inner.build_id.clone())
        .expect("epoch");

    let error = start_subagent(
        &supervisor.inner,
        &parent,
        &agent_addr_of("peer"),
        message(""),
        VdfsCaller::Model,
        &CancellationToken::new(),
        &AtomicBool::new(false),
    )
    .await
    .expect_err("empty route is still rejected");
    assert!(
        error.contains("只允许 vdfs.write / message.post 或 agent.* 动作"),
        "{error}"
    );
}

/// 投递动作也是合法的子会话启动动作（`agent_run` 的投递走 `message.post`）。
///
/// 判据取的是**下一关**的拒绝文案：本用例给 `message.post` + 合法地址，于是闸放行后
/// 停在归属校验（声明地址与目标不一致）——若动作闸仍然只认 `vdfs.write`，错误会是
/// 「只允许 vdfs.write / message.post 或 agent.* 动作」。
#[tokio::test]
async fn subagent_start_accepts_message_post() {
    let temp = tempfile::tempdir().expect("tempdir");
    let agents = temp.path().join("agent");
    let parent_dir = agents.join("parent");
    write_agent(&parent_dir, "parent", None);
    write_agent(&agents.join("peer"), "peer", None);
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");
    let parent = EpochRegistry::new(agent_addr_of("parent"), parent_dir)
        .expect("registry")
        .allocate(supervisor.inner.build_id.clone())
        .expect("epoch");

    let post = PluginMessageWire {
        metadata: json!({
            "path": agent_addr_of("peer"),
            "agent_adr": agent_addr_of("other"),
            "action": symbio_plugin_api::message_post::Request::ACTION_KEY,
        }),
        payload: json!({ "text": "hello" }),
    };
    let error = start_subagent(
        &supervisor.inner,
        &parent,
        &agent_addr_of("peer"),
        post,
        VdfsCaller::Model,
        &CancellationToken::new(),
        &AtomicBool::new(false),
    )
    .await
    .expect_err("declared address must match the target");
    assert!(
        !error.contains("只允许 vdfs.write"),
        "message.post 应通过动作闸：{error}"
    );
}

#[tokio::test]
async fn shutdown_rejects_new_requests_and_subagent_starts() {
    let temp = tempfile::tempdir().expect("tempdir");
    let agents = temp.path().join("agent");
    let parent_dir = agents.join("parent");
    write_agent(&parent_dir, "parent", None);
    write_agent(
        &parent_dir.join("agents").join("child"),
        "child",
        Some("parent"),
    );
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");
    let parent = EpochRegistry::new(agent_addr_of("parent"), parent_dir)
        .expect("registry")
        .allocate(supervisor.inner.build_id.clone())
        .expect("epoch");

    supervisor.shutdown().await;

    assert!(supervisor
        .invoke(write_message(&agent_addr_of("child")), VdfsCaller::Model)
        .await
        .is_err());
    assert!(start_subagent(
        &supervisor.inner,
        &parent,
        &agent_addr_of("child"),
        write_message(&agent_addr_of("child")),
        VdfsCaller::Model,
        &CancellationToken::new(),
        &AtomicBool::new(false),
    )
    .await
    .is_err());
    assert!(get_or_spawn_at(
        &supervisor.inner,
        &agent_addr_of("parent"),
        agents.join("parent"),
    )
    .await
    .is_err());
}

#[tokio::test]
async fn lifecycle_cancellation_unblocks_subagent_waiting_for_routing() {
    let temp = tempfile::tempdir().expect("tempdir");
    let agents = temp.path().join("agent");
    let parent_dir = agents.join("parent");
    write_agent(&parent_dir, "parent", None);
    write_agent(
        &parent_dir.join("agents").join("child"),
        "child",
        Some("parent"),
    );
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");
    let parent = EpochRegistry::new(agent_addr_of("parent"), parent_dir)
        .expect("registry")
        .allocate(supervisor.inner.build_id.clone())
        .expect("epoch");
    let routing = supervisor.inner.routing.write().await;
    let inner = Arc::clone(&supervisor.inner);
    let dispatched = Arc::new(AtomicBool::new(false));
    let start_dispatched = Arc::clone(&dispatched);
    let start = tokio::spawn(async move {
        start_subagent(
            &inner,
            &parent,
            &agent_addr_of("child"),
            write_message(&agent_addr_of("child")),
            VdfsCaller::Model,
            &CancellationToken::new(),
            &start_dispatched,
        )
        .await
    });
    tokio::task::yield_now().await;
    let mut lifecycle = supervisor.inner.subagent_lifecycle.lock().await;
    std::mem::replace(&mut *lifecycle, CancellationToken::new()).cancel();
    drop(lifecycle);
    let error = tokio::time::timeout(std::time::Duration::from_secs(1), start)
        .await
        .expect("subagent start must not wait behind shutdown")
        .expect("start task")
        .expect_err("cancelled start");
    assert!(error.contains("已取消"));
    assert!(!supervisor
        .inner
        .workers
        .lock()
        .await
        .contains_key(&agent_addr_of("child")));
    assert!(
        DurableInbox::new(agent_addr_of("child"), agents.join("parent/agents/child"))
            .expect("inbox")
            .recover()
            .expect("recover")
            .pending
            .is_empty()
    );
    drop(routing);
}

#[tokio::test]
async fn subagent_rejects_control_routes_before_spawning() {
    let temp = tempfile::tempdir().expect("tempdir");
    let agents = temp.path().join("agent");
    let parent_dir = agents.join("parent");
    write_agent(&parent_dir, "parent", None);
    write_agent(
        &parent_dir.join("agents").join("child"),
        "child",
        Some("parent"),
    );
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");
    let parent = EpochRegistry::new(agent_addr_of("parent"), parent_dir)
        .expect("registry")
        .allocate(supervisor.inner.build_id.clone())
        .expect("epoch");

    // 空 route = 体系根，没有资源地址：子智能体启动必须先有一条智能体地址。
    let error = start_subagent(
        &supervisor.inner,
        &parent,
        &agent_addr_of("child"),
        message(""),
        VdfsCaller::Model,
        &CancellationToken::new(),
        &AtomicBool::new(false),
    )
    .await
    .expect_err("must reject control routes");
    assert!(error.contains("只允许 vdfs.write / message.post 或 agent.* 动作"));
}

#[test]
fn routing_rejects_unknown_agent_scope() {
    let temp = tempfile::tempdir().expect("tempdir");
    write_agent(&temp.path().join("agent/parent"), "parent", None);
    write_agent(&temp.path().join("agent/child"), "child", None);
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");

    // 地址即 route，会话归属以 route 地址为准。
    let missing_route = symbio_plugin_api::join_addr(&agent_addr_of("missing"), "inbox");
    let unknown = message(&missing_route);
    assert!(supervisor.agent_for(&unknown).is_err());

    let mut mismatch = message(&symbio_plugin_api::join_addr(
        &agent_addr_of("child"),
        "inbox",
    ));
    mismatch.metadata["agent_adr"] = json!(agent_addr_of("parent"));
    assert_eq!(
        supervisor
            .agent_for(&mismatch)
            .expect("path is authoritative"),
        Some(agent_addr_of("child"))
    );

    // agent 动作按**声明地址**归属：动作标识不属于地址面那一族，走声明分支。
    let mut unknown_action = message("agent/consume");
    unknown_action.metadata["action"] = json!("agent.consume");
    unknown_action.metadata["agent_adr"] = json!(agent_addr_of("missing"));
    unknown_action.payload = json!({});
    assert!(supervisor.agent_for(&unknown_action).is_err());
}

#[test]
fn routing_requires_a_declared_session_address_domain() {
    let temp = tempfile::tempdir().expect("tempdir");
    write_agent(&temp.path().join("agent/child"), "child", None);
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");

    // 挂载点之外的形似地址（`other/agent/...`、`xagent/...`）不是智能体地址：控制面。
    let root = declared_addr_root().expect("declared root");
    for path in ["other/agent/child/inbox", "xagent/child/inbox"] {
        let request = message(&symbio_plugin_api::join_addr(root, path));
        assert_eq!(supervisor.agent_for(&request).expect("control route"), None);
    }
    // agent 挂载子树内、但没落到任何会话目录的地址 ⇒ 请求会话不存在。
    let missing = message(&symbio_plugin_api::join_addr(
        &agent_addr_of("missing"),
        "inbox",
    ));
    let error = supervisor
        .agent_for(&missing)
        .expect_err("outside every session address domain");
    assert!(error.to_string().contains("请求会话不存在"), "{error}");
}

#[test]
fn temporary_context_never_routes_reads_to_worker() {
    let temp = tempfile::tempdir().expect("tempdir");
    write_agent(&temp.path().join("agent/child"), "child", None);
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");

    for action in [
        vdfs_list::Request::ACTION_KEY,
        vdfs_stat::ACTION_KEY,
        vdfs_read::ACTION_KEY,
    ] {
        let addr = symbio_plugin_api::join_addr(&agent_addr_of("child"), "messages");
        let mut read = message(&addr);
        read.metadata["agent_adr"] = json!(agent_addr_of("child"));
        read.metadata["action"] = json!(action);
        read.payload = json!({});
        assert_eq!(supervisor.agent_for(&read).expect("agent read"), None);
    }
}

#[tokio::test]
async fn subagent_cancellation_is_fenced_to_its_owner() {
    let temp = tempfile::tempdir().expect("tempdir");
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");
    let build = BuildId::parse(format!("{:064x}", 1)).expect("build");
    let owner = EpochRegistry::new("parent", temp.path().join("parent"))
        .expect("registry")
        .allocate(build.clone())
        .expect("owner");
    let stranger = EpochRegistry::new("other", temp.path().join("other"))
        .expect("registry")
        .allocate(build)
        .expect("stranger");
    let id = RequestId::parse("subagent-1").expect("id");
    let cancel = CancellationToken::new();
    let (done_tx, done_rx) = oneshot::channel();
    supervisor.inner.subagents.lock().await.insert(
        id.clone(),
        SubagentStart {
            owner: owner.clone(),
            cancel: cancel.clone(),
            done: done_rx,
        },
    );
    drop(done_tx);

    assert!(cancel_subagent(&supervisor.inner, &stranger, &id)
        .await
        .is_err());
    assert!(!cancel.is_cancelled());
    cancel_subagent(&supervisor.inner, &owner, &id)
        .await
        .expect("owner cancellation");
    assert!(cancel.is_cancelled());
}

#[test]
fn routing_keeps_global_vdfs_calls_on_the_control_plane() {
    let temp = tempfile::tempdir().expect("tempdir");
    write_agent(&temp.path().join("agent/parent"), "parent", None);
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");

    let root = declared_addr_root().expect("declared root");
    let agent_mount = symbio_plugin_api::join_addr(root, "agent");
    for (route, action) in [
        ("", vdfs_list::Request::ACTION_KEY),
        (agent_mount.as_str(), vdfs_list::Request::ACTION_KEY),
    ] {
        let mut global = message(route);
        global.metadata["agent_adr"] = json!(agent_addr_of("child"));
        global.metadata["action"] = json!(action);
        global.payload = json!({});
        assert_eq!(supervisor.agent_for(&global).expect("global route"), None);
    }

    let mut create = message(&agent_addr_of("new-agent"));
    create.metadata["action"] = json!(vdfs_write::Request::ACTION_KEY);
    create
        .metadata
        .as_object_mut()
        .expect("metadata")
        .remove("agent_adr");
    create.payload = json!({ "content": { "create": true, "text": "{}" } });
    assert_eq!(supervisor.agent_for(&create).expect("create route"), None);

    let parent_addr = agent_addr_of("parent");
    create.metadata["path"] = json!(parent_addr);
    assert_eq!(
        supervisor.agent_for(&create).expect("existing upsert"),
        Some(agent_addr_of("parent"))
    );
}

#[test]
fn agent_reads_never_route_to_worker() {
    let temp = tempfile::tempdir().expect("tempdir");
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");

    // 会话读数已从 `agent/stats` / `agent/changes` 的 path 路由搬成智能体地址上的
    // 动作：资源路由 + action 标识，与 vdfs 读投影同口径留控制面。
    write_agent(&temp.path().join("agent/child"), "child", None);
    for action in [
        vdfs_read::ACTION_KEY,
        vdfs_list::Request::ACTION_KEY,
        vdfs_stat::ACTION_KEY,
        "agent.stats",
        "agent.changes",
    ] {
        let mut msg = message(&symbio_plugin_api::join_addr(
            &agent_addr_of("child"),
            "inbox",
        ));
        msg.metadata["action"] = json!(action);
        msg.payload = json!({});
        assert_eq!(
            supervisor.agent_for(&msg).expect(action),
            None,
            "action={action}"
        );
    }
}

#[test]
fn nested_agent_addresses_route_to_the_leaf_worker() {
    let temp = tempfile::tempdir().expect("tempdir");
    write_agent(&temp.path().join("agent/parent"), "parent", None);
    write_agent(
        &temp.path().join("agent/parent/agents/child"),
        "child",
        Some("parent"),
    );
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");

    // 子智能体目录嵌在父会话的 agents/ 下；目标地址取**最深命中**的目录。
    let nested = message(&symbio_plugin_api::join_addr(
        &agent_addr_of("child"),
        "inbox/item",
    ));
    assert_eq!(
        supervisor.agent_for(&nested).expect("nested"),
        Some(agent_addr_of("child"))
    );
    let shallow = message(&symbio_plugin_api::join_addr(
        &agent_addr_of("parent"),
        "inbox",
    ));
    assert_eq!(
        supervisor.agent_for(&shallow).expect("shallow"),
        Some(agent_addr_of("parent"))
    );
}

#[test]
fn delete_by_action_uses_the_same_lifecycle_as_vdfs_delete() {
    // 判据是动作标识，与 route 首段叫什么无关（路由表不归内核硬编码）。
    assert!(is_agent_delete(
        &json!({ "action": vdfs_delete::Request::ACTION_KEY })
    ));
    // 会话动作（中止 / 重试）不是删除，仍进 worker
    assert!(!is_agent_delete(&json!({ "action": "agent.abort" })));
    assert!(!is_agent_delete(
        &json!({ "action": "agent.retry_subtree" })
    ));
    // 非删除动作的其他路由不受影响
    assert!(!is_agent_delete(
        &json!({ "action": vdfs_write::Request::ACTION_KEY })
    ));
}

#[test]
fn delete_guard_accepts_the_address_as_route() {
    let temp = tempfile::tempdir().expect("tempdir");
    write_agent(&temp.path().join("agent/child"), "child", None);
    let agent_root = temp.path().join("agent");
    let addr = agent_addr_of("child");

    // 生产路由就是完整地址本身（方案形态）。删除守门必须先归一到声明根；
    // 漏掉这一步，删除会被送进 worker：worker 删掉自己的 epoch 后回执失败，
    // 用户看到「会话尚未分配 worker epoch」但数据已经没了。
    let targeted = message_target_addr(&addr).expect("resource address");
    assert!(agent_addr_in_root(&agent_root, &targeted));
    // 会话的子路径不是删除目标（只认智能体节点地址本身）。
    let child_path = symbio_plugin_api::join_addr(&addr, "messages");
    assert!(!agent_addr_in_root(&agent_root, &child_path));
}

#[tokio::test]
async fn deleting_a_agent_stops_its_worker_subtree_only() {
    let temp = tempfile::tempdir().expect("tempdir");
    let parent = temp.path().join("agent/parent");
    write_agent(&parent, "parent", None);
    write_agent(&parent.join("agents/child"), "child", Some("parent"));
    write_agent(&temp.path().join("agent/other"), "other", None);
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");
    let build = supervisor.inner.build_id.clone();
    let mut receivers = Vec::new();
    for id in ["parent", "child", "other"] {
        let addr = agent_addr_of(id);
        let worker = EpochRegistry::new(&addr, temp.path().join(id))
            .expect("registry")
            .allocate(build.clone())
            .expect("worker");
        let (sender, receiver) = mpsc::channel(1);
        let done = CancellationToken::new();
        done.cancel();
        receivers.push(receiver);
        supervisor.inner.workers.lock().await.insert(
            addr,
            Arc::new(WorkerState {
                worker,
                local: false,
                sender,
                pending: Mutex::new(HashMap::new()),
                resync_pending: AtomicBool::new(false),
                ready: ready_channel(),
                stop: CancellationToken::new(),
                done,
            }),
        );
    }

    supervisor.stop_agent_tree(&agent_addr_of("parent")).await;

    let workers = supervisor.inner.workers.lock().await;
    assert!(!workers.contains_key(&agent_addr_of("parent")));
    assert!(!workers.contains_key(&agent_addr_of("child")));
    assert!(workers.contains_key(&agent_addr_of("other")));
    drop(workers);
    receivers.pop();
    for receiver in &mut receivers {
        let line = receiver.recv().await.expect("shutdown line");
        assert!(matches!(line, Outgoing::Line(WorkerLine::Shutdown { .. })));
    }
}

#[tokio::test]
async fn subagent_rejects_payload_targeting_another_agent() {
    let temp = tempfile::tempdir().expect("tempdir");
    let agents = temp.path().join("agent");
    let parent_dir = agents.join("parent");
    write_agent(&parent_dir, "parent", None);
    write_agent(
        &parent_dir.join("agents").join("child"),
        "child",
        Some("parent"),
    );
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");
    let parent = EpochRegistry::new(agent_addr_of("parent"), parent_dir)
        .expect("registry")
        .allocate(supervisor.inner.build_id.clone())
        .expect("epoch");
    let wrong_target = write_message(&agent_addr_of("other"));

    let error = start_subagent(
        &supervisor.inner,
        &parent,
        &agent_addr_of("child"),
        wrong_target,
        VdfsCaller::Model,
        &CancellationToken::new(),
        &AtomicBool::new(false),
    )
    .await
    .expect_err("must reject another payload target");
    assert!(error.contains("子会话启动地址的会话归属不一致"));
    assert!(!supervisor
        .inner
        .workers
        .lock()
        .await
        .contains_key(&agent_addr_of("child")));
}

#[tokio::test]
async fn local_executor_events_are_not_relayed_to_other_local_executors() {
    let temp = tempfile::tempdir().expect("tempdir");
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");
    let new_worker = |agent: &str, epoch: u64| {
        WorkerId::new(
            agent,
            crate::worker::Epoch::new(epoch).expect("epoch"),
            supervisor.inner.build_id.clone(),
        )
        .expect("worker")
    };
    let (source_tx, _source_rx) = mpsc::channel(1);
    let source = Arc::new(WorkerState {
        worker: new_worker("source", 1),
        local: true,
        sender: source_tx,
        pending: Mutex::new(HashMap::new()),
        resync_pending: AtomicBool::new(false),
        ready: ready_channel(),
        stop: CancellationToken::new(),
        done: CancellationToken::new(),
    });
    let (local_tx, mut local_rx) = mpsc::channel(4);
    let local = Arc::new(WorkerState {
        worker: new_worker("local", 2),
        local: true,
        sender: local_tx,
        pending: Mutex::new(HashMap::new()),
        resync_pending: AtomicBool::new(false),
        ready: ready_channel(),
        stop: CancellationToken::new(),
        done: CancellationToken::new(),
    });
    let (remote_tx, mut remote_rx) = mpsc::channel(4);
    let remote = Arc::new(WorkerState {
        worker: new_worker("remote", 3),
        local: false,
        sender: remote_tx,
        pending: Mutex::new(HashMap::new()),
        resync_pending: AtomicBool::new(false),
        ready: ready_channel(),
        stop: CancellationToken::new(),
        done: CancellationToken::new(),
    });
    {
        let mut workers = supervisor.inner.workers.lock().await;
        workers.insert("local".to_string(), Arc::clone(&local));
        workers.insert("remote".to_string(), Arc::clone(&remote));
    }

    let frame = PluginFrame::data(event_bus_build_envelope(
        "vdfs",
        None,
        json!({ "path": "agent/source" }),
    ));
    route_worker_event(&supervisor.inner, &source, &source.worker, frame).await;

    let Outgoing::Event { frame: relayed } = remote_rx.recv().await.expect("remote event") else {
        panic!("expected remote event");
    };
    assert_eq!(
        relayed.value().expect("frame")["data"]["kind"],
        "vdfs",
        "跨进程事件应原样投递（中继标记在写帧时补）"
    );
    assert!(
        local_rx.try_recv().is_err(),
        "进程内执行体与宿主共享总线，不应再收到中继帧"
    );
}

#[tokio::test]
async fn full_event_destination_does_not_block_relay_and_receives_one_resync() {
    let temp = tempfile::tempdir().expect("tempdir");
    let supervisor = WorkerSupervisor::new(
        temp.path().to_path_buf(),
        crate::root_factory::tests::test_root_factory(),
    )
    .expect("supervisor");
    let worker = EpochRegistry::new("destination", temp.path())
        .expect("registry")
        .allocate(supervisor.inner.build_id.clone())
        .expect("epoch");
    let (sender, mut receiver) = mpsc::channel(1);
    let destination = Arc::new(WorkerState {
        worker,
        local: false,
        sender,
        pending: Mutex::new(HashMap::new()),
        resync_pending: AtomicBool::new(false),
        ready: ready_channel(),
        stop: CancellationToken::new(),
        done: CancellationToken::new(),
    });
    destination
        .sender
        .send(Outgoing::Event {
            frame: PluginFrame::data(json!({})),
        })
        .await
        .expect("fill destination");
    let frame = PluginFrame::data(event_bus_build_envelope(
        "vdfs.changed",
        None,
        json!({ "path": "agent/destination" }),
    ));

    relay_event(&destination, frame.clone());
    relay_event(&destination, frame);
    tokio::task::yield_now().await;
    let Outgoing::Event { .. } = receiver.recv().await.expect("queued event") else {
        panic!("expected queued event");
    };
    let Outgoing::Event { frame: marker } =
        tokio::time::timeout(std::time::Duration::from_secs(1), receiver.recv())
            .await
            .expect("resync timeout")
            .expect("resync")
    else {
        panic!("expected resync event");
    };
    assert_eq!(
        marker.value().expect("marker")["data"]["data"]["type"],
        EVENT_BUS_RESYNC_MARKER_TYPE
    );
    tokio::task::yield_now().await;
    assert!(!destination.resync_pending.load(Ordering::SeqCst));
    assert!(receiver.try_recv().is_err());
}

#[tokio::test]
async fn cancelled_dispatch_removes_pending_reply_and_durable_record() {
    let temp = tempfile::tempdir().expect("tempdir");
    let agent_dir = temp.path().join("agent");
    write_agent(&agent_dir, "child", None);
    let build = BuildId::parse(format!("{:064x}", 1)).expect("build");
    let worker = EpochRegistry::new(agent_addr_of("child"), &agent_dir)
        .expect("registry")
        .allocate(build)
        .expect("worker");
    let (sender, mut receiver) = mpsc::channel(1);
    let state = Arc::new(WorkerState {
        worker,
        local: false,
        sender,
        pending: Mutex::new(HashMap::new()),
        resync_pending: AtomicBool::new(false),
        ready: ready_channel(),
        stop: CancellationToken::new(),
        done: CancellationToken::new(),
    });
    state
        .sender
        .send(Outgoing::Event {
            frame: PluginFrame::data(json!({})),
        })
        .await
        .expect("fill outgoing channel");
    let id = RequestId::parse("cancelled-request").expect("id");
    let request_id = id.clone();
    let state_for_dispatch = Arc::clone(&state);
    let mut tasks = JoinSet::new();
    tasks.spawn(async move {
        deliver(
            &agent_addr_of("child"),
            agent_dir,
            &state_for_dispatch,
            request_id,
            message(&vdfs_write_route()),
            VdfsCaller::Model,
        )
        .await
    });
    for _ in 0..100 {
        if state.pending.lock().await.contains_key(&id) {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(state.pending.lock().await.contains_key(&id));
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}

    let inbox =
        DurableInbox::new(agent_addr_of("child"), temp.path().join("agent")).expect("inbox");
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            if state.pending.lock().await.is_empty()
                && inbox.recover().expect("recover").pending.is_empty()
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("cancelled dispatch cleanup");
    assert!(receiver.try_recv().is_ok(), "未发送的请求不得进入 worker");
}

/// 入队必须晚于 worker 就绪（= 启动快照已拍完）。
///
/// worker 在等 Ready 之前就发布到 `inner.workers`，并发派发能在那时拿到它。
/// 若此刻就把请求写进 `pending`，启动快照会把它当成「启动前的残留」重放，
/// 于是同一条请求被执行两次：先认领的赢，输的那次以
/// `worker 读取 失败（…pending…）` 结束，回给用户的正是这次发送的响应。
#[tokio::test]
async fn dispatch_waits_for_worker_ready_before_touching_the_inbox() {
    let temp = tempfile::tempdir().expect("tempdir");
    let agent_dir = temp.path().join("agent");
    write_agent(&agent_dir, "child", None);
    let build = BuildId::parse(format!("{:064x}", 1)).expect("build");
    let worker = EpochRegistry::new(agent_addr_of("child"), &agent_dir)
        .expect("registry")
        .allocate(build)
        .expect("worker");
    let (sender, mut receiver) = mpsc::channel(4);
    let (ready, _) = watch::channel(false);
    let state = Arc::new(WorkerState {
        worker,
        // 门只对进程内执行体（`local`）成立：子进程 worker 由 Ready 帧串行。
        local: true,
        sender,
        pending: Mutex::new(HashMap::new()),
        resync_pending: AtomicBool::new(false),
        ready,
        stop: CancellationToken::new(),
        done: CancellationToken::new(),
    });
    let id = RequestId::parse("ready-gated-request").expect("id");
    let request_id = id.clone();
    let state_for_dispatch = Arc::clone(&state);
    let dispatch = tokio::spawn(async move {
        deliver(
            &agent_addr_of("child"),
            agent_dir,
            &state_for_dispatch,
            request_id,
            message(&vdfs_write_route()),
            VdfsCaller::Model,
        )
        .await
    });

    // 未就绪：请求不得落进 `pending`，也不得占用 reply 槽。
    let inbox =
        DurableInbox::new(agent_addr_of("child"), temp.path().join("agent")).expect("inbox");
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert!(inbox.recover().expect("recover").pending.is_empty());
    assert!(state.pending.lock().await.is_empty());

    // 就绪之后照常入队并投递。
    let _ = state.ready.send(true);
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            if state.pending.lock().await.contains_key(&id) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("ready 后应完成入队");
    assert_eq!(
        inbox.recover().expect("recover").pending.len(),
        1,
        "就绪后请求必须落在 pending"
    );
    assert!(dispatch.await.expect("dispatch task").is_ok());
    assert!(matches!(
        receiver.try_recv(),
        Ok(Outgoing::Request { id: sent, .. }) if sent == id
    ));
}

/// 内置智能体（如 `assistant`）没有 `agent_adr` 格，但顶层清单按目录名列它。
/// 通讯录给出的地址必须真能定位到目录，否则「地址即身份」成了死链。
#[test]
fn an_agent_directory_without_a_declared_address_is_found_by_its_name() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(temp.path().join("assistant")).expect("agent dir");
    std::fs::write(
        temp.path().join("assistant/agent.json"),
        json!({ "id": "assistant", "metadata": { "title": "助手" } }).to_string(),
    )
    .expect("agent metadata");

    let (dir, addr) = find_agent_dir_by_addr(temp.path(), &agent_addr_of("assistant"))
        .expect("按目录名也要能找到");
    assert_eq!(dir, temp.path().join("assistant"));
    assert_eq!(addr, agent_addr_of("assistant"));
}
