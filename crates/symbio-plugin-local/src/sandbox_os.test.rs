//! `sandbox_os.rs` 的 Linux 单元测试：路径守卫生效时写工作区可、写外部拒；
//! 路径守卫关闭（无写入根）时不施加文件系统限制。

use super::linux;
use std::path::{Path, PathBuf};
use std::process::Stdio;

fn workspace() -> tempfile::TempDir {
    tempfile::tempdir().expect("创建临时工作区")
}

/// `/var/tmp` 下的外部目录（不在 Landlock 允许写入的 `/tmp` 内）。
/// 当前用户无权限创建时返回 `None`，测试跳过写入断言。
fn outside_dir(tag: &str) -> Option<PathBuf> {
    let path = PathBuf::from(format!(
        "/var/tmp/symbio-landlock-test-{}-{tag}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).ok()?;
    Some(path)
}

async fn run(command: &mut tokio::process::Command) -> std::process::Output {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("启动测试命令");
    child.wait_with_output().await.expect("等待测试命令")
}

fn shell_in(workspace: &Path, command: &str, roots: Option<&[PathBuf]>) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c").arg(command).current_dir(workspace);
    super::harden(&mut cmd, roots);
    cmd
}

#[tokio::test]
async fn landlock_allows_workspace_write_and_denies_outside_write() {
    if !linux::supported() {
        eprintln!("内核不支持 Landlock，跳过");
        return;
    }
    let ws = workspace();
    let Some(outside) = outside_dir("write") else {
        eprintln!("无法创建 /var/tmp 外部目录，跳过");
        return;
    };
    let outside_bypass = outside.join(format!("blocked-{}.txt", std::process::id()));
    let command = format!(
        "echo ok > inside.txt && echo no > '{}'",
        outside_bypass.display()
    );
    let roots = vec![ws.path().to_path_buf()];
    let mut cmd = shell_in(ws.path(), &command, Some(&roots));
    let output = run(&mut cmd).await;
    assert!(
        ws.path().join("inside.txt").exists(),
        "工作区内写入应成功: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!outside_bypass.exists(), "工作区外写入应被 Landlock 拒绝");
    assert!(!output.status.success(), "外部写入失败应反映在退出码上");

    let _ = std::fs::remove_dir_all(&outside);
}

#[tokio::test]
async fn landlock_blocks_symlink_escape_and_is_inherited_by_children() {
    if !linux::supported() {
        eprintln!("内核不支持 Landlock，跳过");
        return;
    }
    let ws = workspace();
    let Some(outside) = outside_dir("symlink") else {
        eprintln!("无法创建 /var/tmp 外部目录，跳过");
        return;
    };
    let target = outside.join(format!("symlink-escape-{}.txt", std::process::id()));
    let link = ws.path().join("escape-link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).expect("创建符号链接");

    let command = "sh -c 'echo escaped > escape-link/out.txt'";
    let roots = vec![ws.path().to_path_buf()];
    let mut cmd = shell_in(ws.path(), command, Some(&roots));
    let output = run(&mut cmd).await;
    assert!(!output.status.success(), "子进程经符号链接写入应被拒绝");
    assert!(!target.exists(), "符号链接目标不应被创建");

    let _ = std::fs::remove_dir_all(&outside);
}

#[tokio::test]
async fn landlock_keeps_system_paths_readable() {
    if !linux::supported() {
        eprintln!("内核不支持 Landlock，跳过");
        return;
    }
    let ws = workspace();
    let roots = vec![ws.path().to_path_buf()];
    let mut cmd = shell_in(
        ws.path(),
        "cat /etc/hostname >/dev/null && echo done",
        Some(&roots),
    );
    let output = run(&mut cmd).await;
    assert!(
        output.status.success(),
        "系统路径应保持只读可用: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn landlock_allows_configured_allowed_root_writes() {
    if !linux::supported() {
        eprintln!("内核不支持 Landlock，跳过");
        return;
    }
    let ws = workspace();
    let Some(extra) = outside_dir("allowed") else {
        eprintln!("无法创建 /var/tmp 外部目录，跳过");
        return;
    };
    let target = extra.join(format!("allowed-{}.txt", std::process::id()));
    let command = format!("echo ok > '{}'", target.display());
    let roots = vec![ws.path().to_path_buf(), extra.clone()];
    let mut cmd = shell_in(ws.path(), &command, Some(&roots));
    let output = run(&mut cmd).await;
    assert!(
        target.exists(),
        "allowed_roots 内的写入应放行: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::remove_dir_all(&extra);
}

#[tokio::test]
async fn no_writable_root_keeps_filesystem_unrestricted() {
    let ws = workspace();
    let Some(outside) = outside_dir("free") else {
        eprintln!("无法创建 /var/tmp 外部目录，跳过");
        return;
    };
    let target = outside.join(format!("free-{}.txt", std::process::id()));
    let command = format!("echo ok > '{}'", target.display());
    let mut cmd = shell_in(ws.path(), &command, None);
    let output = run(&mut cmd).await;
    assert!(
        output.status.success() && target.exists(),
        "路径守卫关闭时不应施加文件系统限制: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::remove_dir_all(&outside);
}
