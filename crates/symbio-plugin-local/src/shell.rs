//! Shell 命令执行工具 —— 工具端口执行体（`PortExecutor`）
//!
//! ## 安全模型
//!
//! - `command` 字段是用户/Agent 提供的**整条 shell 命令**，不是部分插值。
//!   因此不构成"把不可信数据拼进固定命令"的注入模式。
//! - 真正的注入防御靠 `SecurityPolicy::is_command_allowed`（白名单）+ 风险等级判定。
//! - 中/高风险命令必须持有 collectors 消费一次性授权后写入的 ctx `approved="true"`
//!   可信标记才会执行（AutonomyLevel::Supervised 模式）；模型参数 `args.approved` 一律忽略。
//! - 执行通过 `tokio::process::Command` 显式 spawn shell（`cmd /C` 或 `sh -c`），
//!   没有把任何不可信片段拼到固定的 argv 里。
//! - Unix 上进一步清空 env，只透传白名单变量，减小环境变量泄漏面。
//!
//! ## 流式输出
//!
//! 只有一条执行路径（不再有「流式 / 非流式」两条）：
//! - `spawn` 子进程，stdout/stderr 各由一个 pump 任务按行读取；
//! - 每行到达后向**执行期出口** `sink` 发一条**消息帧**（`ChatNode`）：
//!   `role=tool` + `status=Streaming`，正文以 `delta`（尾部追加）承载；
//!   非后缀增长（stdout/stderr 交替、转义序列回退）时改用 `content`（整条替换）；
//! - 进程结束后把完整输出作为 `Data` 返回，由 `tool_executor` 定稿为工具结果；
//! - 中止（`ExecAbortSignal`）/超时（`SHELL_TIMEOUT_SECS`）时 kill 子进程并收尸。
//!
//! ## 为什么这里的出口受限
//!
//! 出口曾是「返回值里的 `PluginPayload::Agent` 通道」——于是执行体**必须**
//! `spawn` 到后台：executor 要先拿到 `Agent(rx)` 才会开始消费，而 `execute()`
//! 不返回就没人消费；输出超过通道容量（64 帧）时 pump 阻塞在 `send`、`execute()`
//! 永不返回 ⇒ **死锁**。出口改成 `ctx` 注入的 `ExecEventSink` 后，`emit` 不会阻塞在
//! 无界背压上，「先返回还是先执行」这个顺序问题连同通道容量、`cancel_token`
//! 克隆、「send 失败 ⇒ 消费端已消失」标志一起消失。
//!
//! 出口缺席（`route()` 直连调用，如 MCP 网关）⇒ `ExecEventSink::of` 给 `Null`：
//! 同一份代码照跑，只是不发增量。

use super::policy::{command_intent_facts, SecurityPolicy};
use super::system::{decode_output, validate_params};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use symbio_plugin_api::CapabilityRiskLevel;
use symbio_plugin_api::{
    chat_node::{ChatNode, MessageContent, NodeKind, NodeStatus},
    missing_caller, port_result, CapabilityMeta, ExecAbortSignal, ExecEnv, ExecEventSink,
    PluginError, PluginInvokeRequest, PluginInvokeRequestExt, PortExecContext, PortExecutor,
    PortInput, PortOutcome, WORKDIR,
};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};

const MAX_OUTPUT_BYTES: usize = 1_048_576;
/// 单行最多读取的原始字节：正文预算加一个换行符。
const MAX_LINE_BYTES: usize = MAX_OUTPUT_BYTES + 1;

/// 流式快照帧的节流间隔：避免高频输出（如 ping/大文件 cat）打爆通道与前端
const STREAM_EMIT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(120);
const PROCESS_CLEANUP_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    pub exit_code: Option<i32>,
    pub output: String,
    pub risk_level: String,
}

/// 增量快照的**节点身份**（由调用 id 派生）。
///
/// `tool_call_id` 与模型交回的调用 id；结果节点 id 由它派生（`result_node_id`）——
/// 工具自己猜 id 正是历史上「同一逻辑节点两个 id」的成因，因此两者只有一份来源。
///
/// **调用 id 缺席 = 直连调用**（`route()`，如 MCP 网关）：没有结果节点，也就不发增量快照——
/// 与 [`ExecEventSink::Null`] 是同一件事的两个面（都由「编排层是否在场」决定）。
#[derive(Debug, Clone)]
struct SnapshotTarget {
    msg_id: String,
    tool_call_id: String,
}

