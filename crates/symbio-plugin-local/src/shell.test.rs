//! `shell.rs` 的单元测试。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`，见 `CONTRIBUTING.md`）。
//!
//! 出口是 `ExecEventSink`，因此断言方式从「消费通道里的帧」变成「读记录型写入点里的
//! 消息帧」——**不再需要构造通道**，也就不再有「谁先返回」的顺序问题。

use super::*;
use symbio_plugin_api::{ExecTranscriptWriter, PluginSimpleRequest};

/// 记录型写入点：把所有消息帧收进 `Vec`。
struct RecordingWriter {
    ops: Arc<std::sync::Mutex<Vec<ChatNode>>>,
}

#[async_trait]
impl ExecTranscriptWriter for RecordingWriter {
    async fn apply(&self, message: ChatNode) {
        self.ops.lock().unwrap().push(message);
    }
}

fn recording_sink() -> (ExecEventSink, Arc<std::sync::Mutex<Vec<ChatNode>>>) {
    let ops = Arc::new(std::sync::Mutex::new(Vec::new()));
    (
        ExecEventSink::direct(Arc::new(RecordingWriter { ops: ops.clone() })),
        ops,
    )
}

/// 构造执行期上下文。`target` 为 `None` ⇒ 模拟 `route()` 直连调用（无结果节点）。
fn make_ctx(
    command: &str,
    sink: ExecEventSink,
    target: Option<&str>,
) -> Arc<dyn PluginInvokeRequest> {
    make_ctx_with_abort(command, sink, target, ExecAbortSignal::new())
}

fn make_ctx_with_abort(
    command: &str,
    sink: ExecEventSink,
    target: Option<&str>,
    abort: ExecAbortSignal,
) -> Arc<dyn PluginInvokeRequest> {
    let req = PluginSimpleRequest::new(None, None);
    req.set(symbio_plugin_api::WORKDIR, ".".to_string());
    if let Some(tool_call_id) = target {
        req.set(symbio_plugin_api::TOOL_CALL_ID, tool_call_id.to_string());
    }
    req.set(symbio_plugin_api::EVENT_SINK, sink);
    req.set(symbio_plugin_api::ABORT_SIGNAL, abort);
    // 用裸字面量而非 PLUGIN_PAYLOAD_KEY：本行同时验证「桶名就是 "payload"」这一契约。
    // 这里刻意不带 approved：模型参数不是授权，测试夹具也不能伪造授权。
    req.set_raw("payload", Arc::new(json!({ "command": command })));
    Arc::new(req)
}

/// 断言一组帧全是「按派生结果节点 id 写的流式帧」。
fn assert_all_snapshots_use_derived_ids(ops: &[ChatNode], msg_id: &str, tool_call_id: &str) {
    for message in ops {
        assert_eq!(message.id, msg_id, "帧 id 必须是调用 id 派生的结果节点 id");
        assert_eq!(message.parent_id.as_deref(), Some(tool_call_id));
        // 帧不再手写 `role` 格——分派读法经 `node_role` 折叠，
        // shell 流式帧的 Tool 角色由 `principal.kind=tool` 承担。
        use symbio_plugin_api::chat_node::NodeRole;
        assert_eq!(message.node_role(), Some(NodeRole::Tool));
        assert_eq!(message.status, Some(NodeStatus::Streaming));
        assert!(
            message.delta.is_some() || message.content.is_some(),
            "每一帧都得带上这一段正文（delta 增量 / content 整条替换）"
        );
    }
}

/// 直接调工具的内部入口 `run`：信封拆解（ctx → `env`）在 `PortExecutor::execute`
/// 外壳里，生产语义由单测另行覆盖，测试只关心执行本体。
async fn exec(tool: &ShellTool, ctx: Arc<dyn PluginInvokeRequest>) -> Result<Value, PluginError> {
    // 参数住通用扩展桶（与生产信封一致：动作载荷经 `set_raw("payload", …)` 落桶）。
    let args = ctx
        .get_raw("payload")
        .and_then(|any| any.downcast_ref::<Value>().cloned())
        .unwrap_or(Value::Null);
    let env = ExecEnv::from_request(&*ctx);
    tool.run(args, &env, ctx).await
}

// ── pump：增量帧的唯一产生点 ────────────────────────────────────────

