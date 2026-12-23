use std::path::{Path, PathBuf};
use symbio_plugin_api::{ExecAbortSignal, PluginError, SandboxFact};

mod policy_tracker;
mod policy_types;

pub use policy_tracker::ActionTracker;
pub use policy_types::AutonomyLevel;
// CapabilityRiskLevel 来自 core capability 域（统一风险定义，避免跨插件硬编码）
pub use symbio_plugin_api::CapabilityRiskLevel;

/// 规范化路径用于比较
pub fn normalize_path_for_comparison(path: &Path) -> PathBuf {
    let path_str = path.to_string_lossy();
    if let Some(stripped) = path_str.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

/// 检查路径是否以另一个路径为前缀
fn path_starts_with_normalized(base: &Path, prefix: &Path) -> bool {
    let normalized_base = normalize_path_for_comparison(base);
    let normalized_prefix = normalize_path_for_comparison(prefix);
    normalized_base.starts_with(&normalized_prefix)
}

/// 把路径解析成真实路径：存在部分用 `canonicalize`，不存在部分逐段拼回。
/// 末段是悬空符号链接时读取链接目标继续解析，防止写穿到外部目标。
/// 解析过深或无法解析返回 `None`（调用方按失败关闭处理）。
fn resolve_with_symlinks(path: &Path, depth: u8) -> Option<PathBuf> {
    if depth > 32 {
        return None;
    }
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return Some(canonical);
    }
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            let target = std::fs::read_link(path).ok()?;
            let joined = if target.is_absolute() {
                target
            } else {
                path.parent()?.join(target)
            };
            return resolve_with_symlinks(&joined, depth + 1);
        }
    }
    let name = path.file_name()?.to_os_string();
    let resolved_parent = resolve_with_symlinks(path.parent()?, depth + 1)?;
    Some(resolved_parent.join(name))
}

/// 检查路径是否是安全的（不含 `..` 段——**两种分隔符都算**）
///
/// 规则本体在 [`symbio_platform::kernel::vdfs::vdfs_has_parent_segment`]：shell 工具的
/// 路径守卫与 VDFS 物理层守卫必须是**同一条**规则，否则修了一处漏另一处。
/// 这里保留函数名（本模块的公开 API），实现转发过去。
pub fn is_safe_relative_path(path: &str) -> bool {
    !symbio_plugin_api::vdfs_has_parent_segment(path)
}

/// 策略规则（可运行期热更的部分；动作计数独立在 `tracker`）。
///
/// 字段与 local 插件的配置文档（`LocalConfig`）一一对应——配置文档是人类入口，
/// 这里是运行期真源。默认值为监督姿态：工作区内执行，中风险需审批，高风险保留
/// 一次性审批机会；显式 `full` 才关闭本地监督审批。
#[derive(Debug, Clone)]
pub struct PolicyRules {
    pub autonomy: AutonomyLevel,
    pub workspace_only: bool,
    /// 命令白名单；**空 = 不限制**（沿用 telegram `allowed_users`「空 = 不限制」
    /// 惯例）。结构性拒绝（命令替换 / 引号未闭合）不受此影响——那些在
    /// [`split_subcommands`] 里，与白名单无关。
    pub allowed_commands: Vec<String>,
    pub forbidden_paths: Vec<String>,
    pub allowed_roots: Vec<PathBuf>,
    /// 每小时动作上限；**0 = 不限流**。
    pub max_actions_per_hour: u32,
    pub require_approval_for_medium_risk: bool,
    pub block_high_risk_commands: bool,
}

impl Default for PolicyRules {
    fn default() -> Self {
        Self {
            autonomy: AutonomyLevel::Supervised,
            workspace_only: true,
            allowed_commands: Vec::new(),
            forbidden_paths: Vec::new(),
            allowed_roots: Vec::new(),
            max_actions_per_hour: 0,
            require_approval_for_medium_risk: true,
            block_high_risk_commands: false,
        }
    }
}

/// 工具执行安全策略
#[derive(Debug)]
pub struct SecurityPolicy {
    /// 规则本体（内部 `RwLock` 持有：配置文档写入即热更，无需重启）
    rules: std::sync::RwLock<PolicyRules>,
    pub tracker: ActionTracker,
}

impl Clone for SecurityPolicy {
    fn clone(&self) -> Self {
        Self {
            rules: std::sync::RwLock::new(self.rules().clone()),
            tracker: self.tracker.clone(),
        }
    }
}

impl Default for SecurityPolicy {
    fn default() -> Self {
        Self::new(PolicyRules::default())
    }
}

impl SecurityPolicy {
    pub fn new(rules: PolicyRules) -> Self {
        Self {
            rules: std::sync::RwLock::new(rules),
            tracker: ActionTracker::new(),
        }
    }