impl SnapshotTarget {
    /// 从 ctx 读调用 id再派生节点 id（`result_node_id`，同一份规则：写侧 / 读侧 / 执行体）。
    /// 调用 id 缺失 ⇒ `None`。
    fn from_ctx(ctx: &dyn PluginInvokeRequest) -> Option<Self> {
        let tool_call_id = ctx.get(symbio_plugin_api::TOOL_CALL_ID).unwrap_or_default();
        if tool_call_id.is_empty() {
            return None;
        }
        let msg_id = symbio_plugin_api::node_build::result_node_id(&tool_call_id);
        Some(Self {
            msg_id,
            tool_call_id,
        })
    }
}

/// 获取当前操作系统信息
fn get_os_info() -> (&'static str, &'static str, &'static str, &'static str) {
    // 返回: (os_name, shell_name, tool_name, example_commands)
    // tool_name 是实际执行命令的工具名称（用于工具注册）
    #[cfg(target_os = "windows")]
    {
        (
            "Windows",
            "cmd.exe",
            "cmd",
            "dir, type, copy, del, mkdir, rmdir, where, findstr",
        )
    }
    #[cfg(target_os = "macos")]
    {
        (
            "macOS",
            "zsh/sh",
            "sh",
            "ls, cat, cp, rm, mkdir, rmdir, which, grep",
        )
    }
    #[cfg(target_os = "linux")]
    {
        (
            "Linux",
            "sh/bash",
            "sh",
            "ls, cat, cp, rm, mkdir, rmdir, which, grep",
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        (
            "Unknown",
            "sh",
            "sh",
            "ls, cat, cp, rm, mkdir, rmdir, which, grep",
        )
    }
}

/// Shell 命令执行工具
#[derive(Clone)]
pub struct ShellTool {
    security: Arc<SecurityPolicy>,
    timeout_secs: u64,
}

impl ShellTool {
    pub fn new(security: Arc<SecurityPolicy>, timeout_secs: u64) -> Self {
        Self {
            security,
            timeout_secs,
        }
    }

    /// 公共前置：参数校验 + 风险等级判定 + 限流等待 + 动作记录。
    /// 返回 `(command, risk)`。
    ///
    /// 限流从「超限即报错」改为「等到窗口释放后继续」：等待由调用方的 `abort` 打断，
    /// 不会把智能体挂死。先验证命令再占名额——非法命令不该消耗用户的限流额度。
    async fn prepare(
        &self,
        args: &Value,
        ctx: &dyn PluginInvokeRequest,
        threshold: CapabilityRiskLevel,
        abort: &ExecAbortSignal,
    ) -> Result<(String, CapabilityRiskLevel), PluginError> {
        validate_params(args, &["command"]).map_err(PluginError::ValidationError)?;

        let command = match args.get("command").and_then(|v| v.as_str()) {
            Some(cmd) if !cmd.is_empty() => cmd.to_string(),
            _ => {
                return Err(PluginError::ValidationError(
                    "Missing or empty 'command' argument".into(),
                ))
            }
        };

        // 授权只认 collectors 在一次性 grant 原子消费后写入的 ctx 字符串标记。
        // `args.approved` 是模型可伪造的历史载荷，不能进入执行判据。
        let approved = ctx
            .get_raw("approved")
            .and_then(|value| value.downcast::<String>().ok())
            .is_some_and(|value| value.as_str() == "true");

        // 所选沙箱档案声明全放开时，本地命令白名单、只读姿态、风险审批与路径守卫都同步
        // 放开（沙箱语义由 sandbox 插件统一裁决）；只算风险档回报。
        let unrestricted = Self::sandbox_unrestricted(ctx);
        // 验证命令（per-agent 风险等级阈值从 ctx[RISK_LEVEL] 透传而来）。
        // 先验证后占名额：非法命令不消耗限流额度。
        let risk = if unrestricted {
            self.security.command_risk_level(&command)
        } else {
            self.security
                .validate_command_execution(&command, approved, threshold)
                .map_err(PluginError::InternalError)?
        };

        let workdir = ctx.get(WORKDIR).unwrap_or_default();
        let workspace_dir = std::path::PathBuf::from(shellexpand::tilde(&workdir).into_owned());
        if !unrestricted {
            for fact in command_intent_facts(&command, Some(&workdir)) {
                if fact.kind == "vdfs_path"
                    && !self
                        .security
                        .is_path_allowed_for_read(std::path::Path::new(&fact.value), &workspace_dir)
                        .await
                {
                    return Err(PluginError::Forbidden(format!(
                        "命令路径不在允许的工作区内: {}",
                        fact.value
                    )));
                }
            }
        }

        // 频率限制：超限不报错，等待到最早记录滑出窗口后继续；abort 可打断等待。
        // 名额的「判定 + 记录」在 tracker 内原子完成，并发下不会超卖。
        self.security.acquire_action_slot(abort).await?;

        Ok((command, risk))
    }

    /// 所选沙箱档案是否声明全放开（只看 sandbox 句柄的通用布尔，不自判档案）。
    fn sandbox_unrestricted(ctx: &dyn PluginInvokeRequest) -> bool {
        symbio_plugin_api::sandbox_of(ctx).is_some_and(|face| face.unrestricted())
    }

    /// 构建按操作系统分派的 shell 命令（不含 workdir/env 设置）
    fn build_command(command: &str) -> tokio::process::Command {
        #[cfg(target_os = "windows")]
        let cmd = {
            let mut c = tokio::process::Command::new("cmd");
            c.arg("/C").arg(command);
            c
        };

        #[cfg(not(target_os = "windows"))]
        let cmd = {
            let mut c = tokio::process::Command::new("sh");
            c.arg("-c").arg(command);
            c
        };
        cmd
    }

    /// 执行命令：spawn 子进程、按行广播增量快照、返回完整输出。
    ///
    /// - `sink`：执行期出口（缺席时是 `Null`，同一份代码不发增量）
    /// - `abort`：中止信号；`abort()` 置位即 kill 子进程
    /// - `target`：增量快照的节点身份（编排层提供，可能为空——直连调用没有占位节点）
    ///
    /// 返回 [`Response`]（`exit_code` / `output` / `risk_level`）。
    ///
    /// `output` 这个**字段名是约定**：编排层按它取正文回传 LLM
    /// （读取侧在 `agent/tools/tool_executor.rs::extract_result`）。改名等于改约定。
    #[allow(clippy::too_many_arguments)]
    async fn execute_streaming(
        &self,
        args: &Value,
        ctx: &dyn PluginInvokeRequest,
        workdir: &str,
        threshold: CapabilityRiskLevel,
        sink: &ExecEventSink,
        abort: &ExecAbortSignal,
        target: Option<&SnapshotTarget>,
    ) -> Result<Response, PluginError> {
        let (command, risk) = self.prepare(args, ctx, threshold, abort).await?;

        let workspace_dir = std::path::PathBuf::from(shellexpand::tilde(workdir).to_string());

        let mut cmd = Self::build_command(&command);
        cmd.current_dir(&*workspace_dir);
        cmd.stdin(std::process::Stdio::null());
        cmd.stdout(std::process::Stdio::piped());
        cmd.stderr(std::process::Stdio::piped());

        // 子进程只继承运行所需的最小环境变量，避免令牌 / API Key 等泄给命令。
        // Windows 也清理：只保留 PATH、系统目录与临时目录等启动所需项。
        #[cfg(not(target_os = "windows"))]
        const SAFE_ENV_VARS: &[&str] = &["PATH", "HOME", "USER", "SHELL", "LANG", "LC_ALL", "TERM"];
        #[cfg(target_os = "windows")]
        const SAFE_ENV_VARS: &[&str] = &[
            "PATH",
            "PATHEXT",
            "COMSPEC",
            "SYSTEMROOT",
            "WINDIR",
            "TEMP",
            "TMP",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "USERNAME",
            "HOME",
            "LANG",
            "LC_ALL",
        ];
        cmd.env_clear();
        for var in SAFE_ENV_VARS {
            if let Ok(val) = std::env::var(var) {
                cmd.env(var, val);
            }
        }

        // OS 级约束跟随路径守卫：workspace_only 开启时只允许写工作区与 allowed_roots；
        // 显式关闭路径守卫、或所选沙箱声明全放开时，只做进程层清理。
        let writable_roots = if Self::sandbox_unrestricted(ctx) {
            None
        } else {
            self.security.writable_roots(&workspace_dir)
        };
        super::sandbox_os::harden(&mut cmd, writable_roots.as_deref());

        let (mut child, process_tree): (tokio::process::Child, super::process_tree::ProcessTree) =
            super::process_tree::spawn(cmd)
                .await
                .map_err(|e| PluginError::InternalError(format!("命令执行失败: {e}")))?;

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        // 共享累积缓冲（stdout 在前，stderr 以 [stderr] 段缀尾——与非流式输出格式一致）
        let stdout_acc: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let stderr_acc: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));

        let mut pump_handles: Vec<tokio::task::JoinHandle<bool>> = Vec::new();
        if let Some(out) = stdout {
            pump_handles.push(pump_lines(
                out,
                stdout_acc.clone(),
                stderr_acc.clone(),
                false,
                sink.clone(),
                abort.clone(),
                target.cloned(),
            ));
        }
        if let Some(err) = stderr {
            pump_handles.push(pump_lines(
                err,
                stderr_acc.clone(),
                stdout_acc.clone(),
                true,
                sink.clone(),
                abort.clone(),
                target.cloned(),
            ));
        }

        let mut status = None;
        let mut termination = None;
        tokio::select! {
            biased;
            result = child.wait() => status = Some(result),
            _ = tokio::time::sleep(Duration::from_secs(self.timeout_secs)) => {
                termination = Some("timeout");
                process_tree.stop(&mut child);
            }
            _ = abort.cancelled() => {
                termination = Some("cancelled");
                process_tree.stop(&mut child);
            }
        }
        if status.is_none() {
            status = tokio::time::timeout(PROCESS_CLEANUP_TIMEOUT, child.wait())
                .await
                .ok();
        }

        let mut output_truncated = false;
        let pumps = async {
            for h in pump_handles.iter_mut() {
                output_truncated |= reap_pump(h).await;
            }
        };
        let mut pumps_timed_out = false;
        if tokio::time::timeout(PROCESS_CLEANUP_TIMEOUT, pumps)
            .await
            .is_err()
        {
            pumps_timed_out = true;
            for h in pump_handles.iter_mut() {
                h.abort();
            }
        }
        let status = status.unwrap_or_else(|| {
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "子进程未在清理期限内退出",
            ))
        });

        // 完整输出即**返回值**——不再需要"哨兵帧"：执行期没有帧面可言
        //（出口只承载增量快照，终态由 `tool_executor` 定稿）。
        let stdout_text = stdout_acc.lock().unwrap().clone();
        let stderr_text = stderr_acc.lock().unwrap().clone();
        let mut full = compose_output(&stdout_text, &stderr_text);
        // 最终截断：落在字符边界上，避免中文输出被硬切导致 panic
        if full.len() > MAX_OUTPUT_BYTES || output_truncated {
            if full.len() > MAX_OUTPUT_BYTES {
                full.truncate(symbio_plugin_api::text_floor_char_boundary(
                    &full,
                    MAX_OUTPUT_BYTES,
                ));
            }
            full.push_str("\n... [输出已截断]");
        }
        if let Some(reason) = termination {
            full.push_str(&format!("\n[terminated: {reason}]"));
        }
        if pumps_timed_out {
            full.push_str("\n[output collection timed out; output may be incomplete]");
        }
        let exit_note = match status.as_ref() {
            Ok(s) => match s.code() {
                Some(code) => format!("\n[exit code: {code}]"),
                None => "\n[exit code: terminated by signal]".to_string(),
            },
            Err(_) => "\n[exit code: unknown]".to_string(),
        };
        full.push_str(&exit_note);

        Ok(Response {
            exit_code: status.as_ref().ok().and_then(|s| s.code()),
            output: full,
            risk_level: risk_level_str(&risk),
        })
    }
}

