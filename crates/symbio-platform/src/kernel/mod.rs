//! 内核模块：封闭语法、基础原语契约与通用冻结机制。
//!
//! 这里装事件信封与 Entity×Verb、视图与预算、事件源、投影构造器、声明容器、环求解器、
//! 时延档位、VDFS 路径代数与存储平凡基线。事实名、视图名、插件 id、路由、actor 策略和
//! 执行体属于 SDK 或 owner 插件；新增能力不得在这里长出业务分支。
//!
//! 平台内部只允许 `sdk → kernel/contract`、`contract → kernel`。内核不得反向依赖 SDK、
//! 契约或部署事实，由 V-003 与 CS 系列判据共同守界。
//!
//! ## 内核文件集
//!
//! 下面的 `core-kernel-files:` 标记是 CS-001（形状）与 CS-004（插件 id 字面量）的判定范围，
//! 由 `scripts/audits/arch-shape-audit.mjs` 读取。
// core-kernel-files: actors.rs adapters.rs keys.rs capability/family.rs capability/mod.rs capability/row.rs chat/chat_node.rs chat/mod.rs chat/principal.rs decl/mod.rs decl/ring.rs event/mod.rs exec/mod.rs plugin/error.rs plugin/mod.rs plugin/response.rs plugin/transport.rs present/detail.rs present/mod.rs present/reading.rs projection/mod.rs store/mod.rs vdfs/access.rs vdfs/change.rs vdfs/content.rs vdfs/error.rs vdfs/mod.rs vdfs/node.rs vdfs/path.rs vdfs/words.rs view/mod.rs

pub mod actors;
pub mod adapters;
pub mod capability;
pub mod chat;
pub mod decl;
pub mod event;
pub mod exec;
pub mod keys;
pub mod plugin;
pub mod present;
pub mod projection;
pub mod store;
pub mod vdfs;
pub mod view;

pub use actors::{ActorSpec, Pattern, Scope};
pub use adapters::LatencyTier;
pub use event::{
    holds_role, Entity, Event, EventDecl, EventEnvelope, FactRole, Seq, Timestamp, Verb,
};
pub use projection::Projection;
