//! `memory_file` 的测试夹具：把临时目录当成一个最小 VDFS 作用域插件。
//!
//! 生产侧只有 `MemoryFile::via(plugin, ctx, rel, …)` 一种构造；测试若想验证落位，
//! 就用这里的文件作用域插件参与同一条「route + Action」读写链路，不在生产类型上
//! 开测试专用后门。

use crate::memory_file::MemoryFile;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    respond, ActionRequest, Plugin, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginInvokeResponse, PluginMeta, PluginPayload, PluginSimpleRequest, VdfsAccess, VdfsContent,
    VdfsError, VdfsNode,
};

fn vctx() -> Arc<dyn PluginInvokeRequest> {
    Arc::new(PluginSimpleRequest::new(None, None))
}

/// 一个落在实际文件上的记忆作用域；`None` = 作用域不存在。
pub(crate) fn at(
    path: Option<PathBuf>,
    write_max_bytes: usize,
    inject_max_bytes: usize,
) -> MemoryFile {
    let Some(path) = path else {
        return MemoryFile::via(None, vctx(), "", write_max_bytes, inject_max_bytes);
    };
    let rel = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("MEMORY.md")
        .to_string();
    let root = path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
    let provider: Arc<dyn Plugin> = Arc::new(FileProvider { root });
    MemoryFile::via(
        Some(provider),
        vctx(),
        rel,
        write_max_bytes,
        inject_max_bytes,
    )
}

pub(crate) fn absent(write_max_bytes: usize, inject_max_bytes: usize) -> MemoryFile {
    MemoryFile::via(None, vctx(), "", write_max_bytes, inject_max_bytes)
}

struct FileProvider {
    root: PathBuf,
}

impl FileProvider {
    fn path(&self, path: &str) -> PathBuf {
        self.root.join(path)
    }
}

#[async_trait::async_trait]
impl Plugin for FileProvider {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("memory-file-fixture", "memory-file-fixture")
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let full = self.path(&path);
        match ctx.payload_key().as_deref() {
            Some(vdfs_read::ACTION_KEY) => {
                let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
                let node = match std::fs::metadata(&full) {
                    Ok(meta) => {
                        let name = full
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("MEMORY.md")
                            .to_string();
                        let mut node = VdfsNode::file(name, "", VdfsAccess::READ_WRITE);
                        node.size = Some(meta.len());
                        node.updated_at = meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs() as i64);
                        node
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        return Err(VdfsError::not_found("记忆文件不存在").into())
                    }
                    Err(e) => {
                        return Err(VdfsError::internal(format!("读取元数据失败：{e}")).into())
                    }
                };
                let caps = node.access;
                let mut out = vdfs_read::Response::at(path.clone(), node);
                if req.wants(vdfs_read::Face::Body, caps) {
                    let text = std::fs::read_to_string(&full)
                        .map_err(|e| VdfsError::internal(format!("读取失败：{e}")))?;
                    out.body = Some(vdfs_read::Body::of(VdfsContent::text(text)));
                }
                respond(&out)
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                let req = ctx.payload::<vdfs_write::Request>()?;
                if let Some(parent) = full.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| VdfsError::internal(format!("创建记忆目录失败：{e}")))?;
                }
                std::fs::write(&full, req.content.text.unwrap_or_default())
                    .map_err(|e| VdfsError::internal(format!("写入失败：{e}")))?;
                respond(&vdfs_write::Response {
                    adr: None,
                    name: None,
                    created: true,
                })
            }
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}