/// 等待一个输出泵收尾，并在它**异常退出时留痕**。
///
/// `JoinHandle` 的 `Err` 只可能是「任务 panic」或「任务被取消」。stdout / stderr
/// 各一个泵，泵静默死掉 = 那一路输出**被截断**，而调用方拿到的是一份「看起来完整」
/// 的输出（`compose_output` 无从分辨「命令没输出」与「读输出的任务死了」）。
/// 这正是必须留痕的原因——它是最不容易被察觉的一类失败。
///
/// 语义与原先的 `let _ = h.await` 完全一致（包括「只 await 尚未结束的 handle」：
/// 对已完成的 `JoinHandle` 再次 await 会 panic），只是把 `Err` 从丢掉改成记一笔。
async fn reap_pump(h: &mut tokio::task::JoinHandle<bool>) -> bool {
    match h.await {
        Ok(truncated) => truncated,
        Err(e) => {
            symbio_plugin_api::plugin_warn!(
                "local",
                "shell 输出泵异常退出（该路输出可能被截断）：{}",
                e
            );
            true
        }
    }
}

fn append_bounded(output: &mut String, text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    if output.len() >= MAX_OUTPUT_BYTES {
        return true;
    }
    let remain = MAX_OUTPUT_BYTES - output.len();
    let take = symbio_plugin_api::text_floor_char_boundary(text, remain);
    output.push_str(&text[..take]);
    take < text.len()
}

