//! `config.rs` 单元测试。

use super::*;

#[test]
fn llama_cpp_launch_args_include_model_and_listener() {
    let cfg = EngineConfig {
        kind: KIND_LLAMA_CPP.into(),
        host: "127.0.0.1".into(),
        port: 8099,
        extra_args: "-c 8192  -ngl 99".into(),
        ..Default::default()
    };
    assert_eq!(
        cfg.launch_args(" C:/models/qwen.gguf "),
        vec![
            "-m",
            "C:/models/qwen.gguf",
            "--host",
            "127.0.0.1",
            "--port",
            "8099",
            "-c",
            "8192",
            "-ngl",
            "99"
        ]
    );
    assert_eq!(cfg.endpoint(), "http://127.0.0.1:8099/v1");
}

#[test]
fn custom_kind_does_not_invent_listener_args() {
    let cfg = EngineConfig {
        kind: KIND_CUSTOM.into(),
        extra_args: "serve --port 9000".into(),
        ..Default::default()
    };
    assert_eq!(
        cfg.launch_args("ignored.gguf"),
        vec!["serve", "--port", "9000"]
    );
}

#[test]
fn llama_cpp_requires_model_path_before_start() {
    let cfg = EngineConfig {
        executable: "llama-server".into(),
        ..Default::default()
    };
    assert!(cfg.validate_for_start("").is_err());
    assert!(cfg.validate_for_start("m.gguf").is_ok());
}

#[test]
fn normalize_fills_id_and_name_and_rejects_zero_port() {
    let v = normalize(
        EngineConfig {
            port: 8091,
            ..Default::default()
        },
        "e1",
    )
    .expect("合法配置");
    assert_eq!(v.get("id").and_then(|x| x.as_str()), Some("e1"));
    assert_eq!(v.get("name").and_then(|x| x.as_str()), Some("e1"));

    assert!(normalize(
        EngineConfig {
            port: 0,
            ..Default::default()
        },
        "e1"
    )
    .is_err());
}

#[test]
fn config_of_reads_existing_file_and_falls_back_title() {
    let cfg = config_of("local-1", r#"{"kind":"llama_cpp","port":1234}"#).expect("可解析");
    assert_eq!(cfg.name, "local-1");
    assert_eq!(cfg.port, 1234);
    assert!(config_of("x", "{not json").is_none());
}
