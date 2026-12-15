//! `children` 面投影的结果形状契约。
//!
//! 这里测的是**纯投影**（`entry_of` / `children_of`），不经过文件系统：合并后
//! 列目录不再是独立工具，走磁盘的用例在 `read.test.rs` 里覆盖「一次调用拿齐」，
//! 本文件只钉形状。三条判据都来自实跑观察，不是设想：
//! 1. **目录在前**——`ToolFs::list` 本就按「目录优先、名升序」排好，这里再排一次
//!    （合并后 children 来自不同 provider 的实现，不能指望排序口径一致）。
//!    此前那一次比较器写反（`tb.cmp(ta)`），线上输出一直是**文件在前**，而注释与
//!    工具描述都写着目录在前；没有用例锁形状，反向排序发了很久没人发现。
//! 2. **回执只在讲数组讲不出的事时说话**——空目录报「空」；截断报总数（实测智能体
//!    cli1a175d1ea440：输出 28 条、文件排在前的那一段先被读完，模型只复述了前 17 条，
//!    然后宣布剩下的「是第二层」，条数写在回执上它就知道自己该说几个）。未截断的非空
//!    目录**不报计数**——那是数组的机械复述，信息量为零。
//! 3. **只报面名，绝不内联契约**——`children` 是最热路径；契约正文由
//!    `node.schema.contract` 那一层给（内联或 `$ref`），模型真要用时再读。

use super::*;

use serde_json::json;
use symbio_plugin_api::{VdfsAccess, VdfsItem, VdfsNode};

fn item(name: &str) -> VdfsItem {
    VdfsItem::new(VdfsNode::file(name, name, VdfsAccess::READ))
}

fn dir_item(name: &str) -> VdfsItem {
    VdfsItem::new(VdfsNode::dir(name, name, VdfsAccess::LIST))
}

fn names_of(entries: &[Value]) -> Vec<&str> {
    entries
        .iter()
        .map(|e| e["name"].as_str().unwrap_or_default())
        .collect()
}

/// 目录排在文件之前，各自按名称升序；未截断时 `message` 为空（计数是数组的机械
/// 复述，不占回执字段）。
///
/// 输入故意**文件在前、且名序混乱**：投影自己负责重排，不能依赖上游顺手排好。
#[test]
fn directories_come_first_and_an_untruncated_receipt_says_nothing() {
    let items = vec![
        item("README.md"),
        item("Cargo.toml"),
        dir_item("src"),
        item("LICENSE"),
        dir_item("docs"),
    ];
    let (entries, truncated, message) = children_of(items, &[], ".");
    assert_eq!(
        names_of(&entries),
        vec!["docs", "src", "Cargo.toml", "LICENSE", "README.md"],
        "目录必须在前（名升序），文件在后（名升序）"
    );
    assert!(!truncated);
    assert!(
        message.is_empty(),
        "未截断时不报计数，把上下文留给数据（实际: {message}）"
    );
}

/// `ignore` 按名称 glob 过滤（过滤发生在排序之前）；未截断时 `message` 为空。
#[test]
fn ignore_glob_filters_entries() {
    let items = vec![
        dir_item("docs"),
        dir_item("src"),
        item("Cargo.toml"),
        item("LICENSE"),
        item("README.md"),
    ];
    let globs: Vec<glob::Pattern> = ["*.toml", "src"]
        .iter()
        .map(|p| glob::Pattern::new(p).unwrap())
        .collect();
    let (entries, _, message) = children_of(items, &globs, ".");
    assert_eq!(
        names_of(&entries),
        vec!["docs", "LICENSE", "README.md"],
        "被 ignore 命中的目录与文件都不该出现"
    );
    assert!(message.is_empty(), "未截断时不报计数（实际: {message}）");
}

/// 空目录要**明说为空**，不能只给一个空数组让模型自己解读。
#[test]
fn an_empty_directory_says_so_in_the_receipt() {
    let (entries, _, message) = children_of(vec![], &[], "vap://agent/main");
    assert!(entries.is_empty());
    assert!(
        message.contains("vap://agent/main") && message.contains("空"),
        "回执要点名地址并说明为空：{message}"
    );
}

