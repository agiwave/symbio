//! 部署面 —— **架构面留名的插件 id** 与 **装配声明的自注册**。
//!
//! 本模块只有两件事，owner 不是同一个：
//!
//! - `PLUGIN_ID_*`（下方手写的 2 个）：读者在依赖图**下方**——ingress / runtime 在构造
//!   任何插件之前就要认出「这条 route 是不是资源寻址」「这个地址段是不是会话挂载段」。
//!   其余插件 id（含 `home` / `composite` / `plugin_manager` / `ui_prefs`）归各自
//!   `crates/symbio-plugin-<id>/src/lib.rs` 的 `pub(crate) const` 自持；装配方要用到
//!   兄弟插件时问**角色**（[`AssemblyRole`]），不问名字。
//! - [`PluginDecl`]（装配声明）：**owner 是插件自己**。每个插件在自己的 crate 里
//!   `submit_plugin_decl!` 一条，链接期进 `inventory`；本模块只做收集、排序、校验与投影。
//!   这里没有「全部插件名 + 装配属性」的字典——加一个插件不需要动架构面。
//!
//! ## 为什么装配声明由插件自报，而不是装配方写死
//!
//! 装配方写死一张清单的代价不在「写」，而在**所有权错位**：谁想调自己的装配位（装到第几
//! 位、能不能被停用、是否属于默认装配）都得去改一个不归自己的模块，而且改的人看不见
//! 那个插件的其余部分。清单写死还带来第二个问题：它是**编译期字面量**，于是「哪些插件在
//! 构建里」这个链接事实被人抄了一遍，单测的子集装配读到的是全仓清单——测试用到的插件集
//! 与它读到的清单不是同一份事实。
//!
//! 自注册后这两条同时消失：声明住在插件里，收集结果是**链接事实**（只链接了一个插件
//! 的单测就看到一条声明），插件之间仍零编译依赖（`inventory` 的既有机制，与
//! `submit_declarations!` / `submit_object_creator!` 同源）。
//!
//! **代价写在明处**：必装集（[`required_plugins`]）从此是插件的自述，任何插件都能把自己
//! 标成必装。救济不是收回去，而是让「扩张」可见——必装集的总量由
//! `crates/symbio/src/assembly_acceptance.test.rs` 的 `required_set_only_shrinks` 对着
//! 一份显式期望值判精确相等：只许减，要加必须同时改那份期望并说明「缺了它为什么一次
//! 正常会话都跑不起来」。裁决权仍在使用者手里，只是从「改架构模块」变成「改期望值」。
//!
//! ## 为什么收集点是本模块，不是每个消费方各自 `iter`
//!
//! 排序与校验是**同一份判据**：`order` 不得重复、`optional` 与 `undisablable` 互斥、
//! `required` 不得同时是 `optional`。三个消费方（`composite` 判可删 / 可停用、
//! `plugin_manager` 渲染市场、`home` 建系统树）各 iter 一遍就等于把这三条判据抄三遍。
//! 收集一次、进程内冻结，各投影表都从这一次排序来。
//!
//! ## 与 `PLUGIN.yml` 的分工
//!
//! `PLUGIN.yml` 仍持有路由 / 授权行 / 事件名这些**部署给运行期读**的事实；装配相关的四个
//! 键（`plugin_assembly` / `plugin_order` / `plugin_optional` / `plugin_undisablable`）
//! 已随本次迁入 Rust——装配属性要与插件的其余代码一起被读、被改、被审，而 YAML 里的
//! 布尔值改动不会被任何编译器看见。两处同一答案由 E-001（`plugin-entry-audit`）守着：
//! 声明的 `id` == 目录名 == `PLUGIN.yml` 的 `plugin_id`。
//!
//! ## 加一个插件
//!
//! 建 crate、写 `PLUGIN.yml`（路由与授权）、在 `lib.rs` 里写一条
//! `submit_plugin_decl!`、写代码。本模块、`assembly.rs`、`symbio-plugin-api` 都是零改动。

use std::sync::OnceLock;

// 宏用 `$crate::deploy::inventory` 展开（卫生），与 `sdk` 的 `submit_declarations!` 同形：
// 调用方不需要自己在依赖里声明 `inventory`。
pub use inventory;
// 提交宏定义在本 crate 根（`#[macro_export]` 的落点），这里再转出一次让它的路径落在
// `deploy` 面内：门面 `pub use symbio_platform::deploy::*` 因此把它一并带给插件，
// 而它也不被算进「机制条目」棘轮——装配声明的提交是部署面，不是宿主机制。
pub use crate::submit_plugin_decl;

