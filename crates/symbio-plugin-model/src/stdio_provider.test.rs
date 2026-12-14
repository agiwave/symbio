//! `crates/symbio-plugin-model/src/stdio_provider.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。只测纯逻辑面：拍平、
//! 命令组装、探针、合成帧形状。进程拉起与解析管道由 e2e（真实 CLI）覆盖——
//! 单元测试不 spawn 外部进程。

use super::*;

fn mk_cfg(family: &str) -> ModelProviderConfig {
    ModelProviderConfig {
        cli_family: family.into(),
        permission_mode: "auto".into(),
        ..Default::default()
    }
}

#[test]
fn flatten_extracts_system_and_marks_turns() {
    let body = json!({
        "messages": [
            {"role": "system", "content": "你是助手"},
            {"role": "user", "content": "第一问"},
            {"role": "assistant", "content": "第一答"},
            {"role": "user", "content": "第二问"},
        ]
    });
    let flat = flatten_request(&body);
    assert_eq!(flat.system, "你是助手");
    assert_eq!(
        flat.prompt,
        "## 对话历史\nUser: 第一问\n\nAssistant: 第一答\n\n## 当前消息\n第二问"
    );
}

#[test]
fn flatten_single_user_turn_has_no_history_header() {
    let body = json!({ "messages": [{"role": "user", "content": "你好"}] });
    let flat = flatten_request(&body);
    assert_eq!(flat.prompt, "你好");
    assert!(flat.system.is_empty());
}

#[test]
fn flatten_joins_parts_text() {
    let body = json!({
        "messages": [
            {"role": "user", "content": [
                {"type": "text", "text": "a"},
                {"type": "text", "text": "b"}
            ]}
        ]
    });
    assert_eq!(flatten_request(&body).prompt, "a\nb");
}

#[test]
fn flatten_without_user_tail_records_all_turns() {
    let body = json!({
        "messages": [
            {"role": "user", "content": "问"},
            {"role": "tool", "content": "工具结果"},
        ]
    });
    let flat = flatten_request(&body);
    assert_eq!(flat.prompt, "User: 问\n\nTool: 工具结果");
}

#[test]
fn full_prompt_merges_system_except_qoder() {
    let flat = Flattened {
        system: "S".into(),
        prompt: "P".into(),
    };
    // qoder 有 `--system-prompt` 旗标 ⇒ 不并入 prompt。
    assert_eq!(full_prompt(&mk_cfg(CLI_FAMILY_QODER), &flat), "P");
    assert_eq!(full_prompt(&mk_cfg(CLI_FAMILY_GENERIC), &flat), "S\n\nP");
    // system 全空白 = 没有 ⇒ 任何家族都不并。
    let blank = Flattened {
        system: "   ".into(),
        prompt: "P".into(),
    };
    assert_eq!(full_prompt(&mk_cfg(CLI_FAMILY_GENERIC), &blank), "P");
}

#[test]
fn build_argv_qoder_family_flags() {
    let flat = Flattened {
        system: "S".into(),
        prompt: "P".into(),
    };
    let argv = build_argv(
        &mk_cfg(CLI_FAMILY_QODER),
        &SessionPlan::New("sid".into()),
        &flat,
        false,
    );
    assert_eq!(
        argv,
        vec![
            "-p",
            "-o",
            "text",
            "--permission-mode",
            "auto",
            "--system-prompt",
            "S",
            "--session-id",
            "sid"
        ]
    );
    // 续谈走 `-r`；prompt 走 stdin 时不追加位置参数。
    let argv = build_argv(
        &mk_cfg(CLI_FAMILY_QODER),
        &SessionPlan::Resume("sid".into()),
        &flat,
        false,
    );
    assert_eq!(argv.last().map(String::as_str), Some("sid"));
    assert!(argv.contains(&"-r".to_string()));
}

