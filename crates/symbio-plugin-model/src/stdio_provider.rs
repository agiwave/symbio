//! `StdioProvider` —— `kind = stdio` 模型 provider 的进程内直调（DE-066）。
//!
//! 翻译契约：智能体消息拍平成 prompt → 按家族旗标拉起 CLI → stdout 逐行即增量 →
//! 合成 OpenAI Chat 形状的 SSE 帧 → 经与 `http` 型**同一条** [`parse_sse_chunks`]
//! 管道落帧与累积（终答事实、流式帧、中止与空闲超时语义全部同源）。
//!
//! 两段职责：
//! - **拍平**（[`flatten_request`]）：CLI 的输入词汇只有一段 prompt。`system`
//!   单独留下（qoder 有 `--system-prompt` 旗标），其余按 `User: / Assistant: /
//!   Tool: ` 行标注；请求里的 `tools` **不透传**（CLI 的内部工具属于 CLI 自己的
//!   世界，DE-066 §6）。
//! - **流式**（[`round_trip`]）：spawn → 逐行合成帧 → 退出码落账。纪律与 MCP
//!   stdio 同族：`kill_on_drop(true)`、超时即杀、中止即杀、Windows 不弹控制台窗口。
//!
//! CLI 会话续谈**不落文件**：执行体从 `model.cli_session` 事实读回上一轮 CLI 会话 id
//! （经 [`RoundRuntime::cli_session`] 传入），成功轮把本轮 CLI 会话 id 写回
//! [`RoundOutput::cli_session`] 由执行体落事实（DE-066 §3.1）。工作目录同属
//! 智能体事实（`agent.config` 的 `workdir`），不在 provider 配置里。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use symbio_plugin_api::chat_node::ChatNode;
use symbio_plugin_api::{plugin_error, plugin_info, CapabilityMeta, ExecEnv, PluginError};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::model_providers::ModelProviderConfig;
use crate::protocols::openai_chat::OpenaiChatProtocol;
use crate::protocols::ModelProtocol;
use crate::provider::{ModelProvider, RoundRuntime};
use crate::round::RoundOutput;
use crate::stream::parse_sse_chunks;

/// CLI 家族：Qoder（`qoderclicn`）。旗标见 DE-066 §4.2。
pub(crate) const CLI_FAMILY_QODER: &str = "qoder";
/// CLI 家族：CodeBuddy。无系统提示词旗标（并入 prompt）。
pub(crate) const CLI_FAMILY_CODEBUDDY: &str = "codebuddy";
/// CLI 家族：通用命令行——可执行文件 + 附加参数原样执行，stdout 即应答，
/// 不塞任何家族旗标（含智能体旗标）。
pub(crate) const CLI_FAMILY_GENERIC: &str = "generic";

/// prompt 走位置参数的长度上限；超过改走 stdin。
/// Windows 的 CreateProcess 命令行上限约 32K 字符，给其余参数留足余量。
const PROMPT_ARGV_LIMIT: usize = 8000;

/// stderr 留存尾部（错误落账用）：只保最后 4KB，不随运行时间无限涨。
const STDERR_TAIL_LIMIT: usize = 4096;

/// 帧通道容量：CLI 逐行产出快于解析消费时在此缓冲，满则背压到子进程写侧。
const FRAME_CHANNEL_CAPACITY: usize = 64;

/// CLI 会话计划：首轮自选 id（`--session-id`），后续轮续谈（`-r`）。
#[derive(Debug, Clone)]
enum SessionPlan {
    New(String),
    Resume(String),
}

impl SessionPlan {
    fn session_id(&self) -> &str {
        match self {
            SessionPlan::New(id) | SessionPlan::Resume(id) => id,
        }
    }
    fn is_resume(&self) -> bool {
        matches!(self, SessionPlan::Resume(_))
    }
}

/// 请求拍平结果：system 段与 prompt 主体分开（qoder 走旗标，其余家族并入）。
#[derive(Debug, Clone, Default)]
struct Flattened {
    system: String,
    prompt: String,
}

/// `content` 的文本形态：字符串原样；Parts 数组取 text 段拼接。
fn content_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn role_label(role: &str) -> &str {
    match role {
        "assistant" => "Assistant",
        "tool" => "Tool",
        _ => "User",
    }
}