/// 一棵子树怎么装这个插件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Assembly {
    /// 挂在子 Agent 子树里：目录可被补出、可启停、可卸载。
    SubAgent,
    /// 系统级 / 宿主插件：它的目录就是根，不参与容器扫描，没有启停动作。
    None,
}

/// 插件在装配拓扑里担任的**角色**：不是「它叫什么」，而是「它在这场装配里做什么」。
///
/// 兄弟插件之间只该问角色，不该问名字。`home` 要问的是「谁是容器」，不是「`composite`
/// 在不在」；`plugin_manager` 要问的是「谁提供界面偏好入口」，不是「`ui_prefs` 叫什么」。
/// 问了名字，就等于把「那个插件必须叫这个」写成一条没人维护的约定——改名时编译器不会
/// 报错，只有运行期的空容器会被发现。
///
/// 角色是**插件的自述**（与装配序同一份声明、同一通路），因此装配方问角色时读到的仍是
/// 链接事实：只链接了一个插件的单测看不到兄弟插件自称的角色，需要时由夹具自带声明。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssemblyRole {
    /// 装配根：组合根据它构造整棵树的入口插件。
    Root,
    /// 容器：父插件把自己的子容器挂到它。
    Container,
    /// 系统级插件：目录即系统根，不参与容器扫描、不进可安装清单。
    ///
    /// 唯一一个**可以是多个**的角色：系统根与它的容器是两个插件。
    SystemProvider,
    /// 插件管理入口：容器为它发布「新建一个插件实例」的类型。
    ManagerEntry,
    /// 界面偏好入口：插件管理跳过它的普通条目（它有专属入口）。
    PrefsOwner,
}

impl AssemblyRole {
    /// 全部角色，固定顺序（投影表的行序，`role_plugins` 线性查它）。
    pub const ALL: [Self; 5] = [
        Self::Root,
        Self::Container,
        Self::SystemProvider,
        Self::ManagerEntry,
        Self::PrefsOwner,
    ];

    /// 是否**至多一个**插件能担任。除 `SystemProvider` 外都是单例：两个根、两个容器、
    /// 两个管理入口都意味着装配方不知道自己在装配哪一棵树，那是装配期错误。
    pub const fn is_singleton(self) -> bool {
        !matches!(self, Self::SystemProvider)
    }
}

/// 插件对自己装配位的声明。由插件 crate 在 `lib.rs` 里经 [`submit_plugin_decl!`] 提交，
/// 链接期进 `inventory`；读侧只经本模块的投影函数取，不直接 iter。
///
/// 字段都是 `'static`：这是一张编译期表，不是运行期注册通道。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginDecl {
    /// 插件目录名（= `PLUGIN.yml` 的 `plugin_id`，E-001 三方一致）
    pub id: &'static str,
    /// 装配序：决定子树里挂载与补目录的顺序。`Assembly::None` 的插件不用它。
    pub order: u32,
    /// 子树 / 宿主
    pub assembly: Assembly,
    /// 市场可选：不默认装配，安装后与核心插件同权
    pub optional: bool,
    /// 界面底座：拒绝停用（停掉它就没有界面再把它打开）
    pub undisablable: bool,
    /// 必装：拒绝卸载
    pub required: bool,
    /// 装配拓扑里担任的角色（见 [`AssemblyRole`]）。空 = 不担任任何角色。
    pub roles: &'static [AssemblyRole],
}

impl PluginDecl {
    /// 子树插件的最小声明。后续用 `.required()` 之类追加属性。
    pub const fn sub_agent(id: &'static str, order: u32) -> Self {
        Self {
            id,
            order,
            assembly: Assembly::SubAgent,
            optional: false,
            undisablable: false,
            required: false,
            roles: &[],
        }
    }

    /// 宿主插件（目录即根，不参与扫描）。
    pub const fn host(id: &'static str) -> Self {
        Self {
            id,
            order: 0,
            assembly: Assembly::None,
            optional: false,
            undisablable: false,
            required: false,
            roles: &[],
        }
    }

    /// 担任若干装配角色（`roles: [Root, SystemProvider]` 的展开目标）。
    pub const fn with_roles(mut self, roles: &'static [AssemblyRole]) -> Self {
        self.roles = roles;
        self
    }

    /// 市场可选：不默认装配。
    pub const fn optional(mut self) -> Self {
        self.optional = true;
        self
    }

    /// 界面底座：拒绝停用。
    pub const fn undisablable(mut self) -> Self {
        self.undisablable = true;
        self
    }

    /// 必装：拒绝卸载。
    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }
}

inventory::collect!(PluginDecl);

