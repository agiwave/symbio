//! 本地推理引擎插件实现。
//!
//! 职责只有一件：**引擎进程的生命周期**。这里不管理模型文件（那是 `model`
//! 插件的事），也不执行推理（推理由引擎自己的 OpenAI 兼容端点提供，`model`
//! 按普通 provider 使用它）。
//!
//! 资源形态：`<本插件目录>/<id>/engine.json`，与 `model` 的 `provider.json`
//! 同构——一条记录 = 一个引擎定义。运行期状态（子进程句柄、启动时间）只在
//! 进程内，不落盘：重启后「引擎是否在跑」只能由进程/端口事实回答。
//!
//! 跨插件协议（`model` 侧消费）：
//! `engine/<id>/status` 返回 `{ running, managed, endpoint, model, message }`。
//! 这条地址不进 `plugin_routes`：`<id>` 是运行期段，无法生成静态常量。

mod config;
mod detail;
mod plugin;
mod process;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_ENGINE: &str = "engine";

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "engine", order: 86);
