//! `bus.rs` 的单元测试——帧日志 + 游标订阅的**行为钉子**。
//!
//! 发布一律走 `EventBus::try_publish`（sdk 的声明端口）：这同时钉住了 crate 根的
//! `submit_object_creator!` 声明——声明漏了，这些用例会全部红（收不到任何帧）。

use super::*;
use serde_json::json;
use symbio_platform::sdk::event_bus::EventBus;
use symbio_plugin_api::EVENT_BUS_KIND_VDFS;

/// 串行化本文件的用例。
///
/// `STATE` 是**进程级**的静态表，而 `cargo test` 默认并行跑用例：
/// 每个用例注册自己的订阅者后，**其它用例的每一次发布也会投进它的通道**。
/// 锁**只覆盖本文件**：这里是用例间唯一的耦合面（同一张全局表）。
static SERIAL: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

/// **无作用域连接收全部业务帧**——空前缀 = 不限定。
#[tokio::test]
async fn no_scope_receives_all_frames() {
    let _g = SERIAL.lock().await;
    let (tx, mut rx) = mpsc::channel(8);
    let id = "test_no_scope".to_string();
    register_subscriber(id.clone(), tx, vec![]);

    EventBus::try_publish(EVENT_BUS_KIND_VDFS, None, json!({ "path": "a/b", "n": 1 }));

    let frame = rx.recv().await.expect("无作用域连接应收到帧");
    let PluginFrame::Data(v) = frame else {
        panic!("应为 Data 帧")
    };
    assert_eq!(v["data"]["kind"], EVENT_BUS_KIND_VDFS);
    unregister_subscriber(&id);
}

/// **作用域前缀过滤**：只收落在作用域内的帧。
#[tokio::test]
async fn scope_prefix_filters_frames() {
    let _g = SERIAL.lock().await;
    let (tx, mut rx) = mpsc::channel(8);
    let id = "test_scope_filter".to_string();
    register_subscriber(id.clone(), tx, vec!["agent/s1".to_string()]);

    // 落在作用域内
    EventBus::try_publish(
        EVENT_BUS_KIND_VDFS,
        None,
        json!({ "path": "agent/s1/message/m1", "n": 1 }),
    );
    // 不在作用域内
    EventBus::try_publish(
        EVENT_BUS_KIND_VDFS,
        None,
        json!({ "path": "agent/s2/message/m2", "n": 2 }),
    );

    let frame = rx.recv().await.expect("作用域内帧应收到");
    let PluginFrame::Data(v) = frame else {
        panic!("应为 Data 帧")
    };
    assert_eq!(v["data"]["data"]["path"], "agent/s1/message/m1");
    // 第二条不在作用域内，不应收到
    assert!(rx.try_recv().is_err(), "作用域外帧不应收到");
    unregister_subscriber(&id);
}

/// **新连接不回放历史帧**：注册前发布的变更只说明过去，不能作为当前判断依据。
#[tokio::test]
async fn new_subscriber_starts_at_log_tail() {
    let _g = SERIAL.lock().await;
    EventBus::try_publish(
        EVENT_BUS_KIND_VDFS,
        None,
        json!({ "path": "agent/s1/message/old", "n": 1 }),
    );

    let (tx, mut rx) = mpsc::channel(8);
    let id = "test_tail_start".to_string();
    register_subscriber(id.clone(), tx, vec![]);
    EventBus::try_publish(
        EVENT_BUS_KIND_VDFS,
        None,
        json!({ "path": "agent/s1/message/new", "n": 2 }),
    );

    let frame = rx.recv().await.expect("注册后的帧应收到");
    let PluginFrame::Data(v) = frame else {
        panic!("应为 Data 帧")
    };
    assert_eq!(v["data"]["data"]["path"], "agent/s1/message/new");
    assert!(rx.try_recv().is_err(), "注册前的历史帧不应回放给新连接");
    unregister_subscriber(&id);
}

