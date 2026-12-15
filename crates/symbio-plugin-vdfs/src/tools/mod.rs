//! VDFS 工具集 —— 把 VDFS 暴露给大语言模型
//!
//! ## 每个工具 = 一个工具端口执行体（`PortExecutor`），持有 [`ToolFs`]
//!
//! 本目录下的每一个文件（`list.rs` / `read.rs` / …）定义一个**端口执行体实现**：
//!
//! - `meta()` 返回工具的 LLM 元数据（名称 / 描述 / 入参 schema / 示例 / 风险类别）；
//! - `execute()` 做两件事——① **对文件系统的操作改为对 `ToolFs` 的操作**
//!   （构造时注入），② 把域响应封装成大模型更易消费的形状（行号、ignore 过滤、
//!   人类可读 `message` …）。
//!
//! 工具不认识能力管理器、不认识目录拓扑、也不认识地址协议：`path` 交给 [`ToolFs`]
//! 背后的 [`UnifiedFs`]，由 `crate::protocols` 按 scheme 选实现，与前端链路
//! （`crate::actions`）共用同一份分流，不存在第二套。
//!
//! ## 地址协议（实现在 `crate::protocols`）
//!
//! 1. **http/https**：`vdfs_read` 只读 GET 网页 / 接口正文；不支持其它动作；
//! 2. **虚拟目录 `vap://`**：交 parent（composite 注册根）；`vdfs_read('vap://')`
//!    即可枚举当前可访问的全部类别；
//! 3. **其余地址 = 本机文件系统**：相对路径从工作目录开始（`README.md`），绝对路径照
//!    操作系统解析（首部的 `/` 是绝对锚点：`/docs` 是文件系统根下的 docs，
//!    `<盘符>:/tmp/a.txt` 是那个盘上的文件）——`docs` 与 `/docs` 是两个位置。
//!
//! ## ToolFs 从哪来
//!
//! 工具注册广播（`traverse`）的 ctx 携带 `CAPABILITY_VISITOR`；`plugin.rs` 在那次
//! 广播中构造 [`ToolFs::new`] 并把工具注册进同一个 visitor。执行时
//! visitor 里已注册好全部挂载资源（容器同时注册的组合根供前端链路使用）。
//!
//! ## 同形工具走表（[`spec`]）
//!
//! 五个工具里，**四个**是「转发到 [`ToolFs`] 的某个方法 + 包一层回执」的同形体，
//! 差异只有「名字 / 描述 / schema / 示例 / 保留策略 / 调哪个方法」六样。
//! 它们由 [`spec::SPECS`] 一张表驱动，`PortExecutor` 实现**只有一份**
//! （[`spec::VdfsTool`]）——不再一个工具一个文件。
//!
//! `read` 是唯一**合三面于一次调用**的工具（`node` / `children` / `body`，见
//! [`read`]），带表装不下的呈现加工，保留为独立文件（判据是「有没有真逻辑」，
//! 不是行数）；它列子项时的投影逻辑在 [`list`]，那里只剩呈现、没有工具。

pub mod list;
pub mod read;
pub(crate) mod receipt;
pub mod spec;

use serde_json::Value;
use std::sync::Arc;
use symbio_plugin_api::collectors::ApprovalSummary;
use symbio_plugin_api::{
    CapabilityCategory, CapabilityMeta, CapabilityRiskLevel, PluginError, PortExecutor, VdfsContent,
};

mod fs;

pub use fs::ToolFs;

/// 抽取 `path` 参数（schema 已由 [`ensure_required`] 先行校验非空）。
pub(crate) fn path_of(args: &Value) -> String {
    args.get("path")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}

/// 把 `text` / `b64` 参数装配成内容体（与前端协议的写契约同一形状）。
pub(crate) fn content_of(args: &Value) -> Result<VdfsContent, PluginError> {
    let text = args
        .get("text")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let b64 = args.get("b64").and_then(|v| v.as_str()).map(str::to_string);
    match (&text, &b64) {
        (Some(t), _) => Ok(VdfsContent {
            size: t.len() as u64,
            text: Some(t.clone()),
            ..Default::default()
        }),
        (None, Some(b)) => Ok(VdfsContent {
            b64: Some(b.clone()),
            binary: true,
            ..Default::default()
        }),
        (None, None) => Err(PluginError::ValidationError(
            "写入需要 text 或 b64 之一作为内容".to_string(),
        )),
    }
}

