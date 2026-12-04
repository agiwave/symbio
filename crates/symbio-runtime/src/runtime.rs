use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, Weak};

use async_trait::async_trait;
use serde_json::Value;
use symbio_http::{clear_invoke_dispatcher, set_invoke_dispatcher, InvokeDispatcher};
use symbio_platform::kernel::plugin::{
    Plugin, PluginError, PluginInvokeRequest, PluginInvokeRequestExt, PluginMessageWire,
    PluginPayload, PluginPayloadWire, PluginSimpleRequest, PluginStopReason,
};
use symbio_platform::sdk::keys::TRACE_ID;
use symbio_plugin_api::routes::{ROUTE_HOME_GET_HOMEDIR, ROUTE_HOME_RELOAD};
use symbio_plugin_api::{SymbioKey, VdfsCaller, PLUGIN_FILE, PLUGIN_PATH_KEY, VDFS_CALLER};
use tracing::{debug, error};

use crate::root_factory::RootFactory;
use crate::worker::{is_worker_agent_route, WorkerSupervisor};

/// One runtime tree shared by embedded clients and the standalone Server.
pub struct RuntimeHost {
    root: Arc<dyn Plugin>,
    supervisor: Option<Arc<WorkerSupervisor>>,
    homedir: Arc<tokio::sync::RwLock<PathBuf>>,
}

const HOST_VDFS_PROTECTED_ROOTS: &str = "vdfs_protected_roots";

fn fallback_homedir() -> PathBuf {
    std::env::var_os("SYMBIO_HOMEDIR")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".symbio")))
        .unwrap_or_else(|| PathBuf::from(".symbio"))
}

fn vdfs_protected_roots(homedir: &Path) -> Vec<String> {
    let mut roots = Vec::new();
    let home_manifest = homedir.join(PLUGIN_FILE);
    if home_manifest.is_file() {
        roots.push(home_manifest);
    }
    if let Ok(entries) = std::fs::read_dir(homedir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let manifest = path.join(PLUGIN_FILE);
            if !manifest.is_file() {
                continue;
            }
            if path.file_name().is_some_and(|name| name == "work") {
                roots.push(manifest);
            } else {
                roots.push(path);
            }
        }
    }
    let worker = homedir.join("worker");
    if worker.is_dir() {
        roots.push(worker);
    }
    roots.sort();
    roots.dedup();
    roots
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

pub(crate) fn attach_vdfs_protected_roots(ctx: &dyn PluginInvokeRequest, homedir: &Path) {
    ctx.set_raw(
        HOST_VDFS_PROTECTED_ROOTS,
        Arc::new(vdfs_protected_roots(homedir)),
    );
}

pub(crate) fn attach_vdfs_protected_roots_from_env(ctx: &dyn PluginInvokeRequest) {
    if let Some(homedir) = std::env::var_os("SYMBIO_HOMEDIR") {
        attach_vdfs_protected_roots(ctx, Path::new(&homedir));
    }
}

struct RuntimeDispatcher {
    host: OnceLock<Weak<RuntimeHost>>,
}

fn worker_reply_to_payload(reply: PluginMessageWire) -> Result<PluginPayload, String> {
    match serde_json::from_value::<PluginPayloadWire>(reply.payload)
        .map_err(|error| error.to_string())?
    {
        PluginPayloadWire::Data(value) => Ok(PluginPayload::new(&value)),
        PluginPayloadWire::Connection(_) => Err("worker 不应返回跨进程会话通道".to_string()),
    }
}

#[async_trait]
impl InvokeDispatcher for RuntimeDispatcher {
    async fn invoke_agent(
        &self,
        message: PluginMessageWire,
        caller: VdfsCaller,
    ) -> Option<Result<PluginPayload, String>> {
        let Some(host) = self.host.get().and_then(Weak::upgrade) else {
            return Some(Err("运行时尚未就绪或已停止".to_string()));
        };
        let path = message
            .metadata
            .get(PLUGIN_PATH_KEY)
            .and_then(Value::as_str)
            .unwrap_or_default();
        // 外部 Model 只走两条路：带地址段的资源调用，或 worker 会话路由。
        if caller == VdfsCaller::Model
            && !is_resource_addr_route(path)
            && !is_worker_agent_route(path)
        {
            return None;
        }
        Some(host.route_invoke(message, caller).await)
    }
}

/// 这条 route 是不是**带地址段**的资源调用：首段 == vdfs 插件的挂载名，且地址非空。
///
/// 入口段是部署身份，值只从 owner（`PLUGIN_ID_VDFS`）取，这里不写 `"vdfs"` 字面量。
fn is_resource_addr_route(path: &str) -> bool {
    path.strip_prefix(symbio_plugin_api::PLUGIN_ID_VDFS)
        .is_some_and(|rest| rest.len() > 1 && rest.starts_with('/'))
}

