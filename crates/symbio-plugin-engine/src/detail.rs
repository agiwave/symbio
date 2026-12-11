//! Engine 详情页定义。
//!
//! 字段与 `EngineConfig` 同源：默认值取自 `Default`，不在前端或另一处抄一份。
//! **没有启动 / 停止按钮**：进程由 `model` 在用户「加载 / 卸载模型」时驱动，
//! 这里只展示运行状态并提供一次只读刷新。

use symbio_plugin_api::{
    DetailAction, DetailBadge, DetailCondition, DetailDefinition, DetailField, DetailOption,
};

use crate::config::{EngineConfig, KIND_CUSTOM, KIND_LLAMA_CPP};

pub fn engine_detail_definition() -> DetailDefinition {
    let d = EngineConfig::default();

    let mut def = DetailDefinition::form(
        "推理引擎设置",
        vec![
            DetailField::text("name", "名称", "显示名称；留空时回落为条目 id"),
            DetailField::select(
                "kind",
                "引擎类型",
                vec![
                    DetailOption {
                        value: KIND_LLAMA_CPP.into(),
                        label: "llama.cpp".into(),
                        description: Some(
                            "启动 llama-server：模型文件与监听地址由加载请求和本表单共同决定"
                                .into(),
                        ),
                    },
                    DetailOption {
                        value: KIND_CUSTOM.into(),
                        label: "自定义命令".into(),
                        description: Some(
                            "可执行文件 + 附加参数原样启动；监听地址由命令自己保证".into(),
                        ),
                    },
                ],
                &d.kind,
            ),
            DetailField::text(
                "executable",
                "可执行文件",
                "llama.cpp 填 llama-server（或完整路径）；可用 ~ 展开",
            ),
            DetailField::text("host", "监听地址", "默认 127.0.0.1，通常不需要改"),
            DetailField::number(
                "port",
                "监听端口",
                "引擎的 OpenAI 兼容端点端口",
                1.0,
                65535.0,
                serde_json::json!(d.port),
            ),
            DetailField::text(
                "extra_args",
                "附加参数",
                "按空白切分后原样追加，例如 -c 8192 -ngl 99",
            ),
            DetailField::toggle(
                "enabled",
                "启用",
                "停用的定义不会被 model 选中加载",
                d.enabled,
            ),
        ],
    );

    def.badges = vec![
        DetailBadge {
            when: Some(DetailCondition {
                key: "running".into(),
                equals: Some(serde_json::json!(true)),
                ..Default::default()
            }),
            label: "运行中".into(),
            style: "accent".into(),
        },
        DetailBadge {
            when: Some(DetailCondition {
                key: "enabled".into(),
                equals: Some(serde_json::json!(false)),
                ..Default::default()
            }),
            label: "已停用".into(),
            style: "disabled".into(),
        },
    ];

    def.actions = vec![
        DetailAction {
            id: "engine.status".into(),
            label: "刷新状态".into(),
            style: "icon".into(),
            icon: Some("🔄".into()),
            ..Default::default()
        },
        DetailAction {
            id: "divider".into(),
            label: String::new(),
            style: "divider".into(),
            ..Default::default()
        },
        DetailAction {
            id: symbio_plugin_api::vdfs_delete::ACTION_KEY.into(),
            label: "删除引擎".into(),
            style: "icon danger".into(),
            disabled_when: Some(DetailCondition {
                key: "is_existing".into(),
                equals: Some(serde_json::json!(false)),
                ..Default::default()
            }),
            ..Default::default()
        },
    ];

    def
}
