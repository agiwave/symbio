//! `apps/desktop/src/main.rs` 的单元测试。
//!
//! 环境变量是进程全局状态，并行测试会互相踩踏，故凡是读写 env 的用例都在同一个
//! `#[test]` 里串行完成。

use super::*;

#[test]
fn tauri_csp_keeps_scripts_strict_in_dev_and_release() {
    let config: serde_json::Value =
        serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri config");
    let csp = config["app"]["security"]["csp"]
        .as_str()
        .expect("desktop CSP must be configured");
    assert!(csp.contains("default-src 'self'"));
    assert!(csp.contains("script-src 'self'"));
    assert!(csp.contains("style-src 'self'"));
    assert!(csp.contains("connect-src 'self' http: https: ws: wss:"));
    assert!(csp.contains("img-src 'self' data: blob: http: https:"));
    assert!(csp.contains("object-src 'none'"));
    assert!(csp.contains("frame-src 'none'"));
    assert!(csp.contains("worker-src 'none'"));
    assert!(!csp.contains("unsafe-inline"));
    assert!(!csp.contains("unsafe-eval"));

    let dev_csp = config["app"]["security"]["devCsp"]
        .as_str()
        .expect("desktop dev CSP must be configured");
    assert!(dev_csp.contains("script-src 'self'"));
    assert!(dev_csp.contains("style-src 'self' 'unsafe-inline'"));
    assert!(!dev_csp.contains("unsafe-eval"));
    assert!(!dev_csp
        .replace("style-src 'self' 'unsafe-inline'", "")
        .contains("unsafe-inline"));
}

#[test]
fn cli_exe_name_matches_platform() {
    let expected = if cfg!(windows) {
        "symbio-cli.exe"
    } else {
        "symbio-cli"
    };
    assert_eq!(cli_exe_name(), expected);
}

#[test]
fn homedir_env_override_and_platform_default() {
    // 显式声明优先。
    std::env::set_var("SYMBIO_HOMEDIR", "test-desktop-homedir");
    assert_eq!(
        resolve_homedir().unwrap(),
        PathBuf::from("test-desktop-homedir")
    );

    // 空值视作未设置，回落到平台配置根。
    std::env::set_var("SYMBIO_HOMEDIR", "");
    let got = resolve_homedir().unwrap();
    std::env::remove_var("SYMBIO_HOMEDIR");
    assert!(
        got.ends_with("symbio"),
        "homedir 应落在用户配置目录下的 symbio: {}",
        got.display()
    );
}

#[test]
fn cli_binary_env_override_and_missing_path() {
    let dir = std::env::temp_dir();
    let fake = dir.join("symbio-cli-test");
    std::fs::write(&fake, b"fake").unwrap();

    std::env::set_var("SYMBIO_CLI", &fake);
    assert_eq!(resolve_cli_binary().unwrap(), fake);

    std::env::set_var("SYMBIO_CLI", "definitely-not-a-real-symbio-cli-binary");
    assert!(
        resolve_cli_binary().is_err(),
        "显式声明的 CLI 路径不存在时应报错，而不是静默回落到 PATH"
    );

    std::env::remove_var("SYMBIO_CLI");
    std::fs::remove_file(&fake).unwrap();
}
