//! 引擎运行期：子进程托管、状态探测与端点。
//!
//! 状态有两条来源，缺一不可：
//! - **本插件托管的子进程**（`managed = true`）：句柄在进程内，退出即被发现；
//! - **外部已启动的引擎**（用户自己跑 `llama-server`）：只能靠端口探测。
//!
//! 两条都归并成同一个 `EngineStatus`，`model` 侧不需要知道引擎是谁拉起来的。
//! 「加载哪个模型文件」是运行时输入，来自 `engine.start` 请求；它不写回引擎定义。

use std::collections::HashMap;
use std::time::Duration;

use tokio::net::TcpStream;
use tokio::process::Child;
use tokio::sync::Mutex;

use crate::config::EngineConfig;

/// 探测单个端口的短超时：状态查询是管理面的交互动作，不该被一个不通的端口拖住。
const PROBE_TIMEOUT: Duration = Duration::from_millis(350);
/// 启动后的就绪轮询：llama.cpp 冷加载模型可达数秒，但**启动动作不阻塞到就绪**——
/// 这里只等到「端口开始接受连接」或窗口用完，剩余进度交给后续 status 查询。
const READY_POLL_INTERVAL: Duration = Duration::from_millis(200);
const READY_POLL_ROUNDS: usize = 15;

/// 引擎内部运行态。跨插件面只映射其中的模型加载事实（见 `LoadStatus`）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EngineStatus {
    /// 引擎进程存在（托管的子进程还活着，或外部端口可达）。
    pub running: bool,
    /// 端口已接受连接：模型真正可服务。进程刚拉起、还在加载权重时为 false。
    pub ready: bool,
    /// 是否由本插件托管（外部启动的引擎为 false，只能探测不能停止）
    pub managed: bool,
    pub endpoint: String,
    /// 当前加载的模型文件（外部引擎未知时为 None）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub message: String,
}

struct Managed {
    child: Child,
    model_path: String,
    model_name: Option<String>,
}

/// 进程内运行表。子进程句柄不能跨请求重建，故它必须有一个宿主。
#[derive(Default)]
pub struct EngineRuntime {
    managed: Mutex<HashMap<String, Managed>>,
}

impl EngineRuntime {
    pub fn new() -> Self {
        Self::default()
    }

    /// 启动一个引擎并加载指定模型文件。已托管在跑的条目直接返回当前状态
    /// （幂等；换模型需要先 stop）。
    pub async fn start(
        &self,
        cfg: &EngineConfig,
        model_path: &str,
        model_name: Option<&str>,
    ) -> Result<EngineStatus, String> {
        cfg.validate_for_start(model_path)?;
        // 已托管在跑时也要报告端口是否真正就绪，而不是把「进程活着」当成可服务。
        let already_ready = probe(cfg).await;

        {
            let mut table = self.managed.lock().await;
            if let Some(entry) = table.get_mut(&cfg.id) {
                match entry.child.try_wait() {
                    Ok(None) => {
                        return Ok(status_json(
                            cfg,
                            true,
                            already_ready,
                            true,
                            Some(entry.model_path.clone()),
                            entry.model_name.clone(),
                            if already_ready {
                                "引擎已在运行"
                            } else {
                                "引擎进程运行中，端口尚未就绪"
                            },
                        ));
                    }
                    _ => {
                        table.remove(&cfg.id);
                    }
                }
            }
        }

        let executable = symbio_plugin_api::plugin_expand_tilde_path(std::path::Path::new(
            cfg.executable.trim(),
        ));
        let mut command = tokio::process::Command::new(&executable);
        command
            .args(cfg.launch_args(model_path))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            // 桌面进程不该因为拉起推理引擎而弹控制台窗口。
            command.creation_flags(0x0800_0000);
        }

        let mut child = command.spawn().map_err(|e| {
            format!(
                "启动引擎「{}」失败（{}）：{e}",
                cfg.name,
                executable.display()
            )
        })?;

