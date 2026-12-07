//! `deploy` 的自洽面：builder 语义、投影划分、装配期校验。
//!
//! 这里**不提交**任何插件声明：本 crate 的测试不链接插件 crate，若在测试里 submit，
//! `OnceLock` 冻结的那张表会带上测试夹具，同 crate 的其它测试读到的就不是生产形态。
//! 「全仓声明确实齐、必装集就是那四个」由装配根 `crates/symbio/src/assembly_acceptance.test.rs`
//! 判——那是唯一链接了全部插件的测试二进制。

use super::*;

#[test]
fn sub_agent_声明默认不带任何装配属性() {
    let d = PluginDecl::sub_agent("example", 42);
    assert_eq!(d.id, "example");
    assert_eq!(d.order, 42);
    assert_eq!(d.assembly, Assembly::SubAgent);
    assert!(!d.optional);
    assert!(!d.undisablable);
    assert!(!d.required);
}

#[test]
fn 宿主声明不占装配序也没有启停属性() {
    let d = PluginDecl::host("home");
    assert_eq!(d.assembly, Assembly::None);
    assert_eq!(d.order, 0);
    assert!(!d.optional && !d.undisablable && !d.required);
}

#[test]
fn builder_方法逐个打开属性且可链式() {
    let d = PluginDecl::sub_agent("example", 1)
        .required()
        .undisablable();
    assert!(d.required);
    assert!(d.undisablable);
    assert!(!d.optional);
}

#[test]
fn 投影把声明表划分成互斥的两半() {
    let decls = declared_plugins();
    let sub_agent = sub_agent_plugins();
    let core = core_plugins();
    let optional = optional_plugins();

    // 每个子树插件恰好落在 core 或 optional 一侧
    for id in sub_agent {
        let in_core = core.contains(id);
        let in_optional = optional.contains(id);
        assert!(
            in_core ^ in_optional,
            "`{id}` 必须恰好属于默认装配或市场可选之一（core={in_core} optional={in_optional}）"
        );
    }
    assert_eq!(core.len() + optional.len(), sub_agent.len());

    // 宿主插件不进子树清单
    for d in decls.iter().filter(|d| d.assembly == Assembly::None) {
        assert!(
            !sub_agent.contains(&d.id),
            "宿主插件 `{}` 不该出现在子树挂载清单里",
            d.id
        );
    }

    // 界面底座与必装都是子树插件的子集
    for id in undisablable_plugins() {
        assert!(sub_agent.contains(id), "不可停用的 `{id}` 必须是子树插件");
    }
    for id in required_plugins() {
        assert!(core.contains(id), "必装的 `{id}` 必须属于默认装配");
    }
}

#[test]
fn 装配序在子树内严格递增() {
    let orders: Vec<u32> = declared_plugins()
        .iter()
        .filter(|d| d.assembly == Assembly::SubAgent)
        .map(|d| d.order)
        .collect();
    let mut sorted = orders.clone();
    sorted.sort_unstable();
    assert_eq!(orders, sorted, "`declared_plugins()` 必须按 order 升序");
    sorted.dedup();
    assert_eq!(sorted.len(), orders.len(), "装配序必须唯一");
}

#[test]
#[should_panic(expected = "装配序必须唯一")]
fn 装配序重复在装配期停住() {
    validate(&[PluginDecl::sub_agent("a", 7), PluginDecl::sub_agent("b", 7)]);
}

#[test]
#[should_panic(expected = "必装插件不能是市场可选")]
fn 必装与可选互斥() {
    validate(&[PluginDecl::sub_agent("a", 1).required().optional()]);
}

#[test]
#[should_panic(expected = "可选插件不默认加载")]
fn 可选与不可停用互斥() {
    validate(&[PluginDecl::sub_agent("a", 1).optional().undisablable()]);
}

#[test]
fn 同源重复声明被归并成一条() {
    // 同一个 crate 被链接两次（宿主门面既是 dev-dependency 又是插件的依赖边）时的形态
    let merged = merge_duplicates(vec![
        PluginDecl::sub_agent("a", 1),
        PluginDecl::sub_agent("b", 2),
        PluginDecl::sub_agent("a", 1),
    ]);
    assert_eq!(merged.len(), 2, "同源的两份声明只留一条");
}

#[test]
#[should_panic(expected = "两条**不同**的装配声明")]
fn 同一插件两条不同声明在装配期停住() {
    merge_duplicates(vec![
        PluginDecl::sub_agent("a", 1),
        PluginDecl::sub_agent("a", 2),
    ]);
}

#[test]
#[should_panic(expected = "没有意义")]
fn 宿主插件带启停属性在装配期停住() {
    validate(&[
        PluginDecl::host("home"),
        PluginDecl {
            required: true,
            ..PluginDecl::host("ghost")
        },
    ]);
}

#[test]
#[should_panic(expected = "必须是正整数")]
fn 装配序为0视为没写() {
    validate(&[PluginDecl::sub_agent("a", 0)]);
}
