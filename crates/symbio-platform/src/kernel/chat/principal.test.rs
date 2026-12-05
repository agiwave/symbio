//! Principal 与 PrincipalKind 的判据钉死。

use super::*;

const SYSTEM_COMPACTOR: &str = crate::vap_addr!("system/compactor");

/// 序列化形态钉死（wire 契约，前端逐字段镜像）：
/// `kind` snake_case、`principal_adr` 原样、`title` 缺省不出现。
#[test]
fn principal_wire_shape_is_three_fields() {
    let p = Principal::new(
        PrincipalKind::Tool,
        crate::sdk::authz::PRINCIPAL_TOOL_VDFS_WRITE,
    )
    .with_title("VDFS 写文件");
    let v = serde_json::to_value(&p).unwrap();
    assert_eq!(
        v,
        serde_json::json!({
            "kind": "tool",
            "principal_adr": crate::sdk::authz::PRINCIPAL_TOOL_VDFS_WRITE,
            "title": "VDFS 写文件",
        })
    );

    let bare = Principal::new(PrincipalKind::Agent, crate::sdk::authz::PRINCIPAL_MAIN);
    let v = serde_json::to_value(&bare).unwrap();
    assert_eq!(
        v,
        serde_json::json!({
            "kind": "agent",
            "principal_adr": crate::sdk::authz::PRINCIPAL_MAIN,
        })
    );
}

/// `PrincipalKind::as_str` 与 serde 序列化**逐字一致**（[chat_node::NodeStatus::as_str] 同款纪律）。
#[test]
fn kind_words_match_serde_names() {
    for (kind, word) in [
        (PrincipalKind::Person, "person"),
        (PrincipalKind::Agent, "agent"),
        (PrincipalKind::Tool, "tool"),
        (PrincipalKind::System, "system"),
    ] {
        assert_eq!(kind.as_str(), word);
        let v = serde_json::to_value(kind).unwrap();
        assert_eq!(
            v,
            serde_json::json!(word),
            "{kind:?} 的 wire 词与 as_str 分叉"
        );
    }
}

/// `is_agent()` 只在 `Agent` 一族为真——kind 层族判据的运行时形态。
#[test]
fn is_agent_covers_only_agent_kind() {
    assert!(PrincipalKind::Agent.is_agent());
    assert!(!PrincipalKind::Person.is_agent());
    assert!(!PrincipalKind::Tool.is_agent());
    assert!(!PrincipalKind::System.is_agent());
}

#[test]
fn from_adr_infers_kind_only_from_complete_vap_addresses() {
    for (adr, kind) in [
        (crate::sdk::authz::PRINCIPAL_MAIN, PrincipalKind::Agent),
        (crate::sdk::authz::PRINCIPAL_USER, PrincipalKind::Person),
        (
            crate::sdk::authz::PRINCIPAL_TOOL_VDFS_WRITE,
            PrincipalKind::Tool,
        ),
        (SYSTEM_COMPACTOR, PrincipalKind::System),
        (
            crate::sdk::authz::PRINCIPAL_SCHEDULER,
            PrincipalKind::System,
        ),
        (crate::vap_addr!("mcp/mockserv/echo"), PrincipalKind::Tool),
        (crate::vap_addr!("legacy/todo_write"), PrincipalKind::Tool),
        (crate::vap_addr!("agent/reviewer"), PrincipalKind::Agent),
    ] {
        let p = Principal::try_from_adr(adr).expect("当前完整地址必须可解析");
        assert_eq!(p.kind, kind, "{adr} 的族属");
        assert_eq!(p.principal_adr, adr);
    }

    for invalid in [
        "agent/main",
        "person/local",
        "user",
        "reviewer",
        crate::vap_addr!("agent"),
        crate::vap_addr!("/main"),
    ] {
        assert!(
            Principal::try_from_adr(invalid).is_none(),
            "{invalid} 不是完整主体地址"
        );
    }
}

