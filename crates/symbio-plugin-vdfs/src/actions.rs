//! VDFS 访问层（vdfs 插件侧）—— 「地址 + 动作」的机械翻译与组合
//!
//! ## 本层职责
//!
//! 1. **前端链路**：把落到本插件的 vdfs 调用翻译成对**统一文件系统**（[`UnifiedFs`]）
//!    的子调用，结果装进线上形状；
//! 2. **LLM 链路**：同一份翻译经 [`super::tools`] 暴露为工具。
//!
//! ```text
//! 前端 / LLM ──地址 + 动作──▶ 本层 ──▶ UnifiedFs（地址分流）──▶ 虚拟层 / 物理层
//! ```
//!
//! ## 本层不认识目录拓扑
//!
//! 虚拟层根归**组合容器**所有：容器在 route 上直接应答 vdfs 动作，把自己登记为
//! 根（`Registry::put` 上的挂载族根行 `CapabilityRow::mount_root`，见
//! `crates/symbio-plugin-composite/src/vdfs.rs`）。本层只取这个根、交给门面，把
//! **规范化后的地址**原样递过去——根之下有多少类别、叫什么，本层完全不知道、
//! 也不必知道。于是「新增资源 = 新增一个注册」不需要改动本层任何一行。
//!
//! 地址规则（根名前缀 = 虚拟，其余 = 磁盘）也不在本层：它在 [`UnifiedFs`]，
//! 两条链路共用同一个实例；根名本身只归 [`super::fs::VAP_ADDR_ROOT`] 一处。
//!
//! ## 动作在 ctx 上，地址在 route 参数上
//!
//! 调用 = `route(<资源地址>)` + `payload_key()` 上的动作标识 + 可选载荷桶。
//! 外层 `vdfs` 插件段已由容器消费；资源地址以 `vap://` 区分虚拟层，其余走物理层。
//! 本层按动作分发（[`handle`]），只实现 `vdfs.read` / `vdfs.write` / `vdfs.delete`
//! 三个资源动作，每个 handler 把地址原样交给 [`UnifiedFs::call`]；需要**子调用**的
//! 组合操作（edit 的 read+write、search 的递归读）由 LLM 工具链路直接调用
//! [`edit_via`] / [`search_via`]，不经过 [`handle`]。
//!
//! ## 根从哪来
//!
//! - **LLM 链路**：`ctx` 已携带 `CAPABILITY_VISITOR`（编排方 `attach_capabilities`
//!   注入），容器在那次广播里把根注册了进去，直接 `capability_vdfs_root()` 即可；
//! - **前端链路**：`ctx` 无能力管理器，父插件（组合容器）本身就是根。
//!
//! 两条链路取到的是**同一个根**。取不到（无组合容器）时虚拟层降级为**空目录**
//! 而非报错——「系统没有资源」与「资源为空」表现一致，前端与 LLM 都不必特判；
//! 物理层与它无关，照常可用。

pub use super::fs::{normalize_addr, UnifiedFs};
use super::limits::MAX_SEARCH_RESULTS;
use super::response::{VdfsEditResponse, VdfsSearchResult};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_read;

use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    action::Outcome, payload_as, plugin_error_as_vdfs, respond, vdfs_list_items, ActionRequest,
    Plugin, PluginError, PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse,
    PluginPayload, CAPABILITY_VISITOR,
};
use symbio_plugin_api::{VdfsContent, VdfsError, VdfsItem, VdfsResult};

// 变更事件的 `kind` 不自持：取自词表的家 `symbio_plugin_api::event_bus::EVENT_BUS_KIND_VDFS`
// （前端 `subscribe({ kind: 'vdfs' })`，见 004-PROTOCOLS.md §事件总线频道）。

pub(crate) fn protected_roots(ctx: &Arc<dyn PluginInvokeRequest>) -> Vec<PathBuf> {
    symbio_providers::protected_roots(ctx)
}

// ==================== 统一文件系统 ====================