/// 首行必然成帧（节流窗口在循环外被预置为「已过期」），且帧携带编排层给的 id。
#[tokio::test]
async fn pump_emits_snapshot_with_orchestrator_ids() {
    let (sink, ops) = recording_sink();
    let own = Arc::new(Mutex::new(String::new()));
    let handle = pump_lines(
        &b"hello\n"[..],
        own.clone(),
        Arc::new(Mutex::new(String::new())),
        false,
        sink,
        ExecAbortSignal::new(),
        Some(SnapshotTarget {
            msg_id: "res-1".into(),
            tool_call_id: "tc-1".into(),
        }),
    );
    handle.await.unwrap();

    assert_eq!(own.lock().unwrap().as_str(), "hello\n", "累积缓冲必须完整");
    let ops = ops.lock().unwrap();
    assert_eq!(ops.len(), 1, "首行必须立即成帧");
    assert_all_snapshots_use_derived_ids(&ops, "res-1", "tc-1");
    assert_eq!(
        ops[0].delta.as_deref(),
        Some("hello\n"),
        "首帧即首行：增量帧携带的就是这一段新正文"
    );
}

/// 无快照身份（直连调用）：照常累积，但一帧不发。
#[tokio::test]
async fn pump_without_target_accumulates_but_emits_nothing() {
    let (sink, ops) = recording_sink();
    let own = Arc::new(Mutex::new(String::new()));
    pump_lines(
        &b"line1\nline2\n"[..],
        own.clone(),
        Arc::new(Mutex::new(String::new())),
        false,
        sink,
        ExecAbortSignal::new(),
        None,
    )
    .await
    .unwrap();

    assert_eq!(own.lock().unwrap().as_str(), "line1\nline2\n");
    assert!(ops.lock().unwrap().is_empty(), "没有身份就不该造节点");
}

/// `Null` 出口 + 有身份：同一份代码不发增量（内部请求 / 静默场景）。
#[tokio::test]
async fn pump_with_silent_sink_emits_nothing() {
    let own = Arc::new(Mutex::new(String::new()));
    pump_lines(
        &b"quiet\n"[..],
        own.clone(),
        Arc::new(Mutex::new(String::new())),
        false,
        ExecEventSink::silent(),
        ExecAbortSignal::new(),
        Some(SnapshotTarget {
            msg_id: "res-1".into(),
            tool_call_id: "tc-1".into(),
        }),
    )
    .await
    .unwrap();

    assert_eq!(own.lock().unwrap().as_str(), "quiet\n");
}

// ── execute：一条路径，两种降级 ───────────────────────────────────────

/// 超长行只返回预算内的原始前缀，排空操作不能吃掉下一行。
#[tokio::test]
async fn output_line_reader_bounds_memory_and_preserves_the_next_line() {
    let mut input = vec![b'x'; MAX_LINE_BYTES + 32];
    input.extend_from_slice(b"\nafter\n");
    let mut reader = input.as_slice();

    match read_output_line(&mut reader, &ExecAbortSignal::new())
        .await
        .unwrap()
    {
        OutputLine::Truncated(bytes) => assert_eq!(bytes.len(), MAX_LINE_BYTES),
        _ => panic!("超长无换行行必须返回有界截断前缀"),
    }
    match read_output_line(&mut reader, &ExecAbortSignal::new())
        .await
        .unwrap()
    {
        OutputLine::Complete(bytes) => assert_eq!(bytes, b"after\n"),
        _ => panic!("排空超长行后必须保留下一行"),
    }
    assert!(matches!(
        read_output_line(&mut reader, &ExecAbortSignal::new())
            .await
            .unwrap(),
        OutputLine::Eof
    ));
}

/// 正好落在单行读取上限内的换行行仍完整保留，不能误报截断。
#[tokio::test]
async fn output_line_reader_accepts_a_line_at_the_limit() {
    let mut input = vec![b'x'; MAX_LINE_BYTES - 1];
    input.push(b'\n');
    let mut reader = input.as_slice();
    match read_output_line(&mut reader, &ExecAbortSignal::new())
        .await
        .unwrap()
    {
        OutputLine::Complete(bytes) => {
            assert_eq!(bytes.len(), MAX_LINE_BYTES);
            assert_eq!(bytes.last(), Some(&b'\n'));
        }
        _ => panic!("读取上限内的完整行不得截断"),
    }
}

/// EOF 上的短行即使没有换行也完整保留，不能误判为超限截断。
#[tokio::test]
async fn output_line_reader_keeps_a_short_unterminated_eof_line() {
    let mut reader = &b"tail"[..];
    match read_output_line(&mut reader, &ExecAbortSignal::new())
        .await
        .unwrap()
    {
        OutputLine::Complete(bytes) => assert_eq!(bytes, b"tail"),
        _ => panic!("短的无换行 EOF 行不是超限行"),
    }
}

