//! 装配验收的断言（通用判据，无任何插件专名）。
//!
//! 两条用例回答两个不同问题：
//! 1. **装配清单里的包能被装出来**：工厂已注册、构造成功、出厂 id 等于目录名
//!    （E-001）。这条不依赖某个具体包，新增包自动被遍历到。
//! 2. **已链接包交来的端口都进了冻结表，并被通用受理行覆盖**：`submit_declarations!`
//!    的每一条 `PortDecl` 都在 `sealed_declarations()` 里；端口协议格由一条
//!    `by = PORT_ACTOR`、`owes = request`、按 `port` 绑定键但**不按端口名分叉**的行
//!    统一受理。端口名是运行时字符串，不进任何行的 `eq`。这条同样不看包名，
//!    也不要求包在默认装配里——只由测试装配的包（`plugin_assembly: none`）照样被覆盖。
//!
//! 工具面不变由 e2e 字节棘轮持有（文件头已说明），这里不重复。

use std::sync::Arc;

use symbio_platform::sdk::declarations::{sealed_declarations, DeclarationsDecl};
use symbio_plugin_api::inventory;
use symbio_plugin_api::rows::PORT_ACTOR;
use symbio_plugin_api::{
    creator_create_object, creator_ids, Plugin, PluginDir, PluginInvokeRequest,
    PluginInvokeRequestExt, PluginSimpleRequest, EVENT_REQUEST, PLUGIN_DIR,
};

#[tokio::test]
async fn every_assembled_package_can_be_constructed() {
    // 必须经本 crate 的门面触达一次，全部插件的链接行才会进最终链接；否则本二进制里
    // `inventory` 为空，判据退化成空跑。
    let _ = crate::assembly::declared_plugins;

    let linked: Vec<&'static str> = creator_ids::<dyn Plugin>();
    for id in symbio_platform::deploy::sub_agent_plugins() {
        assert!(
            linked.contains(id),
            "装配表里的 `{id}` 没有注册工厂（`submit_object_creator!` 漏了？）"
        );
    }

    // 反方向：每个链接进来的插件都必须自报装配位。装配声明是插件的自述
    // （`submit_plugin_decl!`），漏一条的后果是它「装了但没人知道」——不补目录、
    // 不进市场、也没法被停用。宿主插件（`assembly: none`）同样要有声明。
    for id in &linked {
        assert!(
            symbio_platform::deploy::declared_plugins()
                .iter()
                .any(|d| d.id == *id),
            "`{id}` 已链接进本二进制，却没有 `submit_plugin_decl!`——装配声明缺失"
        );
    }

    // 遍历**全部已链接包**（含只由测试装配的包），逐个构造。加包不加文件：
    // 新 crate 只要链接进来就自动进入这份清单。
    let tmp = tempfile::tempdir().expect("临时插件目录");
    // 遍历里会构造 Home，而 Home 构造时 publish 部署根：与驱动用例串行，
    // 否则 t29 的「先 publish、后解析」会被这里的构造插队（见锁的注释）。
    let _serial = crate::DEPLOYMENT_ROOT_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for id in linked {
        let dir = tmp.path().join(id);
        std::fs::create_dir_all(&dir).expect("建临时插件目录");
        let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(PluginSimpleRequest::new(None, None));
        ctx.set(PLUGIN_DIR, PluginDir::at(dir, id));
        let plugin = creator_create_object::<dyn Plugin>(id, ctx)
            .unwrap_or_else(|| panic!("工厂 `{id}` 已注册但构造失败"));
        assert_eq!(
            plugin.meta().id,
            id,
            "PluginMeta 首参必须等于目录名（E-001）"
        );
    }
}

/// 必装集的**棘轮**：只许减，加要在这里留痕。
///
/// 必装由插件自报（`submit_plugin_decl!(…, required)`），代价是任何插件都能把自己标成
/// 不可删。这条用例就是那道闸：新增一笔必装必须改这份期望值，改动因此出现在 diff 里、
/// 被 reviewer 看见；而减少一笔不需要任何「豁免」——收窄本来就该是免费的。
///
/// 为什么判据是「精确相等」而不是「包含」：包含只能拦住偷偷删，拦不住偷偷加。
#[tokio::test]
async fn required_set_only_shrinks() {
    let _ = crate::assembly::declared_plugins;
    let expected = [
        // 插件管理入口：删了就没有启停 / 删除任何插件的界面
        "plugin_manager",
        // 模型服务：没有它不产生任何回复
        "model",
        // 资源树底座：界面所有资源页经它取数（同时是界面底座）
        "vdfs",
        // 界面偏好底座：外观 / 关于的后端权威（同时是界面底座）
        "ui_prefs",
    ];
    let actual = symbio_platform::deploy::required_plugins();
    assert_eq!(
        actual,
        expected.as_slice(),
        "必装集变了。减少是允许的（改这里的期望值即可）；增加必须说明「缺了它为什么一次正常\
         智能体都跑不起来」——裁决权在改基线的人手里，但改动必须可见"
    );
}

#[test]
fn every_submitted_port_is_in_the_sealed_table_with_an_executor_row() {
    let frozen = sealed_declarations().expect("生产声明表应能冻结（含 loop 与全部已链接插件）");
    assert!(
        frozen.actors().iter().any(|a| a.name == PORT_ACTOR),
        "端口行绑定后 `{PORT_ACTOR}` 应进执行体声明表"
    );

    // 端口名是运行时字符串：受理行按 `port` 绑定键，不对它做字面量约束，因此
    // 一条通用行覆盖全部已申报端口（加端口不用加行）。
    //
    // 「这一行归受理口」由 `owes` 派生（ 裁决一）：指向端口开启侧、且不钉
    // 端口名。行上没有 `by` 可断，判据因此就是它欠的那一格。
    assert!(
        frozen.rows().iter().any(|r| {
            r.owes.source == EVENT_REQUEST
                && r.owes.key.contains(&"port")
                && !r.owes.eq.iter().any(|(field, _)| *field == "port")
        }),
        "端口协议格应由一条通用受理行覆盖（`owes` 指向 request、端口名不进声明表）"
    );

    let mut ports = 0;
    for decl in inventory::iter::<DeclarationsDecl>() {
        let submitted = (decl.make)();
        for port in submitted.ports {
            ports += 1;
            assert!(
                frozen.ports().iter().any(|p| p.port == port.port),
                "`{}` 申报的端口 `{}` 没有被冻结表接纳",
                decl.owner,
                port.port
            );
        }
    }
    assert!(ports > 0, "至少要有一个包申报端口，否则这条判据是空跑");
}
