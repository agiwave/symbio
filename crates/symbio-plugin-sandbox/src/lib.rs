//! Sandbox 插件（横切沙箱机制的实现方 / 发布方 / DE-058）
//!
//! 沙箱是**被调用的执行环境**，不是反过来依赖工具实现。本 crate 做三件事：
//!
//! | 文件 | 职责 |
//! |---|---|
//! | [`engine`] | 沙箱引擎：策略与具名配置（内部数据，不暴露给其它插件） |
//! | [`detail`] | 沙箱档案详情表单定义（前端机制化渲染，不理解沙箱概念） |
//! | [`plugin`] | 收集期发布引擎句柄 + 沙箱档案的 VDFS 通用管理面 |
//!
//! 架构层（`symbio_platform::sdk::sandbox`）只定义接口形状与 ctx 键；工具名、op 常量、黑白名单
//! 规则一律不进 SDK、不进门面的词汇面。本插件拥有审批策略与永久授权；平台保留不可绕过的
//! 执行闸门，策略缺席时拒绝执行。

mod detail;
mod engine;
mod grants;
mod plugin;
mod policy;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_SANDBOX: &str = "sandbox";

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "sandbox", order: 92);
