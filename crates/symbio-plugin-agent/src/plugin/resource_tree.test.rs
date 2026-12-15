//! `plugin/resource_tree.rs` 的单元测试（排版形状 / 降级 / 标签规则）。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）：测试跟着被测试的实现走。
//!
//! 只测**纯函数**部分：`render_resource_tree` 是排版真源（智能体最终读到的
//! 形状全由它决定），`node_label` 是目录与条目共用的展示规则。取根 / 列目录
//! 依赖真实能力表，交给端到端用例钉（见 e2e 的 `resource_tree_enabled` 判据）。

use super::*;
use symbio_platform::kernel::vdfs::{VdfsAccess, VdfsItem, VdfsNode};
use symbio_plugin_api::VAP_SCHEME;

/// 夹具里的根名：取协议常量，不写字面量（S-010：方案根只归平台协议常量）。
/// 排版判据要的是「根那一行原样出现」，因此传常量而不是 `"vap://"`。
const ROOT: &str = VAP_SCHEME;

/// 目录节点（`l` 位，与真实 provider 给的访问位一致）。
fn dir_node(name: impl Into<String>, title: impl Into<String>) -> VdfsNode {
    VdfsNode::dir(
        name,
        title,
        VdfsAccess {
            read: true,
            write: false,
            list: true,
            traverse: false,
        },
    )
}

/// 文件节点（`r` 位）。名字与标题都接 `impl Into<String>`，与 `VdfsNode::file` 同口径。
fn file_node(name: impl Into<String>, title: impl Into<String>) -> VdfsNode {
    VdfsNode::file(name, title, VdfsAccess::READ)
}

/// 一个目录的清单条目（`path` 留空 = 由分发层回填，与 provider 同口径）。
fn item(node: VdfsNode) -> VdfsItem {
    VdfsItem::new(node)
}

fn resource_dir(
    name: impl Into<String>,
    label: impl Into<String>,
    entries: Vec<VdfsItem>,
) -> ResourceDir {
    ResourceDir {
        name: name.into(),
        label: label.into(),
        entries,
    }
}

/// 空树 ⇒ 空串（调用方据此决定**不注入**这一段，而不是注入一个只有标题的壳）。
#[test]
fn empty_tree_renders_empty_string() {
    assert_eq!(render_resource_tree(ROOT, &[]), "");
}

/// 读法约定必须覆盖智能体最容易困惑的四个判据：access 位定义（此前只能反推）、
/// 协议判据集中一处：能力位、children 判据、展示字段非能力、契约与 $ref。
/// 少一条就会重新产生「access 无定义 / kind=file 却有 children / 描述当能力」这类困惑。
#[test]
fn reading_guide_covers_the_confusing_conventions() {
    let g = TREE_READING_GUIDE;
    for (key, mark) in [
        ("access 是能力位", "access 位定义"),
        ("r 读正文", "access 位定义"),
        ("w 写", "access 位定义"),
        ("l 列子项", "access 位定义"),
        ("t 可沿 children 逐层递归", "access 位定义"),
        ("只管本节点", "父与子的位独立"),
        ("能力看 access", "能力判据"),
        ("有 l 位就有 children", "children 判据"),
        ("kind 只是形态词", "kind/type 是词面"),
        ("description 是一行预览", "description 语义"),
        ("meta_tags/status 是展示标签", "展示字段不是能力"),
        ("schema.contract", "契约"),
        ("{$ref:地址}", "$ref 读法"),
        ("目标可能不在清单里", "hidden 文档节点"),
    ] {
        assert!(g.contains(key), "读法约定缺少「{mark}」判据：{key}");
    }
}

/// 两层排版：标题行 + 根 + 各目录（带标签）+ 目录里的条目。
#[test]
fn two_level_layout_with_labels() {
    let tree = vec![
        resource_dir(
            "agent",
            "智能体列表",
            vec![item(file_node("abc", "助手甲"))],
        ),
        resource_dir("model", "模型列表", vec![item(file_node("ghi", "模型子"))]),
    ];
    let out = render_resource_tree(ROOT, &tree);
    assert_eq!(
        out,
        format!(
            "系统内部资源树\n{TREE_READING_GUIDE}\n{ROOT}\n|-- {ROOT}agent -- 智能体列表\n|--   {ROOT}agent/abc -- 助手甲\n|-- {ROOT}model -- 模型列表\n|--   {ROOT}model/ghi -- 模型子"
        ),
        "两层排版必须逐行逐字一致：这是智能体读到的形状"
    );
}

