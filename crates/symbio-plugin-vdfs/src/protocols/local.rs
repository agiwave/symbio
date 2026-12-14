//! 本机文件系统协议实现 —— 默认分支
//!
//! 物理磁盘实现住在 `symbio-providers::disk`，与容器和工具链共用一份。这里只做
//! 协议角色绑定：其余一切地址（相对、POSIX 绝对、Windows 盘符 / UNC）都落这里。

use std::sync::Arc;
use symbio_plugin_api::{PluginInvokeRequest, PluginInvokeResponse, PluginPayload};

pub type LocalFs = Arc<crate::physical::PhysicalFs>;

pub struct LocalProtocol {
    fs: LocalFs,
}

impl LocalProtocol {
    pub fn new(fs: LocalFs) -> Self {
        Self { fs }
    }

    pub async fn call(
        &self,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        self.fs.call(path, ctx).await
    }
}