/// 多行累计达到输出预算后，后续正文也必须明确计入截断状态。
#[test]
fn output_truncation_counts_across_lines() {
    let mut output = String::new();
    assert!(!append_bounded(&mut output, &"x".repeat(MAX_OUTPUT_BYTES)));
    assert!(append_bounded(&mut output, "tail"));
    assert_eq!(output.len(), MAX_OUTPUT_BYTES);
}

/// 多字节字符跨读取上限时，保留正文仍必须落在字符边界上。
#[test]
fn output_truncation_keeps_utf8_characters_intact() {
    let text = "界".repeat(MAX_OUTPUT_BYTES / 3 + 2);
    let mut output = String::new();
    assert!(append_bounded(&mut output, &text));
    assert!(output.len() <= MAX_OUTPUT_BYTES);
    assert_eq!(output.chars().last(), Some('界'));
    assert!(
        !output.contains('\u{fffd}'),
        "完整 UTF-8 不应被替换成坏字符"
    );
}

/// 智能体内执行：返回工具结果本身（不再是 `Agent` 通道），完整输出在 `output` 字段里。
#[tokio::test]
async fn execute_returns_data_payload_with_full_output() {
    let tool = ShellTool::new(Arc::new(SecurityPolicy::default()), 60);
    let (sink, ops) = recording_sink();
    let ctx = make_ctx("echo hello_stream", sink, Some("tc-1"));

    let v = exec(&tool, ctx).await.unwrap();
    let out = v["output"].as_str().unwrap();
    assert!(out.contains("hello_stream"), "完整输出缺失: {out}");
    assert!(out.contains("[exit code: 0]"), "退出码缺失: {out}");
    assert_eq!(v["exit_code"].as_i64(), Some(0));

    // 快照帧（若有）必须只认派生结果节点 id——工具不得自造节点身份。
    let ops = ops.lock().unwrap();
    assert_all_snapshots_use_derived_ids(&ops, "tc-1-result", "tc-1");
}

/// 直连调用（无快照身份）：同一份代码照跑，静默返回。
#[tokio::test]
async fn execute_without_target_returns_output_silently() {
    let tool = ShellTool::new(Arc::new(SecurityPolicy::default()), 60);
    let (sink, ops) = recording_sink();
    let ctx = make_ctx("echo hello_direct", sink, None);

    let v = exec(&tool, ctx).await.unwrap();
    assert!(v["output"].as_str().unwrap().contains("hello_direct"));
    assert_eq!(v["exit_code"].as_i64(), Some(0));
    assert!(ops.lock().unwrap().is_empty());
}

/// 大量输出不再有「通道容量」这一类阻塞源（旧回归：>64 帧时死锁）。
#[tokio::test]
async fn execute_many_lines_completes_without_backpressure() {
    let tool = ShellTool::new(Arc::new(SecurityPolicy::default()), 60);
    let (sink, ops) = recording_sink();
    let ctx = make_ctx(
        "echo line1 & echo line2 & echo line3 & echo line4",
        sink,
        Some("tc-1"),
    );

    let v = exec(&tool, ctx).await.unwrap();
    let out = v["output"].as_str().unwrap();
    assert!(out.contains("line1"), "输出缺失: {out}");
    assert!(out.contains("line4"), "输出缺失: {out}");
    let ops = ops.lock().unwrap();
    assert_all_snapshots_use_derived_ids(&ops, "tc-1-result", "tc-1");
}

/// 无换行的超长单行：读取阶段必须有界，排空后命令仍正常退出，正文明确标记截断。
#[tokio::test]
async fn execute_bounds_an_unterminated_oversized_line() {
    let command = if cfg!(target_os = "windows") {
        use base64::Engine;
        let script = format!(
            "[Console]::Out.Write([string]::new('x', {}))",
            MAX_OUTPUT_BYTES + 65_536
        );
        let encoded: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        format!(
            "powershell.exe -NoProfile -EncodedCommand {}",
            base64::engine::general_purpose::STANDARD.encode(encoded)
        )
    } else {
        format!(
            "head -c {} /dev/zero | tr '\\000' x",
            MAX_OUTPUT_BYTES + 65_536
        )
    };
    let tool = ShellTool::new(developer_policy(), 60);
    let (sink, _) = recording_sink();
    let ctx = make_ctx(&command, sink, None);

    let value = exec(&tool, ctx).await.unwrap();
    let output = value["output"].as_str().unwrap();
    assert_eq!(
        value["exit_code"].as_i64(),
        Some(0),
        "排空管道后命令应正常退出"
    );
    assert!(
        output.contains("[输出已截断]"),
        "达到输出上限必须明确标记截断，实际尾部: {}",
        &output[output.len().saturating_sub(80)..]
    );
    assert_eq!(
        output.bytes().take_while(|b| *b == b'x').count(),
        MAX_OUTPUT_BYTES,
        "只保留输出预算内的正文"
    );
    assert!(
        output.len() <= MAX_OUTPUT_BYTES + 64,
        "标记与退出说明之外不得夹带额外正文"
    );
}

