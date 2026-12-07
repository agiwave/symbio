// 编译期装配清单 —— **由 `scripts/facts/assembly.mjs` 生成，请勿手改**。
//
// 事实源：`crates/symbio-plugin-<id>/PLUGIN.yml`。加插件 = 建目录 + 写声明 + 代码，
// 本文件与 `assembly.rs` 都不需要人改；漂移由 `gen-facts --check` 判红。
// dead-code-allow R-003: 装配清单是部署契约面，未用常量仍须存在（owner: scripts/facts/assembly.mjs 生成，每个插件目录的 PLUGIN.yml 是唯一声明处）

// ============ 跨 crate 必须认识的插件 id（地址根 / 装配拓扑） ============
//
// 其余插件 id 归各自 crate 的 `pub(crate) const PLUGIN_ID_X` 自持：部署身份在
// 它自己的模块里，core 不持有「全部插件名」的字典（见生成器模块文档）。

/// 会话树挂载段：ingress 按它划外部 Model 的地址域（`<根>/agent/...`）
// dead-code-allow R-001: 读者在依赖图下方（ingress / runtime / 装配方），没有它就只能写裸字面量
pub const PLUGIN_ID_AGENT: &str = "agent";

/// 系统树容器：`home` 按它构造根容器
// dead-code-allow R-001: 读者在依赖图下方（ingress / runtime / 装配方），没有它就只能写裸字面量
pub const PLUGIN_ID_COMPOSITE: &str = "composite";

/// 装配根：`crates/symbio/src/init.rs` 用它建根插件
// dead-code-allow R-001: 读者在依赖图下方（ingress / runtime / 装配方），没有它就只能写裸字面量
pub const PLUGIN_ID_HOME: &str = "home";

/// 工具分发容器：`composite` 按它识别工具子插件
// dead-code-allow R-001: 读者在依赖图下方（ingress / runtime / 装配方），没有它就只能写裸字面量
pub const PLUGIN_ID_LOCAL: &str = "local";

/// 插件管理入口：`composite` 不把它当普通子插件
// dead-code-allow R-001: 读者在依赖图下方（ingress / runtime / 装配方），没有它就只能写裸字面量
pub const PLUGIN_ID_MANAGER: &str = "plugin_manager";

/// 界面偏好：`plugin_manager` 跳过它的重复条目（有专属入口）
// dead-code-allow R-001: 读者在依赖图下方（ingress / runtime / 装配方），没有它就只能写裸字面量
pub const PLUGIN_ID_UI_PREFS: &str = "ui_prefs";

/// 资源寻址入口段：ingress / runtime / CLI 在插件实例出现之前就要认出 `vdfs/<地址>`
// dead-code-allow R-001: 读者在依赖图下方（ingress / runtime / 装配方），没有它就只能写裸字面量
pub const PLUGIN_ID_VDFS: &str = "vdfs";

/// 子 Agent 子树默认挂载的插件清单（按 `plugin_order` 排序）。
#[rustfmt::skip]
pub const ASSEMBLY_SUB_AGENT_PLUGINS: &[&str] = &[
    "plugin_manager", // 插件管理与配置入口
    "event_bus", // 事件总线
    "chat", // 通用群聊：房间、成员、消息与参与方接入，不认识智能体
    "profile", // 我的：当前用户资料与固定自动入群成员
    "agent", // 智能体
    "task", // 任务表：清单声明成事实、独立验证与返工、就绪集调度与调度段
    "heartbeat", // 心跳调度：会话空闲后自主开一轮（经地址面写会话收件箱，随每棵子树分形）
    "persona", // 人格：一处定义「我是谁」，两条输出面（轮内正文 / 对话措辞）读同一段
    "conation", // 目标自生成：把「欲」的表达折成意图视图，并把升格做成自申报的债
    "slo", // 时延分层：按派发档折叠时延 / 兜底 / 跨度三列（单片读数 + 跨会话合并）
    "cost", // 成本台账：把事件自带的实测耗时按主体折成一本书（熔断与出口共用的那一个口径）
    "classify", // 对话面·判决（无它 ⇒ 全部输入直接进工具循环）
    "reputation", // 声誉台账：把承诺三格折成各主体的守约与违约账（淘汰裁决与出口共用的那一个口径）
    "forecast", // 未来预测：把任务事实折成「还剩多少没完成」的读数视图（名册 #34）
    "compose", // 对话面·措辞（无它 ⇒ 无对话面文本，worker 正文照旧）
    "model", // 模型服务（子智能体自己的模型；子树会话自行解析）
    "compact", // 上下文压缩：超水位时把本轮之前的上下文压成一份快照（落 agent.consolidated）
    "local", // 本地文件
    "sandbox", // 安全运行环境（沙箱）
    "tool", // 工具世界（执行 / 路由 / 结果提取）
    "web", // 网络访问
    "mcp", // 工具
    "telegram", // 消息渠道
    "hook", // 钩子
    "skill", // 技能
    "gateway", // 外部 API 网关
    "vdfs", // VDFS 根（单槽归系统 Agent）
    "memory", // 记忆：智能体自身（分形）+ 工作区（WORKDIR 继承父会话），两作用域同属一个所有者
    "setting", // 智能体自身的信息设置与指令（分形：系统树与每棵子树各有一份）
    "glossary", // 项目术语表：一个工具、一条领域事实、一条效果行为（含重复定义的前置判断）、一个上下文段
    "ui_prefs", // 界面偏好（外观 / 提示音 / 关于）的后端权威数据
];

