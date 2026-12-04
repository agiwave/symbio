//! Principal 与 PrincipalKind 的判据钉死。

use super::*;

/// 序列化形态钉死（wire 契约，前端逐字段镜像）：
/// `kind` snake_case、`id` 原样、`title` 缺省不出现。
#[test]
fn principal_wire_shape_is_three_fields() {
    let p = Principal::new(
        PrincipalKind::Tool,
        crate::sdk::authz::PRINCIPAL_TOOL_VDFS_WRITE,
    )
    .with_title("VDFS 写文件");
    let v = serde_json::to_value(&p).unwrap();
    assert_eq!(v["kind"], serde_json::json!("tool"));
    assert_eq!(
        v["id"],
        serde_json::json!(crate::sdk::authz::PRINCIPAL_TOOL_VDFS_WRITE)
    );
    assert_eq!(v["title"], serde_json::json!("VDFS 写文件"));

    // title=None 不出现——skip_serializing_if = "Option::is_none"。
    let bare = Principal::new(PrincipalKind::Agent, crate::sdk::authz::PRINCIPAL_MAIN);
    let v = serde_json::to_value(&bare).unwrap();
    assert_eq!(v["kind"], serde_json::json!("agent"));
    assert_eq!(
        v["id"],
        serde_json::json!(crate::sdk::authz::PRINCIPAL_MAIN)
    );
    assert!(v.get("title").is_none(), "title=None 时不上 wire");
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

/// **旧形态一次性映射**——历史 `messages.json` 里的 principal
/// 字符串读进协议时都从 `from_legacy` 走，读侧别名与 kind 归属**唯一入口**。
#[test]
fn from_legacy_maps_all_known_shapes() {
    // 新形态：`<ns>/<name>`——agent 归 Agent，person 归 Person，vdfs/web/local 归 Tool，
    // system 归 System。
    let p = Principal::from_legacy(crate::sdk::authz::PRINCIPAL_MAIN);
    assert_eq!(p.kind, PrincipalKind::Agent);
    assert_eq!(p.id, crate::sdk::authz::PRINCIPAL_MAIN);

    let p = Principal::from_legacy(crate::sdk::authz::PRINCIPAL_USER);
    assert_eq!(p.kind, PrincipalKind::Person);
    assert_eq!(p.id, crate::sdk::authz::PRINCIPAL_USER);

    let p = Principal::from_legacy(crate::sdk::authz::PRINCIPAL_TOOL_VDFS_WRITE);
    assert_eq!(p.kind, PrincipalKind::Tool);
    assert_eq!(p.id, crate::sdk::authz::PRINCIPAL_TOOL_VDFS_WRITE);

    let p = Principal::from_legacy(crate::sdk::vdfs::join_addr(
        crate::sdk::vdfs::address::VAP_SCHEME,
        "system/compactor",
    ));
    assert_eq!(p.kind, PrincipalKind::System);
    assert_eq!(
        p.id,
        crate::sdk::vdfs::join_addr(crate::sdk::vdfs::address::VAP_SCHEME, "system/compactor")
    );

    // 旧形态 `agent:xxx` → `{Agent, agent/xxx}`（本机部署的 agent 都住在 agent 下）。
    let p = Principal::from_legacy("agent:main");
    assert_eq!(p.kind, PrincipalKind::Agent);
    assert_eq!(p.id, crate::sdk::authz::PRINCIPAL_MAIN);

    let p = Principal::from_legacy("agent:worker");
    assert_eq!(p.kind, PrincipalKind::Agent);
    assert_eq!(p.id, crate::sdk::authz::PRINCIPAL_WORKER);

    // 旧形态 `person:local` → `{Person, person/local 的地址形态}`：分隔符归一到地址，
    // 族属不变（读侧别名只做一次归一，不留第二形态）。
    let p = Principal::from_legacy("person:local");
    assert_eq!(p.kind, PrincipalKind::Person);
    assert_eq!(p.id, crate::sdk::authz::PRINCIPAL_USER);

    // 旧形态 `tool:vdfs_write` → `{Tool, legacy/vdfs_write 的地址形态}`（未识别归属插件时的兜底 namespace）。
    let p = Principal::from_legacy("tool:vdfs_write");
    assert_eq!(p.kind, PrincipalKind::Tool);
    assert_eq!(
        p.id,
        crate::sdk::vdfs::join_addr(crate::sdk::vdfs::address::VAP_SCHEME, "legacy/vdfs_write")
    );

    // 裸字面量 `user` → Person + `person/local`（今天的会话属主）。
    let p = Principal::from_legacy("user");
    assert_eq!(p.kind, PrincipalKind::Person);
    assert_eq!(p.id, crate::sdk::authz::PRINCIPAL_USER);

    // 完全裸的名字（无冒号无斜杠）——兜底当作 agent 挂 agent 下；授权表按 id 精确判，
    // 未登记 ⇒ fail-closed，kind 猜宽不放大权限面。
    let p = Principal::from_legacy("reviewer");
    assert_eq!(p.kind, PrincipalKind::Agent);
    assert_eq!(
        p.id,
        crate::sdk::vdfs::join_addr(crate::sdk::vdfs::address::VAP_SCHEME, "agent/reviewer")
    );
}

/// `from_legacy` **可幂等**——已经是新形态的 id 再喂一次得到同一 Principal（读侧
/// 别名对已迁移数据无害）。
#[test]
fn from_legacy_is_idempotent_on_new_shape() {
    for id in [
        crate::sdk::authz::PRINCIPAL_MAIN.to_string(),
        crate::sdk::authz::PRINCIPAL_USER.to_string(),
        crate::sdk::authz::PRINCIPAL_TOOL_VDFS_WRITE.to_string(),
        crate::sdk::vdfs::join_addr(crate::sdk::vdfs::address::VAP_SCHEME, "system/compactor"),
        // `tool_principal` 合成的三个 namespace 都要读回 Tool 族
        crate::sdk::vdfs::join_addr(crate::sdk::vdfs::address::VAP_SCHEME, "legacy/todo_write"),
        crate::sdk::vdfs::join_addr(crate::sdk::vdfs::address::VAP_SCHEME, "mcp/mockserv/echo"),
        crate::sdk::vdfs::join_addr(crate::sdk::vdfs::address::VAP_SCHEME, "agent/run"),
    ] {
        let p1 = Principal::from_legacy(&id);
        let p2 = Principal::from_legacy(&p1.id);
        assert_eq!(p1, p2, "from_legacy({id}) 应幂等");
    }
}

/// `tool_principal`：LLM 可见工具名（wire 形态）→ 可路由的 Tool 主体。
#[test]
fn tool_principal_maps_wire_tool_names() {
    // 首段是归属插件 ⇒ `ns/其余`，与 authz 登记的主体行逐一对齐
    let p = Principal::tool_principal("vdfs_write");
    assert_eq!(p.kind, PrincipalKind::Tool);
    assert_eq!(p.id, crate::sdk::authz::PRINCIPAL_TOOL_VDFS_WRITE);
    assert_eq!(
        Principal::tool_principal("web_fetch").id,
        crate::sdk::authz::PRINCIPAL_TOOL_WEB_FETCH
    );
    assert_eq!(
        Principal::tool_principal("local_content_search").id,
        crate::sdk::authz::PRINCIPAL_TOOL_CONTENT_SEARCH
    );
    assert_eq!(
        Principal::tool_principal("agent_run").id,
        crate::sdk::vdfs::join_addr(crate::sdk::vdfs::address::VAP_SCHEME, "agent/run")
    );

    // 限定名原样（含 MCP 的斜杠形态）
    assert_eq!(
        Principal::tool_principal("local/todo_write").id,
        crate::sdk::vdfs::join_addr(crate::sdk::vdfs::address::VAP_SCHEME, "local/todo_write")
    );
    assert_eq!(
        Principal::tool_principal("mcp/github/create_issue").id,
        crate::sdk::vdfs::join_addr(
            crate::sdk::vdfs::address::VAP_SCHEME,
            "mcp/github/create_issue"
        )
    );

    // MCP 双下划线拼接名 ⇒ `mcp/server/tool`
    assert_eq!(
        Principal::tool_principal("mcp__mockserv__echo").id,
        crate::sdk::vdfs::join_addr(crate::sdk::vdfs::address::VAP_SCHEME, "mcp/mockserv/echo")
    );

    // 只名历史工具 ⇒ legacy 兜底段，族不变
    assert_eq!(
        Principal::tool_principal("todo_write").id,
        crate::sdk::vdfs::join_addr(crate::sdk::vdfs::address::VAP_SCHEME, "legacy/todo_write")
    );
    assert_eq!(
        Principal::tool_principal("context_compact").id,
        crate::sdk::vdfs::join_addr(
            crate::sdk::vdfs::address::VAP_SCHEME,
            "legacy/context_compact"
        )
    );
    assert_eq!(
        Principal::tool_principal("").id,
        crate::sdk::vdfs::join_addr(crate::sdk::vdfs::address::VAP_SCHEME, "legacy/unknown")
    );
    assert_eq!(Principal::tool_principal("  ").kind, PrincipalKind::Tool);
}

/// **工具命名空间是部署事实，不是写死的匹配分支**（DE-025 ）。
///
/// 登记表 `TOOL_NAMESPACES` 由各插件 `PLUGIN.yml` 的 `tool_namespace:` 生成：
/// 加一个带工具的插件 = 在自己目录里写一行，这里的判据证明那条声明真的生效
/// ——每个登记过的命名空间都能合成 `<ns>/<tool>`，并读回 Tool 族。
///
/// 反向用例（未登记的前缀落 `legacy/`）钉住缺省的方向：漏声明不会静默变成
/// 一个看似正常但没人能判的地址，而是**看得见**的 `legacy/<name>`。
#[test]
fn every_declared_tool_namespace_round_trips() {
    assert!(
        !TOOL_NAMESPACES.is_empty(),
        "登记表读空了——空表会让所有工具主体落 legacy/，与授权表里的行对不上"
    );
    for ns in TOOL_NAMESPACES {
        let p = Principal::tool_principal(&format!("{ns}_do_thing"));
        assert_eq!(
            p.id,
            crate::sdk::vdfs::join_addr(
                crate::sdk::vdfs::address::VAP_SCHEME,
                &format!("{ns}/do_thing")
            ),
            "登记过的命名空间必须合成 <ns>/<tool>"
        );
        assert_eq!(p.kind, PrincipalKind::Tool);
        assert_eq!(
            Principal::from_legacy(&p.id).kind,
            PrincipalKind::Tool,
            "{ns} 必须读回 Tool 族（否则构造⇄字符串往返不幂等）"
        );
    }
    assert_eq!(
        Principal::tool_principal("unknown_ns_do_thing").id,
        crate::sdk::vdfs::join_addr(
            crate::sdk::vdfs::address::VAP_SCHEME,
            "legacy/unknown_ns_do_thing"
        ),
        "未声明的插件落 legacy/：缺省要看得见，不能变成一个没人能判的地址"
    );
}