        // 立即失败（路径不对 / 参数被拒）必须在动作回执里说出来；等用户下次
        // 查状态时才发现，错误已经离开现场了。
        tokio::time::sleep(Duration::from_millis(400)).await;
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!(
                "引擎「{}」启动后立刻退出（{}）",
                cfg.name,
                status
                    .code()
                    .map(|code| format!("退出码 {code}"))
                    .unwrap_or_else(|| "无退出码".to_string())
            ));
        }

        let model_name_owned = model_name.map(|name| name.to_string());
        let mut table = self.managed.lock().await;
        table.insert(
            cfg.id.clone(),
            Managed {
                child,
                model_path: model_path.to_string(),
                model_name: model_name_owned.clone(),
            },
        );
        drop(table);

        let mut reachable = false;
        for _ in 0..READY_POLL_ROUNDS {
            if probe(cfg).await {
                reachable = true;
                break;
            }
            tokio::time::sleep(READY_POLL_INTERVAL).await;
        }
        Ok(status_json(
            cfg,
            true,
            reachable,
            true,
            Some(model_path.to_string()),
            model_name_owned,
            if reachable {
                "引擎已启动"
            } else {
                "引擎进程已启动，端口尚未就绪"
            },
        ))
    }

    /// 停止本插件托管的引擎。外部启动的引擎只报告、不越权杀进程。
    pub async fn stop(&self, cfg: &EngineConfig) -> Result<EngineStatus, String> {
        let mut table = self.managed.lock().await;
        let Some(mut entry) = table.remove(&cfg.id) else {
            drop(table);
            let reachable = probe(cfg).await;
            return Ok(status_json(
                cfg,
                reachable,
                reachable,
                false,
                None,
                None,
                "该引擎不是由本插件启动的，无法停止；请到启动它的终端结束进程",
            ));
        };
        let _ = entry.child.start_kill();
        match tokio::time::timeout(Duration::from_secs(5), entry.child.wait()).await {
            Ok(Ok(_)) => Ok(status_json(
                cfg,
                false,
                false,
                false,
                None,
                None,
                "引擎已停止",
            )),
            Ok(Err(e)) => Err(format!("等待引擎退出失败：{e}")),
            Err(_) => Err("引擎未在 5 秒内退出（进程可能卡在磁盘或 GPU 调用）".to_string()),
        }
    }

    /// 状态：托管句柄优先，端口探测兜底。
    pub async fn status(&self, cfg: &EngineConfig) -> EngineStatus {
        let mut table = self.managed.lock().await;
        let model = match table.get_mut(&cfg.id) {
            Some(entry) => match entry.child.try_wait() {
                Ok(None) => Some((entry.model_path.clone(), entry.model_name.clone())),
                _ => {
                    table.remove(&cfg.id);
                    None
                }
            },
            None => None,
        };
        drop(table);
        let managed = model.is_some();
        // 托管只说明进程还在；是否可服务只看端口。加载大模型期间二者会分叉。
        let reachable = probe(cfg).await;
        let (model_path, model_name) = model.unwrap_or((String::new(), None));
        status_json(
            cfg,
            managed || reachable,
            reachable,
            managed,
            managed.then_some(model_path),
            model_name,
            if managed {
                if reachable {
                    "引擎进程运行中"
                } else {
                    "引擎进程运行中，端口尚未就绪"
                }
            } else if reachable {
                "端口可达（由外部进程提供）"
            } else {
                "引擎未运行"
            },
        )
    }

    /// 插件被停用 / 卸载 / 进程收尾时，托管子进程不能留下。
    pub async fn stop_all(&self) {
        let mut table = self.managed.lock().await;
        for (_, mut entry) in table.drain() {
            if let Err(error) = entry.child.start_kill() {
                eprintln!("engine: 无法结束托管进程：{error}");
            }
            if let Err(error) = entry.child.wait().await {
                eprintln!("engine: 回收托管进程失败：{error}");
            }
        }
    }
}

fn status_json(
    cfg: &EngineConfig,
    running: bool,
    ready: bool,
    managed: bool,
    model_path: Option<String>,
    model_name: Option<String>,
    message: &str,
) -> EngineStatus {
    EngineStatus {
        running,
        ready,
        managed,
        endpoint: cfg.endpoint(),
        model_path,
        model: model_name.filter(|name| !name.trim().is_empty()),
        message: message.to_string(),
    }
}

async fn probe(cfg: &EngineConfig) -> bool {
    let host = cfg.host.trim();
    let addr = format!("{host}:{}", cfg.port);
    matches!(
        tokio::time::timeout(PROBE_TIMEOUT, TcpStream::connect(&addr)).await,
        Ok(Ok(_))
    )
}

#[cfg(test)]
#[path = "process.test.rs"]
mod tests;