    /// 短临界区读取；锁中毒视为可恢复（持锁方只在赋值瞬间持写锁）
    fn rules(&self) -> std::sync::RwLockReadGuard<'_, PolicyRules> {
        self.rules.read().unwrap_or_else(|p| p.into_inner())
    }

    /// 运行期热更规则（配置文档写入后调用；无需重启）
    pub fn update_rules(&self, rules: PolicyRules) {
        *self.rules.write().unwrap_or_else(|p| p.into_inner()) = rules;
    }
}

/// 归一化命令首词：去掉路径前缀（`C:\tools\npm.cmd` → `npm.cmd`）
/// 与 Windows 可执行扩展名（`npm.cmd` / `python.exe` / `run.bat` → `npm` / `python` / `run`）。
///
/// 模型在 Windows 上常写出带扩展名或路径前缀的命令，若不归一化会导致
/// 白名单匹配失败（"命令不在允许列表中"）与风险等级误判（`rm.exe` 被当成 Low 风险）。
fn normalize_base_command(base_cmd: &str) -> &str {
    let name = base_cmd.rsplit(['/', '\\']).next().unwrap_or(base_cmd);
    match name.rsplit_once('.') {
        Some((stem, "exe" | "cmd" | "bat")) => stem,
        _ => name,
    }
}

/// 代码执行器：真实命令藏在**参数里的脚本 / 表达式**中，白名单看不见内层。
///
/// 它们**保留在白名单**（Windows 下模型确实要靠它跑命令，砍掉能力是过度反应），
/// 但风险固定为 [`CapabilityRiskLevel::High`]——默认 Medium 阈值下必须用户审批，
/// 用户显式开到 High 阈值即代表自担风险。
///
/// 列表按**能力**而非「名字眼熟」收录：凡是能执行任意代码的解释器、shell、
/// 批量执行器都算。只收 `cmd` / `powershell` 会漏掉 `sh -c`、`node -e`、
/// `python -c`、`xargs` 等同样能跑任意命令的入口。
const CODE_RUNNERS: &[&str] = &[
    // shell / 包装器
    "powershell",
    "pwsh",
    "cmd",
    "sh",
    "bash",
    "zsh",
    "dash",
    "fish",
    "ksh",
    "csh",
    "tcsh",
    "wsl",
    "runas",
    "start",
    "env",
    "nohup",
    "xargs",
    "eval",
    "source",
    // 语言解释器
    "node",
    "nodejs",
    "deno",
    "bun",
    "python",
    "python3",
    "py",
    "perl",
    "ruby",
    "php",
    "lua",
    "rscript",
    "julia",
    "java",
    "javaw",
    "awk",
    "gawk",
    "mawk",
];

/// 只读命令：不写文件、不改系统状态、不执行任意代码。
///
/// **这是唯一能判 `Low` 的集合**。不在集合里的命令一律按 [`CapabilityRiskLevel::High`]
/// 处理（见 `segment_risk_level` 的 fail-closed 注释）——「没见过 = 安全」正是
/// 审批闸门被绕过的原因：`del` / `rd` / `taskkill` 在 Windows 上都是系统自带命令，
/// 却因为不在旧的 Unix 风险表里被判成 `Low`，于是自动模式直接执行。
const READ_ONLY_COMMANDS: &[&str] = &[
    "ls",
    "dir",
    "pwd",
    "cd",
    "echo",
    "cat",
    "type",
    "more",
    "less",
    "head",
    "tail",
    "wc",
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "ag",
    "fd",
    "find",
    "where",
    "which",
    "whoami",
    "hostname",
    "date",
    "printenv",
    "set",
    "ver",
    "uname",
    "systeminfo",
    "tree",
    "stat",
    "file",
    "du",
    "df",
    "ps",
    "tasklist",
    "netstat",
    "ipconfig",
    "ifconfig",
    "ping",
    "nslookup",
    "dig",
    "tracert",
    "traceroute",
    "diff",
    "cmp",
    "sort",
    "uniq",
    "cut",
    "tr",
    "nl",
    "basename",
    "dirname",
    "realpath",
    "readlink",
    "md5sum",
    "sha1sum",
    "sha256sum",
    "true",
    "false",
    "test",
];