enum OutputLine {
    Complete(Vec<u8>),
    Truncated(Vec<u8>),
    Eof,
}

/// 读取一行，但原始字节最多只保留 `MAX_LINE_BYTES`；超限后继续排空到换行或 EOF。
async fn read_output_line<R>(reader: &mut R, abort: &ExecAbortSignal) -> std::io::Result<OutputLine>
where
    R: AsyncBufRead + Unpin,
{
    let mut line = Vec::new();
    let mut limited = (&mut *reader).take(MAX_LINE_BYTES as u64);
    let read = tokio::select! {
        biased;
        _ = abort.cancelled() => return Ok(OutputLine::Eof),
        result = limited.read_until(b'\n', &mut line) => result,
    };
    match read {
        Ok(0) => return Ok(OutputLine::Eof),
        Ok(_) if line.last() == Some(&b'\n') => return Ok(OutputLine::Complete(line)),
        Ok(_) if line.len() < MAX_LINE_BYTES => return Ok(OutputLine::Complete(line)),
        Ok(_) => {}
        Err(error) => return Err(error),
    }

    loop {
        let buffered = tokio::select! {
            biased;
            _ = abort.cancelled() => return Ok(OutputLine::Eof),
            result = reader.fill_buf() => result?,
        };
        if buffered.is_empty() {
            return Ok(OutputLine::Truncated(line));
        }
        if let Some(end) = buffered.iter().position(|byte| *byte == b'\n') {
            reader.consume(end + 1);
            return Ok(OutputLine::Truncated(line));
        }
        let len = buffered.len();
        reader.consume(len);
    }
}

