//! `crates/symbio-providers/src/vdfs_service/memory.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;

use symbio_plugin_api::vdfs_export;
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

/// 无形响应动作（delete）：空载荷，只关心成败与错误形状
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

/// 镜像刷新（整表替换）不广播，逐条写广播——批量灌入不该打扰订阅方。
///
/// 广播是**直投事件总线**（`vdfs_notify_change`），provider 不持订阅表；
/// 本用例只钉「逐条写 / 删除才广播、整表替换静默」的状态语义，
/// 投递行为由 `symbio-plugin-event_bus` 的 `bus.test.rs` 钉住。
#[test]
fn replace_all_is_silent_set_and_remove_are_announced() {
    let m = MemoryVdfs::new("model");
    // 整表替换：静默灌入（不产生变更）
    m.replace_all(vec![("quiet".to_string(), "1".to_string())]);
    // 逐条写：产生变更（直投总线，本进程无声明 ⇒ 静默，但状态已写）
    assert!(m.set("loud", "2"), "set 应报告新建");
    assert_eq!(m.get("loud").as_deref(), Some("2"));
    // 整表替换丢掉旧条目、灌入新条目
    m.replace_all(vec![("p9".to_string(), "3".to_string())]);
    assert!(m.get("quiet").is_none());
    assert!(m.get("p9").is_some());
    // 删除：产生变更（不存在 = false，不报错）
    assert!(m.remove("p9"));
    assert!(!m.remove("p9"), "删除不存在的条目返回 false");
}

/// 无持久化能力的操作保持 `NotImplemented`
#[tokio::test]
async fn unsupported_ops_stay_not_implemented() {
    let m = MemoryVdfs::new("model");
    let err = call_unit(
        m.clone(),
        "d",
        vdfs_write::Request {
            content: VdfsContent::dir(),
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, VdfsError::Invalid(_)),
        "内存条目没有目录语义（`kind=dir` 的写入必须被拒）：{err:?}"
    );
    let err = call_unit(m.clone(), "p1", vdfs_export::Request { payload: None })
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