/// 系统性破坏 / 不可逆命令（内建命令与系统管理入口）。
///
/// 与 `CODE_RUNNERS` 分开：这些命令的**首个词本身就是动作**，不需要靠参数里的脚本
/// 才能造成后果。跨平台收录——风险表按命令名而不是按 host OS 分支，Windows 命令在
/// Unix 上不存在时多判一档无害，漏判则是一条真实的绕过路径。
const DESTRUCTIVE_COMMANDS: &[&str] = &[
    // 删除 / 覆盖
    "rm",
    "rmdir",
    "rd",
    "del",
    "erase",
    "deltree",
    "unlink",
    "shred",
    "truncate",
    "wipe",
    "dd",
    // 权限 / 属主
    "chmod",
    "chown",
    "chgrp",
    "setfacl",
    "icacls",
    "takeown",
    "cacls",
    // 磁盘 / 分区 / 文件系统
    "mkfs",
    "mke2fs",
    "fdisk",
    "parted",
    "diskpart",
    "format",
    "mount",
    "umount",
    "cipher",
    "vssadmin",
    "bcdedit",
    // 进程 / 电源
    "shutdown",
    "reboot",
    "halt",
    "poweroff",
    "logoff",
    "kill",
    "killall",
    "pkill",
    "taskkill",
    "tskill",
    "systemctl",
    "service",
    "launchctl",
    // 账户 / 注册表 / 计划任务 / 网络配置
    "reg",
    "regedit",
    "regedt32",
    "sc",
    "net",
    "netsh",
    "schtasks",
    "at",
    "wmic",
    "runas",
    "sudo",
    "su",
    "doas",
    // 外发 / 远程执行（数据外带与远程通道）
    "curl",
    "wget",
    "ftp",
    "scp",
    "ssh",
    "nc",
    "ncat",
    "socat",
    "docker",
    "podman",
    "kubectl",
    "helm",
    // PowerShell 动词（包装器之外的直达形态）
    "remove-item",
    "ri",
    "clear-content",
    "clc",
    "set-executionpolicy",
    "invoke-expression",
    "iex",
    "start-process",
    "stop-process",
    "stop-computer",
    "restart-computer",
    "format-volume",
    "clear-disk",
    "remove-partition",
];

/// 有副作用但可回滚的命令：写入 / 移动 / 建立链接。
const WRITE_COMMANDS: &[&str] = &[
    "touch", "mkdir", "md", "mv", "move", "cp", "copy", "xcopy", "robocopy", "ren", "rename", "ln",
    "link", "mklink", "tee", "sed", "rsync", "install",
];

/// 把命令行按**引号外的**命令分隔符切成子命令；遇不可枚举的构造则报错。
///
/// ## 为什么必须逐段检查
///
/// 白名单若只比整条命令的首词，`git status; rm -rf D:\` 的首词是 `git`
/// （在白名单、判 Low 风险），**第二个命令完全不可见**——而危害最大的恰恰
/// 是这种「尾随命令」。切成子命令后每一段都要过白名单、都要算风险。
///
/// ## 分隔符与引号
///
/// - 分隔符：`;` `&` `|` 与换行（`&&` / `||` 会被折叠成一次切分）
/// - 引号内的一切按字面量处理：`grep 'a|b'` 里的 `|` **不是**管道，
///   不切分才不会把命令切碎导致误伤合法命令
///
/// ## 被拒绝的构造
///
/// 命令替换 `` ` `` / `$(` 会执行**任意**子命令，其内容无法用白名单枚举，
/// 因此直接拒绝（双引号内同样生效——`sh` 在双引号里照样执行替换）。
/// 变量展开（`$VAR` / `%VAR%`）只替换文本、不执行命令，故不在此列。
fn split_subcommands(command: &str) -> Result<Vec<String>, String> {
    #[cfg(windows)]
    if command.contains('^') {
        return Err("Windows cmd 的插入符转义无法安全枚举，请改写命令".to_string());
    }
    let mut segments: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut chars = command.chars().peekable();

    while let Some(c) = chars.next() {
        if escaped {
            current.push(c);
            escaped = false;
            continue;
        }
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                }
                current.push(c);
            }
            Some('"') => match c {
                '"' => {
                    quote = None;
                    current.push(c);
                }
                '\\' => {
                    current.push(c);
                    escaped = true;
                }
                '`' => return Err(format!("不允许命令替换：{command}")),
                '$' if chars.peek() == Some(&'(') => {
                    return Err(format!("不允许命令替换：{command}"))
                }
                _ => current.push(c),
            },
            Some(_) => current.push(c),
            None => match c {
                '\\' => {
                    current.push(c);
                    escaped = true;
                }
                '\'' | '"' => {
                    quote = Some(c);
                    current.push(c);
                }
                '`' => return Err(format!("不允许命令替换：{command}")),
                '$' if chars.peek() == Some(&'(') => {
                    return Err(format!("不允许命令替换：{command}"))
                }
                '<' | '>' if chars.peek() == Some(&'(') => {
                    return Err(format!("不允许进程替换：{command}"))
                }
                // fd 重定向（`2>&1` / `1>&2`）：`&` 是重定向语法的一部分，不是
                // 分隔符——当分隔符会把后面的 `1` 切成独立「命令」，整条命令被
                // 误拒（实测智能体 `09d74431` 有 43 次这样的假阳性拒绝）。
                '&' if current.ends_with('>') => current.push(c),
                ';' | '&' | '|' | '\n' | '\r' => {
                    let seg = current.trim();
                    if !seg.is_empty() {
                        segments.push(seg.to_string());
                    }
                    current.clear();
                }
                _ => current.push(c),
            },
        }
    }

    if escaped {
        return Err(format!("转义未闭合：{command}"));
    }
    if quote.is_some() {
        return Err(format!("引号未闭合：{command}"));
    }
    let seg = current.trim();
    if !seg.is_empty() {
        segments.push(seg.to_string());
    }
    if segments.is_empty() {
        return Err("空命令".to_string());
    }
    Ok(segments)
}