/// 按行读取管道，累积到共享缓冲并节流广播累积快照。
///
/// `own`/`other`：本管道/对侧管道的累积缓冲（is_stderr=false 时 own=stdout）。
/// `sink`：执行期出口；`Null` 时同一份代码只是不发增量（`emit` 是 no-op），
/// 因此这里**没有**「消费端是否还在」的判断——没有可关闭的通道，也就没有
/// 「send 失败」这种信号。
#[allow(clippy::too_many_arguments)]
fn pump_lines<R>(
    reader: R,
    own: Arc<Mutex<String>>,
    other: Arc<Mutex<String>>,
    is_stderr: bool,
    sink: ExecEventSink,
    abort: ExecAbortSignal,
    target: Option<SnapshotTarget>,
) -> tokio::task::JoinHandle<bool>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut reader = BufReader::new(reader);
        let mut last_emit = tokio::time::Instant::now() - STREAM_EMIT_INTERVAL;
        // 已发送内容跟踪（delta 切分依据）：sent_prefix + sent_len = 已广播的累积文本。
        let mut sent_prefix: Vec<u8> = Vec::new();
        let mut sent_len: usize = 0;
        let mut output_truncated = false;
        loop {
            let bytes = match read_output_line(&mut reader, &abort).await {
                Ok(OutputLine::Complete(bytes)) => bytes,
                Ok(OutputLine::Truncated(bytes)) => {
                    output_truncated = true;
                    bytes
                }
                Ok(OutputLine::Eof) => break,
                Err(_) => break,
            };
            let line = decode_output(&bytes);
            output_truncated |= append_bounded(&mut own.lock().unwrap(), &line);
            // 节流广播：只发**新增增量**（`delta` = 尾部追加语义）。
            // 全量重发会把同一内容传多次——`content` 只留给「正文被改写」那一种情形。
            // stdout 与 stderr 交替增长时新文本未必是累积文本的后缀（如 stderr
            // 段整体前移）：此时改用 `content`（整条替换）对齐——消费端永远不需要
            // 面对「拼接还是替换」的歧义，帧自己说清了是哪一种。
            if last_emit.elapsed() >= STREAM_EMIT_INTERVAL {
                last_emit = tokio::time::Instant::now();
                let Some(target) = target.as_ref() else {
                    continue;
                };
                let snapshot = {
                    let (a, b) = if is_stderr {
                        (other.lock().unwrap(), own.lock().unwrap())
                    } else {
                        (own.lock().unwrap(), other.lock().unwrap())
                    };
                    compose_output(&a, &b)
                };
                let delta = if snapshot.len() > sent_len
                    && snapshot.as_bytes().starts_with(&sent_prefix)
                {
                    snapshot[sent_len..].to_string()
                } else {
                    // 非后缀增长：正文被改写（转义序列回退等）——用一条
                    // `content`（整条替换）帧对齐：`delta` 只表达"追加"，
                    // 表达不了"这一段被换掉了"，而节点本身还在（不该用
                    // 删除帧宣告它没了）。
                    sink.emit(ChatNode {
                        id: target.msg_id.clone(),
                        parent_id: Some(target.tool_call_id.clone()),
                        // 帧要自给自足：这张卡是**本工具的结果流**，
                        // 族归工具自己（名字就是本插件注册的能力名，见 `meta()`）。
                        // `role` 格不再手写：`principal.kind` 折叠出同一读法。
                        principal: Some(symbio_plugin_api::principal::Principal::tool_principal(
                            get_os_info().2,
                        )),
                        msg_type: Some(NodeKind::Body),
                        status: Some(NodeStatus::Streaming),
                        content: Some(MessageContent::Text(snapshot.clone())),
                        ..Default::default()
                    })
                    .await;
                    sent_len = snapshot.len();
                    sent_prefix = snapshot.into_bytes();
                    continue;
                };
                if delta.is_empty() {
                    continue;
                }
                sink.emit(ChatNode {
                    id: target.msg_id.clone(),
                    parent_id: Some(target.tool_call_id.clone()),
                    // 与上面 `content` 帧同一身份
                    principal: Some(symbio_plugin_api::principal::Principal::tool_principal(
                        get_os_info().2,
                    )),
                    msg_type: Some(NodeKind::Body),
                    status: Some(NodeStatus::Streaming),
                    delta: Some(delta),
                    ..Default::default()
                })
                .await;
                sent_len = snapshot.len();
                sent_prefix = snapshot.into_bytes();
            }
        }
        output_truncated
    })
}

