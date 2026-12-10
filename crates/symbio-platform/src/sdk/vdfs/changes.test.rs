//! `changes.rs` 的单元测试：直投总线的发布语义。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。
//!
//! 本 crate 的测试进程里**没有声明 event_bus 投递实现**（`PUBLISHER` 为 `None`），
//! 所以这些用例钉的是**形状契约**（`VdfsChange::bare` / `with_data` 的序列化）与
//! **静默语义**（无声明时发布不炸、不残留状态），不测投递——投递的行为钉子住在
//! `symbio-plugin-event_bus` 的 `bus.test.rs`。

use super::*;
use crate::kernel::vdfs::VdfsChange;

/// `VdfsChange::bare` 的序列化就是总线上的载荷形状：`{path}`，无 `data` 字段。
#[test]
fn bare_change_serializes_to_path_only() {
    let change = VdfsChange::bare("agent/a/message/m1");
    let value = serde_json::to_value(&change).expect("应可序列化");
    assert_eq!(value["path"], "agent/a/message/m1");
    assert!(
        value.get("data").is_none(),
        "无载荷变更不得带 data 字段：{:#?}",
        value
    );
}

/// `VdfsChange::with_data` 把业务载荷挂进 `data`（消息帧 / 节点视图走这条）。
#[test]
fn change_with_data_carries_payload() {
    let change = VdfsChange::with_data("agent/a/message/m1", serde_json::json!({ "n": 1 }));
    let value = serde_json::to_value(&change).expect("应可序列化");
    assert_eq!(value["path"], "agent/a/message/m1");
    assert_eq!(value["data"]["n"], 1);
}

/// 无声明时（测试进程没装 event_bus 插件）发布静默：不炸、不残留状态。
#[tokio::test]
async fn notify_without_publisher_is_silent() {
    vdfs_notify_change("vdfs", "agent/a/message/m1");
    // 发布入口只认声明的端口；本 crate 不声明，调用恒静默（无 panic、无残留）
    crate::sdk::event_bus::EventBus::try_publish("vdfs", None, serde_json::json!({ "path": "x" }));
    vdfs_notify_change("vdfs", "a");
}
