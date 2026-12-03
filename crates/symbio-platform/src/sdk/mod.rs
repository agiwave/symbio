//! Symbio SDK：跨插件复用的宿主机制层。
//!
//! 本层装配置 IO、事件总线、VDFS 地址装配、授权判定、收集、端口、投影与驱动机制。
//! 它可以依赖 `kernel / contract`，不得反向依赖控制面、具体插件或装配根。机制是否
//! 属于 SDK，看它是否在不认识具体能力名、owner 或插件 id 的前提下说明合同；是否进入
//! 扩展门面，再看它是否与容器概念无关且有真实扩展消费方。
//!
//! `kernel / contract / sdk / deploy` 同住 `symbio-platform`。SDK 使用内核类型时走
//! 私有导入，不公开镜像内核符号；`inventory` 为宏卫生从根转出，使用方不必直接依赖。

use crate::kernel::*;
pub use inventory;

// `submit_declarations!` 的宏体写的是 `$crate::sdk::DeclarationsDecl`：收集类型与平台同住，
// 使用方不必认识内部模块路径（与 `submit_object_creator!` 同形）。
pub use declarations::DeclarationsDecl;

// `#[macro_export]` 宏固定挂在 crate 根。这里整块转回 `sdk` 之下：平台的每一样东西都在
// `symbio_platform::<子模块>::…` 之下可寻，门面与调用点不必记「哪些在根上」。
pub use crate::{
    plugin_debug, plugin_error, plugin_info, plugin_warn, submit_behavior, submit_context_provider,
    submit_contributor, submit_declarations, submit_fact_source_opener, submit_object_creator,
    submit_reports, submit_retriever, submit_row,
};

pub mod actors;
pub mod agent;
pub mod authz;
pub mod capability;
pub mod collectors;
// 门面走 `symbio_platform::sdk::{port,address}::…`：短路径，避免长前缀把每个 `pub use`
// 折成两行、把 plugin-api 的自有实现行数棘轮（FA-001）顶红。
pub use capability::port;
pub use vdfs::address;
pub mod chat;
pub mod clock;
pub mod creator;
pub mod debt_scope;
pub mod declarations;
pub mod drive;
pub mod embedding;
pub mod event_bus;
pub mod governance;
pub mod invariants;
pub mod keys;
pub mod llm;
pub mod logger;
pub mod plugin;
pub mod port_stamp;
pub mod projection;
pub mod round;
pub mod sandbox;
pub mod sealed_declarations;
pub mod text;
pub mod vdfs;

/// 用例自己交的事件拼写与三张词表（DE-024 ）。
///
/// 只在 `cfg(test)` 或 `test-fixtures` feature 下存在：生产拼写来自各 owner 的清单
/// 生成物，本模块一份都不参与生产。会话、`actors` 与 `governance` 的用例共用同一份
/// 拼写，两份真源会让「同一性质两份结论」重演（那是  抽 `invariants::kernel`
/// 时踩过的坑）。
#[cfg(any(test, feature = "test-fixtures"))]
pub mod test_fixtures;
