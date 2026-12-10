//! `process.rs` 单元测试。

use super::*;
use crate::config::KIND_CUSTOM;

fn unused_port_config() -> EngineConfig {
    EngineConfig {
        id: "probe".into(),
        name: "probe".into(),
        kind: KIND_CUSTOM.into(),
        host: "127.0.0.1".into(),
        // 端口 1 在普通进程下不可监听：状态探测因此稳定给出「未运行」。
        port: 1,
        ..Default::default()
    }
}

#[tokio::test]
async fn status_reports_not_running_and_still_offers_endpoint() {
    let runtime = EngineRuntime::new();
    let status = runtime.status(&unused_port_config()).await;
    assert!(!status.running);
    assert!(!status.ready);
    assert!(!status.managed);
    assert_eq!(status.endpoint, "http://127.0.0.1:1/v1");
}

#[tokio::test]
async fn stop_without_managed_child_is_a_no_op_with_reason() {
    let runtime = EngineRuntime::new();
    let status = runtime.stop(&unused_port_config()).await.expect("不报错");
    assert!(!status.ready);
    assert!(!status.managed);
    assert!(status.message.contains("不是由本插件启动"));
}

#[tokio::test]
async fn start_rejects_disabled_engine_before_spawning() {
    let runtime = EngineRuntime::new();
    let mut cfg = unused_port_config();
    cfg.executable = "definitely-not-a-real-binary".into();
    cfg.enabled = false;
    let err = runtime
        .start(&cfg, "m.gguf", None)
        .await
        .expect_err("停用引擎不得启动");
    assert!(err.contains("已停用"));
}
