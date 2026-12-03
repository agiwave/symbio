//! 相对地址 ↔ 绝对地址：**当前父地址**与它的唯一来源
//!
//! ## 相对地址是常态，绝对地址是例外
//!
//! vdfs 动作处理方收到的地址
//! 一律是**自身子树内的相对地址**（`""` = 自身根）——绝大多数访问只跟相对地址
//! 打交道，从不需要知道自己在地址空间里的绝对位置。只有少数**协议级**场合需要
//! 全局地址：提示词里印给模型的可编辑地址、错误信息里给用户指路等。
//! 本模块只服务这些场合。
//!
//! ## 绝对地址怎么来：一层层往下传，不写死、不问全局
//!
//! ```text
//! crates/symbio-plugin-vdfs  ──静态声明根名──▶ AddrRootDecl（编译期随二进制生效）
//! composite     ──装配子插件时──▶ 当前父地址 = join(根名, 子插件名)，经 ctx 传递
//! 子插件        ──存下父地址────▶ 绝对地址 = join(父地址, 相对地址)，本地纯数据操作
//! ```
//!
//! - 根名是**方案形态**（`<scheme>://`，与 `http://` / `file://` 同类），字面量**只在
//!   vdfs 插件内**（`crates/symbio-plugin-vdfs/src/fs.rs`），它经
//!   [`AddrRootDecl`] 静态声明——早于任何插件实例构造，容器转发时即可读取；
//! - 当前父地址是**上下文数据**（`VDFS_PARENT_ADDR`）：父插件把请求转发给子
//!   插件时改写它，与 `WORKDIR` / `AGENT_ID` 同类；
//! - 拼接规则全项目只有一份：`join_addr`；带上下文的封装入口是
//!   `absolute_addr`。
//!
//! ## 没有声明时怎么办
//!
//! `declared_addr_root` 返回 `None`（构建里没有 vdfs 插件），容器传给子插件
//! 的父地址退化为裸槽名，绝对地址随之退化为根相对地址——可诊断的降级，
//! 不是错误：整个虚拟资源面本就不存在。

use std::sync::Arc;

use crate::kernel::plugin::{PluginInvokeRequest, PluginInvokeRequestExt};
use crate::sdk::keys::VDFS_PARENT_ADDR;

/// 地址空间根的**静态声明** —— 由 vdfs 插件提交（`inventory::submit!`）。
///
/// 根名是 vdfs 插件的挂载规则，字面量只存在于那个插件里；静态声明使它在
/// **任何插件实例构造之前**就可用（容器装配子插件时要用），同时不引入
/// 「容器认识 vdfs」的依赖——容器只认本类型，不认识任何具体插件。
pub struct AddrRootDecl(pub &'static str);

inventory::collect!(AddrRootDecl);

/// 已声明的地址空间根名；构建里没有 vdfs 插件时为 `None`。
///
/// 归一化（去首尾空白与分隔符）在此一次完成：声明方给带尾部 `/` 的形态
/// 与裸名都是同一个根。本模块（core）对具体名字零知识——它由 vdfs 插件
/// 声明，字面量只存在于那个插件里。
pub fn declared_addr_root() -> Option<&'static str> {
    inventory::iter::<AddrRootDecl>().next().map(|d| {
        let root = d.0.trim();
        // 方案形态的根（`<scheme>://`）：尾部的 `//` 是方案分隔，不是可折叠的分隔符。
        if root.ends_with("://") {
            root
        } else {
            root.trim_end_matches('/')
        }
    })
}

/// 地址是否落在**已声明的地址空间根**之下（含根自身）。
///
/// 根可以是路径段（`@root`）或方案前缀（`<scheme>://`）：前者要求段边界，后者只需
/// 前缀（根名之后直接接相对路径）。没声明根时恒假。caller（如变更投影）用它
/// 区分「虚拟资源」与「工作目录里的真实文件」，不写根名字面量。
pub fn is_virtual_addr(addr: &str) -> bool {
    let Some(root) = declared_addr_root() else {
        return false;
    };
    if addr == root {
        return true;
    }
    match addr.strip_prefix(root) {
        // 方案根：`<scheme>://agent` 在 `<scheme>://` 之下（`//` 已属于根名）。
        Some(rest) => root.ends_with("://") || rest.starts_with('/'),
        None => false,
    }
}

/// 纯核：`join_addr(parent, rel)` —— 把相对地址接到父地址上，拼出绝对地址。
///
/// - `join_addr("@root/agent", "abc/MEMORY.md")` → `@root/agent/abc/MEMORY.md`
/// - `join_addr("<scheme>://", "agent")` → `<scheme>://agent`（方案根的 `//` 属于根名）
/// - `join_addr("agent", "x")` → `agent/x`（父地址本身也可以是相对的）
/// - `join_addr("", "x")` → `x`（无父可接：原样返回相对地址，见模块文档的降级说明）
/// - `join_addr("/", "docs")` → `/docs`（**父地址的绝对锚点必须带走**：从 `/docs`
///   出发的遍历若交出相对子地址，绝对子树就被列成了工作目录下的影子树——见
///   ）
pub fn join_addr(parent: &str, rel: &str) -> String {
    let parent = parent.trim();
    let rel = rel.trim();
    // 方案形态的父地址（`<scheme>://…`）：`//` 是方案分隔，不是可折叠的空段，
    // 根名之后直接接相对路径（`<scheme>://` + `agent` → `<scheme>://agent`）——与
    // `http://` / `file://` 的地址形态一致。
    if let Some(scheme_end) = parent.find("://") {
        let (scheme, rest) = parent.split_at(scheme_end + 3);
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

/// **转发跳的改写规则**：把当前父地址往下一级。
///
/// `current` 是转发方自己拿到的当前父地址——嵌套转发时已有值（往它下面接）；
/// 顶层为空，落到静态声明的根。`name` 是本级挂载名（子插件名 / 目录名）。
/// 规则全项目只有一份：容器的请求转发、能力收集与 vdfs 协议派发共用。
pub fn descend_addr(current: &str, name: &str) -> String {
    let base = if current.trim().is_empty() {
        declared_addr_root().unwrap_or("")
    } else {
        current
    };
    join_addr(base, name)
}

/// **插件侧的封装入口**：上下文父地址 + 相对地址 → 绝对地址。
///
/// 只在少数协议级场合调用（提示词里印给模型的可编辑地址、错误信息指路等）；
/// 上下文没有父地址（顶层请求 / 无 vdfs 装配）时退化为根相对地址。
pub fn absolute_addr(ctx: &Arc<dyn PluginInvokeRequest>, rel: &str) -> String {
    join_addr(ctx.get(VDFS_PARENT_ADDR).unwrap_or_default().as_str(), rel)
}

// ==================== 路径判定 ====================
//
// 两个函数是**纯词汇**，已随 VDFS 纯接口住 `crate::kernel::vdfs::path`（ C2b）；
// 这里只做路径与根地址拼接。调用方仍从 `crate::sdk::vdfs::*` / 根出口取用。

#[cfg(test)]
#[path = "address.test.rs"]
mod tests;