/// 组合 stdout/stderr 为统一输出文本（与非流式格式一致）
fn compose_output(stdout: &str, stderr: &str) -> String {
    if stderr.is_empty() {
        stdout.to_string()
    } else {
        format!("{stdout}\n[stderr]\n{stderr}")
    }
}

fn risk_level_str(risk: &CapabilityRiskLevel) -> String {
    match risk {
        CapabilityRiskLevel::Low => "low".to_string(),
        CapabilityRiskLevel::Medium => "medium".to_string(),
        CapabilityRiskLevel::High => "high".to_string(),
    }
}

impl ShellTool {
    pub fn meta(&self) -> CapabilityMeta {
        let (_os_name, shell_name, tool_name, example_commands) = get_os_info();
        let description = format!("执行操作系统 {shell_name} 命令");
        CapabilityMeta {
            name: tool_name.to_string(),
            description,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "要执行的 Shell 命令。请根据当前操作系统使用正确的命令语法。"
                    },
                },
                "required": ["command"]
            }),
            category: Some(symbio_plugin_api::CapabilityCategory::SystemOperation),
            // 静态档取**最高可能**：shell 的实际风险随命令而变（注册点以闭包作答，
            // 复用执行期同一份 `SecurityPolicy::command_risk_level`，见 plugin.rs），
            // 这里的声明只兜住「有人只看 meta 不看参数」的那些读者。
            risk: Some(CapabilityRiskLevel::High),
            examples: Some(vec![
                format!(
                    "command='{}'",
                    example_commands.split(", ").next().unwrap_or("dir")
                ),
                "command='git status'".to_string(),
            ]),
            ..Default::default()
        }
    }

    async fn run(
        &self,
        args: Value,
        _env: &ExecEnv,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> Result<Value, PluginError> {
        // 沙箱裁决由注册收口点的 GatedExecutor 在执行前一次性完成；shell 不在这里
        // 再读 permits / risk_of，避免把不同档案快照拼成第二次判定。
        let workdir_str = ctx.get(symbio_plugin_api::WORKDIR).ok_or_else(|| {
            PluginError::ValidationError("Missing workdir in context".to_string())
        })?;
        if workdir_str.is_empty() {
            return Err(PluginError::ValidationError(
                "Empty workdir in context".to_string(),
            ));
        }
        // per-agent 风险等级阈值：与主体地址/provider_id/mode 同级别，由 orchestrator
        // 写入 ctx。字面量→档位的映射问 [`CapabilityRiskLevel::from_name`]（唯一解析点，
        // 审批闸门用同一个方法）——不在这里再写一份 `match`。
        let threshold = ctx
            .get(symbio_plugin_api::RISK_LEVEL)
            .map(|s| CapabilityRiskLevel::from_name(&s))
            .unwrap_or_default();

        // 执行期双原语 + 快照身份，全部由编排层经 ctx 注入；**缺席即降级**：
        // `ExecEventSink::Null`（不发增量）、永不中止的信号、`None` 快照身份。
        // 于是「智能体里跑」与「被 route() 直连调用」共用同一条代码路径——
        // 不再有第二条分支、不再需要后台 spawn（没有通道容量可阻塞）。
        let sink = ExecEventSink::of(&*ctx);
        let abort = ExecAbortSignal::of(&*ctx);
        let target = SnapshotTarget::from_ctx(&*ctx);

        let resp = self
            .execute_streaming(
                &args,
                ctx.as_ref(),
                &workdir_str,
                threshold,
                &sink,
                &abort,
                target.as_ref(),
            )
            .await?;
        Ok(serde_json::to_value(&resp)?)
    }
}