/// 普通 serde 结构不再接受裸字符串或旧 `id` 字段。
#[test]
fn principal_rejects_legacy_wire_shapes() {
    assert!(serde_json::from_value::<Principal>(serde_json::json!("agent:main")).is_err());
    assert!(serde_json::from_value::<Principal>(serde_json::json!({
        "kind": "agent",
        "id": crate::sdk::authz::PRINCIPAL_MAIN,
    }))
    .is_err());
    // 即使同时携带新字段，旧 `id` 也不是可接受的别名或双写形式。
    assert!(serde_json::from_value::<Principal>(serde_json::json!({
        "kind": "agent",
        "id": "agent/main",
        "principal_adr": crate::sdk::authz::PRINCIPAL_MAIN,
    }))
    .is_err());
}

/// `tool_principal`：LLM 可见工具名（wire 形态）→ 可路由的 Tool 主体。
#[test]
fn tool_principal_maps_wire_tool_names() {
    let p = Principal::tool_principal("vdfs_write");
    assert_eq!(p.kind, PrincipalKind::Tool);
    assert_eq!(
        p.principal_adr,
        crate::sdk::authz::PRINCIPAL_TOOL_VDFS_WRITE
    );
    assert_eq!(
        Principal::tool_principal("web_fetch").principal_adr,
        crate::sdk::authz::PRINCIPAL_TOOL_WEB_FETCH
    );
    assert_eq!(
        Principal::tool_principal("local_content_search").principal_adr,
        crate::sdk::authz::PRINCIPAL_TOOL_CONTENT_SEARCH
    );
    assert_eq!(
        Principal::tool_principal("agent_run").principal_adr,
        crate::vap_addr!("agent/run")
    );

    // 限定名原样（含 MCP 的斜杠形态）
    assert_eq!(
        Principal::tool_principal("local/todo_write").principal_adr,
        crate::vap_addr!("local/todo_write")
    );
    assert_eq!(
        Principal::tool_principal("mcp/github/create_issue").principal_adr,
        crate::vap_addr!("mcp/github/create_issue")
    );

    // MCP 双下划线拼接名 ⇒ `mcp/server/tool`
    assert_eq!(
        Principal::tool_principal("mcp__mockserv__echo").principal_adr,
        crate::vap_addr!("mcp/mockserv/echo")
    );

    // 未登记工具落 legacy 归属段，族不变
    assert_eq!(
        Principal::tool_principal("todo_write").principal_adr,
        crate::vap_addr!("legacy/todo_write")
    );
    assert_eq!(
        Principal::tool_principal("context_compact").principal_adr,
        crate::vap_addr!("legacy/context_compact")
    );
    assert_eq!(
        Principal::tool_principal("").principal_adr,
        crate::vap_addr!("legacy/unknown")
    );
    assert_eq!(Principal::tool_principal("  ").kind, PrincipalKind::Tool);
}

/// **工具命名空间是部署事实，不是写死的匹配分支**（DE-025）。
#[test]
fn every_declared_tool_namespace_round_trips() {
    assert!(
        !TOOL_NAMESPACES.is_empty(),
        "登记表读空了——空表会让所有工具主体落 legacy/，与授权表里的行对不上"
    );
    for ns in TOOL_NAMESPACES {
        let p = Principal::tool_principal(&format!("{ns}_do_thing"));
        assert_eq!(
            p.principal_adr,
            format!("{}{ns}/do_thing", crate::sdk::vdfs::address::VAP_SCHEME),
            "登记过的命名空间必须合成 <ns>/<tool>"
        );
        assert_eq!(p.kind, PrincipalKind::Tool);
        assert_eq!(
            Principal::try_from_adr(&p.principal_adr).map(|p| p.kind),
            Some(PrincipalKind::Tool),
            "{ns} 必须推断为 Tool 族"
        );
    }
    assert_eq!(
        Principal::tool_principal("unknown_ns_do_thing").principal_adr,
        crate::vap_addr!("legacy/unknown_ns_do_thing"),
        "未声明的插件落 legacy/：缺省要看得见，不能变成一个没人能判的地址"
    );
}
