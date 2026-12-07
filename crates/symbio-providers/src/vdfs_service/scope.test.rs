use super::*;
use symbio_plugin_api::{
    payload_as, plugin_error_as_vdfs, IntoPayload, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginSimpleRequest,
};

type Ctx = Arc<dyn PluginInvokeRequest>;

fn vctx() -> Ctx {
    Arc::new(PluginSimpleRequest::new(None, None))
}

/// route + Action 信封下的调用：动作/载荷一次写进 ctx，域错误从 PluginError 翻回
async fn call<T>(p: Arc<dyn Plugin>, addr: &str, payload: impl IntoPayload) -> VdfsResult<T>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Clone + Send + Sync + 'static,
{
    let ctx = vctx();
    ctx.set_payload(payload).unwrap();
    let resp = p
        .route(addr.to_string(), ctx)
        .await
        .map_err(plugin_error_as_vdfs)?;
    payload_as(resp)
}

#[tokio::test]
async fn scoped_read_write_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let provider: Arc<dyn Plugin> = Arc::new(ScopeDirVdfs::at(dir.path().to_path_buf()));

    let r = call::<vdfs_write::Response>(
        provider.clone(),
        "MEMORY.md",
        vdfs_write::Request {
            content: VdfsContent::text("hello scope"),
        },
    )
    .await
    .unwrap();
    assert!(r.created);

    let content = call::<VdfsContent>(provider.clone(), "MEMORY.md", vdfs_read::ACTION_KEY)
        .await
        .unwrap();
    assert_eq!(content.text.as_deref(), Some("hello scope"));

    // 真实文件落在根下，没有外层目录泄漏
    assert_eq!(
        std::fs::read_to_string(dir.path().join("MEMORY.md")).unwrap(),
        "hello scope"
    );
}

#[tokio::test]
async fn parent_segment_and_absolute_path_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let provider: Arc<dyn Plugin> = Arc::new(ScopeDirVdfs::at(dir.path().to_path_buf()));

    let bad = call::<VdfsContent>(provider.clone(), "../escape.md", vdfs_read::ACTION_KEY).await;
    assert!(bad.is_err(), "父段地址必须被拒绝");

    let bad = call::<VdfsContent>(provider, "/etc/passwd", vdfs_read::ACTION_KEY).await;
    assert!(bad.is_err(), "绝对路径必须被拒绝");
}

#[tokio::test]
async fn list_and_stat_see_only_scope_entries() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("AGENTS.md"), "agent memory").unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    let provider: Arc<dyn Plugin> = Arc::new(ScopeDirVdfs::at(dir.path().to_path_buf()));

    let items = call::<Vec<VdfsItem>>(provider.clone(), "", vdfs_list::Request::default())
        .await
        .unwrap();
    let names: Vec<_> = items.iter().map(|n| n.node.name.as_str()).collect();
    assert!(names.contains(&"AGENTS.md"));
    assert!(names.contains(&"sub"));

    let node = call::<VdfsNode>(provider.clone(), "AGENTS.md", vdfs_stat::ACTION_KEY)
        .await
        .unwrap();
    assert_eq!(node.name, "AGENTS.md");
    assert_eq!(node.size, Some("agent memory".len() as u64));
}

#[test]
fn physical_root_is_controlled_exposure() {
    let dir = tempfile::tempdir().unwrap();
    let provider = ScopeDirVdfs::at(dir.path().to_path_buf());
    assert_eq!(provider.physical_root(), dir.path());
}

#[tokio::test]
async fn stat_and_list_carry_the_modified_time() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("AGENTS.md"), "mtime").unwrap();
    let provider: Arc<dyn Plugin> = Arc::new(ScopeDirVdfs::at(dir.path().to_path_buf()));

    let stat = call::<VdfsNode>(provider.clone(), "AGENTS.md", vdfs_stat::ACTION_KEY)
        .await
        .unwrap();
    assert!(stat.updated_at.is_some(), "Stat 必须带 mtime，供按时间淘汰");

    let list = call::<Vec<VdfsItem>>(provider, "", vdfs_list::Request::default())
        .await
        .unwrap();
    assert!(
        list.iter().any(|n| n.node.updated_at.is_some()),
        "List 也要带 mtime"
    );
}

#[tokio::test]
async fn binary_files_roundtrip_as_base64() {
    let dir = tempfile::tempdir().unwrap();
    let provider: Arc<dyn Plugin> = Arc::new(ScopeDirVdfs::at(dir.path().to_path_buf()));
    let bytes = vec![0u8, 1, 2, 0xff, 0xfe, 0x80];
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);

    call::<vdfs_write::Response>(
        provider.clone(),
        "cache/index.bin",
        vdfs_write::Request {
            content: VdfsContent::binary(encoded.clone(), bytes.len() as u64),
        },
    )
    .await
    .unwrap();

    let content = call::<VdfsContent>(provider, "cache/index.bin", vdfs_read::ACTION_KEY)
        .await
        .unwrap();
    assert_eq!(
        content.b64.as_deref(),
        Some(encoded.as_str()),
        "非 UTF-8 以 b64 返回"
    );
    assert_eq!(content.size, bytes.len() as u64);
    assert!(content.text.is_none());
}

/// 开轮注入不得覆盖上层已重挂的 agent 作用域（T15：子空间会话要读自己的 AGENTS.md）
#[tokio::test]
async fn round_injection_keeps_the_existing_agent_scope() {
    use symbio_platform::sdk::agent::{AgentHome, AGENT_KEY};
    // 测试数据：会话地址（部署身份段名取自 deploy 常量，不写字面量）。
    let agent_addr = |name: &str| {
        symbio_platform::sdk::vdfs::join_addr(
            symbio_platform::kernel::vdfs::VAP_SCHEME,
            &format!("{}/{}", symbio_platform::deploy::PLUGIN_ID_AGENT, name),
        )
    };

    let work_dir = tempfile::tempdir().unwrap();
    let agent_dir = tempfile::tempdir().unwrap();
    std::fs::write(agent_dir.path().join("AGENTS.md"), "评审子智能体").unwrap();

    let ctx: Ctx = Arc::new(PluginSimpleRequest::new(None, None));
    // 模拟 owner 插件在子树 ctx 上按子智能体目录重挂的那一份（地址 = 子智能体）。
    let sub_scoped: Arc<dyn Plugin> = Arc::new(ScopeDirVdfs::at(agent_dir.path().to_path_buf()));
    ctx.set(
        AGENT_KEY,
        AgentHome::with_work(agent_addr("child"), Some(sub_scoped), None),
    );

    attach_round_providers(
        &*ctx,
        Some(agent_home_from_addr(
            &agent_addr("main"),
            Some(agent_dir.path()),
            Some(work_dir.path()),
        )),
    );

    // agent 层仍是子智能体地址与目录，而不是被本会话顶回
    let kept = ctx.get(AGENT_KEY).unwrap();
    assert!(kept.addr().ends_with("/child"), "{}", kept.addr());
    let store = kept.store().unwrap();
    let read = call::<VdfsContent>(store, "AGENTS.md", vdfs_read::ACTION_KEY)
        .await
        .unwrap();
    assert_eq!(read.text.as_deref(), Some("评审子智能体"));

    // 工作区按本次开轮参数补上（地址树里的 `work/` 段与 `work` 视图同源）
    assert!(kept.work_store().is_some());
}