/// 提交一条装配声明。在插件 crate 的模块作用域调用一次。
///
/// ```ignore
/// // 普通子树插件
/// symbio_plugin_api::submit_plugin_decl!(id: "event_bus", order: 20);
///
/// // 带属性：旗标名就是 `PluginDecl` 上的 builder 方法
/// symbio_plugin_api::submit_plugin_decl!(
///     id: "plugin_manager",
///     order: 10,
///     roles: [ManagerEntry],
///     required,
///     undisablable,
/// );
///
/// // 宿主插件（目录即根）
/// symbio_plugin_api::submit_plugin_decl!(id: "home", assembly: none, roles: [Root, SystemProvider]);
/// ```
///
/// 旗标是**方法名**而不是字符串：拼错 `requried` 是编译错误（没有那个方法），不是一条
/// 静默的「属性没生效」。角色同理——`roles: [Contaner]` 是「没有这个变体」。宏用
/// `$crate::deploy::…` 展开（卫生），调用方不需要认识 `inventory` 与 `PluginDecl`。
#[macro_export]
macro_rules! submit_plugin_decl {
    // ── 子树插件 ──────────────────────────────────────────────────────────
    // 四个臂而不是「可选组」：`$(roles: …)?` 与 `$flag:ident` 在 `, roles` 处产生
    // 局部歧义（ident 也能匹配 `roles`），macro_rules 不会回溯。拆成互斥的臂即可。
    (id: $id:expr, order: $order:expr, roles: [$($role:ident),+ $(,)?], $($flag:ident),+ $(,)?) => {
        $crate::deploy::inventory::submit! {
            $crate::deploy::PluginDecl::sub_agent($id, $order)
                .with_roles(&[$($crate::deploy::AssemblyRole::$role),+])
                $(.$flag())+
        }
    };
    (id: $id:expr, order: $order:expr, roles: [$($role:ident),+ $(,)?]) => {
        $crate::deploy::inventory::submit! {
            $crate::deploy::PluginDecl::sub_agent($id, $order)
                .with_roles(&[$($crate::deploy::AssemblyRole::$role),+])
        }
    };
    (id: $id:expr, order: $order:expr $(, $flag:ident)* $(,)?) => {
        $crate::deploy::inventory::submit! {
            $crate::deploy::PluginDecl::sub_agent($id, $order) $(.$flag())*
        }
    };
    // ── 宿主插件（目录即根） ──────────────────────────────────────────────
    (id: $id:expr, assembly: none, roles: [$($role:ident),+ $(,)?]) => {
        $crate::deploy::inventory::submit! {
            $crate::deploy::PluginDecl::host($id)
                .with_roles(&[$($crate::deploy::AssemblyRole::$role),+])
        }
    };
    (id: $id:expr, assembly: none $(,)?) => {
        $crate::deploy::inventory::submit! {
            $crate::deploy::PluginDecl::host($id)
        }
    };
}

