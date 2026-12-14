//! 智能体选项 —— 宿主端点与智能体自有选项的**字段声明**
//!
//! ## 角色
//!
//! agent 插件是**选项宿主**：智能体页输入区下方的选项栏与智能体详情页的可修改项
//! 是**同一批字段**（工作目录 + 各插件贡献的沙箱 / Model / 心跳任务）。
//! 本模块只声明**智能体自有**的工作目录；其余由贡献方在自己的
//! `traverse(available_options)` 分支注册（sandbox → 沙箱、model → Model、
//! `heartbeat` → 心跳任务）。子智能体不贡献选择字段，绑定只来自既有权威事实。
//!
//! 原「执行风险 / 运行模式」两项已随裁决 B 纳入沙箱档案内部：智能体不再
//! 单独选择安全参数，只选一个沙箱；审批语义由沙箱句柄按 id 解析后写回 ctx。
//!
//! ## 三条通路（设计文档 §3.2）
//!
//! ```text
//! 定义   <根>/agent/<id> → node.schema               = DetailDefinition { binding: "option", … }
//!        <根>/agent      → new_type.schema          = 同一份
//! 当前值 <根>/agent/<id> → node.attributes.metadata  （键 = 定义里的字段 key）
//! 落库   vdfs.write(<根>/agent/<id>, {"metadata": {<字段 key>: <值>}})
//! ```
//!
//! 定义只声明「有哪些字段、候选有哪些、什么条件禁用」——**不带当前值**，
//! 因此与「是哪个智能体」无关：可在智能体清单里算一次、给每一项复用。
//!
//! ⚠️ 不设并行的 `options/list` 通道（`OptionNode` 节点协议，带
//! `action.endpoint` / `action.bind` 点路径 / `display` 显示策略），已于
//! 2026-09-23 整体下线：同一件事有两条下发通道，而守卫不会因为「两边说的
//! 不一样」变红。
//!
//! ## order 约定（跨插件协调，禁止插件间直接依赖）
//!
//! 插件之间不可见，故 order 采用**号段约定**（各自定义本地常量）：
//! `10` 工作目录 / `30` Model / `60` 心跳任务（心跳调度插件，本表
//! 只登记号段、不声明那个字段）/ `70` 沙箱（sandbox 插件贡献，承接原 `40` 风险
//! 与 `50` 模式两项安全选项）；`20` 子智能体选择与 `40` / `50` 号段已退役。
//! 新增贡献方取空闲号段。
//!
//! 号段只用于**收集层排序**，不下发：前端收到的是已排好序的字段数组
//! （见 `symbio_platform::sdk::capability::option` 的 `capability_option_fields`）

use super::capabilities::collect_options;
use super::plugin::AgentPlugin;
use crate::PLUGIN_ID_AGENT;
use serde_json::json;
use std::sync::Arc;
use symbio_platform::kernel::plugin::PluginInvokeRequest;
use symbio_platform::kernel::present::{
    DetailAction, DetailCondition, DetailDefinition, DetailField, DetailOption, DetailSection,
    DETAIL_PICK_DIRECTORY,
};
use symbio_platform::sdk::capability::capability_option_fields;
use symbio_plugin_api::vdfs_delete;

/// 智能体自有选项的展示顺序（号段见模块文档）
const ORDER_WORKDIR: i32 = 10;

impl AgentPlugin {
    /// 智能体自有选项的**字段声明**（供 `node.schema` 下发）。
    ///
    /// 只声明**有哪些字段**，**不带当前值**——值随节点 `attributes.metadata`
    /// 下发（设计文档 §3.2）。因此本函数与「是哪个智能体」无关：可在智能体清单里
    /// 算一次、给每一项复用（清单一次取全是既有取向，见
    /// `../docs/109-vdfs-agent-messages.md`）。
    ///
    /// 返回 `(order, field)`：`order` 只给收集层排序用，不下发。
    pub(crate) fn agent_option_fields(&self) -> Vec<(i32, DetailField)> {
        vec![(ORDER_WORKDIR, workdir_field())]
    }

