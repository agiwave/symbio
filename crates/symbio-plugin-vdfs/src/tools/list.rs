//! 目录条目的投影 —— 合并后 `vdfs_read` 的 `children` 面。
//!
//! 没有独立的 `vdfs_list` 工具了：列目录是「读一个地址」的一面，与 `node`（自述）、
//! `body`（正文）同属**一次调用**。模型因此不必先猜一个地址是文件还是目录——
//! 那正是两次往返的来源。
//!
//! 本模块只剩**呈现**：挑字段、按名称 glob 忽略、目录优先排序、截断与回执账目。
//! 三条判据都来自实跑观察，不是设想：
//! 1. **目录在前**——provider 的 list 已按「目录优先、名升序」排好，这里再排一次，
//!    因为合并后 children 来自不同 provider 的实现，不能指望排序口径一致。
//! 2. **回执只在讲数组讲不出的事时说话**——空目录报「空」；截断报总数（实测智能体
//!    cli1a175d1ea440：输出 28 条，模型只复述了前 17 条，然后宣布剩下的「是第二层」，
//!    条数写在回执上它就知道自己该说几个）。未截断的非空目录**不报计数**——那是数组
//!    的机械复述，信息量为零，省略它把上下文留给真正的数据。
//! 3. **一行说明、能力与契约面名**——`description` 压成一行并截断（发现线索，不是文档），
//!    `access` 给能力位（`r`/`w`/`l`/`t`，模型据此决定能改哪些项，不必盲试），
//!    `contract` 只报**有哪几面**，绝不内联正文：children 是最热路径，
//!    把最贵的字节放在这里会稀释模型对当前任务的注意力。

use crate::limits::MAX_CHILDREN_ENTRIES;
use serde_json::{json, Value};
use symbio_plugin_api::{VdfsItem, VdfsNode};

/// 条目**一行说明**的字符上限。
///
/// 80 是「一眼读完、不换行」的经验值：再长模型也会跳过，只是白付字节。
/// 完整说明仍可通过 `vdfs_read` 的 `node.description` 读到。
pub(crate) const DESC_MAX_CHARS: usize = 80;

/// 节点 → 列表条目（**只挑模型要看的字段**）。
///
/// 单独成函数是为了能直接喂一个构造好的节点去测：走真实磁盘的用例只能造出
/// 「没有 description / contract」的物理节点，回显逻辑在那里永远测不到。
///
/// 能力（`access`）必须在这里给：规范的不变量是「能力只认访问位」，而列目录是
/// 模型最省的一次调用——少了它，模型只能对每一项盲试 `vdfs_write` / `vdfs_delete`
/// 才知道能不能改。`title` 只在**与 `name` 不同**时出现（名字是寻址用的路径段，
/// 标题是给人看的展示名；相同的节点不重复占一个键）。`deletable` 只报否定值
/// （与节点线格式同一口径：缺省为真，不占线）。
pub(crate) fn entry_of(n: &VdfsNode) -> Value {
    let mut entry = json!({
        "name": n.name,
        "type": if n.is_dir() { "directory" } else { "file" },
        "access": n.access,
        "size": n.size.unwrap_or(0),
        "modified": n.updated_at.unwrap_or(0),
    });
    // 展示名：与路径段不同才带（如智能体 `name = id`、`title = 名称`）。
    if !n.title.is_empty() && n.title != n.name {
        entry["title"] = json!(n.title);
    }
    if !n.deletable {
        entry["deletable"] = json!(false);
    }
    // 状态标签是机器字段，不塞进 description：装配失败 / 已停用这类判断此前只能
    // 从一句中文里读出来，不同节点的措辞还不一致。给了字段，消费者就按值判断。
    if let Some(tags) = n.attributes.get("meta_tags").filter(|v| v.is_array()) {
        if !tags.as_array().is_some_and(Vec::is_empty) {
            entry["meta_tags"] = tags.clone();
        }
    }
    // 一行说明：模型列一次目录就知道每一项是干什么的，不必逐项再读。
    if let Some(desc) = n
        .description
        .as_deref()
        .and_then(|d| one_line(d, DESC_MAX_CHARS))
    {
        entry["description"] = json!(desc);
    }
    // 契约**只报有哪几面**，绝不内联正文。
    if let Some(contract) = n.schema_contract() {
        let mut faces: Vec<&str> = Vec::new();
        for key in ["own", "body", "children"] {
            if contract.get(key).is_some() && !contract[key].is_null() {
                faces.push(key);
            }
        }
        if !faces.is_empty() {
            entry["contract"] = json!(faces);
        }
    }
    entry
}

/// 把说明压成一行并截断（超长补省略号）。
///
/// 压平换行是必需的一步：目录说明常写成多行小段，原样带进列表会让「一行一个
/// 条目」的结构在读的时候散架。
fn one_line(text: &str, max_chars: usize) -> Option<String> {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    let total = flat.chars().count();
    let mut out: String = flat.chars().take(max_chars).collect();
    if total > max_chars {
        out.push('…');
    }
    Some(out)
}

/// 条目集合 → `children` 面的三个输出：条目、是否截断、回执账目。
///
/// `shown` 是回执里印的地址写法：工作目录根印成 `.`——`/` 已经是文件系统的
/// 绝对锚点，把空地址显示成 `/` 会让模型下一次照着它去列磁盘根。
pub(crate) fn children_of(
    items: Vec<VdfsItem>,
    ignore_globs: &[glob::Pattern],
    shown: &str,
) -> (Vec<Value>, bool, String) {
    let mut entries: Vec<Value> = Vec::new();
    for it in items {
        let n = &it.node;
        if ignore_globs.iter().any(|g| g.matches(&n.name)) {
            continue;
        }
        entries.push(entry_of(n));
        if entries.len() >= MAX_CHILDREN_ENTRIES {
            break;
        }
    }

    // 目录在前、文件在后，各自按名称排序。判据是 `type` 字符串字典序的反面：
    // 这里**显式比布尔**，不靠 "directory" < "file" 这种字面量巧合——一旦呈现
    // 形状改名，排序会静默反向。
    let is_dir = |e: &Value| e["type"].as_str() == Some("directory");
    entries.sort_by(|a, b| {
        is_dir(b).cmp(&is_dir(a)).then_with(|| {
            a["name"]
                .as_str()
                .unwrap_or("")
                .cmp(b["name"].as_str().unwrap_or(""))
        })
    });

    let truncated = entries.len() >= MAX_CHILDREN_ENTRIES;
    // 回执只在 children 面**讲 children 数组讲不出来的事**：
    // - 空目录：一句说明，否则读者分不清「空」还是「漏读」；
    // - 截断（条目达上限）：报总数，弱模型据此知道「还有多少没列出来」，不会把
    //   已列条目误当成全部（实测 cli1a175d1ea440：28 条只复述前 17 条）。
    // 未截断的非空目录**不报计数**——那是数组的机械复述，信息量为零，省略它把
    // 上下文留给真正的数据。LLM 工具不传窗口参数，故本层截断是唯一截断来源。
    let message = if entries.is_empty() {
        format!("目录 '{shown}' 为空或无可列举条目。")
    } else if truncated {
        let dirs = entries.iter().filter(|e| is_dir(e)).count();
        let files = entries.len() - dirs;
        format!(
            "条目已达上限，仅列前 {} 个（{dirs} 个目录 + {files} 个文件），还有更多。",
            entries.len()
        )
    } else {
        String::new()
    };
    (entries, truncated, message)
}

#[cfg(test)]
#[path = "list.test.rs"]
mod tests;
