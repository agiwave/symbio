//! VDFS 词表：状态 / 基础类型 / 呈现扩展名（线上取值常量）。
//!
//! 节点动作词表与调用级参数已迁入契约层 `crate::contract::vdfs_*`：动作标识住
//! `contract::vdfs_test` 等动作模块，`list` 的窗口参数（limit / before / with_hidden）与
//! 写意图随各自的请求契约走，不再有调用级参数袋。

// ==================== 状态取值 ====================

pub const VDFS_STATUS_ACTIVE: &str = "active";
pub const VDFS_STATUS_WORKING: &str = "working";
pub const VDFS_STATUS_DISABLED: &str = "disabled";
/// **以错误结束** —— 节点存在，但上一次运行失败了。
///
/// 与 [`VDFS_STATUS_ACTIVE`]（就绪）并列的一个**真实状态**，不是标志位：
/// 「智能体上次失败了」= `status == failed`，而不是「状态 + `last_failed` 布尔」——
/// 后者要求读状态的人同时读两个字段，漏读一处就静默错。
///
/// 承载者不止智能体：插件条目用同一个词表达「用户想装它，这一轮装配没装成」
/// （见 `plugins::plugin_manager` 的 `entry_node`）——「这次没跑起来」是一件事，
/// 不该因为节点是智能体还是插件而换第二个词。
///
/// 词面与消息层的 `NodeStatus::Failed` 一致：同一个概念在两类节点上不换词。
pub const VDFS_STATUS_FAILED: &str = "failed";
pub const VDFS_STATUS_UNKNOWN: &str = "unknown";
/// **无运行状态** —— 显式声明「本节点没有会变化的状态」。
///
/// 与 [`VDFS_STATUS_ACTIVE`]（就绪，一个**真实**状态）不同，本值表示**不适用**：
/// 静态资源（如设置分区）本来就没有「运行中 / 就绪」可言，给它画一个状态点
/// 只是噪音。列表据此**不渲染状态点**（见 `../../../../../docs/003-design/010-ADR前端页面规范.md` §4.2）。
///
/// 缺省仍是 `active`（见 `node.rs` 的 `default_status`）：只有**显式**声明本值的节点才会
/// 失去状态点，因此这是「声明出来的无状态」，不是「忘了填」。
pub const VDFS_STATUS_NONE: &str = "";

/// 节点基础类型：目录
pub const VDFS_KIND_DIR: &str = "dir";
/// 节点基础类型：文件
pub const VDFS_KIND_FILE: &str = "file";

// ==================== 呈现扩展名（约定，宿主可自行扩展） ====================
//
// 节点 `ext` 是宿主选择详情呈现方式的键。VDFS 只透传、不解释；
// 以下是**约定俗成**的几个取值，宿主可自由增添自己的扩展名。
// （智能体域的两个扩展名 `agent` / `message` 属智能体词表，
// 住在 `crates/symbio-plugin-agent/src/plugin/words.rs`，不在此登记。）

/// 定义驱动表单（呈现描述放 `node.schema`）
pub const VDFS_EXT_FORM: &str = "form";
/// 纯文本编辑器
#[allow(dead_code)] // dead-code-allow R-002: vdfs 词表常量（消费方=protocol-mirror A 组 + 前端 schemas/adr.ts（Rust 侧无调用点））
pub const VDFS_EXT_TEXT: &str = "text";
/// JSON 编辑器
#[allow(dead_code)] // dead-code-allow R-002: vdfs 词表常量（消费方=protocol-mirror A 组 + 前端 schemas/adr.ts（Rust 侧无调用点））
pub const VDFS_EXT_JSON: &str = "json";
/// Markdown 编辑器
#[allow(dead_code)] // dead-code-allow R-002: vdfs 词表常量（消费方=protocol-mirror A 组 + 前端 schemas/adr.ts（Rust 侧无调用点））
pub const VDFS_EXT_MARKDOWN: &str = "md";
/// 文件树（目录节点的默认呈现）
#[allow(dead_code)] // dead-code-allow R-002: vdfs 词表常量（消费方=protocol-mirror A 组 + 前端 schemas/adr.ts（Rust 侧无调用点））
pub const VDFS_EXT_DIR: &str = "dir";
/// 只读读数面板（正文即 `ReadingPanel` 方言，状态页用它）
pub const VDFS_EXT_READING: &str = "reading";
/// 整包（zip）——**导入**用扩展名：内容是一整个资源目录的压缩包
pub const VDFS_EXT_ZIP: &str = "zip";

// ==================== 节点动作 ====================
//
// 动作词表（`VDFS_ACTION_*` 与动作载荷字段名）与调用级参数已迁入契约层
// 各动作模块 / 各请求契约——它们是插件间共享的线上词汇，
// 不是内核机制读的语法；本域只留**节点自述**的词（状态 / 类型 / 呈现扩展名）。
