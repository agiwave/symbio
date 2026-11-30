// 编译期装配清单 —— **由 `scripts/facts/assembly.mjs` 生成，请勿手改**。
//
// 事实源：`crates/symbio-plugin-<id>/PLUGIN.yml`。加插件 = 建目录 + 写声明 + 代码，
// 本文件与 `assembly.rs` 都不需要人改；漂移由 `gen-facts --check` 判红。
// dead-code-allow R-003: 插件 id / 装配清单是部署契约面，未用常量仍须存在（owner: scripts/facts/assembly.mjs 生成，每个插件目录的 PLUGIN.yml 是唯一声明处）

// ============ 插件工厂 id（部署身份） ============

/// 协同智能体：成员发现、默认智能体与群聊回复
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_AGENT: &str = "agent";

/// 通用群聊：房间、成员、消息与参与方接入，不认识智能体
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_CHAT: &str = "chat";

/// 对话面·判决（无它 ⇒ 全部输入直接进工具循环）
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_CLASSIFY: &str = "classify";

/// 上下文压缩：超水位时把本轮之前的上下文压成一份快照（落 session.consolidated）
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_COMPACT: &str = "compact";

/// 对话面·措辞（无它 ⇒ 无对话面文本，worker 正文照旧）
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_COMPOSE: &str = "compose";

/// 执行容器
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_COMPOSITE: &str = "composite";

/// 目标自生成：把「欲」的表达折成意图视图，并把升格做成自申报的债
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_CONATION: &str = "conation";

/// 成本台账：把事件自带的实测耗时按主体折成一本书（熔断与出口共用的那一个口径）
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_COST: &str = "cost";

/// 事件总线
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_EVENT_BUS: &str = "event_bus";

/// 未来预测：把任务事实折成「还剩多少没完成」的读数视图（名册 #34）
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_FORECAST: &str = "forecast";

/// 外部 API 网关
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_GATEWAY: &str = "gateway";

/// 项目术语表：一个工具、一条领域事实、一条效果行为（含重复定义的前置判断）、一个上下文段
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_GLOSSARY: &str = "glossary";

/// 心跳调度：会话空闲后自主开一轮（经地址面写会话收件箱，随每棵子树分形）
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_HEARTBEAT: &str = "heartbeat";

/// 系统根
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_HOME: &str = "home";

/// 钩子
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_HOOK: &str = "hook";

/// 本地文件
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_LOCAL: &str = "local";

/// 工具
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_MCP: &str = "mcp";

/// 记忆：智能体自身（分形）+ 工作区（WORKDIR 继承父会话），两作用域同属一个所有者
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_MEMORY: &str = "memory";

/// 模型服务（子智能体自己的模型；子树会话自行解析）
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_MODEL: &str = "model";

/// 人格：一处定义「我是谁」，两条输出面（轮内正文 / 对话措辞）读同一段
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_PERSONA: &str = "persona";

/// 插件管理与配置入口
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_MANAGER: &str = "plugin_manager";

/// 我的：当前用户资料与固定自动入群成员
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_PROFILE: &str = "profile";

/// 声誉台账：把承诺三格折成各主体的守约与违约账（淘汰裁决与出口共用的那一个口径）
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_REPUTATION: &str = "reputation";

/// 安全运行环境（沙箱）
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_SANDBOX: &str = "sandbox";

/// 会话
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_SESSION: &str = "session";

/// 智能体自身的信息设置与指令（分形：系统树与每棵子树各有一份）
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_SETTING: &str = "setting";

/// 技能
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_SKILL: &str = "skill";

/// 时延分层：按派发档折叠时延 / 兜底 / 跨度三列（单片读数 + 跨会话合并）
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_SLO: &str = "slo";

/// 子智能体（子 Agent 的管理与连接 —— 分形）
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_SUBAGENT: &str = "subagent";

/// 任务表：清单声明成事实、独立验证与返工、就绪集调度与调度段
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_TASK: &str = "task";

/// 消息渠道
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_TELEGRAM: &str = "telegram";

/// 工具世界（执行 / 路由 / 结果提取）
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_TOOL: &str = "tool";

/// 界面偏好（外观 / 提示音 / 关于）的后端权威数据
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_UI_PREFS: &str = "ui_prefs";

/// VDFS 根（单槽归系统 Agent）
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_VDFS: &str = "vdfs";

/// 网络访问
// dead-code-allow R-001: 插件 id 是部署身份，未被引用不等于可删（同文件头 R-003）
pub const PLUGIN_ID_WEB: &str = "web";

/// 子 Agent 子树默认挂载的插件清单（按 `plugin_order` 排序）。
#[rustfmt::skip]
pub const ASSEMBLY_SUB_AGENT_PLUGINS: &[&str] = &[
    "plugin_manager", // 插件管理与配置入口
    "event_bus", // 事件总线
    "chat", // 通用群聊：房间、成员、消息与参与方接入，不认识智能体
    "profile", // 我的：当前用户资料与固定自动入群成员
    "agent", // 协同智能体：成员发现、默认智能体与群聊回复
    "session", // 会话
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
    "compact", // 上下文压缩：超水位时把本轮之前的上下文压成一份快照（落 session.consolidated）
    "local", // 本地文件
    "sandbox", // 安全运行环境（沙箱）
    "tool", // 工具世界（执行 / 路由 / 结果提取）
    "web", // 网络访问
    "mcp", // 工具
    "telegram", // 消息渠道
    "hook", // 钩子
    "subagent", // 子智能体（子 Agent 的管理与连接 —— 分形）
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
    "agent", // 协同智能体：成员发现、默认智能体与群聊回复
    "session", // 会话
    "task", // 任务表：清单声明成事实、独立验证与返工、就绪集调度与调度段
    "classify", // 对话面·判决（无它 ⇒ 全部输入直接进工具循环）
    "compose", // 对话面·措辞（无它 ⇒ 无对话面文本，worker 正文照旧）
    "model", // 模型服务（子智能体自己的模型；子树会话自行解析）
    "compact", // 上下文压缩：超水位时把本轮之前的上下文压成一份快照（落 session.consolidated）
    "local", // 本地文件
    "sandbox", // 安全运行环境（沙箱）
    "tool", // 工具世界（执行 / 路由 / 结果提取）
    "web", // 网络访问
    "mcp", // 工具
    "hook", // 钩子
    "subagent", // 子智能体（子 Agent 的管理与连接 —— 分形）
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
    "session", // 会话
    "model", // 模型服务（子智能体自己的模型；子树会话自行解析）
    "vdfs", // VDFS 根（单槽归系统 Agent）
    "ui_prefs", // 界面偏好（外观 / 提示音 / 关于）的后端权威数据
];
