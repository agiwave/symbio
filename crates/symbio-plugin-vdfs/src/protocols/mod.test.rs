//! 协议层判据：分类只能有一个答案，且 URL 必须早于路径规范化。

use super::AddressKind;

#[test]
fn urls_are_classified_before_path_normalization() {
    // `//` 与 query / fragment 对 URL 有意义，不能被 VDFS 路径规则折叠或拒绝。
    assert_eq!(
        AddressKind::classify("https://example.com/a?x=..&y=1#f").unwrap(),
        AddressKind::Http("https://example.com/a?x=..&y=1#f".to_string())
    );
    assert_eq!(
        AddressKind::classify("HTTP://Example.com/A").unwrap(),
        AddressKind::Http("HTTP://Example.com/A".to_string())
    );
}

#[test]
fn vap_and_local_addresses_keep_their_existing_shape() {
    assert_eq!(
        AddressKind::classify("vap://").unwrap(),
        AddressKind::Vap(String::new())
    );
    assert_eq!(
        AddressKind::classify("VAP://Agent/A").unwrap(),
        AddressKind::Vap("Agent/A".to_string())
    );
    assert_eq!(
        AddressKind::classify("README.md").unwrap(),
        AddressKind::Local("README.md".to_string())
    );
    // 单斜杠不是方案形态；锚点地址也不是虚拟地址
    assert_eq!(
        AddressKind::classify("vap:/agent").unwrap(),
        AddressKind::Local("vap:/agent".to_string())
    );
    assert_eq!(
        AddressKind::classify("/vap://x").unwrap(),
        AddressKind::Local("/vap:/x".to_string())
    );
}

#[test]
fn parent_traversal_is_still_rejected_for_non_url_addresses() {
    assert!(AddressKind::classify("../secret").is_err());
}