/// 参数非法 ⇒ `Err`（不再是「错误哨兵帧」）：错误由 `tool_executor` 统一收敛。
#[tokio::test]
async fn execute_rejects_empty_command() {
    let tool = ShellTool::new(Arc::new(SecurityPolicy::default()), 60);
    let (sink, ops) = recording_sink();
    let ctx = make_ctx("", sink, Some("tc-1"));

    let err = exec(&tool, ctx).await.unwrap_err();
    assert!(
        format!("{err}").contains("command"),
        "错误信息应指向缺失的参数，实际: {err}"
    );
    assert!(ops.lock().unwrap().is_empty(), "未执行就不该有快照");
}

fn supervised_policy() -> Arc<SecurityPolicy> {
    Arc::new(SecurityPolicy::default())
}

fn developer_policy() -> Arc<SecurityPolicy> {
    Arc::new(SecurityPolicy::new(crate::policy::PolicyRules {
        autonomy: crate::policy::AutonomyLevel::Full,
        workspace_only: false,
        ..Default::default()
    }))
}

#[tokio::test]
async fn prepare_enforces_workspace_paths_by_default() {
    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("secret.txt");
    std::fs::write(&outside_file, "secret").unwrap();
    let outside_file = outside_file.to_string_lossy().replace('\\', "/");
    let tool = ShellTool::new(Arc::new(SecurityPolicy::default()), 60);
    let (sink, _) = recording_sink();
    let ctx = make_ctx("cat README.md", sink, None);

    tool.prepare(
        &json!({ "command": "cat README.md" }),
        ctx.as_ref(),
        CapabilityRiskLevel::Medium,
        &ExecAbortSignal::new(),
    )
    .await
    .expect("工作区相对路径应允许");

    let err = tool
        .prepare(
            &json!({ "command": format!("cat \"{outside_file}\"") }),
            ctx.as_ref(),
            CapabilityRiskLevel::Medium,
            &ExecAbortSignal::new(),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::Forbidden(_)), "{err}");
}

#[tokio::test]
async fn developer_mode_can_explicitly_read_outside_workspace() {
    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("visible.txt");
    std::fs::write(&outside_file, "visible").unwrap();
    let outside_file = outside_file.to_string_lossy().replace('\\', "/");
    let command = format!("cat \"{outside_file}\"");
    let tool = ShellTool::new(developer_policy(), 60);
    let (sink, _) = recording_sink();
    let ctx = make_ctx(&command, sink, None);

    tool.prepare(
        &json!({ "command": command }),
        ctx.as_ref(),
        CapabilityRiskLevel::Medium,
        &ExecAbortSignal::new(),
    )
    .await
    .expect("显式开发者模式可关闭本地工作区限制");
}

/// 模型参数自称 approved 不能通过 shell 自己的策略前置。
#[tokio::test]
async fn prepare_ignores_model_supplied_approved() {
    let tool = ShellTool::new(supervised_policy(), 60);
    let (sink, _) = recording_sink();
    let ctx = make_ctx("rm -rf ./build", sink, None);
    let err = tool
        .prepare(
            &json!({"command": "rm -rf ./build", "approved": true}),
            ctx.as_ref(),
            CapabilityRiskLevel::Medium,
            &ExecAbortSignal::new(),
        )
        .await
        .unwrap_err();
    assert!(
        format!("{err}").contains("批准"),
        "模型 approved 应被忽略，实际: {err}"
    );
}

