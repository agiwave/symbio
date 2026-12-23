//! 本地命令执行的操作系统级加固。
//!
//! 策略与审批仍归 `sandbox` 插件与本地策略所有；本模块只在真正 spawn 时补上一层
//! **由系统强制、且被所有子进程继承**的约束，不依赖 shell 文本解析：
//!
//! - 所有 Unix：关闭核心转储（`RLIMIT_CORE=0`），避免崩溃把敏感环境与工件落盘。
//! - Linux：内核支持 Landlock 时，只允许写工作区与系统临时目录，其余路径只读/执行。
//!   符号链接按真实路径判定，子进程与孙进程自动继承同一限制。
//! - macOS：用系统 Seatbelt（`sandbox_init`）施加默认拒绝配置，只放开进程派生、
//!   文件读取与工作区/临时目录写入，网络默认禁止。
//! - Windows：不提供内核级文件系统限制；环境变量清理与 Job Object 进程树回收由
//!   `shell` 与 `process_tree` 承担。
//!
//! 能力不足时回退到策略与审批（例如内核不支持 Landlock 的旧系统）：这与
//! `sandbox/README` 的边界一致，不声称容器级隔离。

use std::path::PathBuf;

/// 在命令上安装 OS 级约束。
///
/// `writable_roots` 为空表示路径守卫未启用（显式关闭 `workspace_only`）：
/// 只做进程层清理，不施加文件系统限制，保证“不超限就尽量不受限制”。
/// 有写入根时，Linux 支持 Landlock 则只允许写这些根与系统临时目录；
/// macOS 用 Seatbelt 放开这些根；其余平台只保留进程层清理。
pub(crate) fn harden(command: &mut tokio::process::Command, writable_roots: Option<&[PathBuf]>) {
    let roots = writable_roots.unwrap_or(&[]);
    #[cfg(target_os = "linux")]
    linux::harden(command, roots);
    #[cfg(target_os = "macos")]
    macos::harden(command, roots);
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    {
        let _ = roots;
        use std::os::unix::process::CommandExt;
        // SAFETY: 闭包只在子进程 exec 前运行，只调用 async-signal-safe 的 setrlimit。
        unsafe {
            command.as_std_mut().pre_exec(|| {
                disable_core_dumps();
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (command, roots);
    }
}

/// 关闭当前进程（含其子进程继承的）核心转储。只降不升，失败不阻止执行。
#[cfg(unix)]
fn disable_core_dumps() {
    let limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: setrlimit 只读指针指向的 rlimit 结构；仅降低当前进程限额。
    unsafe {
        let _ = libc::setrlimit(libc::RLIMIT_CORE, &limit);
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::CString;
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};

    /// 查询 Landlock ABI 版本：`landlock_create_ruleset(NULL, 0, VERSION)`。
    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
    const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;

    const ACCESS_FS_EXECUTE: u64 = 1 << 0;
    const ACCESS_FS_WRITE_FILE: u64 = 1 << 1;
    const ACCESS_FS_READ_FILE: u64 = 1 << 2;
    const ACCESS_FS_READ_DIR: u64 = 1 << 3;
    const ACCESS_FS_REMOVE_DIR: u64 = 1 << 4;
    const ACCESS_FS_REMOVE_FILE: u64 = 1 << 5;
    const ACCESS_FS_MAKE_CHAR: u64 = 1 << 6;
    const ACCESS_FS_MAKE_DIR: u64 = 1 << 7;
    const ACCESS_FS_MAKE_REG: u64 = 1 << 8;
    const ACCESS_FS_MAKE_SOCK: u64 = 1 << 9;
    const ACCESS_FS_MAKE_FIFO: u64 = 1 << 10;
    const ACCESS_FS_MAKE_BLOCK: u64 = 1 << 11;
    const ACCESS_FS_MAKE_SYM: u64 = 1 << 12;
    const ACCESS_FS_REFER: u64 = 1 << 13;
    const ACCESS_FS_TRUNCATE: u64 = 1 << 14;

    /// 只读 + 执行：系统路径可以查找和运行程序，但不能改写。
    const READ_ONLY: u64 = ACCESS_FS_EXECUTE | ACCESS_FS_READ_FILE | ACCESS_FS_READ_DIR;

    /// Landlock ABI v1 支持的全部文件系统访问位。
    const FS_V1_ALL: u64 = READ_ONLY
        | ACCESS_FS_WRITE_FILE
        | ACCESS_FS_REMOVE_DIR
        | ACCESS_FS_REMOVE_FILE
        | ACCESS_FS_MAKE_CHAR
        | ACCESS_FS_MAKE_DIR
        | ACCESS_FS_MAKE_REG
        | ACCESS_FS_MAKE_SOCK
        | ACCESS_FS_MAKE_FIFO
        | ACCESS_FS_MAKE_BLOCK
        | ACCESS_FS_MAKE_SYM;

    // SAFETY 约定：两个结构体布局与内核 UAPI 一致（`path_beneath` 为 packed，12 字节）。
    #[repr(C, packed)]
    struct RulesetAttr {
        handled_access_fs: u64,
    }

    #[repr(C, packed)]
    struct PathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    struct Rule {
        path: CString,
        access: u64,
    }

    fn abi_version() -> Option<i32> {
        // SAFETY: 空指针 + size 0 的 VERSION 查询是只读系统调用，不触碰用户内存。
        let version = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<libc::c_void>(),
                0usize,
                LANDLOCK_CREATE_RULESET_VERSION,
            )
        };
        (version >= 1).then_some(version as i32)
    }

    fn cpath(path: &Path) -> Option<CString> {
        CString::new(path.as_os_str().as_bytes()).ok()
    }

    pub(super) fn harden(command: &mut tokio::process::Command, roots: &[PathBuf]) {
        if roots.is_empty() {
            // SAFETY: 闭包只在子进程 exec 前运行，只调用 async-signal-safe 的 setrlimit。
            unsafe {
                command.as_std_mut().pre_exec(|| {
                    super::disable_core_dumps();
                    Ok(())
                });
            }
            return;
        }
        let Some(abi) = abi_version() else {
            // 内核不支持 Landlock：只做 rlimit，保持策略与审批的语义。
            // SAFETY: 闭包只在子进程 exec 前运行，只调用 async-signal-safe 的 setrlimit。
            unsafe {
                command.as_std_mut().pre_exec(|| {
                    super::disable_core_dumps();
                    Ok(())
                });
            }
            return;
        };
        let mut handled = FS_V1_ALL;
        if abi >= 2 {
            handled |= ACCESS_FS_REFER;
        }
        if abi >= 3 {
            handled |= ACCESS_FS_TRUNCATE;
        }
        let mut rules = Vec::new();
        let Some(root) = cpath(Path::new("/")) else {
            return;
        };
        rules.push(Rule {
            path: root,
            access: READ_ONLY,
        });
        // `/dev` 与系统临时目录可写：常见命令要写 `/dev/null`、`/dev/tty` 与临时文件。
        for writable in [Path::new("/dev"), Path::new("/tmp")] {
            if let Some(path) = cpath(writable) {
                if writable.exists() {
                    rules.push(Rule {
                        path,
                        access: handled,
                    });
                }
            }
        }
        for root in roots {
            let Some(path) = cpath(root) else {
                return;
            };
            rules.push(Rule {
                path,
                access: handled,
            });
        }

        // SAFETY: pre_exec 闭包只在子进程 exec 前运行，只调用 async-signal-safe 系统调用，
        // 不分配内存；规则路径在父进程已构造成 CString。
        // SAFETY: 闭包见上方注释；只调用 async-signal-safe 系统调用，不分配内存。
        unsafe {
            command.as_std_mut().pre_exec(move || {
                super::disable_core_dumps();
                apply_landlock(handled, &rules)
            });
        }
    }

    fn apply_landlock(handled: u64, rules: &[Rule]) -> io::Result<()> {
        let attr = RulesetAttr {
            handled_access_fs: handled,
        };
        // SAFETY: attr 布局与内核 UAPI 一致，指针在调用期间有效。
        let ruleset_fd = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                &attr as *const RulesetAttr as *const libc::c_void,
                std::mem::size_of::<RulesetAttr>(),
                0u32,
            )
        };
        if ruleset_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let ruleset_fd = ruleset_fd as i32;
        for rule in rules {
            // SAFETY: O_PATH|O_CLOEXEC 只取得目录句柄，不读写文件内容。
            let dir_fd = unsafe { libc::open(rule.path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
            if dir_fd < 0 {
                let error = io::Error::last_os_error();
                // SAFETY: ruleset_fd 由本函数创建且唯一持有。
                unsafe { libc::close(ruleset_fd) };
                return Err(error);
            }
            let path_attr = PathBeneathAttr {
                allowed_access: rule.access,
                parent_fd: dir_fd,
            };
            // SAFETY: path_attr 为 packed UAPI 布局，大小 12 字节。
            let added = unsafe {
                libc::syscall(
                    libc::SYS_landlock_add_rule,
                    ruleset_fd,
                    LANDLOCK_RULE_PATH_BENEATH,
                    &path_attr as *const PathBeneathAttr as *const libc::c_void,
                    0u32,
                )
            };
            let error = (added < 0).then(io::Error::last_os_error);
            // SAFETY: dir_fd 由本函数打开且不再使用。
            unsafe { libc::close(dir_fd) };
            if let Some(error) = error {
                // SAFETY: ruleset_fd 由本函数创建且唯一持有。
                unsafe { libc::close(ruleset_fd) };
                return Err(error);
            }
        }
        // SAFETY: PR_SET_NO_NEW_PRIVS 是进程级布尔开关，使非特权进程也能自我限制。
        let no_new_privs = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
        if no_new_privs < 0 {
            let error = io::Error::last_os_error();
            // SAFETY: ruleset_fd 由本函数创建且唯一持有。
            unsafe { libc::close(ruleset_fd) };
            return Err(error);
        }
        // SAFETY: ruleset_fd 是已填充规则的有效句柄；限制不可撤销。
        let restricted =
            unsafe { libc::syscall(libc::SYS_landlock_restrict_self, ruleset_fd, 0u32) };
        let error = (restricted < 0).then(io::Error::last_os_error);
        // SAFETY: ruleset_fd 由本函数创建且不再使用。
        unsafe { libc::close(ruleset_fd) };
        match error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// 测试与文档共用：当前内核是否支持 Landlock。
    #[cfg(test)]
    pub(super) fn supported() -> bool {
        abi_version().is_some()
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int};
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;

    extern "C" {
        /// 系统 Seatbelt 入口（libSystem 导出）；成功返回 0，失败返回 -1。
        fn sandbox_init(profile: *const c_char, flags: u64, errorbuf: *mut *mut c_char) -> c_int;
    }

    fn escape_sbpl(path: &str) -> String {
        path.replace('\\', "\\\\").replace('"', "\\\"")
    }

    fn profile_for(roots: &[PathBuf]) -> String {
        let mut writes = String::new();
        for root in roots {
            writes.push_str(&format!(
                " (subpath \"{}\")",
                escape_sbpl(&root.to_string_lossy())
            ));
        }
        writes.push_str(" (subpath \"/private/tmp\") (subpath \"/tmp\") (subpath \"/dev\")");
        format!(
            "(version 1)\n\
             (deny default)\n\
             (allow process*)\n\
             (allow sysctl*)\n\
             (allow mach-lookup)\n\
             (allow file-read*)\n\
             (allow file-write*{writes})\n"
        )
    }

    pub(super) fn harden(command: &mut tokio::process::Command, roots: &[PathBuf]) {
        if roots.is_empty() {
            // SAFETY: 闭包只在子进程 exec 前运行，只调用 async-signal-safe 的 setrlimit。
            unsafe {
                command.as_std_mut().pre_exec(|| {
                    super::disable_core_dumps();
                    Ok(())
                });
            }
            return;
        }
        let Ok(profile) = CString::new(profile_for(roots)) else {
            return;
        };
        // SAFETY: pre_exec 闭包只在子进程 exec 前运行；sandbox_init 只读取常量字符串。
        // SAFETY: 闭包见上方注释；sandbox_init 只读取常量字符串，不分配内存。
        unsafe {
            command.as_std_mut().pre_exec(move || {
                super::disable_core_dumps();
                // SAFETY: profile 以 NUL 结尾且在闭包生命周期内有效；errorbuf 传空指针。
                let rc = unsafe { sandbox_init(profile.as_ptr(), 0, std::ptr::null_mut()) };
                if rc != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "sandbox_os.test.rs"]
mod tests;