/// **核心插件**——默认装配且不可删除。这是注入 `REQUIRED_PLUGINS` 的唯一清单（）。
#[rustfmt::skip]
pub const ASSEMBLY_CORE_PLUGINS: &[&str] = &[
    "plugin_manager", // 插件管理与配置入口
    "event_bus", // 事件总线
    "chat", // 通用群聊：房间、成员、消息与参与方接入，不认识智能体
    "profile", // 我的：当前用户资料与固定自动入群成员
    "agent", // 智能体
    "task", // 任务表：清单声明成事实、独立验证与返工、就绪集调度与调度段
    "classify", // 对话面·判决（无它 ⇒ 全部输入直接进工具循环）
    "compose", // 对话面·措辞（无它 ⇒ 无对话面文本，worker 正文照旧）
    "model", // 模型服务（子智能体自己的模型；子树会话自行解析）
    "compact", // 上下文压缩：超水位时把本轮之前的上下文压成一份快照（落 agent.consolidated）
    "local", // 本地文件
    "sandbox", // 安全运行环境（沙箱）
    "tool", // 工具世界（执行 / 路由 / 结果提取）
    "web", // 网络访问
    "mcp", // 工具
    "hook", // 钩子
    "skill", // 技能
    "vdfs", // VDFS 根（单槽归系统 Agent）
    "memory", // 记忆：智能体自身（分形）+ 工作区（WORKDIR 继承父会话），两作用域同属一个所有者
    "setting", // 智能体自身的信息设置与指令（分形：系统树与每棵子树各有一份）
    "ui_prefs", // 界面偏好（外观 / 提示音 / 关于）的后端权威数据
];

/// **可选插件**——不默认装配，出现在插件市场里，安装后与核心插件同权（）。
#[rustfmt::skip]
pub const ASSEMBLY_OPTIONAL_PLUGINS: &[&str] = &[
    "heartbeat", // 心跳调度：会话空闲后自主开一轮（经地址面写会话收件箱，随每棵子树分形）
    "persona", // 人格：一处定义「我是谁」，两条输出面（轮内正文 / 对话措辞）读同一段
    "conation", // 目标自生成：把「欲」的表达折成意图视图，并把升格做成自申报的债
    "slo", // 时延分层：按派发档折叠时延 / 兜底 / 跨度三列（单片读数 + 跨会话合并）
    "cost", // 成本台账：把事件自带的实测耗时按主体折成一本书（熔断与出口共用的那一个口径）
    "reputation", // 声誉台账：把承诺三格折成各主体的守约与违约账（淘汰裁决与出口共用的那一个口径）
    "forecast", // 未来预测：把任务事实折成「还剩多少没完成」的读数视图（名册 #34）
    "telegram", // 消息渠道
    "gateway", // 外部 API 网关
    "glossary", // 项目术语表：一个工具、一条领域事实、一条效果行为（含重复定义的前置判断）、一个上下文段
];

/// **不可停用的插件**——界面自身的底座（停用其中一个，少的是整个界面）。
#[rustfmt::skip]
pub const ASSEMBLY_UNDISABLABLE_PLUGINS: &[&str] = &[
    "plugin_manager", // 插件管理与配置入口
    "vdfs", // VDFS 根（单槽归系统 Agent）
    "ui_prefs", // 界面偏好（外观 / 提示音 / 关于）的后端权威数据
];

/// **必装插件**——不可删除的最小底座（`plugin_required: true`）。
/// 与核心集是两件事：核心集决定首次启动补哪些目录，本集只决定「能不能删」。
/// 删除拒绝（`uninstall`）与前端只读投影（`PluginEntry.required`）都查这一份。
#[rustfmt::skip]
pub const ASSEMBLY_REQUIRED_PLUGINS: &[&str] = &[
    "plugin_manager", // 插件管理与配置入口
    "model", // 模型服务（子智能体自己的模型；子树会话自行解析）
    "vdfs", // VDFS 根（单槽归系统 Agent）
    "ui_prefs", // 界面偏好（外观 / 提示音 / 关于）的后端权威数据
];
