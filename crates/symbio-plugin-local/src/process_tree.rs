#[cfg(windows)]
mod windows {
    use std::io;
    use std::ptr;
    use std::time::Duration;

    use tokio::process::{Child, Command};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        OpenThread, ResumeThread, CREATE_SUSPENDED, THREAD_SUSPEND_RESUME,
    };

    struct HandleGuard(HANDLE);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            // SAFETY: 句柄由本模块的原生 API 打开，且只在此守卫中关闭一次。
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    fn last_error(context: &str) -> io::Error {
        let error = io::Error::last_os_error();
        io::Error::new(error.kind(), format!("{context}: {error}"))
    }

    pub struct ProcessJob(HANDLE);

    // SAFETY: Job Object 句柄可跨线程传递，生命周期由同一实例独占并在 Drop 时关闭。
    unsafe impl Send for ProcessJob {}
    unsafe impl Sync for ProcessJob {}

    impl Drop for ProcessJob {
        fn drop(&mut self) {
            // SAFETY: 句柄由 CreateJobObjectW 创建，且只在此守卫中关闭一次。
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    impl ProcessJob {
        fn create() -> io::Result<Self> {
            // SAFETY: 空安全描述符和空名称创建匿名 Job Object。
            let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if handle.is_null() {
                return Err(last_error("创建 Windows Job Object 失败"));
            }
            Ok(Self(handle))
        }

        fn assign(&self, child: &Child) -> io::Result<()> {
            let handle = child
                .raw_handle()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "子进程缺少原生句柄"))?;
            // SAFETY: child 的活动进程句柄由 Tokio 持有，Job 句柄由本结构持有。
            let assigned = unsafe { AssignProcessToJobObject(self.0, handle as HANDLE) };
            if assigned == 0 {
                return Err(last_error("把子进程加入 Windows Job Object 失败"));
            }
            Ok(())
        }

        fn resume_main_thread(&self, process_id: u32) -> io::Result<()> {
            // SAFETY: 快照与条目缓冲区按 Toolhelp API 契约构造，条目 dwSize 已初始化。
            let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
            if snapshot == INVALID_HANDLE_VALUE {
                return Err(last_error("枚举挂起进程线程失败"));
            }
            let snapshot = HandleGuard(snapshot);
            let mut entry = THREADENTRY32 {
                dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            // SAFETY: snapshot 在作用域内保持活动，entry 的大小与布局由 API 类型保证。
            let mut present = unsafe { Thread32First(snapshot.0, &mut entry) };
            while present != 0 {
                if entry.th32OwnerProcessID == process_id {
                    // SAFETY: 只请求恢复挂起线程所需的权限，句柄随后由守卫关闭。
                    let thread =
                        unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                    if thread.is_null() {
                        return Err(last_error("打开挂起进程线程失败"));
                    }
                    let thread = HandleGuard(thread);
                    // SAFETY: thread 是刚打开的有效线程句柄。
                    let previous = unsafe { ResumeThread(thread.0) };
                    if previous == u32::MAX {
                        return Err(last_error("恢复挂起进程线程失败"));
                    }
                    return Ok(());
                }
                // SAFETY: 同一有效快照与已初始化条目继续枚举下一线程。
                present = unsafe { Thread32Next(snapshot.0, &mut entry) };
            }
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "挂起进程没有可恢复的主线程",
            ))
        }

        pub fn stop(&self, child: &mut Child) {
            // SAFETY: Job 句柄由本结构持有；终止失败仍由直接子进程 kill 兜底。
            let terminated = unsafe { TerminateJobObject(self.0, 1) };
            if terminated == 0 {
                let error = last_error("终止 Windows Job Object 失败");
                symbio_plugin_api::plugin_warn!("local", "shell 进程树终止失败：{error}");
            }
            let _ = child.start_kill();
        }
    }

    pub async fn spawn(mut command: Command) -> io::Result<(Child, ProcessJob)> {
        let job = ProcessJob::create()?;
        command.creation_flags(CREATE_SUSPENDED);
        let mut child = command.spawn()?;
        let initialized = child
            .id()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "子进程缺少 PID"))
            .and_then(|process_id| {
                job.assign(&child)
                    .and_then(|_| job.resume_main_thread(process_id))
            });
        if let Err(error) = initialized {
            job.stop(&mut child);
            match tokio::time::timeout(Duration::from_secs(5), child.wait()).await {
                Ok(Ok(_)) => {}
                Ok(Err(wait_error)) => {
                    symbio_plugin_api::plugin_warn!("local", "shell 子进程回收失败：{wait_error}");
                }
                Err(_) => {
                    symbio_plugin_api::plugin_warn!("local", "shell 子进程回收超时");
                }
            }
            return Err(error);
        }
        Ok((child, job))
    }
}

#[cfg(not(windows))]
mod unix {
    use std::io;

    use tokio::process::{Child, Command};

    /// Unix 子进程以独立进程组启动：超时或取消时整组回收，孙进程不会残留。
    pub struct ProcessTree {
        #[cfg(unix)]
        pgid: i32,
    }

    impl ProcessTree {
        pub fn stop(&self, child: &mut Child) {
            // SAFETY: 只向自己刚创建的进程组发送信号；负 pid 表示整组。
            #[cfg(unix)]
            if self.pgid > 0 {
                unsafe {
                    libc::kill(-self.pgid, libc::SIGKILL);
                }
            }
            let _ = child.start_kill();
        }
    }

    pub async fn spawn(mut command: Command) -> io::Result<(Child, ProcessTree)> {
        // 0 = 子进程成为新进程组的组长（pgid = 子进程 pid）。
        #[cfg(unix)]
        command.process_group(0);
        let child = command.spawn()?;
        #[cfg(unix)]
        let pgid = child.id().map(|pid| pid as i32).unwrap_or(0);
        Ok((
            child,
            ProcessTree {
                #[cfg(unix)]
                pgid,
            },
        ))
    }
}

#[cfg(not(windows))]
pub use unix::spawn;
#[cfg(not(windows))]
pub use unix::ProcessTree;
#[cfg(windows)]
pub use windows::spawn;
#[cfg(windows)]
pub use windows::ProcessJob as ProcessTree;