/// `vdfs_write` 的入参解析结果：已校验的载荷 + 节点类型 + 创建意图位。
pub(crate) struct WriteContent {
    pub content: VdfsContent,
    pub is_dir: bool,
    pub create: bool,
}

/// 把 `vdfs_write` 的参数装配成内容体（与前端协议的写契约同一形状）。
///
/// `kind` 是**节点自身的一个属性**（契约 `own` 面的 `kind`），不是写动作的特殊
/// 分支：它原样进 `attrs`，与正文一起交给同一次 `vdfs.write`；缺省 `file` 让既有
/// 调用零改动。目录没有正文，带上 `text` / `b64` 明说拒绝而不是静默丢弃。
pub(crate) fn write_content_of(args: &Value) -> Result<WriteContent, PluginError> {
    let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("file");
    if kind != "file" && kind != "dir" {
        return Err(PluginError::ValidationError(format!(
            "kind 只能是 file 或 dir：{kind}"
        )));
    }
    let create = args
        .get("create")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let is_dir = kind == "dir";
    let content = if is_dir {
        let has_body = ["text", "b64"].iter().any(|k| {
            args.get(*k)
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.is_empty())
        });
        if has_body {
            return Err(PluginError::ValidationError(
                "kind=dir 是建目录，不能带 text / b64：目录没有正文".to_string(),
            ));
        }
        VdfsContent::dir()
    } else {
        let mut content = content_of(args)?;
        if create {
            content = content.with_create();
        }
        content
    };
    Ok(WriteContent {
        content,
        is_dir,
        create,
    })
}

/// 校验 schema 声明为 `required` 的**字符串**参数确实存在且非空。
///
/// `request_of` 的 `unwrap_or_default` 会把缺失字段吞成空串/空结构——空 path
/// 落到物理层恰好解析成工作目录根本身，产生「'…' 是目录」这类与真实
/// 原因无关的误导性错误（实测智能体 `09d74431`：LLM 在超限上下文下吐出空参数，
/// `vdfs_read` 收到 `{}` 后一路静默走到物理层才炸）。schema 说了 required，
/// 执行侧就要兑现它。
pub(crate) fn ensure_required(args: &Value, field: &str) -> Result<(), PluginError> {
    let present = args
        .get(field)
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.is_empty());
    if present {
        Ok(())
    } else {
        Err(PluginError::ValidationError(format!(
            "缺少必填参数: {field}"
        )))
    }
}

/// 统一的路径语义（**全文只此一份**，由 [`crate::context`] 作为一段上下文注入）。
///
/// 与后端统一地址规则同一口径（实现见 `super::super::fs` 的 `normalize_addr` /
/// `super::super::physical` 的 `join_target`）。这份文案要说清的是**两件事各自的写法**：
/// 相对段从工作目录起算（`.` 是工作目录根）、首部的 `/` 是操作系统的绝对锚点
/// （`/docs` ≠ `docs`）。裁决与后果见
///
/// **不要再把这段文字抄进 schema**：`path` 参数只写 [`PATH_SHORT`] 一句短话，
/// 重复出现由 `e2e/cases/t46-prompt-shape-baseline.mjs` 判红（同一段 ≥200 B 的
/// description 出现在 ≥3 个工具 schema 里即红）。
pub const PATH_DESC: &str =
    "路径（统一文件系统）。磁盘文件有两种写法，**不是同一个位置**：① 相对工作目录——'README.md'、'src/main.rs'、'tmp/note.md' 都落在工作目录之下，工作目录根本身写成 '.'；② 绝对路径——首部的 '/' 是操作系统的绝对锚点，'/docs' 指文件系统根下的 docs（POSIX 的 /docs，Windows 落在工作目录所在盘的根目录下），带盘符的 'D:/tmp/a.txt' 同理。因此 '/docs' 与 'docs' 是两个位置：前者在文件系统根，后者在工作目录里；想把工作目录下的 docs 当成绝对路径交给工具，请写 '.' 再加名字，不要照抄一条外部机器的绝对路径。系统资源：以 'vap://' 打头，列 'vap://' 可枚举全部资源类别，'vap://<类别>/...' 深入对应资源（如 'vap://plugin_manager/appearance'）。";

