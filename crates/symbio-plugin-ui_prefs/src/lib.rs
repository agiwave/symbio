//! ui_prefs —— **界面偏好**插件：外观与提示音的后端权威数据。
//!
//! ## 它解决什么
//!
//! 此前「外观」「关于」是 `plugin_manager` 的自有分区，数据在前端 localStorage 里，
//! 后端没有归属——「一切皆插件」的一致性在这里破了一个口子。本插件把那两份真实
//! 用户数据（主题 / 字号 / 提示音）接成一份配置文档 `<根>/ui_prefs/PLUGIN.yml`，
//! 读写、校验与落盘由 [`PluginConfigFile`] 统一承担（vdfs 动作在 `route` 分发）。
//!
//! ## 首屏为什么仍用 localStorage
//!
//! `main.ts` 在 `app.mount` 之前同步调用 `useAppearanceStore().apply()` 来防止主题
//! 闪烁 / 白屏；这是一条**同步**路径，不能改成异步 VDFS 读取。因此 localStorage 保留，
//! 但身份从「唯一数据源」降为「首屏快照 + 离线降级」：后端配置读到后覆盖它，之后
//! 双写；后端缺席时（插件未装配 / 读取失败）前端退回首屏快照，功能不残废。
//!
//! ## 「关于」为什么不落盘
//!
//! 关于页没有用户数据：版本来自编译期（`package.json`），描述是硬编码自述，引导按钮
//! 是纯 UI 流程状态。它归在本插件名下只是**节点归属**（由 `plugin_manager` 声明时
//! 指向本插件），正文恒为空；不为「一致」而制造一份没有消费者的数据。
//!
//! ## 文件
//!
//! - [`config`]：字段结构、缺省值与表单/校验定义
//! - [`plugin`]：插件本体与配置挂载点（route 的 `vdfs.*` 分派）

mod config;
mod plugin;

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_UI_PREFS: &str = "ui_prefs";

symbio_plugin_api::submit_plugin_decl!(id: "ui_prefs", order: 215, roles: [PrefsOwner], undisablable, required);
