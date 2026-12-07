//! 装配面 —— 「一棵标准插件树挂哪些插件」「哪些插件不许被停用」。
//!
//! ## 这里是门面，不是清单
//!
//! 清单的 **owner 是每个插件自己**：它在 `lib.rs` 里用
//! `submit_plugin_decl!(id: "x", order: N[, optional][, undisablable][, required])`
//! 自报「装在第几位、能不能被停用 / 卸载、是不是市场可选」。本模块只把
//! [`symbio_platform::deploy`] 的投影函数转出去，让消费方写 `symbio::assembly::…`。
//!
//! 为什么不在 `symbio-kernel` / `symbio-sdk`：装配声明**不是**上下文键（不走 `SymbioKey`、
//! 不进 `ctx`），**也不是**路由地址——它描述的是「这棵插件树里我是谁」。容器只经
//! [`symbio_platform::sdk::keys::REQUIRED_PLUGINS`] 接收「默认装配哪些」这一条结果。
//!
//! ## 消费方
//!
//! | 投影 | 消费方 |
//! |---|---|
//! | [`sub_agent_plugins`] | 文档与审计口径：所有 `sub_agent` 插件（含可选的） |
//! | [`core_plugins`] | `crates/symbio-plugin-home`（系统树）· 子 Agent 树的 owner 插件——**默认装配**清单（开箱补目录），其中可删项由必装集之外的部分构成 |
//! | [`required_plugins`] | `crates/symbio-plugin-composite`（`is_required`：卸载拒绝）——不可删除的最小底座 |
//! | [`optional_plugins`] | `crates/symbio-plugin-plugin_manager`（插件市场候选） |
//! | [`undisablable_plugins`] | `crates/symbio-plugin-composite`（执行停用前查）· `crates/symbio-plugin-plugin_manager`（界面置灰） |
//! | [`role_plugins`] / [`role_plugin`] | 装配方按**角色**找兄弟插件（谁是根 / 容器 / 系统级 / 管理入口 / 界面偏好入口）——`home` · `composite` · `plugin_manager` · `crates/symbio` 的组合根 |
//! | [`PLUGIN_ID_*`](PLUGIN_ID_VDFS) | **只剩 `vdfs` 一处**：`is_readonly_allowed` 是「放行」语义，必须 fail-closed 地确认 route 通向 VDFS（只看 action 不够）。其余插件 id 一律由各自 `crates/symbio-plugin-<id>/src/lib.rs` 的 `pub(crate) const` 自持——含 `agent`：它在 ingress 的最后一处读者（实时订阅的默认域）已随「订阅必须声明地址」删除 |
//!
//! ## 加一个插件要动哪里
//!
//! 建 crate、写 `PLUGIN.yml`（路由与授权行）、在 `lib.rs` 里写一条 `submit_plugin_decl!`、
//! 写代码。本文件、`symbio-platform` 的 `deploy`、`symbio-plugin-api` 都是零改动——
//! 这是「加插件不改内核」的判据（DE-023）。
//!
//! ## 与 `plugin::ids` 的分工（该域已整体并入本模块）
//!
//! - 本模块：**部署事实**——一棵树装哪些、哪些不能关，以及「别人必须认识」的那几个 id；
//! - `plugin` 域：**协议面**——`Plugin` trait、信封、`PluginDir`、清单键。
//!   两者都以插件名为字面量，但一个是「这批插件怎么装」，一个是「插件对象长什么样」——
//!   问题不同，owner 也不同。
//! - 各插件自己：**自己的装配位与部署身份**（`submit_plugin_decl!` 与
//!   `pub(crate) const PLUGIN_ID_X`）。id 是插件的自述，不是 core 的字典：把它整表放进
//!   架构面，等于让每个插件都能按名字认出任何兄弟插件。
//!
//! ## 子 Agent 子树清单的事实与边界
//!
//! 子 Agent 是一棵 composite 插件树（与系统 Agent 同构，agent-directory-spec §1.1），
//! 构造时经 ctx 键 [`symbio_platform::sdk::keys::REQUIRED_PLUGINS`] 告知容器「必须挂哪些插件」。
//! 注入的是**核心集**（[`core_plugins`]），系统树那份（`crates/symbio-plugin-home` 的
//! `system_plugins()`）直接取同一个投影，因此不存在需要手工同步的第二份字面量。可选插件
//! （[`optional_plugins`]）不进这张清单——它们不默认补目录，只在插件市场里供按需安装。
//! 差异**不在清单里**，而在收集期的**作用域**：
//!
//! - `vdfs`（VDFS 根）是**单槽**注册，归系统 Agent 独占。子树**会构造**自己的
//!   `vdfs` 实例（故本清单在列），但它的**注册**经 owner 插件的作用域访问器在每一层丢弃。
//! - `model` **在列**：子智能体有自己的模型服务——子树会话收集能力时以**子容器**
//!   为 parent，子树 `model` 注册进该次收集自己的管理器；父会话收集期，子树的
//!   `model` 注册才经 `SubAgentVisitor` 丢弃（单槽，防子树模型劫持父会话）。
//! - 其余插件（含 `agent` 自身、`plugin_manager`、`memory`）都在列：子树因此与父树
//!   **结构相同**。`memory` 尤其必须分形：子智能体自己的 `AGENTS.md` 由子树里那个
//!   `memory` 实例读写与注入——系统树那份管的是 `{homedir}/AGENTS.md`，两者是**同一个
//!   插件的两个实例**，不是两份实现。
//! - 任意层级复用同一清单：若子 Agent 自己再挂子 Agent，同一清单 + 同一套构造逻辑
//!   自动套用，不存在「支持子 Agent 却不支持子 Agent 的子 Agent」的特例。
//!
//! 若将来两侧确需分叉，**加一条只属于某一侧的声明并写清理由**——不要恢复「两张各写
//! 一遍、靠人同步」的形态：两份各自演化的清单会静默漂移。
//!
//! ## 在列 ≠ 不可卸载：`classify` / `compose` 为什么在列
//!
//! 对话面拆成两个插件（`classify` 判决 · `compose` 措辞），两者的**卸载平凡值**是
//! 「全部输入直接进工具循环」「没有对话面文本，worker 正文照旧」——即卸载前的行为。
//! 它们在**本清单**（⇒ 目录自动补出、默认可达）而不是在 [`undisablable_plugins`]：
//! 本清单管的是「一棵标准树默认挂什么」，与「能不能停用」是两件事。停用是**装配期**
//! 动作（不构造 ⇒ 路由 `NotFound` ⇒ 消费方按「缺插件」处理）；可卸载项留在本清单是
//! 「有这个插件就拥有这个能力」的默认态——一个智能体开箱即能与人对话。
//!
//! ## 不可停用的判据
//!
//! 停用一个普通插件（如 `tool`）少的是一个功能；停用 [`undisablable_plugins`] 里的任何
//! 一个，少的是**整个界面**：前端所有资源页都经 `vdfs` 取数，插件清单与启停按钮都长在
//! `plugin_manager` 的页面上。于是用户会看到一个再也点不到「启用」的界面，只能去磁盘上
//! 改 `PLUGIN.yml`——那不是权限设计，是自断其路。因此它是一条**装配期**判据：容器在
//! 执行停用前查投影，而声明来自插件自己（「我关掉自己会让界面失能」是它最清楚的事）。
//!
//! ## 必装自报的代价与救济
//!
//! 必装集现在也是插件自述（`required` 旗标），于是任何插件都能把自己标成不可删。救济
//! 不是把裁决权收回去，而是让**扩张可见**：`crates/symbio/src/assembly_acceptance.test.rs`
//! 的 `required_set_only_shrinks` 对着一份显式期望值判精确相等——减少免费（改期望值即可），
//! 增加必须出现在 diff 里并说明「缺了它为什么一次会话都跑不起来」。
//!
//! ## id 的事实与边界
//!
//! **值**与**标识符**分开：值（`"home"`）是跨进程 / 跨文件的字面量——插件目录名、
//! `PLUGIN.yml` 的 `plugin_provider`、前端路由前缀都取它，**不能改**；标识符只服务
//! 编译期，必须让调用点自证归属，故加 `PLUGIN_ID_` 前缀。插件自己的 `PLUGIN.yml` 与
//! 目录名是运行期同一答案；常数表是编译期的镜像，由 `plugin-entry-audit` 的 E-001 / E-016
//! 守着三方一致。
//!
//! 名单外的 id **不在这里**：`crates/symbio-plugin-<id>/src/lib.rs` 自持一条
//! `pub(crate) const`，值仍与目录名 / `PLUGIN.yml` 同一答案（E-001 从全局常量表校验）。
//!
//! ## 兄弟插件之间问角色，不问名字
//!
//! 「谁是容器」「谁是根」「谁提供管理入口」是**装配拓扑**，不是身份：把这些名字写进
//! 消费方的代码，等于让 `home` 认识 `composite`、让 `plugin_manager` 认识 `ui_prefs`，
//! 而这层认识没有任何机制维护——改名时编译器不报错，只有运行期挂不出子容器才被发现。
//! 故它们改为**插件自报角色**（`submit_plugin_decl!` 的 `roles: [...]`），消费方查
//! [`role_plugin`] / [`role_plugins`]：问不到就没有这个功能，而不是挂在一句无人维护的
//! 约定上。角色随声明一起是**链接事实**，子集装配里没有兄弟插件就没有那个角色。
//!
//! 只有「读者位于依赖图下方、且读的不是身份而是**地址语法**」的两个段留在架构面——
//! `agent` / `vdfs`，理由逐条写在 `symbio-platform/src/deploy/mod.rs` 的常量上。
//!
//! - **LLM 工具名不在这里**：工具名是 `CapabilityMeta.name` 短名，属各插件自己的
//!   实现细节（`agent_run` 由 owner 插件注册，`vdfs_*` 由
//!   `crates/symbio-platform/src/contract/vdfs_test.rs` 等动作模块派生），不经全局注册表。
//! - **model 协议 id 不在这里**：协议 id 是插件内部实现细节，定义在
//!   `crates/symbio-plugin-model/src/protocols/mod.rs`；core 既不暴露 `MODEL_PROTOCOL_*` 常量，
//!   也不定义 `ModelProtocol` trait。
//! - **嵌入服务 id 不在这里**：它描述的是嵌入服务而非插件，归 `embedding` 域
//!   （`embedding::ids`）。
//! - **路由地址不在这里**：`<插件目录名>/<子路径>` 是调用路径而非对象身份，
//!   见 `crate::routes`。

pub use symbio_platform::deploy::*;

// 注：`SYSTEM_LEVEL_PROVIDERS`（「系统级插件不参与容器扫描」）不在这里——它只被
// `crates/symbio-plugin-composite` 一个模块消费，依赖方判据已让它下沉到该模块。