/// 收集到的全部声明 + 五张投影表。
///
/// 投影在冻结时一次算好：`required.contains(x)` 是三个消费方的热路径（卸载、置灰、
/// 渲染市场），不必每次重新过滤。
struct Tables {
    /// 全部声明，按 `(assembly, order, id)` 排序：宿主的 `order` 无意义，排在最后
    decls: Vec<PluginDecl>,
    /// 子树里挂的全部插件（含 optional），按 `order`
    sub_agent: Vec<&'static str>,
    /// 默认装配（子树里非 optional 的那批，含可删项）
    core: Vec<&'static str>,
    /// 市场可选
    optional: Vec<&'static str>,
    /// 界面底座（拒绝停用）
    undisablable: Vec<&'static str>,
    /// 必装（拒绝卸载）
    required: Vec<&'static str>,
    /// 按角色分组的插件 id，行序固定为 [`AssemblyRole::ALL`]
    roles: Vec<(AssemblyRole, Vec<&'static str>)>,
}

fn build() -> Tables {
    let decls = merge_duplicates(inventory::iter::<PluginDecl>().copied().collect());
    validate(&decls);
    let mut decls = decls;
    decls.sort_by_key(|d| {
        let group = match d.assembly {
            Assembly::SubAgent => 0u8,
            Assembly::None => 1,
        };
        (group, d.order, d.id)
    });

    let sub_agent: Vec<&'static str> = decls
        .iter()
        .filter(|d| d.assembly == Assembly::SubAgent)
        .map(|d| d.id)
        .collect();
    let core = decls
        .iter()
        .filter(|d| d.assembly == Assembly::SubAgent && !d.optional)
        .map(|d| d.id)
        .collect();
    let optional = decls
        .iter()
        .filter(|d| d.assembly == Assembly::SubAgent && d.optional)
        .map(|d| d.id)
        .collect();
    let undisablable = decls
        .iter()
        .filter(|d| d.undisablable)
        .map(|d| d.id)
        .collect();
    let required = decls.iter().filter(|d| d.required).map(|d| d.id).collect();
    let roles = AssemblyRole::ALL
        .iter()
        .map(|&role| {
            let ids = decls
                .iter()
                .filter(|d| d.roles.contains(&role))
                .map(|d| d.id)
                .collect();
            (role, ids)
        })
        .collect();

    Tables {
        decls,
        sub_agent,
        core,
        optional,
        undisablable,
        required,
        roles,
    }
}

/// 同一条声明可能被链接两次，归并先于校验。
///
/// ## 为什么会有重复
///
/// 测试二进制常把宿主门面 `symbio` 挂成 dev-dependency（要一整棵装配树就得有全部工厂
/// 注册），而 `symbio` 自己也依赖各插件 crate。于是同一个 crate 在这份二进制里被链接
/// 两次，`inventory` 收到两份**同源**的 static。
///
/// ## 判据是逐字段相等
///
/// 同一份源码编出来的两份声明必然逐字段相等——归并它。不相等说明真有两条互相矛盾的
/// 声明（有人复制粘贴改了 id 没改别的），那是装配期错误，不能靠「留第一条」蒙过去。
fn merge_duplicates(collected: Vec<PluginDecl>) -> Vec<PluginDecl> {
    let mut merged: Vec<PluginDecl> = Vec::with_capacity(collected.len());
    for d in collected {
        match merged.iter().find(|e| e.id == d.id) {
            Some(existing) => assert!(
                *existing == d,
                "插件 `{}` 提交了两条**不同**的装配声明（{existing:?} vs {d:?}）——\
                 同一插件只该有一条 `submit_plugin_decl!`",
                d.id
            ),
            None => merged.push(d),
        }
    }
    merged
}

/// 装配期的自洽校验。失败即 panic：这张表被改坏了，不是「少一个插件也能跑」的缺口。
///
/// 为什么在这里而不是审计脚本：判据全部是**链接进本次构建的声明之间**的关系，脚本看不
/// 见「本次构建链接了谁」；而脚本能判的另一半（声明 id 与目录名 / `PLUGIN.yml` 一致）
/// 由 E-001 判——两侧各判自己看得见的那一半。
///
/// 为什么不报假红：子集装配只让集合变小，没有一条判据依赖「某个插件必须在场」。
fn validate(decls: &[PluginDecl]) {
    let mut seen_order = std::collections::HashMap::new();
    let mut seen_role: std::collections::HashMap<AssemblyRole, &'static str> =
        std::collections::HashMap::new();
    for d in decls {
        assert!(
            !d.id.is_empty(),
            "装配声明缺少 id：`submit_plugin_decl!` 的第一个参数是插件目录名"
        );
        match d.assembly {
            Assembly::SubAgent => {
                assert!(
                    d.order > 0,
                    "插件 `{}` 的 plugin_order 必须是正整数（装配序从装配方读，0 表示没写）",
                    d.id
                );
                // 同一装配序两条声明：挂载顺序会取决于链接顺序（每次构建可能不同），
                // 那种非确定性比启动失败更难诊断，故在装配期停住。
                let prev = seen_order.insert(d.order, d.id);
                assert!(
                    prev.is_none(),
                    "plugin_order {} 同时被 `{}` 与 `{}` 声明——装配序必须唯一，否则挂载顺序取决于链接顺序",
                    d.order,
                    prev.unwrap_or(""),
                    d.id
                );
            }
            Assembly::None => {
                assert!(
                    !d.optional && !d.undisablable && !d.required,
                    "宿主插件 `{}` 不在子树里，没有启停 / 卸载动作，装配属性没有意义",
                    d.id
                );
            }
        }
        assert!(
            !(d.required && d.optional),
            "插件 `{}` 同时声明了 required 与 optional——必装插件不能是市场可选",
            d.id
        );
        assert!(
            !(d.optional && d.undisablable),
            "插件 `{}` 同时声明了 optional 与 undisablable——可选插件不默认加载，不会是界面底座",
            d.id
        );
        for role in d.roles {
            if role.is_singleton() {
                let prev = seen_role.insert(*role, d.id);
                assert!(
                    prev.is_none(),
                    "角色 {role:?} 被 `{}` 与 `{}` 同时声明——装配方据此问「谁是它」，两个答案等于没有答案",
                    prev.unwrap_or(""),
                    d.id
                );
            }
        }
    }
}

static TABLES: OnceLock<Tables> = OnceLock::new();

fn tables() -> &'static Tables {
    TABLES.get_or_init(build)
}