#[async_trait]
impl PortExecutor for ShellTool {
    async fn execute(&self, exec: PortExecContext, input: PortInput) -> PortOutcome {
        let Some(ctx) = exec.ctx else {
            return missing_caller();
        };
        let env = ExecEnv::from_request(&*ctx);
        port_result(self.run(input.payload, &env, ctx).await)
    }
}
#[cfg(test)]
#[path = "shell.test.rs"]
mod tests;

// ── panic 面登记（PN-001…003）─────────────────────────────────────────
// 本文件每一处 `unwrap` / `expect` / `panic!` / `unreachable!` 的理由。登记放在
// 文件内而不是集中一张表：理由与它解释的那段代码会一起被 review、一起被删。
// 判据见 `scripts/audits/panic-audit.mjs`。**加一处 panic 必须同时加一行登记，理由非空。**
// panic-allow crates/symbio-plugin-local/src/shell.rs::execute_streaming: std 锁中毒只在持锁期间 panic 时传播，本仓把这些锁当无中毒用（同一条约定）。改成毒后恢复是行为变更，需单独 ADR。
// panic-allow crates/symbio-plugin-local/src/shell.rs::pump_lines: std 锁中毒只在持锁期间 panic 时传播，本仓把这些锁当无中毒用（同一条约定）。改成毒后恢复是行为变更，需单独 ADR。
