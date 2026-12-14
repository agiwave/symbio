//! vap:// 协议实现 —— 落到 parent（composite 注册根）
//!
//! 虚拟地址不在这里解析拓扑：完整 `vap://…` 地址与动作载荷原样交给容器根，
//! 容器按首段找属主。本实现只负责两件翻译：
//! 1. 把调用 ctx 的父地址重置为方案根（避免工具轮次的智能体地址污染绝对资源）；
//! 2. list 结果的条目地址翻回展示口径。
//!
//! 无容器登记时按空目录降级：根可列、可 stat，其余地址 NotFound。

use super::{empty_virtual, retag, root_ctx};
use std::sync::Arc;
use symbio_plugin_api::{
    payload_as, respond, vdfs_read, Plugin, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginInvokeResponse, PluginPayload,
};

/// 虚拟半的落地：完整 `vap://` 地址原样交给容器根。
pub struct VapProtocol {
    /// 容器注册根。门面由 `resolve_fs` **按请求**构造、一次调用即丢弃，不跨插件
    /// 重建存活；根实例来自能力行 / 父容器，不是缓存的兄弟引用
    /// （清除条件：门面若改为长驻，须改为调用时取根）。
    // plugin-entry-allow E-007: 按请求构造，不跨插件重建存活——同上行理由。
    root: Option<Arc<dyn Plugin>>,
}

impl VapProtocol {
    pub fn new(root: Option<Arc<dyn Plugin>>) -> Self {
        Self { root }
    }

    pub async fn call(
        &self,
        addr: &str,
        rel: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let Some(root) = self.root.clone() else {
            return empty_virtual(&ctx.payload_key().unwrap_or_default(), rel);
        };

        let root_ctx = root_ctx(ctx);
        let resp = root.route(addr.to_string(), root_ctx).await?;
        // 虚拟层的地址口径与磁盘层不同：子项地址要按 `vap://` 的展示形式重标一次。
        // 读回包是唯一形态，重标只作用于 `children` 面。
        if ctx.payload_key().as_deref() == Some(vdfs_read::ACTION_KEY) {
            let mut r = payload_as::<vdfs_read::Response>(resp)?;
            if let Some(children) = r.children.as_mut() {
                retag(&mut children.items);
            }
            return respond(&r);
        }
        Ok(resp)
    }
}
