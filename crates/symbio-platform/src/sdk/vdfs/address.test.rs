//! `crates/symbio-platform/src/sdk/vdfs/address.rs` 的单元测试 —— 拆自源码末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;

/// 拼接规则：单级 / 多级 / 两边多余分隔符 / 无父可接
#[test]
fn join_addr_normalizes_both_sides() {
    assert_eq!(join_addr("@root", ""), "@root");
    assert_eq!(join_addr("@root/", "/"), "@root");
    assert_eq!(
        join_addr("@root/agent", "abc/MEMORY.md"),
        "@root/agent/abc/MEMORY.md"
    );
    assert_eq!(join_addr("@root/agent/", "/abc/"), "@root/agent/abc");
    assert_eq!(join_addr("", "agent/x"), "agent/x");
    assert_eq!(join_addr("  ", "agent/x"), "agent/x");
}

/// 方案形态的根（`<scheme>://`，与 `http://` / `file://` 同类）：`//` 属于根名。
#[test]
fn join_addr_keeps_the_scheme_prefix() {
    assert_eq!(join_addr("xs://", "agent"), "xs://agent");
    assert_eq!(join_addr("xs://", ""), "xs://");
    assert_eq!(join_addr("xs://agent", "/abc"), "xs://agent/abc");
    assert_eq!(join_addr("xs://agent/", "abc/"), "xs://agent/abc");
    // 单字母方案不认：`C://foo` 是盘符路径（`C:/foo`）
    assert_eq!(join_addr("C://docs", "a.md"), "c:/docs/a.md");
    assert_eq!(join_addr("XS://Agent", "/A"), "xs://Agent/A");
    assert_eq!(join_addr("1://", "agent"), "1:/agent");
}

/// 父地址首部的 `/` 是绝对锚点，必须被子地址带走
///
/// 折叠掉它，从 `/docs` 出发的一次遍历就交出不带锚点的相对写法——绝对子树被读成
/// 了工作目录下的影子树，而且每一步都「成功」。
#[test]
fn join_addr_carries_the_absolute_anchor() {
    assert_eq!(join_addr("/", "docs"), "/docs");
    assert_eq!(join_addr("/docs", "a.md"), "/docs/a.md");
    assert_eq!(join_addr("/docs/", "a.md"), "/docs/a.md");
    assert_eq!(join_addr("/", ""), "/");
    assert_eq!(join_addr("//srv/share", "a.md"), "//srv/share/a.md");
    assert_eq!(join_addr("D:/tmp", "a.txt"), "d:/tmp/a.txt");
}

#[test]
fn vap_scheme_is_stripped_only_when_present() {
    assert_eq!(
        strip_vap_scheme(&crate::sdk::vdfs::join_addr(
            crate::sdk::vdfs::address::VAP_SCHEME,
            "agent/assistant"
        )),
        "agent/assistant"
    );
    assert_eq!(strip_vap_scheme("/VAP://agent"), "agent");
    assert_eq!(strip_vap_scheme("agent/assistant"), "agent/assistant");
    assert_eq!(strip_vap_scheme("/docs"), "docs");
}
