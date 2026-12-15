//! Glossary 插件 —— 项目术语表。
//!
//! 能力面（全部只依赖 `symbio-plugin-api` 与自己的目录）：
//!
//! | 面 | 实现 | 提交点 |
//! |---|---|---|
//! | 资源 | [`resource`] 的 `<根>/glossary/define`（经 `vdfs_write` 写 JSON） | `Plugin::route`（实例被构造才可达） |
//! | 领域事实 | [`decl`] 的 `glossary.defined`（`Domain × Opened`） | `submit_declarations!` |
//! | 效果 | [`behavior::GlossaryRecord`]（共享 `resource_write`） | `submit_behavior!` |
//! | 前置判断 | [`behavior::GlossaryRecord::before`]（同样的释义重复定义在执行前拒） | 同一个 `submit_behavior!` |
//! | 上下文段 | [`context::GlossaryProvider`]（`glossary_context`） | `submit_context_provider!` |
//!
//! 读面是**上下文注入**：每轮把当前术语表（同一术语取最新释义，至多 20 条）拼进
//! 提示词。视图默认私有，本插件不导出跨插件视图。
//!
//! ## 域内分工
//!
//! | 文件 | 职责 |
//! |---|---|
//! | [`plugin`] | 插件本体：挂载资源、路由分发 |
//! | [`resource`] | `<根>/glossary/define` 的 VDFS 读写、自描述契约与入参校验 |
//! | [`decl`] | 本插件拥有的名字、格位与归宿行 |
//! | [`behavior`] | 成功的资源写 ⇒ 一条 `glossary.defined` 草稿；重复释义在执行前拒 |
//! | [`context`] | 把当前术语表渲染成一段上下文 |
//!
//! 内部依赖是单向的：`plugin` → `resource`；`behavior` / `context` 只读 [`decl`] 的名字。

mod behavior;
mod context;
mod decl;
mod plugin;
mod resource;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_GLOSSARY: &str = "glossary";

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "glossary", order: 210, optional);
