//! `protocols::http` 的判据：URL 上的非读动作必须显式拒绝，读族两动作（stat / read）都必须答。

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
        err.to_string().contains("只支持读取"),
        "URL 上的写动作必须显式拒绝，不能退化成本机路径：{err}"
    );
}

/// `stat` 必须答：模型侧只有一个读工具，它先取自述再按访问位取面。
///
/// 不答 `stat` 的后果是那条链路在第一步就断，而模型没有第二个工具可换——
/// 报错说「不支持 vdfs.stat」时它只会再试一次同一个工具。
#[tokio::test]
async fn stat_answers_with_a_readonly_leaf_node_without_touching_the_network() {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set_payload(symbio_plugin_api::vdfs_stat::ACTION_KEY)
        .unwrap();
    let resp = HttpProtocol::new()
        .call("https://example.com/docs/page.html?a=1#frag", &ctx)
        .await
        .expect("stat 不该发请求，也不该失败");
    let node: symbio_plugin_api::VdfsNode = symbio_plugin_api::payload_as(resp).unwrap();
    assert_eq!(
        node.name, "page.html",
        "名字取地址末段（去掉 query / fragment）"
    );
    assert!(node.access.read && !node.access.list && !node.access.write);
    assert_eq!(node.effective_ext().as_deref(), Some("html"));
}

/// 只有主机名的 URL：名字取主机名，不能是空串（空名字在清单里就是一行空白）。
#[tokio::test]
async fn a_bare_host_url_names_itself_by_the_host() {
    let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set_payload(symbio_plugin_api::vdfs_stat::ACTION_KEY)
        .unwrap();
    let resp = HttpProtocol::new()
        .call("https://example.com/", &ctx)
        .await
        .unwrap();
    let node: symbio_plugin_api::VdfsNode = symbio_plugin_api::payload_as(resp).unwrap();
    assert_eq!(node.name, "example.com");
}
