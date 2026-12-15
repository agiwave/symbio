//! 系统内部资源树 —— 开轮时并入系统提示词的那一段（`resource_tree_enabled` 的产物）。
//!
//! ## 它回答什么问题
//!
//! 「系统里有什么资源、各自在哪」这个问题今天分散在每个插件的自述里。把它们摊进
//! 系统提示词，智能体就能用 `vdfs_read` / `vdfs_write` 直接寻址，
//! 而不必依赖某个专门的工具——**工具数量因此减少**（读技能、读配置、读清单都是
//! 同一组动作，只是地址不同）。
//!
//! ## 形状：两层
//!
//! ```text
//! 系统内部资源树
//! vap://
//! |-- vap://agent -- 智能体列表
//! |--   vap://agent/abc -- 智能体abc
//! |-- vap://model -- 模型列表
//! |--   vap://model/ghi -- 模型ghi
//! ```
//!
//! - **一层** = 根下的各目录（每个目录是一个资源域）；
//! - **两层** = 各目录里的条目。
//!
//! 目录与条目都直接写出可寻址的完整地址，智能体读到后可直接交给
//! `vdfs_read` / `vdfs_write`，不必按层级自行拼接。
//!
//! 只有两层是**有意的**：再往下（智能体内部的转写 / 收件箱）是运行态细节，摊进每一轮
//! 的上下文既贵又无关。要看更深的，智能体用 `vdfs_read` 自己下去看。
//!
//! ## 根从哪来
//!
//! 根插件取自能力表的挂载族（[`capability_vdfs_root`]），**不是**本插件认识的某个
//! 具体插件；根名由 [`declared_addr_root`] 静态声明给出，本文件不持有根名字面量。
//! 目录与条目都按地址发起 `vdfs.read` 子调用取——与智能体自己用的动作完全同一组。
//!
//! ## 降级
//!
//! 取不到根、列不出、解析失败一律**降级为空**（不注入这一段），而不是报错：
//! 「系统里没有资源」与「资源为空」表现一致，开轮不该因为一段可选提示词而失败。

use std::sync::Arc;

use symbio_platform::kernel::capability::Registry;
use symbio_platform::kernel::plugin::{Plugin, PluginError, PluginInvokeRequest};
use symbio_platform::kernel::vdfs::{VdfsItem, VdfsNode};
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::{
    action_call, capability_vdfs_root, declared_addr_root, join_addr, vdfs_list_items, VAP_SCHEME,
};

/// 段标题（提示词里那一段的第一行）。
const TREE_TITLE: &str = "系统内部资源树";

/// 读法约定：紧随标题之后的一小段，教智能体怎么读这棵树。
///
/// 为什么需要它：只给裸地址 + 标题时，智能体只能从取值分布**反推** `access` 位含义、
/// 分不清 `kind`/`type`、把 `description` 当成统一的能力说明（实际是动态摘要），
/// 并误以为「目录 access 只有 l 却带 new_type/delete」是自相矛盾。这些困惑都源于
/// 同一件事——树的**读法**此前只写在设计文档里，没随这棵树一起进上下文。这里用
/// 四行把它讲清：读的是哪棵树，就该带上这棵树的读法。
///
/// 每轮都注入，故只有协议判据、没有案例：一个字段一个含义，能力只认 access；
/// 单个节点的动作看它自己的 `schema.actions` / `new_type`，契约三面的完整读法在
/// `vdfs_read` 工具描述里。
const TREE_READING_GUIDE: &str = "\
读法：access 是能力位——r 读正文 / w 写 / l 列子项 / t 可沿 children 逐层递归（不是一次取全树），只管本节点；\
能力看 access 与 schema.actions/new_type，有 l 位就有 children（kind 只是形态词）。\
description 是一行预览、meta_tags/status 是展示标签，都不代表能力；\
schema.contract 是数据契约（own/children/body；{$ref:地址} 指向另一次 vdfs_read，\
目标可能不在清单里）。";

/// 每个目录最多列几条：一层目录的条目数有限，超出的用 `…` 点名「还有更多」。
///
/// 不设成「不限」是因为这一段每轮都进上下文——一个目录里几百条时，
/// 提示词会被清单撑爆，而智能体真正需要的是「有哪些、去哪儿看」。
const MAX_ENTRIES_PER_DIR: usize = 40;

/// 一个目录的条目（目录名 + 展示标签 + 里面的条目）。
pub(crate) struct ResourceDir {
    /// 目录名（根下的路径段）
    pub name: String,
    /// 展示标签（标题优先，退回描述）
    pub label: String,
    /// 目录里的条目
    pub entries: Vec<VdfsItem>,
}