/// OpenAI Chat 请求体 → 拍平结果。`tools` 不透传（DE-066 §6）。
fn flatten_request(body: &Value) -> Flattened {
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut system_parts: Vec<String> = Vec::new();
    let mut turns: Vec<(String, String)> = Vec::new();
    for m in &messages {
        let role = m
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user")
            .to_string();
        let text = content_text(m.get("content"));
        if role == "system" {
            if !text.trim().is_empty() {
                system_parts.push(text);
            }
        } else {
            turns.push((role, text));
        }
    }
    // 当前消息 = 末尾的 user 消息；其后还有别的（工具结果回放等）就整段当记录。
    let prompt = match turns.last().filter(|(r, _)| r == "user") {
        Some(_) => {
            let idx = turns.len() - 1;
            let history: Vec<String> = turns[..idx]
                .iter()
                .map(|(r, t)| format!("{}: {t}", role_label(r)))
                .collect();
            let mut out = String::new();
            if !history.is_empty() {
                out.push_str("## 对话历史\n");
                out.push_str(&history.join("\n\n"));
                out.push_str("\n\n## 当前消息\n");
            }
            out.push_str(&turns[idx].1);
            out
        }
        None => turns
            .iter()
            .map(|(r, t)| format!("{}: {t}", role_label(r)))
            .collect::<Vec<_>>()
            .join("\n\n"),
    };
    Flattened {
        system: system_parts.join("\n\n"),
        prompt,
    }
}

/// system 段并入 prompt 的家族（qoder 走旗标，不并）。
fn full_prompt(cfg: &ModelProviderConfig, flat: &Flattened) -> String {
    let system = flat.system.trim();
    if cfg.cli_family.trim() == CLI_FAMILY_QODER || system.is_empty() {
        flat.prompt.clone()
    } else {
        format!("{system}\n\n{}", flat.prompt)
    }
}

fn push_permission(args: &mut Vec<String>, cfg: &ModelProviderConfig) {
    let mode = cfg.permission_mode.trim();
    if !mode.is_empty() {
        args.push("--permission-mode".into());
        args.push(mode.to_string());
    }
}

/// 启动命令参数（不含 argv[0]）。prompt 走 stdin 时不追加位置参数。
fn build_argv(
    cfg: &ModelProviderConfig,
    plan: &SessionPlan,
    flat: &Flattened,
    prompt_in_argv: bool,
) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    match cfg.cli_family.trim() {
        CLI_FAMILY_QODER => {
            args.push("-p".into());
            args.push("-o".into());
            args.push("text".into());
            push_permission(&mut args, cfg);
            if !flat.system.trim().is_empty() {
                args.push("--system-prompt".into());
                args.push(flat.system.clone());
            }
        }
        CLI_FAMILY_CODEBUDDY => {
            args.push("-p".into());
            args.push("--output-format".into());
            args.push("text".into());
            push_permission(&mut args, cfg);
        }
        _ => {}
    }
    // 智能体旗标只属于认识它们的家族：generic 是「可执行文件 + 附加参数原样执行」，
    // 塞一个 `--session-id` 进去只会被陌生 CLI 当成非法选项。
    if cfg.cli_family.trim() != CLI_FAMILY_GENERIC {
        match plan {
            SessionPlan::New(id) => {
                args.push("--session-id".into());
                args.push(id.clone());
            }
            SessionPlan::Resume(id) => {
                args.push("-r".into());
                args.push(id.clone());
            }
        }
    }
    args.extend(cfg.extra_args.split_whitespace().map(str::to_string));
    if prompt_in_argv {
        args.push(full_prompt(cfg, flat));
    }
    args
}

/// 可执行文件解析：Windows 上 CreateProcess 只自动补 `.exe`，npm 风格的
/// `.cmd` 垫片（codebuddy 等）会报 program not found。无扩展名的名字按
/// PATH 逐目录找 `.cmd` / `.bat` / `.exe`；找不到就原样交给探针报如实错误。
///
/// **必须扫到绝对路径**：裸名字（自动探测的候选就是裸名字）相对进程 cwd 判
/// `is_file()` 永远为假——探针的存在性检查只有拿到 PATH 解析出的绝对路径才成立。
#[cfg(windows)]
fn resolve_executable(exec: &Path) -> PathBuf {
    if exec.extension().is_some() {
        return exec.to_path_buf();
    }
    let Some(name) = exec.file_name().and_then(|n| n.to_str()) else {
        return exec.to_path_buf();
    };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for ext in ["cmd", "bat", "exe"] {
                let cand = dir.join(format!("{name}.{ext}"));
                if cand.is_file() {
                    return cand;
                }
            }
        }
    }
    exec.to_path_buf()
}