impl RuntimeHost {
    pub async fn create(root_factory: Arc<dyn RootFactory>) -> Result<Arc<Self>, String> {
        // gateway 入站在插件树构造期就会异步监听；分发桥必须先占位，否则窗口期进来的
        // 会话写请求会落到还没有 worker 语义的控制面树上。
        let dispatcher = Arc::new(RuntimeDispatcher {
            host: OnceLock::new(),
        });
        let concrete = Arc::<RuntimeDispatcher>::clone(&dispatcher);
        let erased: Arc<dyn InvokeDispatcher> = concrete;
        set_invoke_dispatcher(erased);
        let root = root_factory
            .create_root(Arc::new(PluginSimpleRequest::new(None, None)))
            .await;
        let bootstrap = Self {
            root,
            supervisor: None,
            homedir: Arc::new(tokio::sync::RwLock::new(fallback_homedir())),
        };
        let homedir = bootstrap
            .homedir()
            .await
            .ok()
            .and_then(|info| {
                info.get("homedir")
                    .and_then(Value::as_str)
                    .map(PathBuf::from)
            })
            .filter(|path| path.is_absolute())
            .unwrap_or_else(fallback_homedir);
        std::env::set_var("SYMBIO_HOMEDIR", &homedir);
        let supervisor = WorkerSupervisor::new(homedir.clone(), root_factory)
            .map_err(|error| error.to_string())?;
        let host = Arc::new(Self {
            root: bootstrap.root,
            supervisor: Some(Arc::new(supervisor)),
            homedir: Arc::new(tokio::sync::RwLock::new(homedir)),
        });
        let _ = dispatcher.host.set(Arc::downgrade(&host));
        Ok(host)
    }

    pub fn from_root(root: Arc<dyn Plugin>) -> Self {
        Self {
            root,
            supervisor: None,
            homedir: Arc::new(tokio::sync::RwLock::new(fallback_homedir())),
        }
    }

    pub fn root(&self) -> Arc<dyn Plugin> {
        Arc::clone(&self.root)
    }

    pub async fn invoke(&self, message: PluginMessageWire) -> Result<PluginPayload, String> {
        self.route_invoke(message, VdfsCaller::Manager).await
    }

    async fn route_invoke(
        &self,
        message: PluginMessageWire,
        caller: VdfsCaller,
    ) -> Result<PluginPayload, String> {
        if let Some(supervisor) = &self.supervisor {
            if let Some(payload) = supervisor
                .invoke_delete(message.clone(), &self.root, caller)
                .await?
            {
                return Ok(payload);
            }
            if let Some(reply) = supervisor.invoke(message.clone(), caller).await? {
                return worker_reply_to_payload(reply);
            }
        }
        let path = message
            .metadata
            .get(PLUGIN_PATH_KEY)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let trace_id = message
            .metadata
            .get(TRACE_ID.name())
            .and_then(Value::as_str)
            .unwrap_or("-");
        let context = Arc::new(PluginSimpleRequest::from_parts(
            message.payload,
            message.metadata.as_object(),
        ));
        // 入站身份：线路 metadata 只声明 `agent_id`，地址由部署层补（kernel 不再
        // 认识会话键与部署身份，见 V-003）。
        symbio_providers::adopt_inbound_agent(context.as_ref());
        attach_vdfs_protected_roots(context.as_ref(), &self.homedir.read().await);
        context.set(VDFS_CALLER, caller);
        let is_reload = path == ROUTE_HOME_RELOAD;
        debug!(trace_id = %trace_id, path = %path, "RuntimeHost route");
        let result = self
            .root
            .clone()
            .route(path.clone(), context)
            .await
            .map_err(|e| {
                error!(trace_id = %trace_id, path = %path, error = %e, "RuntimeHost route failed");
                e.to_string()
            });
        if is_reload && result.is_ok() {
            if let Ok(info) = self.control(ROUTE_HOME_GET_HOMEDIR).await {
                if let Some(home) = info.get("homedir").and_then(Value::as_str) {
                    let homedir = PathBuf::from(home);
                    *self.homedir.write().await = homedir.clone();
                    std::env::set_var("SYMBIO_HOMEDIR", &homedir);
                    if let Some(supervisor) = &self.supervisor {
                        supervisor.set_homedir(homedir).await;
                    }
                }
            }
        }
        result
    }

    async fn control(&self, path: &str) -> Result<Value, String> {
        let context = Arc::new(PluginSimpleRequest::new(None, None));
        attach_vdfs_protected_roots(context.as_ref(), &self.homedir.read().await);
        context.set(VDFS_CALLER, VdfsCaller::Manager);
        let payload = self
            .root
            .clone()
            .route(path.to_string(), context)
            .await
            .map_err(|error| error.to_string())?;
        payload.get::<Value>()
    }

    pub async fn subscribe(
        &self,
    ) -> Result<symbio_platform::kernel::plugin::PluginChannel, String> {
        let context = Arc::new(PluginSimpleRequest::new(None, None));
        attach_vdfs_protected_roots(context.as_ref(), &self.homedir.read().await);
        context.set(VDFS_CALLER, VdfsCaller::Manager);
        match self
            .root
            .clone()
            .route(
                symbio_plugin_api::routes::ROUTE_EVENT_BUS_SUBSCRIBE.to_string(),
                context,
            )
            .await
            .map_err(|e| e.to_string())?
        {
            PluginPayload::Agent(channel) => Ok(channel),
            _ => Err("event_bus/subscribe 返回了非会话载荷".to_string()),
        }
    }

    pub async fn homedir(&self) -> Result<Value, String> {
        self.control(ROUTE_HOME_GET_HOMEDIR).await
    }

    pub async fn shutdown(&self) -> Result<(), PluginError> {
        if let Some(supervisor) = &self.supervisor {
            supervisor.shutdown().await;
        }
        let result = self.root.clone().stop(PluginStopReason::Shutdown).await;
        clear_invoke_dispatcher();
        result
    }
}

#[cfg(test)]
#[path = "runtime.test.rs"]
mod tests;