/// 根下各目录的清单（**两层**：目录 + 目录里的条目）。
///
/// 取不到根 / 列不出 / 解析失败 ⇒ 空 vec（降级，见模块文档）。
pub(crate) async fn list_resource_tree(
    manager: &Arc<dyn Registry>,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> Vec<ResourceDir> {
    let Some(root) = capability_vdfs_root(manager.as_ref()).await else {
        return Vec::new();
    };
    let dirs = match list_dir(&root, ctx, "").await {
        Ok(items) => items,
        Err(_) => return Vec::new(),
    };
    let mut out: Vec<ResourceDir> = Vec::with_capacity(dirs.len());
    for dir in dirs {
        // 隐藏目录不在清单里（与前端同一口径）：它按路径仍可寻址，但不该出现在
        // 「系统里有什么」这一段。
        if dir.node.hidden {
            continue;
        }
        let addr = if dir.path.is_empty() {
            join_addr(&root_addr(), &dir.node.name)
        } else {
            dir.path.clone()
        };
        // 目录列不出来（不可列 / 属主没应答）⇒ 只列目录名，不猜里面有什么。
        // 判据是**访问位**（`is_dir()`），不是 `kind` 的词面——与 VDFS 规范
        // §1 不变量 2「能力只认访问位」同一条。
        let entries = if dir.node.is_dir() {
            list_dir(&root, ctx, &addr).await.unwrap_or_default()
        } else {
            Vec::new()
        };
        out.push(ResourceDir {
            name: dir.node.name.clone(),
            label: node_label(&dir.node),
            entries,
        });
    }
    out
}

/// 把资源树排成提示词里那一段（见模块文档的形状）。
///
/// 空树 ⇒ 空串（调用方据此决定不注入这一段）。
pub(crate) fn render_resource_tree(root: &str, tree: &[ResourceDir]) -> String {
    if tree.is_empty() {
        return String::new();
    }
    let mut out = String::from(TREE_TITLE);
    out.push('\n');
    out.push_str(TREE_READING_GUIDE);
    out.push('\n');
    out.push_str(root);
    for dir in tree {
        let dir_addr = join_addr(root, &dir.name);
        out.push_str("\n|-- ");
        out.push_str(&dir_addr);
        if !dir.label.is_empty() && dir.label != dir.name {
            out.push_str(" -- ");
            out.push_str(&dir.label);
        }
        let shown = dir.entries.len().min(MAX_ENTRIES_PER_DIR);
        for entry in dir.entries.iter().take(shown) {
            let label = node_label(&entry.node);
            out.push_str("\n|--   ");
            out.push_str(&join_addr(&dir_addr, &entry.node.name));
            if !label.is_empty() && label != entry.node.name {
                out.push_str(" -- ");
                out.push_str(&label);
            }
        }
        if dir.entries.len() > shown {
            out.push_str(&format!(
                "\n|--   … 还有 {} 条（用 vdfs_read 查看）",
                dir.entries.len() - shown
            ));
        }
    }
    out
}

/// 地址空间根名（静态声明；构建里没有 vdfs 插件时退化为协议常量）。
///
/// `pub(crate)`：开轮装配那一段也要根名（`round.rs` 的注入点），两处必须同一个
/// 来源——各写一遍就是两份可能漂移的根名，而智能体读到的那一段只该有一个真源。
pub(crate) fn root_addr() -> String {
    declared_addr_root().unwrap_or(VAP_SCHEME).to_string()
}

/// 列一个目录的直接子节点（地址为空 = 根）。
///
/// 回包两种形状都经 [`vdfs_list_items`] 归一（信封 / 裸清单）；错误原样上抛，
/// 由调用方决定降级还是只列目录名。
async fn list_dir(
    root: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    addr: &str,
) -> Result<Vec<VdfsItem>, PluginError> {
    let resp = action_call(root, addr, vdfs_read::Request::children_only(), ctx).await?;
    vdfs_list_items(resp).map_err(|e| PluginError::InternalError(e.to_string()))
}

/// 节点的展示标签：标题优先，退回描述，再退回空。目录与条目共用一条规则。
fn node_label(node: &VdfsNode) -> String {
    if !node.title.trim().is_empty() {
        return node.title.clone();
    }
    node.description.clone().unwrap_or_default()
}

#[cfg(test)]
#[path = "resource_tree.test.rs"]
mod tests;