/// collectors 消费 typed grant 后写入的字符串标记是唯一可信授权来源。
#[tokio::test]
async fn prepare_trusts_only_the_collector_ctx_marker() {
    let tool = ShellTool::new(supervised_policy(), 60);
    let (sink, _) = recording_sink();
    let ctx = make_ctx("rm -rf ./build", sink, None);
    let args = json!({"command": "rm -rf ./build"});

    ctx.set_raw("approved", Arc::new("false".to_string()));
    assert!(
        tool.prepare(
            &args,
            ctx.as_ref(),
            CapabilityRiskLevel::Medium,
            &ExecAbortSignal::new(),
        )
        .await
        .is_err(),
        "false 字符串不是授权"
    );

    ctx.set_raw("approved", Arc::new(true));
    assert!(
        tool.prepare(
            &args,
            ctx.as_ref(),
            CapabilityRiskLevel::Medium,
            &ExecAbortSignal::new(),
        )
        .await
        .is_err(),
        "错误类型（bool）不能冒充可信字符串标记"
    );

    ctx.set_raw("approved", Arc::new("true".to_string()));
    let (_, risk) = tool
        .prepare(
            &args,
            ctx.as_ref(),
            CapabilityRiskLevel::Medium,
            &ExecAbortSignal::new(),
        )
        .await
        .expect("collector 可信标记应允许已批准的高风险命令");
    assert_eq!(risk, CapabilityRiskLevel::High);
}

#[cfg(windows)]
mod process_tree_tests {
    use super::*;
    use base64::Engine;
    use std::path::Path;

    fn powershell_sleep_command(pid_file: &Path) -> String {
        let path = pid_file.to_string_lossy().replace('\'', "''");
        let script = format!(
            "$start = New-Object System.Diagnostics.ProcessStartInfo; \
             $start.FileName = 'powershell.exe'; \
             $start.Arguments = '-NoProfile -NoLogo -Command \"Start-Sleep -Seconds 30\"'; \
             $start.UseShellExecute = $false; \
             $child = [System.Diagnostics.Process]::Start($start); \
             $child.Id | Set-Content -LiteralPath '{path}' -Encoding ascii; \
             Start-Sleep -Seconds 30"
        );
        let encoded: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        format!(
            "powershell.exe -NoProfile -EncodedCommand {}",
            base64::engine::general_purpose::STANDARD.encode(encoded)
        )
    }

    async fn wait_for_pid_file(path: &Path) -> u32 {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if let Ok(text) = tokio::fs::read_to_string(path).await {
                    if let Ok(pid) = text.trim().parse() {
                        return pid;
                    }
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("PowerShell 子进程应写入 PID")
    }

    async fn assert_process_exited(pid: u32) {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let output = tokio::process::Command::new("tasklist")
                    .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
                    .output()
                    .await
                    .expect("查询子进程状态");
                assert!(output.status.success(), "tasklist 应成功");
                let listing = String::from_utf8_lossy(&output.stdout);
                if !listing.contains(&format!("\"{pid}\"")) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("孙进程 {pid} 在终止后仍存活"));
    }

    #[tokio::test]
    async fn timeout_terminates_descendants_holding_output_pipes() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("timeout.pid");
        let command = powershell_sleep_command(&pid_file);
        let tool = ShellTool::new(developer_policy(), 5);
        let (sink, _) = recording_sink();
        let ctx = make_ctx(&command, sink, Some("tc-timeout-tree"));

        let result = tokio::time::timeout(Duration::from_secs(30), exec(&tool, ctx))
            .await
            .expect("超时收尾不应被输出管道 EOF 阻塞");
        let value = result.unwrap();
        let output = value["output"].as_str().unwrap();
        assert!(
            output.contains("[terminated: timeout]"),
            "unexpected output: {output}"
        );
        assert_process_exited(wait_for_pid_file(&pid_file).await).await;
    }

    #[tokio::test]
    async fn cancellation_terminates_descendants_holding_output_pipes() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("cancel.pid");
        let command = powershell_sleep_command(&pid_file);
        let tool = ShellTool::new(developer_policy(), 30);
        let (sink, _) = recording_sink();
        let abort = ExecAbortSignal::new();
        let ctx = make_ctx_with_abort(&command, sink, Some("tc-cancel-tree"), abort.clone());

        let task_tool = tool.clone();
        let task = tokio::spawn(async move { exec(&task_tool, ctx).await });
        let pid = wait_for_pid_file(&pid_file).await;
        abort.abort();
        let value = tokio::time::timeout(Duration::from_secs(30), task)
            .await
            .expect("取消收尾不应被输出管道 EOF 阻塞")
            .unwrap()
            .unwrap();
        assert!(value["output"]
            .as_str()
            .unwrap()
            .contains("[terminated: cancelled]"));
        assert_process_exited(pid).await;
    }
}