/// 取本次调用的统一文件系统（前端链路入口）。
///
/// - `ctx` 已带能力管理器（LLM 链路）→ 直接用其中的根（`Registry` 收集）；
/// - 否则（前端链路）→ 父插件（组合容器）本身就是根。两条链路拿到的是
///   同一个根实例；都取不到时降级为空目录（见 [`UnifiedFs`] 的虚拟半降级）。
pub async fn resolve_fs(
    parent: Option<&Arc<dyn Plugin>>,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> UnifiedFs {
    let protected_roots = protected_roots(ctx);
    let root = match ctx.get(CAPABILITY_VISITOR) {
        Some(visitor) => symbio_plugin_api::capability_vdfs_root(&*visitor).await,
        None => None,
    };
    UnifiedFs::with_protected_roots(root.or_else(|| parent.cloned()), protected_roots)
}

// ==================== 地址回填（兜底） ====================
//
// 收尾口径（节点自述兜底、条目地址、`ext` / `title`、隐藏过滤、检索阈值）与容器
// 路径共用同一份实现：`symbio_providers::finish_read_response` / `vdfs_item_addr`。
// 本文件不再留第二份——两份必然各漏一份。

// ==================== 详情动作归属 ====================
//
// 详情页动作由节点自述（`schema.actions`）声明；机制默认的「删除」由前端
// `declaredActionsOf` 按 `access.w + deletable` 推导，不在后端注入。
// 动作执行后的后续效果由回执 `data.effects` 或节点 `schema.client_action_effects`
// 决定，前端不认识具体动作语义。

// ==================== 统一分发 ====================

/// vdfs 动作统一分发入口。
///
/// `fs` 是**统一文件系统**（[`resolve_fs`] 的产物）：本层不认识它背后的虚拟层
/// 与物理层，只把地址原样递过去。动作标识从 `ctx.payload_key()` 读——`None`
/// 说明调用方没带动作（不是 vdfs 调用，路由误入），按未知动作拒绝。
pub async fn handle(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    match ctx.payload_key().as_deref() {
        Some(vdfs_read::Request::ACTION_KEY) => read(fs, addr, ctx).await,
        Some(vdfs_write::Request::ACTION_KEY) => write(fs, addr, ctx).await,
        Some(vdfs_delete::ACTION_KEY) => delete(fs, addr, ctx).await,
        // 本层只实现**资源动作**。其它动作属于地址上的属主插件，由容器按地址
        // 分发——访问层不替任何人代发（那会让它变成路由的中间层）。
        Some(action) => Err(PluginError::NotFound(format!(
            "VDFS 访问层不转发动作 {action}（地址 {addr}）：地址即路由，容器直接分发"
        ))),
        None => Err(PluginError::NotFound(format!(
            "VDFS: 缺少动作标识（地址 {addr}）"
        ))),
    }
}

// 检索入口阈值（`LIST_SEARCH_MIN_ITEMS`）与收尾逻辑住在共享实现
// `symbio_providers::finish_read_response`——直连路径与容器路径共用一份。

/// `vdfs.read` —— **一次调用给齐三面**（自述 / 子项 / 正文）。
///
/// 三个旧动作（`list` / `stat` / `read`）在这里合成一个：实现方按契约的
/// `wants` 规则决定填哪几面，访问层只做它独有的收尾（统一收尾函数）。
/// 回包形状是**唯一**的：`vdfs_read::Response`。
async fn read(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    let addr = normalize_addr(addr)?;
    let with_hidden = ctx
        .payload::<vdfs_read::Request>()
        .map(|r| r.with_hidden)
        .unwrap_or(false);
    let mut r = payload_as::<vdfs_read::Response>(
        fs.call(&addr, ctx).await.map_err(plugin_error_as_vdfs)?,
    )?;
    symbio_providers::finish_read_response(&addr, &mut r, with_hidden);
    respond(&r)
}

async fn write(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    let req: vdfs_write::Request = ctx.payload().unwrap_or_default();
    // 机制级守卫：写入必须携带**内容或建目录意图**（语义级校验归实现方）。
    // 建目录是 `kind = dir` 的载荷，没有正文——它不是「空写入」，不能按
    // 「必须带 text / b64」拒掉。
    if !req.content.is_dir_write() && req.content.text.is_none() && req.content.b64.is_none() {
        return Err(VdfsError::invalid(
            "写入需要 text / b64 之一作为内容，或用 attrs.kind=dir 建目录",
        )
        .into());
    }
    let mut r = payload_as::<vdfs_write::Response>(
        fs.call(addr, ctx).await.map_err(plugin_error_as_vdfs)?,
    )?;
    if r.adr.is_none() {
        r.adr = Some(match r.name.as_deref().filter(|name| !name.is_empty()) {
            Some(name) => symbio_plugin_api::join_addr(addr, name),
            None => addr.to_string(),
        });
    }
    respond(&r)
}

/// `vdfs.delete` —— 成功回统一动作回执。
///
/// 不回传被删地址：那是调用方给的。回包必须是 `action::Outcome`：前端按
/// `ok` / `message` 呈现结果，空载荷会被读成「没有回答」。
async fn delete(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    fs.call(addr, ctx).await?;
    respond(&Outcome {
        ok: true,
        message: "已删除".to_string(),
        data: None,
    })
}

// ==================== 组合操作（edit / search）====================
//
// 实现方只出**原子动作**（`vdfs.read` / `vdfs.write` / `vdfs.delete` + 自有动作）；
// 组合逻辑在访问层**只写一次**——前端协议入口经 [`handle`] 走标准读写，LLM 工具
// 链路（`tools::ToolFs`）直接调用 `edit_via` / `search_via`，任何实现方都无需
// 重复实现这些逻辑。
//
// 注意**移动不在其中**：它不是组合操作而是被整条下线了——理由见
// `symbio_plugin_api::vdfs` 的「没有 `Move`」一节（跨子树时它不是原语，
// 由外层组合才是它的正确位置；当前外层也没提供）。

/// 统一换行符为 `\n`（用于精确替换匹配）
fn normalize_line_endings(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// 探测原文换行符风格（CRLF 优先），替换后恢复原风格
fn find_line_ending_style(content: &str) -> &'static str {
    if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// 编辑 = `read` → 精确替换 → `write` 的组合。
///
/// `fs` + `rel` 由调用方给定（前端链路 = 门面 + 展示地址；工具链路同）；
/// 安全规则（白名单 / 拒符号链接写）经实现方的 read / write 自持生效，
/// 本函数不重复实现。
pub(crate) async fn edit_via(
    fs: &UnifiedFs,
    ctx: &Arc<dyn PluginInvokeRequest>,
    rel: &str,
    old_string: &str,
    new_string: &str,
) -> VdfsResult<VdfsEditResponse> {
    if rel.contains('\0') {
        return Err(VdfsError::invalid("无效路径：不允许 null 字节"));
    }
    if old_string.is_empty() {
        return Err(VdfsError::invalid("old_string 不能为空"));
    }

    let read_sub = ctx.fork();
    // 只要正文那一面：编辑不需要自述，更不需要子项。
    let _ = read_sub.set_payload(vdfs_read::Request {
        parts: Some(vec![vdfs_read::Face::Body]),
        ..Default::default()
    });
    let raw = payload_as::<vdfs_read::Response>(
        fs.call(rel, &read_sub)
            .await
            .map_err(plugin_error_as_vdfs)?,
    )?;
    let Some(raw_content) = raw.body.and_then(|b| b.content.text) else {
        return Err(VdfsError::invalid("仅支持编辑文本内容（二进制不可编辑）"));
    };

    // 探明原文换行符风格，规范化后做精确匹配，写回时恢复
    let line_ending = find_line_ending_style(&raw_content);
    let content = normalize_line_endings(&raw_content);
    let old_normalized = normalize_line_endings(old_string);
    let new_normalized = normalize_line_endings(new_string);

    if old_normalized == new_normalized {
        return Ok(VdfsEditResponse {
            replaced: 0,
            message: Some(format!("已检查 {rel}：内容已为最新，无需修改")),
        });
    }

    let match_count = content.matches(&old_normalized).count();
    if match_count == 0 {
        // 安全截断：取前 200 字节内的最后合法字符边界作为上下文
        let context_end = raw_content
            .char_indices()
            .map(|(idx, _)| idx)
            .rfind(|&idx| idx <= 200)
            .unwrap_or(0);
        let context = &raw_content[..context_end];
        return Err(VdfsError::invalid(format!(
            "未找到 old_string 在文件 '{rel}' 中。文件前 {context_end} 字节上下文: {context:?}"
        )));
    }
    if match_count > 1 {
        return Err(VdfsError::invalid(format!(
            "old_string 在文件 '{rel}' 中匹配 {match_count} 次；必须精确匹配一次"
        )));
    }

    let new_content = content.replacen(&old_normalized, &new_normalized, 1);
    let final_content = if line_ending == "\r\n" {
        new_content.replace('\n', "\r\n")
    } else {
        new_content
    };
    let size = final_content.len();

    let write_sub = ctx.fork();
    let _ = write_sub.set_payload(vdfs_write::Request {
        content: VdfsContent::text(final_content),
    });
    fs.call(rel, &write_sub)
        .await
        .map_err(plugin_error_as_vdfs)?;

    Ok(VdfsEditResponse {
        replaced: 1,
        message: Some(format!("已编辑 {rel}：替换了 1 处（{size} 字节）")),
    })
}

/// 单次搜索返回上限（唯一 owner 在 `limits`，`receipt` 的复核截断共用同一数值）。
/// 对 `dir` 发一次 list 子调用（发现开关关：导航口径，隐藏条目不出现）。
async fn list_children(
    fs: &UnifiedFs,
    ctx: &Arc<dyn PluginInvokeRequest>,
    dir: &str,
) -> VdfsResult<Vec<VdfsItem>> {
    let sub = ctx.fork();
    let _ = sub.set_payload(vdfs_read::Request {
        parts: Some(vec![vdfs_read::Face::Children]),
        ..Default::default()
    });
    vdfs_list_items(fs.call(dir, &sub).await.map_err(plugin_error_as_vdfs)?)
}

/// 文件名 Glob 搜索 = 递归 `list` + 模式过滤的组合。
///
/// 沿 list 子调用下钻（`t` 位控制、单分支失败跳过），对每个普通文件做
/// Glob 匹配；实现方的安全规则（访问位、路径守卫）经 list 自持生效。
///
/// `base` 为搜索基地址（空 = 工作目录根）。**模式相对于 `base`**，**结果与 `base`
/// 同坐标系**（即返回可直接再次寻址的完整地址）——两条链路、虚拟层与物理层都是
/// 这一条规则，因此 `*.rs` 在 `vap://agent` 下与在 `src` 下含义一致。
pub(crate) async fn search_via(
    fs: &UnifiedFs,
    ctx: &Arc<dyn PluginInvokeRequest>,
    base: &str,
    glob: &str,
) -> VdfsResult<VdfsSearchResult> {
    if glob.starts_with('/') || glob.starts_with('\\') {
        return Err(VdfsError::invalid(
            "不允许使用绝对路径。请使用相对 Glob 模式。",
        ));
    }
    // 与物理层、shell 策略共用同一条规则（按段判定，与分隔符无关）：
    // 原先的 `contains("../") || contains("..\\") || == ".."` 会放过 `a/..`
    // 这种 `..` 收尾的写法——三处各写一份，就必然三处各漏一处。
    if symbio_plugin_api::vdfs_has_parent_segment(glob) {
        return Err(VdfsError::invalid(
            "不允许在 Glob 模式中使用路径遍历 ('..')。",
        ));
    }
    let pat = glob::Pattern::new(glob)
        .map_err(|e| VdfsError::invalid(format!("无效的 Glob 模式：{e}")))?;

    let base_dir = base.trim_end_matches('/').to_string();
    let mut results: Vec<String> = Vec::new();
    let mut truncated = false;
    let mut queue: VecDeque<String> = VecDeque::new();
    queue.push_back(base.to_string());

    while let Some(dir) = queue.pop_front() {
        // 单分支失败降级：不让一棵子树拖垮整个搜索
        let children = match list_children(fs, ctx, &dir).await {
            Ok(c) => c,
            Err(e) => {
                symbio_plugin_api::plugin_warn!(
                    "vdfs",
                    "vdfs_search: 列出 {dir} 失败，已跳过: {e}"
                );
                continue;
            }
        };
        // 子地址 = 父目录 + 子名（父段的绝对锚点随之带走）；
        // 实现方显式给了地址的条目（如设置页条目指向别的挂载点）用它给的那个。
        for child in children {
            let child_addr = symbio_providers::vdfs_item_addr(&dir, &child);
            // 匹配用「相对 base 的地址」，收集用完整地址
            let rel = child_addr
                .strip_prefix(base_dir.as_str())
                .map(|s| s.trim_start_matches('/'))
                .unwrap_or(child_addr.as_str());
            if !child.node.is_dir() && pat.matches(rel) {
                results.push(child_addr.clone());
                if results.len() >= MAX_SEARCH_RESULTS {
                    truncated = true;
                    break;
                }
            }
            if child.node.access.traverse {
                queue.push_back(child_addr);
            }
        }
        if truncated {
            break;
        }
    }
    results.sort();
    Ok(VdfsSearchResult { results, truncated })
}

#[cfg(test)]
#[path = "actions.test.rs"]
mod tests;
