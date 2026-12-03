//! `crates/symbio-providers/src/vdfs_service/memory.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;

use symbio_platform::kernel::vdfs::{VdfsChange, VdfsChangeSink};
use symbio_plugin_api::vdfs_action;
use symbio_plugin_api::{
    payload_as, plugin_error_as_vdfs, IntoPayload, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginSimpleRequest,
};

type Ctx = Arc<dyn PluginInvokeRequest>;

fn vctx() -> Ctx {
    Arc::new(PluginSimpleRequest::new(None, None))
}

/// route + Action 信封下的调用：动作/载荷一次写进 ctx，域错误从 PluginError 翻回
async fn call<T>(
    p: impl Plugin + Clone + 'static,
    addr: &str,
    payload: impl IntoPayload,
) -> VdfsResult<T>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Clone + Send + Sync + 'static,
{
    let ctx = vctx();
    ctx.set_payload(payload).unwrap();
    let resp = Arc::new(p)
        .route(addr.to_string(), ctx)
        .await
        .map_err(plugin_error_as_vdfs)?;
    payload_as(resp)
}

#[tokio::test]
async fn ops_mirror_the_disk_shapes() {
    let m = MemoryVdfs::new("model");

    let items = call::<Vec<VdfsItem>>(m.clone(), "", vdfs_list::Request::default())
        .await
        .unwrap();
    assert!(items.is_empty(), "空表也是合法的清单");
    let r = call::<vdfs_write::Response>(
        m.clone(),
        "p1.model",
        vdfs_write::Request {
            content: VdfsContent::text("{\"id\":\"p1\"}"),
        },
    )
    .await
    .unwrap();
    assert!(r.created);
    // 具名写**不回传地址**：写哪儿是调用方自己说的；呈现扩展名也不是地址的一部分
    assert!(
        r.name.is_none(),
        "名字是调用方给的，provider 没有新名字可交回"
    );
    let c = call::<VdfsContent>(m.clone(), "p1", vdfs_read::ACTION_KEY)
        .await
        .unwrap();
    assert_eq!(c.as_text(), Some("{\"id\":\"p1\"}"));
    let n = call::<VdfsNode>(m.clone(), "p1.model", vdfs_stat::ACTION_KEY)
        .await
        .unwrap();
    assert_eq!(n.name, "p1");
    call_unit(m.clone(), "p1", vdfs_delete::Request { recursive: false })
        .await
        .unwrap();
    let err = call_unit(m.clone(), "p1", vdfs_delete::Request { recursive: false })
        .await
        .unwrap_err();
    assert!(
        matches!(err, VdfsError::NotFound(_)),
        "删除不存在的条目必须报 NotFound：{err:?}"
    );
}

/// 无形响应动作（delete / watch / unwatch）：空载荷，只关心成败与错误形状
async fn call_unit(
    p: impl Plugin + Clone + 'static,
    addr: &str,
    payload: impl IntoPayload,
) -> VdfsResult<()> {
    let ctx = vctx();
    ctx.set_payload(payload).unwrap();
    Arc::new(p)
        .route(addr.to_string(), ctx)
        .await
        .map_err(plugin_error_as_vdfs)?;
    Ok(())
}

/// 克隆共享同一张表：每次 traverse 重新构造 provider 也不会读到旧清单
#[test]
fn clones_share_one_table() {
    let a = MemoryVdfs::new("model");
    let b = a.clone();
    a.set("p1", "x");
    assert_eq!(b.get("p1").as_deref(), Some("x"));
    b.remove("p1");
    assert!(a.get("p1").is_none());
}

/// 镜像刷新（整表替换）不广播，逐条写广播——批量灌入不该打扰订阅方
///
/// 广播频道按 `kind` 全局持有（同一 provider 会被每次 traverse 重新构造），
/// 因此订阅类测试必须用**独占的 kind**，否则与同 binary 内其它测试互相串台。
#[tokio::test]
async fn replace_all_is_silent_set_is_announced() {
    let m = MemoryVdfs::new("watch-model");
    let seen: Arc<RwLock<Vec<VdfsChange>>> = Arc::new(RwLock::new(Vec::new()));
    let sink: VdfsChangeSink = {
        let seen = seen.clone();
        Arc::new(move |c: VdfsChange| {
            seen.write().unwrap().push(c);
        })
    };
    // sink 经 ctx 键传入；动作标识在标记桶上（route 地址 `""` = 自身根）
    let ctx = vctx();
    ctx.set_payload(vdfs_watch::ACTION_KEY).unwrap();
    ctx.set(VDFS_SINK, sink);
    Arc::new(m.clone()).route(String::new(), ctx).await.unwrap();

    m.replace_all(vec![("quiet".to_string(), "1".to_string())]);
    m.set("loud", "2");
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let paths: Vec<String> = seen
        .read()
        .unwrap()
        .iter()
        .map(|c| c.path.clone())
        .collect();
    assert_eq!(paths, vec!["loud".to_string()]);
    assert!(
        seen.read().unwrap()[0].data.is_none(),
        "资源信号无载荷：信封没有操作枚举，消费端回读收敛"
    );

    // 整表替换同样是静默的（且丢掉旧条目）
    m.replace_all(vec![("p9".to_string(), "3".to_string())]);
    assert!(m.get("quiet").is_none());
    assert!(m.get("p9").is_some());
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert_eq!(seen.read().unwrap().len(), 1);
    let ctx = vctx();
    ctx.set_payload(vdfs_unwatch::ACTION_KEY).unwrap();
    Arc::new(m.clone()).route(String::new(), ctx).await.unwrap();
    m.set("again", "4");
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(
        seen.read().unwrap().len(),
        1,
        "unwatch 后不得再收到事件（watch/unwatch 严格配对）"
    );
}

/// 无持久化能力的操作保持 `NotImplemented`
#[tokio::test]
async fn unsupported_ops_stay_not_implemented() {
    let m = MemoryVdfs::new("model");
    let err = call_unit(m.clone(), "d", vdfs_mkdir::ACTION_KEY)
        .await
        .unwrap_err();
    assert!(
        matches!(err, VdfsError::NotImplemented),
        "内存条目没有目录语义：{err:?}"
    );
    let err = call_unit(
        m.clone(),
        "p1",
        vdfs_action::Request {
            action: "export".to_string(),
            payload: None,
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, VdfsError::NotImplemented),
        "节点动作是 owner 插件的自持动词，本存储不接：{err:?}"
    );
    let err = call::<vdfs_write::Response>(
        m.clone(),
        "p1",
        vdfs_write::Request {
            content: VdfsContent::binary("eA==", 1),
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, VdfsError::Invalid(_)),
        "内存型条目不支持整包导入：{err:?}"
    );
}