/// 非 Windows：裸命令名按 PATH 解析成绝对路径（exec 在 spawn 时同样按 PATH
/// 解析，探针的存在性检查必须用同一口径，否则自动探测永远探不到）。
#[cfg(not(windows))]
fn resolve_executable(exec: &Path) -> PathBuf {
    if exec.extension().is_some()
        || exec
            .parent()
            .map(|p| !p.as_os_str().is_empty())
            .unwrap_or(false)
    {
        return exec.to_path_buf();
    }
    let Some(name) = exec.file_name().and_then(|n| n.to_str()) else {
        return exec.to_path_buf();
    };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let cand = dir.join(name);
            if cand.is_file() {
                return cand;
            }
        }
    }
    exec.to_path_buf()
}

/// executable 留空时的家族默认候选（按序探测）。
///
/// `generic` 的语义就是「可执行文件 + 附加参数原样执行」——没有可猜的命令名，
/// 必须显式配置；两家已知 CLI 的 npm 垫片名是稳定事实，探测失败时如实报错。
fn default_executable_candidates(family: &str) -> &'static [&'static str] {
    match family {
        CLI_FAMILY_QODER => &["qoder", "qoderclicn"],
        CLI_FAMILY_CODEBUDDY => &["codebuddy"],
        _ => &[],
    }
}

/// 可执行文件探针：家族合法 + （配置非空或家族有默认候选）+ `~` 展开 + 垫片解析 + 存在性。
///
/// 保存（`validate_config`）与装配（traverse）共用这一句；真实失败（登录态、
/// 进程崩溃）在第一轮调用时响亮呈现，探针只回答「拉得起来吗」。
pub(crate) fn probe_executable(cfg: &ModelProviderConfig) -> Result<PathBuf, String> {
    let family = cfg.cli_family.trim();
    if !matches!(
        family,
        CLI_FAMILY_QODER | CLI_FAMILY_CODEBUDDY | CLI_FAMILY_GENERIC
    ) {
        return Err(format!(
            "未识别的 CLI 家族「{family}」：支持 {CLI_FAMILY_QODER} / {CLI_FAMILY_CODEBUDDY} / {CLI_FAMILY_GENERIC}"
        ));
    }
    let raw = cfg.executable.trim();
    let candidates: Vec<String> = if raw.is_empty() {
        let defaults = default_executable_candidates(family);
        if defaults.is_empty() {
            return Err(format!(
                "未配置 CLI 可执行文件（executable）：{family} 家族没有默认候选，须显式填写完整路径"
            ));
        }
        defaults.iter().map(|s| s.to_string()).collect()
    } else {
        vec![raw.to_string()]
    };
    let mut last = PathBuf::new();
    for cand in &candidates {
        let exec = symbio_plugin_api::plugin_expand_tilde_path(Path::new(cand));
        let resolved = resolve_executable(&exec);
        if resolved.is_file() {
            return Ok(resolved);
        }
        #[cfg(windows)]
        {
            // CreateProcess 会自动补 `.exe`，`is_file()` 不知道这一点——无扩展名再试一次。
            let mut os = resolved.as_os_str().to_os_string();
            os.push(".exe");
            let exe = PathBuf::from(os);
            if exe.is_file() {
                return Ok(exe);
            }
        }
        last = resolved;
    }
    Err(if raw.is_empty() {
        format!(
            "未在 PATH 探测到 CLI 可执行文件：{} 都不存在；可在表单填写完整路径",
            candidates.join(" / ")
        )
    } else {
        format!(
            "CLI 可执行文件不存在：{}（executable 须指向已安装的文件）",
            last.display()
        )
    })
}

// ── 合成帧：子进程 stdout → OpenAI Chat 形状的 SSE data 行 ──────────────
//
// 帧形状与 `http` 型的网关字节同谱（`protocols/openai_chat.rs` 的 parse_line
// 是它们的唯一读者）：正文 = `delta.content` 增量；退出码 0 ⇒ `finish_reason:
// "stop"`；非零 ⇒ `error.message`（措辞带 stderr 尾部）；`[DONE]` 收尾。

fn content_frame(text: &str) -> Vec<u8> {
    format!(
        "data: {}\n",
        json!({ "choices": [{ "delta": { "content": text } }] })
    )
    .into_bytes()
}

fn finish_frame(reason: &str) -> Vec<u8> {
    format!(
        "data: {}\n",
        json!({ "choices": [{ "finish_reason": reason }] })
    )
    .into_bytes()
}

