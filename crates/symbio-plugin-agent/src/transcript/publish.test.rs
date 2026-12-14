//! `attributed`（落库补身份的唯一执行点）的判据。

use super::*;

/// 未标身份的节点回落到本智能体主体；**已带主体的一律不覆盖**——
/// 覆盖转播进来的别的智能体 / 子智能体的消息就是串主体。
#[test]
fn attributed_fills_unmarked_and_never_overwrites() {
    use symbio_platform::kernel::chat::principal::Principal;
    let base = || cm::ChatNode {
        id: uuid::Uuid::new_v4().to_string(),
        ..Default::default()
    };
    let main = symbio_platform::sdk::authz::PRINCIPAL_MAIN;
    let of = |m: cm::ChatNode| attributed(m, main).principal.map(|p| p.principal_adr);

    // 未标身份 ⇒ 本智能体主体。
    assert_eq!(of(base()), Some(main.to_string()));

    // 已带主体 ⇒ 原样交还（转播的身份优先，这是「不串主体」的写侧那一半）。
    let mut relayed = base();
    relayed.principal = Some(Principal::from_adr(symbio_platform::vap_addr!(
        "agent/reviewer"
    )));
    assert_eq!(
        of(relayed),
        Some(
            symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/reviewer")
                .to_string()
        ),
        "不得把子智能体的发言改成本智能体主体"
    );

    // 换个智能体主体，未标身份仍回落到该主体。
    let user = base();
    assert_eq!(
        attributed(user, symbio_platform::vap_addr!("agent/reviewer"))
            .principal
            .map(|p| p.principal_adr),
        Some(symbio_platform::vap_addr!("agent/reviewer").to_string())
    );
}
