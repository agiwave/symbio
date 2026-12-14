//! 装配表在**本 crate 的测试二进制**里也要能冻结。
//!
//! ## 为什么本文件还要交一份「协议行」夹具
//!
//! 本插件的测试二进制只链接自己：协议五格的归宿行住在
//! `crates/symbio-providers/src/orchestrator`，不在这里 ⇒ `seal` 报 `OrphanFact`、整张表失败
//! （装载期检查），于是 [`symbio_plugin_api::vocab`] 退回共享清单——而
//! `task.rework_created` 的 `CountsRework` 角色只在本插件自己的声明里。
//!
//! 夹具补的正是完整进程里由 loop 提供的那一半：五条协议自读行，只在 `cfg(test)` 生效；
//! 生产装配（全插件链接）不会走到这份提交——`cfg(test)` 不进 lib 的正常构建。

use super::{EVENT_TASK_REWORK_CREATED, OWNER};
use symbio_plugin_api::reports::ReportCtx;
use symbio_plugin_api::ring::{Decl, Pattern};
use symbio_plugin_api::{Entity, PluginDeclarations, TASK_CAP};

/// 协议五格的自读行：完整进程里由 loop 交表，本二进制不链接它 ⇒ 夹具补上。
fn protocol_rows() -> &'static [Decl] {
    let mut out = Vec::new();
    for name in [
        symbio_plugin_api::EVENT_REQUEST,
        symbio_plugin_api::EVENT_SENT,
        symbio_plugin_api::EVENT_RESPONSE,
        symbio_plugin_api::EVENT_FAILED,
        symbio_plugin_api::testkit::EVENT_RETRY,
    ] {
        let pattern: &'static [Pattern] = Box::leak(Box::new([Pattern {
            source: name,
            key: &[],
            eq: &[],
        }]));
        out.push(Decl {
            name,
            reads: &[],
            expand: None,
            owes: pattern[0],
            until: pattern,
            unless: &[],
        });
    }
    Box::leak(out.into_boxed_slice())
}

/// `agent.config` 的格位夹具：完整进程由智能体插件交（ 贡献键的载体），
/// 本二进制不链接它 ⇒ `task.readyset` 读 `readyset_cap`会报
/// `UnknownFact`。它只有事件格位、没有事实声明 ⇒ 视图 reads 冻结为
/// assertion read，字段形状无从校验也不必校验。
const HARNESS_EVENTS: &[symbio_plugin_api::EventDecl] = &[symbio_plugin_api::EventDecl::new(
    symbio_plugin_api::events::EVENT_AGENT_CONFIG,
    (Entity::Scope, symbio_plugin_api::Verb::Asserted),
)];

fn harness_declarations() -> PluginDeclarations<'static> {
    PluginDeclarations {
        events: HARNESS_EVENTS,
        facts: &[],
        views: &[],
        ports: &[],
        actors: Vec::new(),
        rows: protocol_rows(),
    }
}

symbio_plugin_api::submit_declarations!(
    "crates/symbio-plugin-task-test-harness",
    harness_declarations
);

/// 本 crate 交的表在装配后能按名字解析，且返工角色留在 `task.rework_created` 上——
/// 后者是 `rework_bounded` 唯一认它的依据（读侧不抄名字）。
#[test]
fn the_task_event_resolves_through_the_process_assembly() {
    let frozen =
        symbio_plugin_api::testkit::sealed_declarations().expect("测试进程的装配表应能冻结");
    assert_eq!(
        frozen.event_cell(EVENT_TASK_REWORK_CREATED),
        Some((Entity::Task, symbio_plugin_api::Verb::Asserted))
    );
    assert_eq!(frozen.event_owner(EVENT_TASK_REWORK_CREATED), Some(OWNER));
    assert!(frozen.holds_role(
        EVENT_TASK_REWORK_CREATED,
        symbio_plugin_api::FactRole::CountsRework
    ));
}

/// 就绪集报表：`slot` 已登记、没有跨智能体合并的轴。
#[test]
fn the_readyset_report_is_registered_without_a_fleet_axis() {
    let reports = symbio_plugin_api::reports::reports().expect("登记表应合法");
    let report = reports
        .iter()
        .find(|r| r.slot == "readyset")
        .expect("就绪集列应有登记项");
    assert_eq!(report.owner, "task");
    assert_eq!(report.views, &[super::READYSET_VIEW][..], "视图只有一个");
    assert!(
        report.fleet.is_none(),
        "就绪集是当前候选集：两个智能体的候选集并起来不是任何一个读数的口径"
    );
}

#[test]
fn the_tasks_report_is_registered_with_an_owner_panel() {
    let reports = symbio_plugin_api::reports::reports().expect("登记表应合法");
    let report = reports
        .iter()
        .find(|r| r.slot == "tasks")
        .expect("任务概览列应有登记项");
    assert_eq!(report.owner, "task");
    assert_eq!(report.views, &[super::OVERVIEW_VIEW][..]);
    assert!(report.fleet.is_none());
    assert!(report.panel.is_some(), "展示分区必须由 task owner 排版");
    assert!(
        symbio_plugin_api::testkit::sealed_declarations()
            .expect("测试进程的装配表应能冻结")
            .view(super::OVERVIEW_VIEW)
            .is_some(),
        "概览视图必须进入冻结声明"
    );
}

/// 容量由读者经 `ReportCtx::cap` 交，owner 套上并报出**生效**值（`cap = 0` 按 1）。
///
/// 这是「容量随配置事实走」在报表这一侧的落点：求值口已按事实里的容量
/// 截断并报出生效容量，报表出口**透传**（截几笔、按什么序都是 owner 一处算）；
/// 视图缺席时交文档写的空形状（出厂容量）。
#[test]
fn the_readyset_report_passes_the_owner_value_through() {
    let ready = serde_json::json!({ "ready": [
        { "task_id": "a", "seq": 1, "depends_on": [] },
        { "task_id": "b", "seq": 2, "depends_on": ["a"] },
    ], "cap": 2 });
    let ctx = ReportCtx {
        principal: symbio_plugin_api::PRINCIPAL_MAIN,
        readable: true,
    };

    let got = super::readyset_report(std::slice::from_ref(&ready), &ctx);
    assert_eq!(
        got, ready,
        "出口 = 视图值：截断与生效容量都在求值口算，排版不再动数字"
    );

    assert_eq!(
        super::readyset_report(&[serde_json::Value::Null], &ctx),
        serde_json::json!({ "ready": [], "cap": TASK_CAP }),
        "视图缺席 ⇒ 空表 + 出厂容量（装配故障不冒充正常读数）"
    );
}