fn error_frame(message: &str) -> Vec<u8> {
    format!("data: {}\n", json!({ "error": { "message": message } })).into_bytes()
}

fn done_frame() -> Vec<u8> {
    b"data: [DONE]\n".to_vec()
}

/// 帧通道 → `futures::Stream` 适配器：tokio 的 `Receiver` 本身不实现 Stream，
/// 而 [`parse_sse_chunks`] 的入口只认 Stream（`http` 型传的是字节流）。
struct FrameStream(tokio::sync::mpsc::Receiver<Vec<u8>>);

impl futures::Stream for FrameStream {
    type Item = Result<Vec<u8>, std::convert::Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.0.poll_recv(cx) {
            Poll::Ready(frame) => Poll::Ready(frame.map(Ok)),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// 发一帧。失败只有一种成因：解析侧已离场（超时 / 中止把 `parse` drop 了）——
/// 帧随通道丢弃是本设计的收口方式，没有第二个动作可做，只在 debug 级留痕。
async fn send_frame(tx: &tokio::sync::mpsc::Sender<Vec<u8>>, frame: Vec<u8>) {
    if let Err(e) = tx.send(frame).await {
        tracing::debug!(target: "symbio", "model: CLI 帧发送失败（解析侧已离场）：{e}");
    }
}

/// 子进程执行结局（终帧渲染在 reader 任务内完成，这里只回报哪一种）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunRender {
    /// 退出码 0（finish + [DONE] 帧已发）。
    Clean,
    /// 非零退出 / 等待失败（error 帧已发，措辞带 stderr 尾部）。
    Failed,
    /// 启动失败（error 帧已发）。
    SpawnFailed,
    /// 消费方已走（帧发不出去；子进程已杀）。
    ConsumerGone,
}

/// `kind = stdio` 的模型 provider 实现体（DE-066）。
///
/// 与 [`crate::bound_provider::BoundProvider`] 并列的第二个实现体：`ModelProvider`
/// 是本插件私有契约，加实现不动任何跨插件协议面。协议侧直接构造
/// [`OpenaiChatProtocol`]（unit struct）——CLI 应答被合成成 OpenAI Chat 帧，
/// 解析管道与 `http` 型同源。
pub(crate) struct StdioProvider {
    cfg: ModelProviderConfig,
}

impl StdioProvider {
    pub(crate) fn new(cfg: ModelProviderConfig) -> Self {
        Self { cfg }
    }
}

#[async_trait]
impl ModelProvider for StdioProvider {
    fn provider_id(&self) -> &str {
        &self.cfg.id
    }

    fn max_context_tokens(&self) -> u32 {
        self.cfg.max_context_tokens
    }

    /// CLI 不上报上下文窗口：直接用用户设置（与云端 API 同档）。
    async fn effective_context_tokens(&self) -> u32 {
        self.cfg.max_context_tokens
    }

    fn cli_session_enabled(&self) -> bool {
        true
    }

