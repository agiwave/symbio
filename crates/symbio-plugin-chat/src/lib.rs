//! 通用群聊：房间、成员、消息和参与方接入的统一 VDFS 机制。

mod actions;
mod model;
mod plugin;
mod store;

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "chat", order: 25);