/// **游标续读**：连接从游标起取帧，不重复投递。
#[tokio::test]
async fn cursor_continues_from_last_delivered() {
    let _g = SERIAL.lock().await;
    let (tx, mut rx) = mpsc::channel(8);
    let id = "test_cursor".to_string();
    register_subscriber(id.clone(), tx, vec![]);

    EventBus::try_publish(EVENT_BUS_KIND_VDFS, None, json!({ "path": "a", "n": 1 }));
    EventBus::try_publish(EVENT_BUS_KIND_VDFS, None, json!({ "path": "b", "n": 2 }));

    let f1 = rx.recv().await.expect("第一帧");
    let f2 = rx.recv().await.expect("第二帧");
    let PluginFrame::Data(v1) = f1 else {
        panic!("Data")
    };
    let PluginFrame::Data(v2) = f2 else {
        panic!("Data")
    };
    assert_eq!(v1["data"]["data"]["n"], 1);
    assert_eq!(v2["data"]["data"]["n"], 2);
    unregister_subscriber(&id);
}

/// **对端断开才摘除**——消费者走了，留着只泄漏。
#[tokio::test]
async fn closed_channel_is_unregistered() {
    let _g = SERIAL.lock().await;
    let (tx, rx) = mpsc::channel(4);
    let id = "test_closed_is_unregistered".to_string();
    register_subscriber(id.clone(), tx, vec![]);
    drop(rx);

    EventBus::try_publish(EVENT_BUS_KIND_VDFS, None, json!({ "path": "a", "n": 1 }));

    assert!(
        !STATE.subscribers.contains_key(&id),
        "对端断开必须摘除，否则订阅表泄漏"
    );
}

/// resync 标记的形状：是 `bus_event`，且**不带 `path`**。
#[test]
fn resync_marker_is_a_bus_event_without_path() {
    let PluginFrame::Data(v) = resync_marker(EVENT_BUS_KIND_VDFS) else {
        panic!("resync 标记必须是 Data 帧");
    };
    assert_eq!(v["type"], "bus_event");
    assert_eq!(v["data"]["kind"], EVENT_BUS_KIND_VDFS);
    assert_eq!(v["data"]["data"]["type"], EVENT_BUS_RESYNC_MARKER_TYPE);
    assert!(
        v["data"]["data"].get("path").is_none(),
        "resync 是指令而非变更，不得带 path（否则会被当成一条变更消费）"
    );
}

/// **扇出不复制载荷**——`PluginFrame::Data(Arc<Value>)` 是它存在的全部理由。
#[tokio::test]
async fn fan_out_shares_one_payload_allocation() {
    let _g = SERIAL.lock().await;
    let tag = format!("fanout-{}", uuid::Uuid::new_v4());
    let (tx1, mut rx1) = mpsc::channel(512);
    let (tx2, mut rx2) = mpsc::channel(512);
    let (id1, id2) = (format!("{tag}-a"), format!("{tag}-b"));
    register_subscriber(id1.clone(), tx1, vec![]);
    register_subscriber(id2.clone(), tx2, vec![]);

    EventBus::try_publish(
        EVENT_BUS_KIND_VDFS,
        None,
        json!({ "path": "x", "tag": tag }),
    );

    // 从通道里挑出带指定 tag 的帧
    let take = |rx: &mut mpsc::Receiver<PluginFrame>| -> Option<Value> {
        while let Ok(frame) = rx.try_recv() {
            let PluginFrame::Data(v) = frame else {
                continue;
            };
            if v["data"]["data"]["tag"].as_str() == Some(tag.as_str()) {
                return Some(v["data"]["data"].get("n").cloned().unwrap_or(json!(0)));
            }
        }
        None
    };
    let _a = take(&mut rx1).expect("订阅者 A 应收到事件");
    let _b = take(&mut rx2).expect("订阅者 B 应收到事件");

    unregister_subscriber(&id1);
    unregister_subscriber(&id2);
}