/// `path` 参数在 schema 里的短说明：完整语义由 [`crate::context`] 的 `vdfs_path` 段注入。
pub const PATH_SHORT: &str = "路径，语义见上下文";

/// 构造工具元数据骨架；子模块在自身 `meta()` 里直接调用，避免重复样板。
///
/// `risk` 由调用方**显式**给出而非走默认档：这几个工具同属一个插件、schema 形状
/// 几乎一样，但风险并不相同（`vdfs_read` 只读、`vdfs_write` 改状态）。让默认值
/// 隐式决定，等于把「哪些工具能改状态」这件事藏进了一个看不见的兜底里。
pub fn tool(
    name: &str,
    description: &str,
    parameters: serde_json::Value,
    examples: Vec<&str>,
    risk: CapabilityRiskLevel,
    behaviors: &'static [&'static str],
) -> CapabilityMeta {
    CapabilityMeta {
        name: name.to_string(),
        description: description.to_string(),
        input_schema: parameters,
        category: Some(CapabilityCategory::Resource),
        examples: Some(examples.into_iter().map(str::to_string).collect()),
        risk: Some(risk),
        // 行为名**显式**给（空集也要写）：`vdfs_write` 一族声明 `file_change`，
        // 其余工具一个都不声明。省略字段就退化成「默认无行为」，而默认值正是
        // 「忘了声明」与「确定不要」不可分的那种形状（DE-025 ）。
        behaviors,
    }
}

/// 构造全部 VDFS 工具：每个工具持有**同一个** [`ToolFs`]（无状态，可复用）。
///
/// 顺序固定（`tools_cover_all_ops` 测试锁死）：带呈现加工的 `read` 手动插入到
/// 它在原清单里的位置，其余四条由 [`spec::SPECS`] 按表序展开。
///
/// **读只有一个工具**——`vdfs_list` / `vdfs_stat` / `vdfs_read` 已合并为
/// [`read::ReadTool`]：模型不知道一个地址是文档还是目录，分三个工具就是逼它猜，
/// 猜错一次就是一次多余往返。
/// 返回 `(meta, 执行体, 审批摘要)`：meta 供注册点静态交档，执行体经注册收口
/// 落进装配期容器；摘要与元数据分离，不进入内核能力数据面。
pub fn vdfs_tools(
    fs: Arc<ToolFs>,
) -> Vec<(
    CapabilityMeta,
    Arc<dyn PortExecutor>,
    Option<ApprovalSummary>,
)> {
    let by_name = |name: &str| -> (
        CapabilityMeta,
        Arc<dyn PortExecutor>,
        Option<ApprovalSummary>,
    ) {
        let s = spec::SPECS
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("规格表缺少工具 {name}"));
        let t = spec::VdfsTool::new(fs.clone(), s);
        (t.meta(), Arc::new(t), s.approval.clone())
    };

    let read_tool = read::ReadTool::new(fs.clone());
    vec![
        (read_tool.meta(), Arc::new(read_tool), None), // 1. vdfs_read（node / children / body 三面）
        by_name("vdfs_edit"),                          // 2. vdfs_edit
        by_name("vdfs_search"),                        // 3. vdfs_search
        by_name("vdfs_write"),                         // 4. vdfs_write
        by_name("vdfs_delete"),                        // 5. vdfs_delete
    ]
}

#[cfg(test)]
#[path = "mod.test.rs"]
mod tests;

// ── panic 面登记（PN-001…003）─────────────────────────────────────────
// 本文件每一处 `unwrap` / `expect` / `panic!` / `unreachable!` 的理由。登记放在
// 文件内而不是集中一张表：理由与它解释的那段代码会一起被 review、一起被删。
// 判据见 `scripts/audits/panic-audit.mjs`。**加一处 panic 必须同时加一行登记，理由非空。**
// panic-allow crates/symbio-plugin-vdfs/src/tools/mod.rs::vdfs_tools: 穷尽性不变量：上游已穷举 / 已校验，走到 else 说明本文件的判据漏了一个分支，属代码缺陷。