fn shell_words(segment: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;
    for c in segment.chars() {
        if escaped {
            if !matches!(
                c,
                ' ' | '\t' | ';' | '|' | '&' | '<' | '>' | '\'' | '"' | '\\' | '`' | '$'
            ) {
                current.push('\\');
            }
            current.push(c);
            escaped = false;
            continue;
        }
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                } else {
                    current.push(c);
                }
            }
            Some('"') => match c {
                '"' => quote = None,
                '\\' => escaped = true,
                _ => current.push(c),
            },
            Some(_) => current.push(c),
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c == '\\' => escaped = true,
            None if c.is_whitespace() => {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
            }
            None => current.push(c),
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

fn redirection_targets(segment: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let mut quote = None;
    let mut escaped = false;
    let mut chars = segment.chars().peekable();
    while let Some(c) = chars.next() {
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if c == '\\' => escaped = true,
            Some(_) => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c == '\\' => escaped = true,
            None if c == '>' || c == '<' => {
                while chars.peek().is_some_and(|c| c.is_whitespace()) {
                    chars.next();
                }
                if chars.peek() == Some(&'&') {
                    chars.next();
                }
                let mut target = String::new();
                let mut target_quote = None;
                let mut target_escaped = false;
                for next in chars.by_ref() {
                    if target_escaped {
                        if !matches!(
                            next,
                            ' ' | '\t'
                                | ';'
                                | '|'
                                | '&'
                                | '<'
                                | '>'
                                | '\''
                                | '"'
                                | '\\'
                                | '`'
                                | '$'
                        ) {
                            target.push('\\');
                        }
                        target.push(next);
                        target_escaped = false;
                        continue;
                    }
                    match target_quote {
                        Some(q) if next == q => target_quote = None,
                        Some('"') if next == '\\' => target_escaped = true,
                        Some(_) => target.push(next),
                        None if next == '\'' || next == '"' => target_quote = Some(next),
                        None if next.is_whitespace()
                            || matches!(next, ';' | '|' | '&' | '<' | '>') =>
                        {
                            break;
                        }
                        None if next == '\\' => target_escaped = true,
                        None => target.push(next),
                    }
                }
                if !target.is_empty() {
                    targets.push(target);
                }
            }
            None => {}
        }
    }
    targets
}

fn has_write_redirection(segment: &str) -> bool {
    let mut quote = None;
    let mut escaped = false;
    for c in segment.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if c == '\\' => escaped = true,
            Some(_) => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c == '\\' => escaped = true,
            None if c == '>' => return true,
            None => {}
        }
    }
    false
}

fn looks_like_path(word: &str) -> bool {
    let word = word.rsplit('=').next().unwrap_or(word);
    if word.contains("://") {
        return false;
    }
    if word.contains('/') || word.starts_with('~') || word.rsplit_once('.').is_some() {
        return true;
    }
    // 反斜杠首先是 shell 转义符：`curl -w "\nHTTP:%{http_code}"` 这类格式串若被
    // 当成路径，会解析出「工作区外路径」并把整条命令拒掉（生产实测发生过）。
    // 只有 Windows 风格前缀里反斜杠才确定是分隔符。
    if word.starts_with("\\\\") || word.starts_with(".\\") || word.starts_with("..\\") {
        return true;
    }
    let bytes = word.as_bytes();
    bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\'
}

/// 标准重定向设备不是宿主数据：读为空/零、写即丢弃、tty 只是控制终端。
/// 不放行会让 `cmd 2>/dev/null` 这类习用写法整体不可用。
fn is_benign_device(path: &str) -> bool {
    matches!(
        path,
        "/dev/null"
            | "/dev/zero"
            | "/dev/full"
            | "/dev/stdout"
            | "/dev/stderr"
            | "/dev/tty"
            | "/dev/urandom"
            | "/dev/random"
    )
}