    async fn round_trip(
        &self,
        system_prompt: &str,
        messages: &[ChatNode],
        tools: &[CapabilityMeta],
        aliases: &BTreeMap<String, String>,
        root_id: &str,
        runtime: &RoundRuntime,
        env: &ExecEnv,
    ) -> Result<RoundOutput, PluginError> {
        let sink = env.sink();
        let abort = env.abort();
        let protocol = OpenaiChatProtocol;
        // ① 规范请求体 → ② 拍平成 prompt（工具表在这一步被丢掉：CLI 的内部工具
        // 属于 CLI 自己的世界）。`tools` / `aliases` 原样交给 prepare_request，
        // 拍平器不读它们。
        let body = protocol.prepare_request(&self.cfg, system_prompt, messages, tools, aliases);
        let flat = flatten_request(&body);
        // ③ 智能体计划：有上一轮智能体 id ⇒ 续谈；没有 ⇒ 首轮自选（uuid v4）。
        // 失效标记（执行体落的空 `session_id`）在装配侧已折成 `None`。
        let plan = match runtime.cli_session.as_deref().map(str::trim) {
            Some(id) if !id.is_empty() => SessionPlan::Resume(id.to_string()),
            _ => SessionPlan::New(uuid::Uuid::new_v4().to_string()),
        };
        let executable = match probe_executable(&self.cfg) {
            Ok(path) => path,
            Err(message) => {
                plugin_error!("model", "[LLM] CLI 可执行文件不可用：{message}");
                return Err(PluginError::InternalError(message));
            }
        };
        // exec 打**解析后**的路径：留空自动探测时配置里是空的，日志要能看出探到了谁。
        plugin_info!(
            "model",
            "[LLM] CLI 请求发起 (provider={}, family={}, exec={}, root={}, resume={}, session={})",
            self.cfg.id,
            self.cfg.cli_family,
            executable.display(),
            root_id,
            plan.is_resume(),
            plan.session_id()
        );
        // Windows 批处理垫片（.cmd/.bat）的参数要过 cmd.exe：多行 prompt 会直接报
        // "batch file arguments are invalid"（npm 装的 codebuddy 实测）。这类垫片
        // 一律走 stdin——两家 CLI 都支持无位置参数时从 stdin 读 prompt。
        let batch_shim = matches!(
            executable
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("cmd") | Some("bat")
        );
        let prompt_in_argv = !batch_shim && flat.prompt.chars().count() <= PROMPT_ARGV_LIMIT;
        let argv = build_argv(&self.cfg, &plan, &flat, prompt_in_argv);
        let mut command = tokio::process::Command::new(&executable);
        command.args(&argv);
        // 工作目录属于智能体（`agent.config` 的 `workdir`），不属于模型配置；
        // 缺席 ⇒ 不设置（继承宿主 cwd）。
        if let Some(workdir) = runtime
            .workdir
            .as_deref()
            .map(str::trim)
            .filter(|w| !w.is_empty())
        {
            command.current_dir(symbio_plugin_api::plugin_expand_tilde_path(Path::new(
                workdir,
            )));
        }
        command.kill_on_drop(true);
        // 桌面代理运行时会给进程环境注入 QODER_AGENT_SDK_ENTRYPOINT；qoderclicn
        // 见到它就按 SDK worker 智能体入口校验旗标并拒绝 text 模式调用（2026-12 实测）。
        // 子进程不需要那个语义，剥掉。
        command.env_remove("QODER_AGENT_SDK_ENTRYPOINT");
        command.stdin(if prompt_in_argv {
            std::process::Stdio::null()
        } else {
            std::process::Stdio::piped()
        });
        command.stdout(std::process::Stdio::piped());
        command.stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        // 桌面进程不该因为拉起外部 CLI 而弹控制台窗口。
        command.creation_flags(0x0800_0000);

        // ④ reader 任务独占子进程：stdout 逐行合成帧发进通道，EOF 后等 stderr
        // 收集、收尸、落终帧。任务结束 ⇒ tx drop ⇒ rx 关闭 ⇒ 解析管道收口。
        let (tx, rx) = tokio::sync::mpsc::channel::<Vec<u8>>(FRAME_CHANNEL_CAPACITY);
        let prompt_text = full_prompt(&self.cfg, &flat);
        let reader = tokio::spawn(async move {
            let mut child = match command.spawn() {
                Ok(c) => c,
                Err(e) => {
                    send_frame(
                        &tx,
                        error_frame(&format!("启动 CLI 失败（{}）：{e}", executable.display())),
                    )
                    .await;
                    send_frame(&tx, done_frame()).await;
                    return RunRender::SpawnFailed;
                }
            };
            // stdin 写入独立任务：CLI 可能边读 stdin 边写 stdout，同任务会死锁。
            let stdin_task = if prompt_in_argv {
                None
            } else {
                let mut stdin = child.stdin.take();
                Some(tokio::spawn(async move {
                    if let Some(mut s) = stdin.take() {
                        // 写失败 = 子进程已提前退出；结局由 stdout/wait 侧判定，这里只留痕。
                        if let Err(e) = s.write_all(prompt_text.as_bytes()).await {
                            tracing::debug!(target: "symbio", "model: 写 CLI stdin 失败：{e}");
                        }
                        if let Err(e) = s.shutdown().await {
                            tracing::debug!(target: "symbio", "model: 关闭 CLI stdin 失败：{e}");
                        }
                    }
                }))
            };
            // stderr 收集：只保尾部。不收集的话，stderr 写满管道缓冲会阻塞子进程。
            let stderr_tail = Arc::new(Mutex::new(String::new()));
            let collector = {
                let tail = stderr_tail.clone();
                let stderr = child.stderr.take();
                tokio::spawn(async move {
                    let Some(stderr) = stderr else { return };
                    let mut lines = BufReader::new(stderr).lines();
                    let mut buf = String::new();
                    while let Ok(Some(line)) = lines.next_line().await {
                        buf.push_str(&line);
                        buf.push('\n');
                        if buf.len() > STDERR_TAIL_LIMIT * 4 {
                            let cut = buf.len() - STDERR_TAIL_LIMIT * 2;
                            buf.drain(..cut);
                        }
                    }
                    if buf.len() > STDERR_TAIL_LIMIT {
                        let cut = buf.len() - STDERR_TAIL_LIMIT;
                        buf.drain(..cut);
                    }
                    if let Ok(mut t) = tail.lock() {
                        *t = buf;
                    }
                })
            };
            let mut end = RunRender::Clean;
            if let Some(out) = child.stdout.take() {
                let mut lines = BufReader::new(out).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    // 逐行即增量：行尾补回换行，解析管道按前缀拼接还原全文。
                    if tx.send(content_frame(&format!("{line}\n"))).await.is_err() {
                        let _ = child.start_kill();
                        end = RunRender::ConsumerGone;
                        break;
                    }
                }
            }
            if end != RunRender::ConsumerGone {
                match child.wait().await {
                    Ok(status) if status.success() => {
                        send_frame(&tx, finish_frame("stop")).await;
                        send_frame(&tx, done_frame()).await;
                    }
                    Ok(status) => {
                        let code = status
                            .code()
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| "无退出码".to_string());
                        if let Err(e) = collector.await {
                            tracing::warn!(target: "symbio", "model: stderr 收集任务异常：{e}");
                        }
                        let tail = stderr_tail
                            .lock()
                            .map(|t| t.trim().to_string())
                            .unwrap_or_default();
                        let message = if tail.is_empty() {
                            format!("CLI 退出码 {code}")
                        } else {
                            format!("CLI 退出码 {code}：\n{tail}")
                        };
                        send_frame(&tx, error_frame(&message)).await;
                        send_frame(&tx, done_frame()).await;
                        end = RunRender::Failed;
                    }
                    Err(e) => {
                        send_frame(&tx, error_frame(&format!("等待 CLI 退出失败：{e}"))).await;
                        send_frame(&tx, done_frame()).await;
                        end = RunRender::Failed;
                    }
                }
            }
            if let Some(t) = stdin_task {
                t.abort();
            }
            end
        });