    /// 智能体的**选项定义**（`binding = "option"`）——选项栏与智能体详情页共用同一份。
    ///
    /// 载体有两处，内容同一份（一处真相、两处投递）：已落盘智能体挂
    /// `VdfsNode::schema`，
    /// 新建草稿挂 `AdrNewType::schema`。
    ///
    /// 本定义同时承载智能体详情页**头部动作区**的动作（`actions`）——智能体的详情是
    /// 注册 editor（聊天工作区），但「有哪些动作」仍属 provider 的自述：它与 agent /
    /// model / mcp 走同一条通道（后端声明、前端只渲染），而不是由前端硬编码一条
    /// 类型专属动作。选项栏（紧凑渲染形态）只读 `sections`，忽略 `actions`。
    ///
    /// ## 为什么不需要请求上下文
    ///
    /// 定义只声明「有哪些字段与候选」，值与「是哪个智能体」都不在这里
    /// （设计文档 §6）——所以这里用一个**空的请求上下文**收集，且这正是它相对
    /// 旧形态的关键简化：同一份定义在「新建草稿」与「已落盘智能体」两个载体上
    /// 逐字节相同，`default` 也始终表示「后端的缺省回落」而非当前值。
    ///
    /// 收集走 `available_options` 广播（各贡献方在同一契约下注册字段）。收集失败
    /// 时按机制约定降级为**空定义**（选项栏退化为不显示），不阻断智能体页。
    ///
    /// ⚠️ 每次调用都会广播一次全项目收集——候选项（provider 表）是运行期数据，
    /// 故不做缓存；若将来成为热点，正确的做法是在**机制层**给
    /// VDFS 动作分发加「自述可缓存」的通用开关，而不是给智能体开特例。
    pub(crate) async fn build_option_definition(&self) -> DetailDefinition {
        let ctx: Arc<dyn PluginInvokeRequest> = Arc::new(
            symbio_platform::kernel::plugin::PluginSimpleRequest::new(None, None),
        );
        let parent = self.get_parent();
        let visitor = collect_options(parent.as_ref(), &ctx).await;
        DetailDefinition {
            // 「值来自外部（节点 metadata），提交只回纯字段值」——与各贡献方的
            // `form` 字段（如 `heartbeat`）同一绑定
            binding: "option".to_string(),
            title_fallback: Some("智能体选项".to_string()),
            sections: vec![DetailSection {
                title: None,
                collapsed: false,
                visible_when: None,
                fields: capability_option_fields(&*visitor).await,
            }],
            actions: agent_detail_actions(),
            ..Default::default()
        }
    }
}

/// 智能体详情页的动作区声明（与 agent / model / mcp 的 `detail_definition` 同一职责）。
///
/// - **进入下一级**（`open-container`）：智能体的内部结构（转写 / 收件箱 / 子智能体 /
///   历史打包智能体 / 工作目录树）在 VDFS 上是「智能体同名目录」，由页面层
///   `browseInto(节点路径)` 进入。它是**纯导航**、与访问位无关，位置由前端机制
///   固定在动作区最右端（`mergeDetailActions`）。
/// - **编辑 / 状态**：智能体自身的定义页与状态页，都由 `client_action_effects` 声明
///   为相对子段名的 `reveal`，并带 `detail: true`——前端打开的是**专注详情页**
///   （表单 / 只读面板 + 返回键），不是三栏资源浏览器；前端不认识这两个业务名字。
/// - **删除**（`vdfs.delete`）：机制内置动作（任何可写节点都能删）。这里**自己声明**
///   而不交给访问层补：本定义同时挂在清单条目与 `new_type.schema` 两处，要求逐字节
///   相同（一处真相、两处投递）；访问层只补「单实例 schema」，补在这里会只落在
///   投递的一半上。只读实例（归档备份）由渲染器按访问位滤掉写类动作。
///
/// 四条都 `when = is_existing`：草稿（新建态）没有同名目录可进入、也没有可打包的
/// 历史。这条判据与 agent 的「导入整包」（`is_existing == false`）用的是同一个
/// 机制键，前端只有一份求值实现。
fn agent_detail_actions() -> Vec<DetailAction> {
    vec![
        // 「编辑」= 在智能体目录里选中自己的定义页（通用表单改名称），不再是
        // 智能体头上的内联重命名。相对子段名由 provider 声明为 reveal effect。
        DetailAction {
            id: "edit".to_string(),
            label: "编辑".to_string(),
            style: "icon".to_string(),
            icon: Some("✏️".to_string()),
            when: Some(DetailCondition {
                key: "is_existing".to_string(),
                equals: Some(json!(true)),
                ..Default::default()
            }),
            ..Default::default()
        },
        // 「状态」= 进入智能体自己的状态页；上下文水位与用量都在那里，工作区
        // 不再各处摆读数。
        DetailAction {
            id: "status".to_string(),
            label: "状态".to_string(),
            style: "icon".to_string(),
            icon: Some("📊".to_string()),
            when: Some(DetailCondition {
                key: "is_existing".to_string(),
                equals: Some(json!(true)),
                ..Default::default()
            }),
            ..Default::default()
        },
        DetailAction {
            id: "open-container".to_string(),
            label: "进入下一级".to_string(),
            style: "primary".to_string(),
            icon: Some("📂".to_string()),
            payload: Some(json!({ "kind": PLUGIN_ID_AGENT })),
            when: Some(DetailCondition {
                key: "is_existing".to_string(),
                equals: Some(json!(true)),
                ..Default::default()
            }),
            ..Default::default()
        },
        DetailAction {
            id: vdfs_delete::ACTION_KEY.to_string(),
            label: "删除".to_string(),
            style: "danger".to_string(),
            busy_label: Some("删除中…".to_string()),
            when: Some(DetailCondition {
                key: "is_existing".to_string(),
                equals: Some(json!(true)),
                ..Default::default()
            }),
            ..Default::default()
        },
    ]
}

