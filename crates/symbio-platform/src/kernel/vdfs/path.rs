//! 路径判定（地址契约的唯一实现，纯词汇面）。
//!
//! 下面三个函数是**地址规则**的实现：任何按路径段比较、或需要收敛坐标系的场合
//! 都调用它们，不得各写一份。历史教训是「按字符串前缀代替按路径段比较」：
//! Windows 的 `src\..\..\..\Windows` 曾绕过守卫，裸 `starts_with("/etc")` 曾误伤
//! `/etcfoo`。

/// 路径中是否含 `..` 段——**两种分隔符都算**。
///
/// 只查 `/` 会让 Windows 的 `src\..\..\..\Windows` 绕过守卫；只查带分隔符的
/// `../../` / `..\` 前缀会放过 `a/..`（`..` 收尾）。因此按**段**判定，与分隔符无关。
pub fn vdfs_has_parent_segment(path: &str) -> bool {
    path.split(['/', '\\']).any(|seg| seg.trim() == "..")
}

/// Windows 词法判定：路径段是否携带 NTFS 备用数据流名。
///
/// 只放过首段的标准盘符；`canonicalize` 会隐藏流名，因此调用方必须在 I/O 前判定。
pub fn vdfs_has_alternate_data_stream(path: &str) -> bool {
    let path = vdfs_normalize_path(path);
    // 方案前缀（`<scheme>://`）里的冒号是方案分隔，不是 NTFS 备用数据流。
    let path = match vdfs_scheme_prefix_len(&path) {
        len if len > 0 => path[len..].trim_start_matches('/'),
        _ => path.as_str(),
    };
    path.split('/').enumerate().any(|(index, segment)| {
        let drive_prefix = index == 0
            && segment.len() == 2
            && segment.as_bytes()[0].is_ascii_alphabetic()
            && segment.as_bytes()[1] == b':';
        segment.contains(':') && !drive_prefix
    })
}

/// 虚拟地址方案前缀：`<scheme>://`，与 `http://` / `file://` 同类。
///
/// 字面量住这里（协议语法归 kernel）：sdk 的 `address` 模块从本处转出，插件经
/// `symbio_plugin_api::VAP_SCHEME` 取。全仓只有这一处写这五个字节。
pub const VAP_SCHEME: &str = "vap://";

/// 测试地址构造器：拼出 `vap://<rel>`（测试不手写 scheme）。
///
/// scheme 字面量只住在本文件：测试要钉地址形状时用它，别在字符串里重述方案前缀。
/// `concat!` 让结果是 `&'static str`，常量上下文也能用（`join_addr` 是运行期函数）。
#[macro_export]
macro_rules! vap_addr {
    ($rel:literal) => {
        ::core::concat!("vap://", $rel)
    };
}

/// 去掉 VAP 方案前缀，返回其后的地址；非 VAP 地址原样返回。
pub fn strip_vap_scheme(value: &str) -> &str {
    let value = value.trim_start_matches('/');
    let lower = value.to_ascii_lowercase();
    if lower.starts_with(VAP_SCHEME) {
        return value[VAP_SCHEME.len()..].trim_start_matches('/');
    }
    value
}

/// 方案前缀（`<scheme>://`）的字节长度；不是 URI 形态时返回 0。
///
/// 方案名按 RFC 3986：字母开头，后续字母 / 数字 / `+` / `-` / `.`。单字母方案
/// 不认——Windows 的 `C://foo` 是盘符路径（`C:/foo`），不是 URI。
pub(crate) fn vdfs_scheme_prefix_len(value: &str) -> usize {
    let Some(end) = value.find("://") else {
        return 0;
    };
    if end < 2 {
        return 0;
    }
    let scheme = &value[..end];
    let mut chars = scheme.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return 0;
    }
    end + 3
}

/// 地址的词法归一化：统一分隔符、逐段去除首尾空白、折叠重复分隔符与 `.`，保留绝对锚点和 `..`。
///
/// 方案形态的地址（`<scheme>://agent`，与 `http://` / `file://` 同类）保留方案前缀：
/// 根名里的 `//` 是方案分隔，不是可折叠的空段。
///
/// 这里**不解析** `..`：事实层必须让穿越意图继续可见，物理层再按自己的边界拒绝。
pub fn vdfs_normalize_path(path: &str) -> String {
    let mut value = path.trim().replace('\\', "/");
    if let Some(rest) = value.strip_prefix("//?/") {
        value = rest.to_string();
    } else if let Some(rest) = value.strip_prefix("//./") {
        value = rest.to_string();
    }
    let scheme_len = vdfs_scheme_prefix_len(&value);
    let (scheme, rest) = value.split_at(scheme_len);
    let scheme = scheme.to_ascii_lowercase();
    // 方案之后的斜杠是分隔符（`<scheme>:///agent`），不是文件系统锚点。
    let rest = if scheme_len > 0 {
        rest.trim_start_matches('/')
    } else {
        rest
    };
    let mut rest = rest.to_string();
    if rest.as_bytes().get(1) == Some(&b':') && rest.as_bytes()[0].is_ascii_alphabetic() {
        rest[..1].make_ascii_lowercase();
    }
    let anchor_len = rest.chars().take_while(|c| *c == '/').count().min(2);
    let (anchor, body) = rest.split_at(anchor_len);
    let mut segments: Vec<String> = body
        .split('/')
        .map(str::trim)
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .map(str::to_string)
        .collect();
    if let Some(first) = segments.first_mut() {
        if first.len() == 2
            && first.as_bytes()[1] == b':'
            && first.as_bytes()[0].is_ascii_alphabetic()
        {
            first.make_ascii_lowercase();
        }
    }
    let body = segments.join("/");
    format!("{scheme}{anchor}{body}")
}