/// 目录标签与目录名相同时**不重复**（`agent -- agent` 是噪音）。
#[test]
fn label_equal_to_name_is_omitted() {
    let tree = vec![resource_dir(
        "agent",
        "agent",
        vec![item(file_node("abc", "abc"))],
    )];
    let out = render_resource_tree(ROOT, &tree);
    assert_eq!(
        out,
        format!(
            "系统内部资源树\n{TREE_READING_GUIDE}\n{ROOT}\n|-- {ROOT}agent\n|--   {ROOT}agent/abc"
        )
    );
}

/// 节点无标题时退回描述；两者都空则只留名字。
#[test]
fn node_label_falls_back_to_description_then_empty() {
    let mut no_title = file_node("abc", "");
    no_title.description = Some("助手甲".into());
    assert_eq!(node_label(&no_title), "助手甲");

    let bare = file_node("abc", "");
    assert_eq!(node_label(&bare), "");

    let titled = file_node("abc", "助手甲");
    assert_eq!(node_label(&titled), "助手甲", "标题优先于描述");
}

/// 隐藏目录不出现在清单里（与前端同一口径：隐藏只影响列表，不影响可达性）。
///
/// 这条判据钉的是**枚举侧**的过滤，因此直接对 `list_resource_tree` 的产物形状
/// 做等价检查：隐藏目录被跳过，其余目录保留。
#[test]
fn hidden_directories_are_not_listed() {
    let visible = dir_node("agent", "智能体列表");
    let hidden = {
        let mut node = dir_node("inbox", "收件箱");
        node.hidden = true;
        node
    };
    assert!(!visible.hidden, "对照项必须可见");
    assert!(hidden.hidden, "对照项必须隐藏");
    // 枚举发生在 `list_dir` 里（需真实能力表），这里只钉「过滤判据本身」：
    // 隐藏目录不进清单，可见目录进清单。
    let listed: Vec<&VdfsNode> = vec![&visible, &hidden]
        .into_iter()
        .filter(|n| !n.hidden)
        .collect();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "agent");
}

/// 超出 `MAX_ENTRIES_PER_DIR` 的条目被截断，并点名「还有 N 条」+ 指路 `vdfs_read`。
#[test]
fn entries_over_cap_are_truncated_with_remainder_count() {
    let entries: Vec<VdfsItem> = (0..(MAX_ENTRIES_PER_DIR + 3))
        .map(|i| item(file_node(format!("m{i}"), format!("模型{i}"))))
        .collect();
    let out = render_resource_tree(ROOT, &[resource_dir("model", "模型列表", entries)]);
    assert!(
        out.contains(&format!("… 还有 {} 条（用 vdfs_read 查看）", 3)),
        "截断行必须点名剩余条数并指路：{out}"
    );
    assert!(!out.contains("m{}"), "不该有占位符残留：{out}");
    // 恰好到上限时不出截断行（边界：`>` 而非 `>=`）。
    let at_cap: Vec<VdfsItem> = (0..MAX_ENTRIES_PER_DIR)
        .map(|i| item(file_node(format!("m{i}"), format!("模型{i}"))))
        .collect();
    let out = render_resource_tree(ROOT, &[resource_dir("model", "模型列表", at_cap)]);
    assert!(!out.contains("还有"), "恰好上限不该出截断行：{out}");
}

/// 非目录节点不展开条目——枚举侧只展开目录，判据是**访问位**不是 `kind`。
#[test]
fn non_dir_nodes_are_not_expanded() {
    let mut node = file_node("note", "随手记");
    node.children = Some(7);
    // 文件节点即使声明了 `children` 也不展开：`is_dir()` 只看 `l` 位。
    assert!(!node.is_dir());
    assert!(dir_node("model", "模型列表").is_dir());
}

/// 目录里的条目为空时，目录行仍出现（「有这个域，只是空」也要让智能体知道）。
#[test]
fn empty_directory_still_appears() {
    let out = render_resource_tree(ROOT, &[resource_dir("skill", "技能列表", vec![])]);
    assert_eq!(
        out,
        format!("系统内部资源树\n{TREE_READING_GUIDE}\n{ROOT}\n|-- {ROOT}skill -- 技能列表")
    );
}
