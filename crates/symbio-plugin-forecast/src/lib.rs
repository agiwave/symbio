//! 未来预测插件 —— **名册 #34「未来预测」的第一条读数型能力**（DE-026 §2.3）。
//!
//! 本 crate 是  首条准入能力的落地：只用**读侧折叠**这一格，不新增事实、
//! 不新增工具、不新增端口，`kernel` / `sdk` / `loop` / `agent` 一行都不动。
//!
//! | 面 | 用在哪 | 谁读 |
//! |---|---|---|
//! | 视图（`ViewDecl`） | `forecast.remaining` 折 `task.opened` / `task.asserted` | 本包私有：没有第二读者，名字不进报表登记（公开动作只对真有读方的视图做） |
//!
//! 账行里的**移除计划**（`DE-026 §2.3` #34）写明期限、触发条件与承接任务：这一格
//! 只由一条能力撑着，所以它带撤除路径。
//!
//! ## 依赖面
//!
//! `[dependencies]` 只有 `symbio-plugin-api`（加 `serde_json` / `async-trait` /
//! `tracing` 这些通用库），HS-001 判的 `kernel` / `sdk` / `deploy` 一个都不列。

mod decl;
mod plugin;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_FORECAST: &str = "forecast";

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "forecast", order: 63, optional);