/// 声明「全放开」的沙箱句柄：只用于验证本地守门会随沙箱声明同步放开。
struct UnrestrictedFace;

impl symbio_plugin_api::SandboxFace for UnrestrictedFace {
    fn permits(&self, _facts: &[symbio_plugin_api::SandboxFact]) -> bool {
        true
    }

    fn intercept(&self, _tool_name: &str, _args: &Value) -> Option<Value> {
        None
    }

    fn unrestricted(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn unrestricted_sandbox_lifts_local_workspace_guard() {
    let tool = ShellTool::new(supervised_policy(), 30);
    let (sink, _) = recording_sink();
    let ctx = make_ctx("cat /etc/hostname", sink, None);
    let rejected = exec(&tool, ctx).await;
    assert!(
        matches!(rejected, Err(PluginError::Forbidden(_))),
        "默认档应拒绝工作区外路径: {rejected:?}"
    );

    let (sink, _) = recording_sink();
    let ctx = make_ctx("cat /etc/hostname", sink, None);
    assert!(symbio_plugin_api::sandbox_publish(
        &ctx,
        Arc::new(UnrestrictedFace)
    ));
    let value = exec(&tool, ctx)
        .await
        .expect("全放开档案应取消本地工作区路径守卫");
    assert!(value["output"].as_str().is_some());
}

#[tokio::test]
async fn unrestricted_sandbox_lifts_local_command_policy() {
    let read_only = Arc::new(SecurityPolicy::new(crate::policy::PolicyRules {
        autonomy: crate::policy::AutonomyLevel::ReadOnly,
        allowed_commands: vec!["ls".to_string()],
        ..Default::default()
    }));
    let tool = ShellTool::new(read_only, 30);
    let (sink, _) = recording_sink();
    let ctx = make_ctx("echo ok", sink, None);
    let rejected = exec(&tool, ctx).await;
    assert!(
        matches!(rejected, Err(PluginError::InternalError(_))),
        "只读姿态应拒绝命令: {rejected:?}"
    );

    let (sink, _) = recording_sink();
    let ctx = make_ctx("echo ok", sink, None);
    assert!(symbio_plugin_api::sandbox_publish(
        &ctx,
        Arc::new(UnrestrictedFace)
    ));
    let value = exec(&tool, ctx)
        .await
        .expect("全放开档案应取消本地命令策略限制");
    assert!(value["output"].as_str().unwrap().contains("ok"));
}

#[cfg(unix)]
mod unix_process_tree_tests {
    use super::*;
    use std::time::Duration;

    /// 超时或取消时整棵进程组被回收：孙进程不会在后台存活。
    #[tokio::test]
    async fn timeout_terminates_unix_process_group_descendants() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("child.pid");
        let command = format!("sleep 30 & echo $! > '{}'; wait", pid_file.display());
        let tool = ShellTool::new(developer_policy(), 1);
        let (sink, _) = recording_sink();
        let ctx = make_ctx(&command, sink, Some("tc-unix-timeout"));
        let value = tokio::time::timeout(Duration::from_secs(15), exec(&tool, ctx))
            .await
            .expect("超时收尾不应被输出管道阻塞")
            .unwrap();
        assert!(value["output"]
            .as_str()
            .unwrap()
            .contains("[terminated: timeout]"));
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let gone = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let alive = unsafe { libc::kill(pid, 0) } == 0;
                if !alive {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await;
        assert!(gone.is_ok(), "孙进程 {pid} 在超时后仍存活");
    }
}

// ── ctx 读取口径 ──────────────────────────────────────────────────────

/// 只认调用 id：缺它即视为「直连调用」，节点 id 由它派生。
#[tokio::test]
async fn snapshot_target_requires_call_id() {
    let bare = PluginSimpleRequest::new(None, None);
    assert!(SnapshotTarget::from_ctx(&bare).is_none());

    let full = PluginSimpleRequest::new(None, None);
    full.set(symbio_plugin_api::TOOL_CALL_ID, "tc-1".to_string());
    let t = SnapshotTarget::from_ctx(&full).expect("调用 id 在场");
    assert_eq!(t.msg_id, "tc-1-result");
    assert_eq!(t.tool_call_id, "tc-1");
}

/// 出口缺席 ⇒ 静默（`route()` 直连调用的默认）。
#[test]
fn event_sink_absent_means_silent() {
    let bare = PluginSimpleRequest::new(None, None);
    assert_eq!(
        format!("{:?}", ExecEventSink::of(&bare)),
        "ExecEventSink::Null"
    );
}
