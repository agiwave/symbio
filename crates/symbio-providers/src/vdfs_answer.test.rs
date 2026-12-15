//! 读回包统一收尾的判据：两条入口（直连 / 容器）共用这一份，兜底口径只在这里测一次。

use super::*;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::{VdfsAccess, VdfsItem, VdfsNode};

/// 展示口径地址：根名只从协议常量拼，不写字面量（S-010）。
fn at(rel: &str) -> String {
    symbio_plugin_api::join_addr(VAP_SCHEME, rel)
}

fn file(name: &str) -> VdfsNode {
    VdfsNode::file(name, name, VdfsAccess::READ)
}

fn item(name: &str) -> VdfsItem {
    VdfsItem::new(file(name))
}

fn dir_node(name: &str, title: &str) -> VdfsNode {
    VdfsNode::dir(name, title, VdfsAccess::LIST_TRAVERSE)
}

#[test]
fn fills_item_paths_ext_title_and_sets_search_at_threshold() {
    let mut r = vdfs_read::Response::at("rel", dir_node("", "目录"));
    r.children = Some(vdfs_read::Children::of(
        (0..LIST_SEARCH_MIN_ITEMS)
            .map(|i| item(&format!("f{i}.md")))
            .collect(),
    ));

    finish_read_response(&at("x"), &mut r, false);

    assert_eq!(r.path, at("x"), "回包地址按请求的展示口径重写");
    assert_eq!(r.node.name, "x", "名字留空按地址末段回填，不换节点");
    assert_eq!(r.node.title, "目录", "属主给的标题保留");
    let items = &r.children.as_ref().unwrap().items;
    assert_eq!(items[0].path, at("x/f0.md"));
    assert_eq!(items[0].node.ext.as_deref(), Some("md"));
    assert_eq!(items[0].node.title, "f0.md");
    assert_eq!(r.node.search, Some(true), "达到阈值才给检索入口");
}

#[test]
fn below_threshold_does_not_offer_search() {
    let mut r = vdfs_read::Response::at("x", dir_node("x", "x"));
    r.children = Some(vdfs_read::Children::of(
        (0..LIST_SEARCH_MIN_ITEMS - 1)
            .map(|i| item(&format!("f{i}.md")))
            .collect(),
    ));

    finish_read_response(&at("x"), &mut r, false);
    assert_eq!(r.node.search, Some(false));
}

#[test]
fn provider_search_declaration_wins_over_threshold() {
    let mut on = dir_node("d", "d");
    on.search = Some(true);
    let mut r = vdfs_read::Response::at("d", on);
    r.children = Some(vdfs_read::Children::of(vec![item("a.md")]));
    finish_read_response(&at("d"), &mut r, false);
    assert_eq!(r.node.search, Some(true), "属主显式要求启用时阈值不覆盖");

    let mut off = dir_node("d", "d");
    off.search = Some(false);
    let mut r = vdfs_read::Response::at("d", off);
    r.children = Some(vdfs_read::Children::of(
        (0..LIST_SEARCH_MIN_ITEMS + 2)
            .map(|i| item(&format!("f{i}.md")))
            .collect(),
    ));
    finish_read_response(&at("d"), &mut r, false);
    assert_eq!(r.node.search, Some(false), "属主显式要求关闭时阈值不覆盖");
}

#[test]
fn hidden_children_are_filtered_unless_asked() {
    let visible = item("a.md");
    let mut masked = file("secret.md");
    masked.hidden = true;
    let masked = VdfsItem::new(masked);
    let build = || {
        let mut r = vdfs_read::Response::at("d", dir_node("d", "d"));
        r.children = Some(vdfs_read::Children::of(vec![
            visible.clone(),
            masked.clone(),
        ]));
        r
    };

    let mut nav = build();
    finish_read_response(&at("d"), &mut nav, false);
    assert_eq!(nav.children.as_ref().unwrap().items.len(), 1);
    assert_eq!(nav.children.as_ref().unwrap().items[0].node.name, "a.md");

    let mut discover = build();
    finish_read_response(&at("d"), &mut discover, true);
    assert_eq!(discover.children.as_ref().unwrap().items.len(), 2);
}

#[test]
fn an_empty_node_falls_back_to_a_directory() {
    // 实现方根本没答自述：无 kind、无访问位（`VdfsNode::default()` 会补 `file`，
    // 故这里显式清掉 kind 来模拟真正的空节点）。
    let mut r = vdfs_read::Response::default();
    r.node.kind = String::new();
    finish_read_response(&at("agent/main"), &mut r, false);
    assert_eq!(r.node.name, "main");
    assert!(r.node.is_dir());
    assert_eq!(r.node.title, "main");
    assert_eq!(r.path, at("agent/main"));

    let mut root = vdfs_read::Response::default();
    root.node.kind = String::new();
    finish_read_response(VAP_SCHEME, &mut root, false);
    assert_eq!(root.node.name, ".", "根没有名字，兜底目录节点印成 .");
    assert!(root.node.is_dir());
}

#[test]
fn a_self_described_root_keeps_its_empty_name() {
    let mut r = vdfs_read::Response::at(String::new(), dir_node("", "系统"));
    finish_read_response(VAP_SCHEME, &mut r, false);
    assert_eq!(r.node.name, "", "根没有父，不发明名字");
    assert_eq!(r.node.title, "系统");
    assert_eq!(r.path, VAP_SCHEME);
}

#[test]
fn explicit_item_path_wins_over_derivation() {
    let mut explicit = item("a.md");
    explicit.path = at("other/doc.md");
    assert_eq!(vdfs_item_addr(&at("x"), &explicit), at("other/doc.md"));

    let plain = item("a.md");
    assert_eq!(vdfs_item_addr(&at("x"), &plain), at("x/a.md"));
}