#[test]
fn build_argv_codebuddy_family_flags() {
    let argv = build_argv(
        &mk_cfg(CLI_FAMILY_CODEBUDDY),
        &SessionPlan::New("s".into()),
        &Flattened::default(),
        false,
    );
    assert_eq!(
        argv,
        vec![
            "-p",
            "--output-format",
            "text",
            "--permission-mode",
            "auto",
            "--session-id",
            "s"
        ]
    );
}

#[test]
fn build_argv_generic_passes_only_extra_and_prompt() {
    let mut cfg = mk_cfg(CLI_FAMILY_GENERIC);
    cfg.extra_args = "--foo bar".into();
    let flat = Flattened {
        system: "S".into(),
        prompt: "P".into(),
    };
    // generic 不塞家族旗标、不塞智能体旗标；prompt 在 argv 时 system 已并入。
    let argv = build_argv(&cfg, &SessionPlan::New("s".into()), &flat, true);
    assert_eq!(argv, vec!["--foo", "bar", "S\n\nP"]);
}

#[test]
fn build_argv_empty_permission_mode_is_omitted() {
    let mut cfg = mk_cfg(CLI_FAMILY_QODER);
    cfg.permission_mode = "  ".into();
    let argv = build_argv(
        &cfg,
        &SessionPlan::New("s".into()),
        &Flattened::default(),
        false,
    );
    assert!(!argv.iter().any(|a| a == "--permission-mode"));
}

#[test]
fn probe_rejects_unknown_family_and_empty_executable() {
    let mut cfg = mk_cfg("nope");
    cfg.executable = "x".into();
    assert!(probe_executable(&cfg).is_err());
    // generic 没有可猜的命令名：留空必须如实报错，而不是探一个碰运气的名字
    let mut cfg = mk_cfg(CLI_FAMILY_GENERIC);
    cfg.executable = "  ".into();
    let err = probe_executable(&cfg).unwrap_err();
    assert!(
        err.contains("完整路径"),
        "generic 留空应提示显式填写：{err}"
    );
}

/// 家族默认候选表（executable 留空时的探测顺序）。只测纯映射——
/// 真实探测结果依赖 PATH 上装没装 CLI，不在单测里断言。
#[test]
fn default_executable_candidates_cover_known_families() {
    assert_eq!(
        default_executable_candidates(CLI_FAMILY_QODER),
        ["qoder", "qoderclicn"]
    );
    assert_eq!(
        default_executable_candidates(CLI_FAMILY_CODEBUDDY),
        ["codebuddy"]
    );
    assert!(default_executable_candidates(CLI_FAMILY_GENERIC).is_empty());
}

#[test]
fn probe_accepts_existing_file() {
    let dir = std::env::temp_dir().join("symbio-stdio-provider-test");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cli-fake.txt");
    std::fs::write(&file, b"").unwrap();
    let mut cfg = mk_cfg(CLI_FAMILY_GENERIC);
    cfg.executable = file.to_str().unwrap().into();
    assert!(probe_executable(&cfg).is_ok());
    std::fs::remove_file(&file).ok();
    std::fs::remove_dir(&dir).ok();
}

#[test]
fn probe_rejects_missing_file() {
    let mut cfg = mk_cfg(CLI_FAMILY_GENERIC);
    cfg.executable = std::env::temp_dir()
        .join("symbio-stdio-provider-missing-xyz.exe")
        .to_str()
        .unwrap()
        .into();
    assert!(probe_executable(&cfg).is_err());
}

#[test]
fn frames_carry_openai_chat_shapes() {
    let payload = |bytes: Vec<u8>| -> Value {
        let text = String::from_utf8(bytes).unwrap();
        let data = text
            .strip_prefix("data: ")
            .expect("frame must carry the sse data prefix");
        serde_json::from_str(data.trim()).expect("frame payload must be json")
    };
    assert_eq!(
        payload(content_frame("hi"))["choices"][0]["delta"]["content"],
        "hi"
    );
    assert_eq!(
        payload(finish_frame("stop"))["choices"][0]["finish_reason"],
        "stop"
    );
    assert_eq!(payload(error_frame("boom"))["error"]["message"], "boom");
    assert_eq!(done_frame(), b"data: [DONE]\n");
}