fn command_path_fact(path: &str, workdir: Option<&str>) -> SandboxFact {
    let expanded = symbio_plugin_api::plugin_expand_tilde_path(Path::new(path));
    SandboxFact::new(
        "vdfs_path",
        symbio_plugin_api::vdfs_resolve_path(
            &expanded.to_string_lossy(),
            workdir.unwrap_or_default(),
        ),
    )
}

fn redact_url_credentials(command: &str) -> String {
    let mut out = String::with_capacity(command.len());
    let mut cursor = 0;
    while cursor < command.len() {
        let lower = command[cursor..].to_ascii_lowercase();
        let Some(relative) = ["http://", "https://"]
            .into_iter()
            .filter_map(|scheme| lower.find(scheme).map(|index| (index, scheme.len())))
            .min_by_key(|(index, _)| *index)
        else {
            out.push_str(&command[cursor..]);
            break;
        };
        let start = cursor + relative.0;
        let mut end = start + relative.1;
        while end < command.len() {
            let Some(ch) = command[end..].chars().next() else {
                break;
            };
            if ch.is_whitespace() || matches!(ch, '\'' | '"' | ';' | '|' | '&' | '<' | '>' | '`') {
                break;
            }
            end += ch.len_utf8();
        }
        out.push_str(&command[cursor..start]);
        match url::Url::parse(&command[start..end]) {
            Ok(mut url) if !url.username().is_empty() || url.password().is_some() => {
                let _ = url.set_username("");
                let _ = url.set_password(None);
                out.push_str(url.as_str());
            }
            _ => out.push_str(&command[start..end]),
        }
        cursor = end;
    }
    out
}

/// 工具侧唯一的命令意图投影：风险判定与沙箱规则共享同一组子命令和路径事实。
pub(crate) fn command_intent_facts(command: &str, workdir: Option<&str>) -> Vec<SandboxFact> {
    let mut facts = Vec::new();
    collect_command_intents(command, workdir, 0, &mut facts);
    facts
}

fn collect_command_intents(
    command: &str,
    workdir: Option<&str>,
    depth: usize,
    facts: &mut Vec<SandboxFact>,
) {
    let command = redact_url_credentials(command);
    let command = command.as_str();
    facts.push(SandboxFact::new("shell_command", command.trim()));
    if let Some(workdir) = workdir.filter(|value| !value.is_empty()) {
        facts.push(command_path_fact(workdir, None));
    }
    let Ok(segments) = split_subcommands(command) else {
        facts.push(SandboxFact::new("shell_unparseable", command));
        return;
    };
    for segment in segments {
        facts.push(SandboxFact::new("shell_subcommand", segment.clone()));
        let words = shell_words(&segment);
        if let Some(executable) = words.first() {
            facts.push(SandboxFact::new(
                "shell_executable",
                normalize_base_command(executable),
            ));
        }
        let targets = redirection_targets(&segment);
        for target in &targets {
            facts.push(SandboxFact::new("shell_redirection_target", target.clone()));
            if !target.chars().all(|c| c.is_ascii_digit()) {
                facts.push(command_path_fact(target, workdir));
            }
        }
        let inner_script = inner_shell_script(&words);
        // awk/sed 的内联程序位：程序文本（`/pat/,$p` 这类地址、`s///`、`{...}`）
        // 不是文件操作数，不产生路径事实——否则常规单行脚本被当「工作区外路径」拒。
        // 收口不放宽 fail-closed：只有程序位（首个非旗标词或 `-e` 脚本）按程序处理；
        // `-f` 脚本文件与其后的数据文件照旧走路径事实。
        let stream_editor = words.first().is_some_and(|executable| {
            matches!(
                normalize_base_command(executable),
                "awk" | "gawk" | "mawk" | "sed"
            )
        });
        let mut program_slot_taken = false;
        let mut script_from_file = false;
        let mut prev_expr_flag = false;
        for word in words.iter().skip(1) {
            if targets.iter().any(|target| target == word)
                || is_redirection_syntax(word)
                || inner_script == Some(word.as_str())
            {
                continue;
            }
            if stream_editor && !script_from_file {
                match word.as_str() {
                    "-f" | "--file" => script_from_file = true,
                    "-e" | "--expression" => prev_expr_flag = true,
                    w if w.starts_with('-') => {}
                    _ => {
                        if prev_expr_flag || !program_slot_taken {
                            facts.push(SandboxFact::new("shell_unresolved_argument", word.clone()));
                            program_slot_taken = true;
                            prev_expr_flag = false;
                            // 程序位已消化：不再生成路径事实。未消化（槽已用且非 -e）
                            // 的词落回正常分支——数据文件照旧走路径检查。
                            continue;
                        }
                    }
                }
            }
            if let Ok(mut url) = url::Url::parse(word) {
                if matches!(url.scheme(), "http" | "https") {
                    url.set_fragment(None);
                    let _ = url.set_username("");
                    let _ = url.set_password(None);
                    facts.push(SandboxFact::new("url", url.to_string()));
                    continue;
                }
            }
            if looks_like_path(word) {
                facts.push(command_path_fact(word, workdir));
            } else if !word.starts_with('-') {
                facts.push(SandboxFact::new("shell_unresolved_argument", word.clone()));
            }
        }
        if let Some(script) = inner_script {
            if depth >= 8 {
                facts.push(SandboxFact::new("shell_unparseable", script));
            } else {
                collect_command_intents(script, workdir, depth + 1, facts);
            }
        }
        if segment.contains('$') || segment.contains('%') {
            facts.push(SandboxFact::new("shell_expansion", segment));
        }
    }
}