// ==================== 选项收集器已迁出 ====================
//
// 选项收集机制（宿主侧）的 `collect_options` 与其平行物 `collect_capabilities`
// 同处一地，见 `super::capabilities`——判据是「一域一文件」：两个 traverse 收集器
// 是同一件事的两半，不应分居两文件。

// ==================== 字段声明（`node.schema`） ====================
//
// 全是**纯函数、与智能体无关**（可在智能体清单里算一次、给每一项复用）：
// 这里只说「字段叫什么、候选有哪些、什么条件禁用」，值不在这里。

/// 造一个候选项（`value → label`，可带一行说明）
fn option(value: &str, label: &str, description: &str) -> DetailOption {
    DetailOption {
        value: value.to_string(),
        label: label.to_string(),
        description: (!description.is_empty()).then(|| description.to_string()),
    }
}

/// 工作目录：机制原生取值原语（`pick = directory`）→ 写回 `metadata.workdir`。
///
/// 锁定条件由**声明**给出（`disabled_when`），不由 Rust 算成一个布尔：
/// 「已绑定目录**且**已有对话历史」⇒ 不能更换（不同目录的上下文混在一起会干扰
/// 模型）。两个条件都要——只看「有历史」会把「有历史但从未绑定目录」的智能体也锁上，
/// 那本来是可以选的。
///
/// 条件求值的作用域是 `{ ...node.attributes, ...字段值 }`（设计文档 §3.5）：
/// `message_count` 来自节点，`workdir` 来自字段自身。
///
/// ⚠️ 「有历史」写成 `truthy: true` 而**不是** `not_equals: 0`：草稿节点没有任何
/// 属性，`message_count` 缺席。`truthy` 对缺席键求值为 `false`（= 没有历史，可
/// 自由选择），而 `not_equals: 0` 对缺席键求值为 `true`（= 有历史）——那会让
/// **新建智能体时工作目录一上来就锁死**。`truthy` 同时覆盖 `0`（无历史）与非 `0`。
///
/// `options` 在这里当**值→标签表**用（`path` 没有候选菜单）：未设置时按钮显示
/// 「未选择目录」，而不是把字段名印上去——紧凑渲染形态的取值规则见
/// [`DetailField::options`] 与前端 `schemas/adrForm.compactFieldText`。
fn workdir_field() -> DetailField {
    DetailField {
        key: "workdir".to_string(),
        label: "工作目录".to_string(),
        // 一句话覆盖两种状态：未锁定时前一句是全部；锁定时按钮变灰，这里就是原因
        description: Some(
            "智能体的工作目录（决定文件工具的作用范围）；已有对话历史后不可更换\
             （如需换目录请新建智能体）"
                .to_string(),
        ),
        widget: "path".to_string(),
        icon: Some("📁".to_string()),
        pick: Some(DETAIL_PICK_DIRECTORY.to_string()),
        options: vec![option("", "未选择目录", "")],
        disabled_when: Some(DetailCondition {
            all: vec![
                DetailCondition {
                    key: "message_count".to_string(),
                    truthy: Some(true),
                    ..Default::default()
                },
                DetailCondition {
                    key: "workdir".to_string(),
                    truthy: Some(true),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests;