/// 相对路径按调用方工作目录解析为事实坐标；绝对路径原样归一化。
///
/// Windows 的盘符相对路径（`C:foo`）不是绝对路径，也不能接到工作目录后冒充绝对路径，
/// 因而原样交给策略层拒绝。UNC 与 POSIX 的首部锚点均保留。
pub fn vdfs_resolve_path(path: &str, base: &str) -> String {
    let normalized = vdfs_normalize_path(path);
    // 方案形态的地址（`<scheme>://…`）是已限定的命名空间，不接任何工作目录。
    if vdfs_scheme_prefix_len(&normalized) > 0 {
        return normalized;
    }
    let drive_relative = normalized.as_bytes().get(1) == Some(&b':')
        && normalized
            .as_bytes()
            .get(2)
            .is_none_or(|byte| *byte != b'/');
    if normalized.starts_with('/')
        || (normalized.as_bytes().get(1) == Some(&b':') && !drive_relative)
    {
        return normalized;
    }
    if drive_relative {
        return normalized;
    }
    let base = vdfs_normalize_path(base);
    if base.is_empty() {
        normalized
    } else {
        format!("{}/{}", base.trim_end_matches('/'), normalized)
    }
}

/// 把相对路径接到父地址上；父地址与子地址先经同一套词法归一化。
///
/// 方案根的 `//` 属于根名，根名之后直接接相对路径；普通路径保留首部绝对锚点。
pub(crate) fn vdfs_join_path(parent: &str, rel: &str) -> String {
    let parent = vdfs_normalize_path(parent);
    let rel = vdfs_normalize_path(rel);
    let scheme_len = vdfs_scheme_prefix_len(&parent);
    if scheme_len > 0 {
        let (scheme, rest) = parent.split_at(scheme_len);
        let rest = rest.trim_matches('/');
        let rel = rel.trim_matches('/');
        let body = match (rest.is_empty(), rel.is_empty()) {
            (true, _) => rel.to_string(),
            (false, true) => rest.to_string(),
            (false, false) => format!("{rest}/{rel}"),
        };
        return format!("{scheme}{body}");
    }

    // 首部连续的 `/` 是锚点（最多认两个：一个 = 文件系统根，两个 = UNC 形态），
    // 与段间分隔符不同——它参与位置判定，不能当作冗余斜杠折叠掉。
    let anchor_len = parent.chars().take_while(|c| *c == '/').count().min(2);
    let (anchor, parent_rest) = parent.split_at(anchor_len);
    let parent_rest = parent_rest.trim_matches('/');
    let rel = rel.trim_matches('/');
    let body = match (parent_rest.is_empty(), rel.is_empty()) {
        (true, _) => rel.to_string(),
        (false, true) => parent_rest.to_string(),
        (false, false) => format!("{parent_rest}/{rel}"),
    };
    format!("{anchor}{body}")
}

/// `path` 是否落在 `prefix` 之内——相等，或紧随一个分隔符。
///
/// 前缀必须按**路径段**比较：裸 `starts_with("/etc")` 会把 `/etcfoo` 误伤。
pub fn vdfs_path_within(path: &str, prefix: &str) -> bool {
    let path = vdfs_normalize_path(path);
    let prefix = vdfs_normalize_path(prefix);
    #[cfg(windows)]
    let (path, prefix) = (path.to_ascii_lowercase(), prefix.to_ascii_lowercase());
    if prefix.is_empty() {
        return false;
    }
    match path.strip_prefix(&prefix) {
        // 方案根（`<scheme>://`）之后直接是相对路径：任何剩余部分都在根之内；
        // 非方案前缀仍按段边界比较（`@rootx` 不在 `@root` 之内）。
        Some(rest) => {
            vdfs_scheme_prefix_len(&prefix) == prefix.len()
                || rest.is_empty()
                || rest.starts_with('/')
        }
        None => false,
    }
}