fn is_redirection_syntax(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '<' | '>' | '&'))
        && word.chars().any(|c| matches!(c, '<' | '>'))
}

fn inner_shell_script(words: &[String]) -> Option<&str> {
    let executable = words.first()?;
    let flag = match normalize_base_command(executable) {
        "sh" | "bash" | "zsh" | "dash" | "fish" | "ksh" | "csh" | "tcsh" => "-c",
        "cmd" => "/c",
        "powershell" | "pwsh" => "-command",
        _ => return None,
    };
    let index = words.iter().position(|word| {
        word.eq_ignore_ascii_case(flag) || (flag == "-command" && word.eq_ignore_ascii_case("-c"))
    })?;
    words.get(index + 1).map(String::as_str)
}

impl SecurityPolicy {
    pub async fn is_path_allowed_for_read<P: AsRef<Path>>(
        &self,
        path: P,
        workspace_dir: &Path,
    ) -> bool {
        let r = self.rules();
        let path = path.as_ref();
        let path_str = path.to_string_lossy();
        if !is_safe_relative_path(&path_str) {
            return false;
        }
        for forbidden in &r.forbidden_paths {
            let expanded = shellexpand::tilde(forbidden);
            if symbio_plugin_api::vdfs_path_within(&path_str, expanded.as_ref()) {
                return false;
            }
        }
        if is_benign_device(&path_str) {
            return true;
        }
        if !r.workspace_only {
            return true;
        }
        if !path.is_absolute() {
            return true;
        }
        let lexical_allowed = path_starts_with_normalized(path, workspace_dir)
            || r.allowed_roots
                .iter()
                .any(|root| path_starts_with_normalized(path, root));
        if !lexical_allowed {
            return false;
        }
        // 工作区内的符号链接可能指向外部：按真实路径再验一次，覆盖悬空链接。
        // 工作区不存在时（仅做静态解析的调用方）保留字典序判定。
        match (
            resolve_with_symlinks(path, 0),
            std::fs::canonicalize(workspace_dir).ok(),
        ) {
            (Some(resolved), Some(workspace_real)) => {
                let resolved = normalize_path_for_comparison(&resolved);
                if resolved.starts_with(normalize_path_for_comparison(&workspace_real)) {
                    return true;
                }
                r.allowed_roots.iter().any(|root| {
                    std::fs::canonicalize(root)
                        .map(|real| resolved.starts_with(normalize_path_for_comparison(&real)))
                        .unwrap_or(false)
                })
            }
            _ => true,
        }
    }

    /// OS 级执行约束的写入根：路径守卫生效（`workspace_only`）时返回工作区与
    /// `allowed_roots`，语义与 `is_path_allowed_for_read` 的允许面一致；
    /// 显式关闭路径守卫时返回 `None`（不施加文件系统限制）。
    pub fn writable_roots(&self, workspace: &Path) -> Option<Vec<PathBuf>> {
        let r = self.rules();
        if !r.workspace_only {
            return None;
        }
        let mut roots = vec![workspace.to_path_buf()];
        roots.extend(r.allowed_roots.iter().cloned());
        Some(roots)
    }

    /// 白名单判定：**每一个子命令**的首词都必须命中允许列表；**空白名单 = 不限制**。
    ///
    /// `_threshold` 刻意不参与判定——白名单管「能跑什么」，风险阈值管「跑之前
    /// 要不要审批」，两者正交。早先这里有 `threshold == High ⇒ 放行一切` 的
    /// 旁路，它让白名单在高危模式下**整体失效**（连命令替换都被放过）。
    pub fn is_command_allowed(&self, command: &str, _threshold: CapabilityRiskLevel) -> bool {
        if self.rules().autonomy == AutonomyLevel::ReadOnly {
            return false;
        }
        match split_subcommands(command) {
            // 结构非法（命令替换 / 引号未闭合）⇒ 拒；合法则逐段过白名单
            Ok(segments) => segments.iter().all(|seg| self.segment_is_allowed(seg)),
            Err(_) => false,
        }
    }

