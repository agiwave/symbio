//! 判决两次路由的**线格式**：`classify/decide` 与 `classify/parse` 的载荷。
//!
//! ## 为什么在本插件里，而不在契约层
//!
//! 两个形状的消费方都只有本插件：`decide` 的请求由本插件自己的债表备出、由本插件的
//! 路由解析；`parse` 的请求同样只被本插件的路由读到。跨插件共享的只有 [`Verdict`]
//! （生产方 `classify`，消费方 `compose` / `agent`），它住在
//! `symbio_platform::contract::dialog`。
//!
//! 按「依赖方 ≥ 2 且分处不同插件才进共享层」的准入判据（DE-023 规则 B），只有一个
//! 消费方的形状跟随消费方：放在契约层等于让本插件的载荷形状占用插件 ABI，还得为它
//! 维护一条没有第二个消费方的门面出口。
//!
//! ## `ACTION_KEY` 只当载荷桶名用
//!
//! 这两条是**路径路由**（`classify/decide` / `classify/parse`），线上信封没有动作标识，
//! 宿主把 body 落进通用载荷桶，路由侧用 `ctx.payload::<T>()` 取——而那个泛型读法要用
//! `T::ACTION_KEY` 定位自己的桶并回退到通用桶，所以类型仍要实现 [`ActionRequest`]。
//! 名字的**定义处**只有一个：[`super::decl`] 的行名 / 路由名常量；这里只做绑定，不写
//! 第二份字面量。

use serde::{Deserialize, Serialize};

use symbio_plugin_api::chat_node::ChatNode;
use symbio_plugin_api::{ActionRequest, PromptMessage, Verdict};

use super::decl::{CLASSIFY_DECIDE, CLASSIFY_PARSE};

/// `classify/decide` 的入参：这一轮发生了什么。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct DecideRequest {
    /// 会话主体（**主体地址**，插件据此取自己的上下文；两个插件都不持有会话状态）
    pub principal: String,
    /// 用户这一轮说的话；无用户输入时为 `None`（如后台触发的判定）
    #[serde(default)]
    pub utterance: Option<String>,
    /// **对话线**投影（`agent` 经 `context::conversation_view` 投影后随请求带来）。
    ///
    /// 判「已知事实能否直答」只需要这条线；`classify` 不读存储、不认节点树。
    #[serde(default)]
    pub context: Vec<ChatNode>,
}

/// `classify/decide` 的回包：判决本身，或一次**待跑的模型往返**。
///
/// 契约把这两件事分成两个变体，编排层据此决定**要不要派发**：
///
/// - [`DecideOutcome::Decided`]：已经判完（规则短路 / 本轮没有用户发言）——零入账格；
/// - [`DecideOutcome::NeedsModel`]：请引擎打一次模型，附一份**计划**。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub(crate) enum DecideOutcome {
    /// 判完了（规则短路命中 / 本轮没有用户发言）：**零模型往返**。
    Decided {
        /// 判决（闭集枚举）。
        verdict: Verdict,
    },
    /// 需要一次模型往返：编排层按 [`Plan`] 派发，把应答交回 `classify/parse`。
    NeedsModel {
        /// 这一次往返的**计划**。
        plan: Plan,
    },
}

/// 一次判决模型往返的**计划**（`classify` 备好，编排层执行）。
///
/// 三个字段都是**执行所需的全部**：提示词、消息、模型。三者缺一，编排层就得反过来
/// 猜。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Plan {
    /// 系统提示词（内置那份或本插件配置覆盖的那份）。
    pub system_prompt: String,
    /// 消息（对话线投影 + 本轮这句话）。
    pub messages: Vec<PromptMessage>,
    /// 判决偏好的模型配置完整地址（model owner 生产的 `model_adr`）。
    ///
    /// `None` = 用**会话选定**的那一个（地址取不到时也落回它——降级而不失效）。
    #[serde(default)]
    pub model_adr: Option<String>,
}

/// `classify/parse` 的入参：会话主体与分类器的应答正文。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ParseRequest {
    /// 会话主体（**主体地址**，插件据此取自己的上下文）。
    pub principal: String,
    /// 分类器的应答正文（自由文本）。
    pub text: String,
}

impl ActionRequest for DecideRequest {
    const ACTION_KEY: &'static str = CLASSIFY_DECIDE;
}

impl ActionRequest for ParseRequest {
    const ACTION_KEY: &'static str = CLASSIFY_PARSE;
}