        // ⑤ 解析管道与 `http` 型同源：帧流 → `parse_sse_chunks`（openai_chat
        // 解析器）。中止 / 每请求超时 / 空闲超时语义都在这一侧收口。
        let mut out = RoundOutput::default();
        let timeout = Duration::from_secs(self.cfg.timeout_secs.max(1));
        let parse = parse_sse_chunks(
            FrameStream(rx),
            root_id,
            sink,
            abort,
            &protocol,
            &[],
            &mut out,
        );
        let failure = tokio::select! {
            biased;
            _ = abort.cancelled() => {
                reader.abort();
                plugin_info!("model", "[LLM] CLI 轮次中止 (root={root_id})");
                Some(PluginError::Aborted)
            }
            res = tokio::time::timeout(timeout, parse) => match res {
                Err(_) => {
                    // timeout drop 掉 parse ⇒ rx drop；reader.abort() ⇒ child drop ⇒
                    // `kill_on_drop` 杀进程树。
                    reader.abort();
                    let message = format!(
                        "CLI 调用超时（{}s），进程已终止",
                        self.cfg.timeout_secs
                    );
                    plugin_error!("model", "[LLM] {message} (root={root_id})");
                    Some(PluginError::StreamError(message))
                }
                Ok(Err(f)) => {
                    reader.abort();
                    Some(PluginError::StreamError(f.message))
                }
                Ok(Ok(())) => None,
            },
        };
        if let Some(error) = failure {
            return Err(error);
        }
        // rx 已关闭 ⇒ reader 任务已结束（tx 只住在它里面）。
        match reader.await {
            Ok(RunRender::Clean) => {
                out.cli_session = Some(plan.session_id().to_string());
                Ok(out)
            }
            // error 帧必让解析管道先报错；走到这里说明帧没被消费到，兜底一句。
            Ok(RunRender::Failed) => Err(PluginError::StreamError(
                "CLI 调用失败（详见错误消息）".to_string(),
            )),
            Ok(RunRender::SpawnFailed) => {
                Err(PluginError::InternalError("启动 CLI 失败".to_string()))
            }
            Ok(RunRender::ConsumerGone) => {
                Err(PluginError::StreamError("CLI 流消费方提前结束".to_string()))
            }
            Err(e) => Err(PluginError::InternalError(format!("CLI 读取任务异常：{e}"))),
        }
    }
}

#[cfg(test)]
#[path = "stdio_provider.test.rs"]
mod tests;
