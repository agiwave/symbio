//! 跨插件调用路径常量 —— **由 `scripts/facts/routes-rs.mjs` 生成，请勿手改**。
//!
//! 事实源：各插件自己目录里的 `PLUGIN.yml` 的 `plugin_routes:` 行（相对臂）。
//! 生成器按目录名补前缀、与该插件 `route()` 的真实臂（或 `VDFS_OPS`）核对后
//! 产出常量。加一条跨插件地址 = 改**自己目录**里的清单；手改本文件会被
//! `gen-facts --check` 判红。
//!
//! # 地址规则（展开见 `docs/003-design/006-插件路由与地址.md`）
//!
//! ## 一、地址只有两种形态
//!
//! | 形态 | 形状 | 谁写它 | 谁读它 |
//! |---|---|---|---|
//! | **绝对地址** | `<插件目录名>/<子路径>` | 调用方（`route(<地址>, …)` 传参） | 容器剥首段 → 目标插件的 `match` |
//! | **相对臂** | `<子路径>` | 目标插件自己的 `route` 体内 `match` | 容器剥完首段后剩下的那截 |
//!
//! 插件里的 `match` 只写相对臂，跨插件调用只写绝对地址——不要在插件内匹配绝对
//! 地址，也不要在调用侧写相对臂。
//!
//! ## 二、前缀是**插件目录名**，不是 `PluginMeta`
//!
//! 容器按目录名建实例表并分发（「目录名 = 实例名」），所以目录名才是路由前缀；
//! `PluginMeta::new` 的首参不参与路由（E-001 钉住两者相等）。
//!
//! ## 三、路径是 `route()` 的**参数**，直连方法**不带**
//!
//! 路径随调用逐层下传：容器剥掉首段后，把余段作参数转发给下一跳的 `route()`。
//! 判据不变：下一跳是 `route()` 还是方法调用。
//!
//! ## 四、本模块只收**有真实 Rust 调用方**的地址
//!
//! 前端要用的地址是 `route()` 臂的生成物（`packages/ui/src/constants/routes.gen.ts`），
//! 不在本模块登记。插件只声明自己要导出给 Rust 调用方的那几条，不为「将来可能
//! 用到」预置常量。生成器逐条在 `crates/` 的生产 `.rs`（已剥注释 / 测试 /
//! `use` 转出行，且排除本文件）里核对常量名，查不到消费方直接抛错——这条
//! 口径由 `scripts/facts/routes-rs.mjs` 的 `assertRustConsumers` 机检。
//!
//! # 命名
//!
//! 标识符去掉 `ROUTE_` 前缀后，必须**逐字等于**值的大写形式（`/` → `_`）。
//! 这条与「值必须是真实分发目标」一起由 `scripts/audits/plugin-entry-audit.mjs` 的
//! E-012 检查。

// ============ agent ============

/// agent/worker_ready — worker 启动闸门：恢复持久化委派链的身份行，再打开事实源写句柄。
pub const ROUTE_AGENT_WORKER_READY: &str = "agent/worker_ready";

// ============ compose ============

/// compose/wording — 按上游判决组织一段面向用户的文本。
pub const ROUTE_COMPOSE_WORDING: &str = "compose/wording";

// ============ event_bus ============

/// event_bus/subscribe — 建立进程内帧订阅连接（前端实时面与 CLI 都走它收会话帧）。
pub const ROUTE_EVENT_BUS_SUBSCRIBE: &str = "event_bus/subscribe";

// ============ home ============

/// home/get_homedir — 取回当前系统目录（homedir）与引导路径。
pub const ROUTE_HOME_GET_HOMEDIR: &str = "home/get_homedir";

/// home/reload — 热重载：切换 homedir（可选）并重建全部子插件。
pub const ROUTE_HOME_RELOAD: &str = "home/reload";

// ============ hook ============

/// hook/fire — 触发一次命名 hook（生命周期点调用，插件之间的通用挂钩）。
pub const ROUTE_HOOK_FIRE: &str = "hook/fire";

// ============ model ============

/// model/project_tools — 本轮工具名的协议投影：哪些能见、各自叫什么、谁因碰撞退出
pub const ROUTE_MODEL_PROJECT_TOOLS: &str = "model/project_tools";

// ============ vdfs ============

/// vdfs/action — 经 `VDFS_OPS` 分发（无静态 `match` 臂）
pub const ROUTE_VDFS_ACTION: &str = "vdfs/action";

/// vdfs/delete — 经 `VDFS_OPS` 分发（无静态 `match` 臂）
pub const ROUTE_VDFS_DELETE: &str = "vdfs/delete";

/// vdfs/list — 经 `VDFS_OPS` 分发（无静态 `match` 臂）
pub const ROUTE_VDFS_LIST: &str = "vdfs/list";

/// vdfs/mkdir — 经 `VDFS_OPS` 分发（无静态 `match` 臂）
pub const ROUTE_VDFS_MKDIR: &str = "vdfs/mkdir";

/// vdfs/read — 经 `VDFS_OPS` 分发（无静态 `match` 臂）
pub const ROUTE_VDFS_READ: &str = "vdfs/read";

/// vdfs/root — 经 `VDFS_OPS` 分发（无静态 `match` 臂）
pub const ROUTE_VDFS_ROOT: &str = "vdfs/root";

/// vdfs/search — 经 `VDFS_OPS` 分发（无静态 `match` 臂）
pub const ROUTE_VDFS_SEARCH: &str = "vdfs/search";

/// vdfs/stat — 经 `VDFS_OPS` 分发（无静态 `match` 臂）
pub const ROUTE_VDFS_STAT: &str = "vdfs/stat";

/// vdfs/tree — 经 `VDFS_OPS` 分发（无静态 `match` 臂）
pub const ROUTE_VDFS_TREE: &str = "vdfs/tree";

/// vdfs/unwatch — 经 `VDFS_OPS` 分发（无静态 `match` 臂）
pub const ROUTE_VDFS_UNWATCH: &str = "vdfs/unwatch";

/// vdfs/watch — 经 `VDFS_OPS` 分发（无静态 `match` 臂）
pub const ROUTE_VDFS_WATCH: &str = "vdfs/watch";

/// vdfs/write — 经 `VDFS_OPS` 分发（无静态 `match` 臂）
pub const ROUTE_VDFS_WRITE: &str = "vdfs/write";