/// 全部装配声明（子树在前按 `order`，宿主在后）。
pub fn declared_plugins() -> &'static [PluginDecl] {
    &tables().decls
}

/// 子 Agent 子树默认挂载的插件清单（含 optional），按 `order`。
///
/// 系统树与子树取同一份：两者结构相同，差异在**收集期作用域**（`vdfs` 单槽归根、
/// `model` 单槽按收集方），不在清单内容。
pub fn sub_agent_plugins() -> &'static [&'static str] {
    &tables().sub_agent
}

/// **核心插件**——默认装配（非 optional，含可删项）。这是注入 `REQUIRED_PLUGINS` 的清单：
/// 首次启动按它补目录。
///
/// 与 [`required_plugins`] 是两件事：本集决定「首次启动补哪些目录」，那一集只决定
/// 「能不能删」。默认内置但可删的插件（如 `tool`）两者都在 `core` 里、只在 `required` 外的
/// 形态不存在——它们在本集、不在必装集。
pub fn core_plugins() -> &'static [&'static str] {
    &tables().core
}

/// **可选插件**——不默认装配，出现在插件市场里，安装后与核心插件同权。
pub fn optional_plugins() -> &'static [&'static str] {
    &tables().optional
}

/// **不可停用的插件**——界面自身的底座。停用其中一个，少的是整个界面：前端所有资源页经
/// `vdfs` 取数，插件清单与启停按钮都长在 `plugin_manager` 的页面上。用户会看到一个再也
/// 点不到「启用」的界面，只能去磁盘上改 `PLUGIN.yml`——那不是权限设计，是自断其路。
pub fn undisablable_plugins() -> &'static [&'static str] {
    &tables().undisablable
}

/// **必装插件**——不可删除的最小底座。`uninstall` 拒绝与前端只读投影
/// （`PluginEntry.required`）都查这一份。
///
/// 总量由 `crates/symbio/src/assembly_acceptance.test.rs` 的 `required_set_only_shrinks`
/// 卡住：只许减，加要同时改期望值并写明理由（见模块文档「代价写在明处」）。
pub fn required_plugins() -> &'static [&'static str] {
    &tables().required
}

/// 担任 `role` 的插件 id，按装配序。没链接到这样的插件时是空切片。
///
/// 这是**问角色**的唯一入口：装配方不该按名字找兄弟插件（见 [`AssemblyRole`]）。
/// 空切片不是错误——子集装配（单测）里兄弟插件本来就不在。
pub fn role_plugins(role: AssemblyRole) -> &'static [&'static str] {
    tables()
        .roles
        .iter()
        .find(|(r, _)| *r == role)
        .map(|(_, ids)| ids.as_slice())
        .unwrap_or(&[])
}

/// 担任**单例角色**的那个插件；没链接它时为 `None`。
///
/// 单例性由 [`validate`] 在装配期保证（两个根 = 装配期错误），所以这里不必在多个答案里
/// 挑一个——`first()` 拿到的就是唯一那个。
pub fn role_plugin(role: AssemblyRole) -> Option<&'static str> {
    role_plugins(role).first().copied()
}

// ============ 跨 crate 必须认识的插件 id（地址根 / 装配拓扑） ============
//
// 判据：有跨 crate 读者，且读者位于依赖图**下方**（不能依赖插件 crate，也不能等插件实例
// 出现才知道段名）。其余插件 id 归各自 `crates/symbio-plugin-<id>/src/lib.rs` 的
// `pub(crate) const` 自持——把全部插件名放进这里，等于让每个插件都能按名字认出任何兄弟
// 插件，这正是 VAP 想消掉的耦合。加条目必须写清读者，否则它只是又一次「core 认识所有
// 插件名」。

/// 会话树挂载段：ingress 按它划外部 Model 的地址域（`<根>/agent/...`）
// dead-code-allow R-001: 读者在依赖图下方（ingress / runtime / 装配方），没有它就只能写裸字面量
pub const PLUGIN_ID_AGENT: &str = "agent";

/// 资源寻址入口段：ingress / runtime / CLI 在插件实例出现之前就要认出 `vdfs/<地址>`
// dead-code-allow R-001: 读者在依赖图下方（ingress / runtime / 装配方），没有它就只能写裸字面量
pub const PLUGIN_ID_VDFS: &str = "vdfs";

#[cfg(test)]
#[path = "mod.test.rs"]
mod tests;
