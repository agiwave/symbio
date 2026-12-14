use super::*;

fn request(model_adr: Option<&str>) -> DriveRequest {
    DriveRequest {
        agent_adr: symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, "agent/s"),
        model_adr: model_adr.map(str::to_string),
        principal: symbio_plugin_api::PRINCIPAL_MAIN.into(),
    }
}

#[test]
fn no_user_input_means_no_model_debt() {
    let rows = ModelDebts.rows(
        &request(Some(symbio_platform::vap_addr!("model/p"))),
        &DebtFacts::default(),
    );
    assert!(rows.is_empty(), "没有输入事实就没有可派的债");
}

#[test]
fn user_turn_debt_derives_its_identity_from_the_input_fact() {
    let mut facts = DebtFacts::default();
    facts.note_fact(EVENT_USER_MESSAGE, "u-1");

    let rows = ModelDebts.rows(
        &request(Some(symbio_platform::vap_addr!("model/p"))),
        &facts,
    );
    assert_eq!(rows.len(), 1, "没有工具产物时只有用户输入那一行");

    let reply = &rows[0];
    assert_eq!(reply.name, "model-reply");
    assert_eq!(reply.port, MODEL_PORT);
    assert_eq!(reply.id, "model:u-1");
    assert_eq!(reply.when.as_deref(), Some(EVENT_USER_MESSAGE));
    assert_eq!(
        reply.unless,
        Some(symbio_plugin_api::drive::Unless::Id {
            kind: EVENT_CHAT_ASSISTANT_FINAL.into(),
            id: "chat.assistant.final:u-1".into(),
        })
    );
    assert_eq!(reply.payload["root_id"], "u-1");
    assert_eq!(
        reply.payload["model_adr"],
        symbio_platform::vap_addr!("model/p")
    );
    assert_eq!(
        reply.payload["principal"],
        symbio_plugin_api::PRINCIPAL_MAIN,
        "智能体主体随驱动请求而来，不再写死 user"
    );
    // 时序只按**端口**表达：不写兄弟插件的行名，也不拼债 id（`after` 为空）。
    // 该端口没人认领 ⇒ 前提已了（缺席即收束）。
    assert_eq!(reply.after_port.as_deref(), Some(PLUGIN_ROW));
    assert!(
        reply.after.is_none(),
        "模型行不许再按兄弟插件的债 id 排时序：{:?}",
        reply.after
    );
}

#[test]
fn tool_result_adds_a_second_row_with_its_own_identity() {
    let mut facts = DebtFacts::default();
    facts.note_fact(EVENT_USER_MESSAGE, "u-1");
    facts.note_fact(EVENT_TOOL_REQUESTED, "tool.requested:model-1");
    facts.note_fact(EVENT_ARTIFACT_ADDED, "a-1");

    let rows = ModelDebts.rows(&request(None), &facts);
    assert_eq!(rows.len(), 2);

    let after_tools = &rows[1];
    assert_eq!(after_tools.name, "model-after-tools");
    assert_eq!(after_tools.id, "model:after:a-1");
    assert_eq!(
        after_tools.when.as_deref(),
        Some(EVENT_TOOL_REQUESTED),
        "没有这一轮的工具请求就不欠（否则每条响应都想再派一次）"
    );
    assert_eq!(
        after_tools.when_no_open.as_ref().map(|scope| scope.port()),
        Some(TOOL_PORT),
        "已落账的调用债未收束就不欠"
    );
    assert!(
        after_tools
            .when_no_open
            .as_ref()
            .is_some_and(|scope| scope.ids().is_none()),
        "没有逐调用标记时不许假装知道「本次调用集合」——退回整条端口的保守读法"
    );
    assert_eq!(
        after_tools.after_port.as_deref(),
        Some(PLUGIN_ROW),
        "完成行与进度行都是 plugin_row 债：等这个端口这一圈跑完，汇报才早于下一轮模型往返"
    );
}

#[test]
fn continuation_waits_for_this_rounds_call_set_not_the_whole_port() {
    let mut facts = DebtFacts::default();
    facts.note_fact(EVENT_USER_MESSAGE, "u-1");
    facts.note_fact(EVENT_TOOL_REQUESTED, "tool.requested:m1");
    // 模型在派发请求时按 `calls[]` 一次落齐的逐笔标记。
    for call_id in ["c1", "c2"] {
        let marker_id = format!("tool.call.requested:tool.requested:m1:{call_id}");
        facts.note_fact_payload(
            EVENT_TOOL_CALL_REQUESTED,
            &marker_id,
            json!({ "request_id": "tool.requested:m1", "call_id": call_id }),
        );
    }
    facts.note_fact(EVENT_ARTIFACT_ADDED, "a-1");

    let rows = ModelDebts.rows(&request(None), &facts);
    let scope = rows[1].when_no_open.as_ref().expect("续跑行必须带端口门");
    assert_eq!(scope.port(), TOOL_PORT);
    assert_eq!(
        scope.ids(),
        Some(
            [
                "tool:tool.requested:m1:c1".to_string(),
                "tool:tool.requested:m1:c2".to_string()
            ]
            .as_slice()
        ),
        "只认本次请求的那两笔调用：同端口上一笔迟归的旧债不该拖住这轮续跑"
    );
}

#[test]
fn latest_input_fact_is_the_turn_identity() {
    let mut facts = DebtFacts::default();
    facts.note_fact(EVENT_USER_MESSAGE, "u-1");
    facts.note_fact(EVENT_USER_MESSAGE, "u-2");

    let rows = ModelDebts.rows(&request(None), &facts);
    assert_eq!(rows[0].id, "model:u-2");
    assert_eq!(rows[0].payload["root_id"], "u-2");
}
