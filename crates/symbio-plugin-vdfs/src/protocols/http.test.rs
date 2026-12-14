//! `protocols::http` 的判据：URL 上的非读动作必须显式拒绝。

use super::*;
use symbio_plugin_api::PluginSimpleRequest;

/// 写动作落在 URL 上时**显式拒绝**，不许退化成工作目录里的同名路径。
///
/// 退化是最坏的失败形态：`https://…/x` 会被当成相对路径落到磁盘，
/// 模型收到「文件不存在」而不是「这里不支持写」。
#[tokio::test]
async fn non_read_actions_are_rejected_instead_of_falling_back_to_disk() {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set_payload("vdfs.write").unwrap();
    let err = HttpProtocol::new()
        .call("https://example.com/", &ctx)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("只支持只读读取"),
        "URL 上的写动作必须显式拒绝，不能退化成本机路径：{err}"
    );
}