/// 条目回显**自述与契约面名**，但绝不内联契约正文。
///
/// 三层 token 策略的中间一层：`children` 是最热路径，只报「有这个面」；
/// 契约正文由 `node.schema.contract` 给（内联或 `$ref`），模型真要用时再读。
#[test]
fn entries_carry_description_and_contract_faces_without_inlining() {
    let node = VdfsNode::dir("todo", "任务清单", VdfsAccess::LIST)
        .with_description("本智能体的任务清单：一条任务一个文件")
        .with_schema(json!({
            "contract": {
                "own": { "type": "object" },
                "body": { "$ref": "vap://agent/x/todo/_schema", "bytes": 1234 },
                "children": { "type": "object" }
            }
        }));
    let e = entry_of(&node);
    assert_eq!(
        e["description"],
        json!("本智能体的任务清单：一条任务一个文件")
    );
    assert_eq!(e["contract"], json!(["own", "body", "children"]));
    let text = e.to_string();
    assert!(
        !text.contains("$ref"),
        "children 面不内联契约，哪怕它是引用：{text}"
    );
    assert!(!text.contains("1234"), "体积数字也只属 node 那一层：{text}");
}

/// 说明压成一行并截断：换行会让「一行一个条目」的结构在读的时候散架。
#[test]
fn a_multiline_description_is_flattened_and_clipped() {
    let long = format!("第一行\n第二行 {}", "长".repeat(200));
    let node = VdfsNode::dir("d", "d", VdfsAccess::LIST).with_description(long);
    let e = entry_of(&node);
    let d = e["description"].as_str().expect("要有说明");
    assert!(!d.contains('\n'), "换行必须压平");
    assert!(d.chars().count() <= DESC_MAX_CHARS + 1, "超长要截断：{d}");
    assert!(d.ends_with('…'), "截断要留省略号：{d}");
}

/// 没有自述 / 没有契约的节点：两个键都不出现（不是空值）。
#[test]
fn a_plain_node_gains_no_empty_keys() {
    let e = entry_of(&VdfsNode::file("a", "a", VdfsAccess::READ));
    assert!(e.get("description").is_none());
    assert!(e.get("contract").is_none());
    assert!(e.get("title").is_none(), "标题与名字相同不重复占键");
    assert!(e.get("deletable").is_none(), "缺省可删不占线");
    assert!(e.get("meta_tags").is_none(), "没有状态标签不占线");
}

/// 条目必须带**能力位**与**展示名**：模型列一次目录就知道每一项能不能改、
/// 叫什么名字，不必逐项盲试或再读一遍节点。
#[test]
fn entries_carry_capability_and_display_title() {
    let node =
        VdfsNode::file("abc123", "我的智能体", VdfsAccess::READ_WRITE).with_description("摘要");
    let e = entry_of(&node);
    assert_eq!(e["name"], json!("abc123"), "name 始终是寻址用的路径段");
    assert_eq!(e["access"], json!("rw"), "能力只认访问位，必须随条目给");
    assert_eq!(e["title"], json!("我的智能体"), "标题与名字不同才带");

    // 单例资源（可写但不可删）：只在否定时显式报出，别让模型盲试删除。
    let singleton = VdfsNode::file("table", "任务表", VdfsAccess::READ_WRITE).undeletable();
    let e = entry_of(&singleton);
    assert_eq!(e["access"], json!("rw"));
    assert_eq!(e["deletable"], json!(false));
}

/// 状态标签必须是机器字段：装配失败 / 已停用不能只藏在一句中文描述里。
#[test]
fn entries_carry_status_tags_as_data() {
    let mut node = VdfsNode::file("hook", "钩子", VdfsAccess::READ_WRITE)
        .with_description("挂载钩子；装配失败：工厂未注册");
    node.attributes
        .insert("meta_tags".into(), json!(["已启用", "装配失败"]));
    let e = entry_of(&node);
    assert_eq!(e["meta_tags"], json!(["已启用", "装配失败"]));
}

/// 超过上限即截断，且 `truncated` 与 `MAX_CHILDREN_ENTRIES` 一致（不静默截断）；
/// 截断时 `message` 报总数——弱模型据此知道还有多少没列出来，不会把已列条目当成全部。
#[test]
fn the_entry_cap_is_reported_rather_than_silently_applied() {
    let items: Vec<VdfsItem> = (0..MAX_CHILDREN_ENTRIES + 1)
        .map(|i| item(&format!("f{i}")))
        .collect();
    let (entries, truncated, message) = children_of(items, &[], ".");
    assert_eq!(entries.len(), MAX_CHILDREN_ENTRIES);
    assert!(truncated, "达到上限必须让模型知道还有条目没显示");
    assert!(
        message.contains(&MAX_CHILDREN_ENTRIES.to_string()) && message.contains("还有更多"),
        "截断时回执要报总数并说明还有更多（实际: {message}）"
    );
}