    /// 单个子命令是否命中白名单（比归一化后的首词）；**空白名单 = 不限制**
    fn segment_is_allowed(&self, segment: &str) -> bool {
        let r = self.rules();
        if r.allowed_commands.is_empty() {
            return true;
        }
        let base_cmd = segment.split_whitespace().next().unwrap_or("");
        let cmd_name = normalize_base_command(base_cmd);
        r.allowed_commands
            .iter()
            .any(|allowed| allowed == cmd_name || allowed == base_cmd)
    }

    /// 只读判定「当前是否已达上限」——仅测试用。
    ///
    /// 执行路径不要用它做「判定后再记录」：那两步分开会在并发下超卖名额。
    /// 执行路径请用 [`Self::acquire_action_slot`]。
    #[cfg(test)]
    pub fn is_rate_limited(&self) -> bool {
        let max = self.rules().max_actions_per_hour;
        self.tracker.is_at_limit(max)
    }

    #[cfg(test)]
    pub fn record_action(&self) {
        self.tracker.record();
    }

    /// 取得一次动作名额：超限**不报错**，等待到窗口释放后继续。
    ///
    /// 与 `is_rate_limited()` 的分工：那个只判定，本方法才是执行入口。等待期间
    /// `abort` 置位立即返回 `PluginError::Aborted`，因此等待是有界的、不会把智能体挂死。
    /// `max_actions_per_hour == 0`（关闭限流）⇒ 立即返回，不等待。
    ///
    /// 循环而非「等一次就记一次」：并发调用同时被唤醒时，只有先抢到锁的那些能记录，
    /// 其余会拿到新的等待时长继续等——这正是不超卖的代价。
    pub async fn acquire_action_slot(&self, abort: &ExecAbortSignal) -> Result<(), PluginError> {
        loop {
            // 每轮重新读规则：配置热更在等待期间生效，无需重启。
            let max = self.rules().max_actions_per_hour;
            match self.tracker.try_record(max) {
                Ok(()) => return Ok(()),
                Err(wait) => {
                    symbio_plugin_api::plugin_warn!(
                        "local",
                        "动作频率已达上限（{max}/小时），等待 {:?} 后继续；可中止",
                        wait
                    );
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = abort.cancelled() => return Err(PluginError::Aborted),
                    }
                }
            }
        }
    }

    /// 整条命令的风险等级 = **各子命令风险的最大值**。
    ///
    /// 只看首词会让 `git status; rm -rf D:\` 判成 Low（首词是 git），
    /// 尾随的破坏性命令因此绕开审批门槛。
    pub fn command_risk_level(&self, command: &str) -> CapabilityRiskLevel {
        match split_subcommands(command) {
            Ok(segments) => segments
                .iter()
                .map(|s| self.segment_risk_level(s))
                .max()
                .unwrap_or(CapabilityRiskLevel::High),
            // 结构非法：fail-closed，按最高风险处理，交给白名单 / 审批拦
            Err(_) => CapabilityRiskLevel::High,
        }
    }

    /// 单个子命令的风险等级（比首词 + 危险模式扫描）。
    ///
    /// **fail-closed**：只有 [`READ_ONLY_COMMANDS`] 与已知只读的 `git` 子命令判
    /// `Low`；解释器判 `High`；破坏性命令判 `High`；写入判 `Medium`；**其余一律
    /// `High`**。最后一条是安全边界——「未知 = Low」会让任何未收录的系统命令
    /// （`del` / `rd` / `format` / `taskkill`）在自动模式下免审批执行，而审批闸门
    /// 正是本项目声明的安全边界。
    fn segment_risk_level(&self, segment: &str) -> CapabilityRiskLevel {
        let command_lower = segment.to_lowercase();
        let base_cmd = command_lower.split_whitespace().next().unwrap_or("");
        let base_cmd = normalize_base_command(base_cmd);

        // 危险模式优先：即使首词是只读命令，参数里也可能藏着执行 / 删除。
        // 用分词后的单空格形状比较，避免连续空格或引号改变判定。
        let words = shell_words(&command_lower);
        let original_words = shell_words(segment);
        let normalized = words.join(" ");
        let high_risk_patterns = [
            "rm -rf /",
            "rm -fr /",
            "mkfs",
            "dd if=",
            "sudo",
            "git reset --hard",
            "git clean -",
            "remove-item",
            "invoke-expression",
            "set-executionpolicy",
        ];
        if high_risk_patterns
            .iter()
            .any(|pattern| normalized.contains(pattern))
            || (base_cmd == "git" && original_words.iter().any(|word| word == "-c"))
            || (base_cmd == "git"
                && (words
                    .windows(2)
                    .any(|pair| pair[0] == "reset" && pair[1] == "--hard")
                    || (words.iter().any(|word| word == "clean")
                        && words.iter().any(|word| word.starts_with('-')))))
            || (base_cmd == "find"
                && words.iter().any(|word| {
                    matches!(
                        word.as_str(),
                        "-delete"
                            | "-exec"
                            | "-execdir"
                            | "-ok"
                            | "-okdir"
                            | "-fprint"
                            | "-fprintf"
                            | "-fls"
                    )
                }))
            || (base_cmd == "sort"
                && words
                    .iter()
                    .any(|word| word == "-o" || word.starts_with("--output=")))
        {
            return CapabilityRiskLevel::High;
        }
        if segment.contains('$') || segment.contains('%') {
            return CapabilityRiskLevel::High;
        }
        if has_write_redirection(segment) {
            return CapabilityRiskLevel::Medium;
        }

        if CODE_RUNNERS.contains(&base_cmd) || DESTRUCTIVE_COMMANDS.contains(&base_cmd) {
            return CapabilityRiskLevel::High;
        }
        if WRITE_COMMANDS.contains(&base_cmd) {
            return CapabilityRiskLevel::Medium;
        }
        if base_cmd == "git" {
            // 全局选项可能出现在子命令前；`-C <dir>` 的值不是子命令。
            let mut index = 1;
            while let Some(word) = words.get(index) {
                if matches!(
                    word.as_str(),
                    "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace"
                ) {
                    index += 2;
                } else if word.starts_with('-') {
                    index += 1;
                } else {
                    break;
                }
            }
            let second = words.get(index).map_or("", String::as_str);
            // `git reset --hard` / `git clean -` 已由上面的模式拦成 High；
            // 其余写操作按「可回滚的写入」处理，只读子命令仍是 Low。
            let git_ops = [
                "commit",
                "push",
                "merge",
                "rebase",
                "cherry-pick",
                "revert",
                "checkout",
                "restore",
                "switch",
                "stash",
                "apply",
                "am",
                "reset",
                "clean",
            ];
            if git_ops.contains(&second) {
                return CapabilityRiskLevel::Medium;
            }
            return CapabilityRiskLevel::Low;
        }
        if READ_ONLY_COMMANDS.contains(&base_cmd) {
            return CapabilityRiskLevel::Low;
        }
        // 没见过 = 不知道会做什么 = 最高档，交给审批闸门。
        CapabilityRiskLevel::High
    }

    /// 拒绝原因分三类：只读姿态 / 结构不可解析 / 白名单未命中。
    /// 智能体拿错误文本决定下一步：把「命令替换不可解析」说成「不在白名单」，
    /// 模型会反复去找一个并不存在的白名单，白耗轮次。
    fn command_denial_reason(&self, command: &str) -> String {
        if self.rules().autonomy == AutonomyLevel::ReadOnly {
            return "只读姿态：本实例不允许执行任何命令".into();
        }
        match split_subcommands(command) {
            Err(_) => {
                "命令结构不可解析（含命令替换、引号未闭合等）：请把复杂逻辑先写成工作目录内的脚本文件再执行".into()
            }
            Ok(_) => format!("命令不在允许列表中: {command}"),
        }
    }

    pub fn validate_command_execution(
        &self,
        command: &str,
        approved: bool,
        threshold: CapabilityRiskLevel,
    ) -> Result<CapabilityRiskLevel, String> {
        if !self.is_command_allowed(command, threshold) {
            return Err(self.command_denial_reason(command));
        }
        let risk = self.command_risk_level(command);
        // 阈值 High = 用户已确认承担高风险 ⇒ 自动批准，不再逐级要审批。
        // 注意：白名单与结构检查在上面已经执行过，**不因此旁路**。
        if threshold == CapabilityRiskLevel::High {
            return Ok(risk);
        }
        let r = self.rules();
        match risk {
            CapabilityRiskLevel::High => {
                if r.block_high_risk_commands {
                    return Err("高风险命令被策略阻止".into());
                }
                if r.autonomy == AutonomyLevel::Supervised && !approved {
                    return Err("高风险命令需要显式批准".into());
                }
            }
            CapabilityRiskLevel::Medium => {
                if r.autonomy == AutonomyLevel::Supervised
                    && r.require_approval_for_medium_risk
                    && !approved
                {
                    return Err("中等风险命令需要批准".into());
                }
            }
            CapabilityRiskLevel::Low => {}
        }
        Ok(risk)
    }
}

#[cfg(test)]
#[path = "mod.test.rs"]
mod tests;
