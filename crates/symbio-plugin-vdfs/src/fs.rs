//! 统一地址空间门面 —— 一棵树的两半按前缀分流
//!
//! ## 唯一的地址规则
//!
//! ```text
//! <根>              根目录（系统资源清单）           ─┐
//! <根><子目录>/…     某插件子树                       ├─▶ 虚拟层（容器注册的根）
//!                                                   ─┘
//! README.md        工作目录相对地址                 ─┐
//! src/main.rs      同上                              │
//! /docs            文件系统绝对地址（`/` 是锚点）    ├─▶ 物理层（磁盘真实文件）
//! D:/tmp/a.txt     同上（带盘符的绝对地址）          ─┘
//! ```
//!
//! **判别只有一条**：规范化后的地址是否以根名（[`VAP_ADDR_ROOT`]）打头。
//! 是 → 虚拟；否 → 物理。根是**方案形态**（`<scheme>://`，与 `http://` / `file://`
//! 同类），根名之后的相对路径直接接续，没有额外分隔符。首部的 `/` 是操作系统的
//! 绝对锚点，不是可折叠的分隔符——`docs` 与 `/docs` 是两个位置。
//! 前端协议、LLM 工具两条链路共用这一个 [`UnifiedFs`]，因此翻译只存在于本文件一处，
//! 页面与工具都不需要知道展示口径与树内口径的差异。
//!
//! ## 根名归本插件，且只归本插件
//!
//! 根名是**本插件的挂载规则**：它就是这么挂在系统资源上的。字面量因此只允许出现在
//! 本插件内（[`VAP_ADDR_ROOT`]，并经 `AddrRootDecl` 静态声明给 core 收集），
//! 对外只经两个口子出去，别的模块都不必知道它：
//!
//! | 消费者 | 拿到的形态 |
//! |---|---|
//! | 其它插件要印一个可编辑地址（提示词里的「地址：…」） | **上下文父地址 + 相对地址**（`absolute_addr`）：转发时由容器写入，插件不持有根名 |
//! | 前端要进入地址空间 | `vdfs` + [`vdfs_list::Request::ACTION_KEY`]：**不给地址**就能列出根，回包里的 `path` 即根地址 |
//!
//! 「改挂载名」因此只需改本文件这一行。
//!
//! ## 为什么需要「口径」转换
//!
//! 虚拟层（组合容器）的 route 只认**自身子树内的相对路径**（容器不该知道宿主把
//! 根目录叫做什么）。所以本门面在进出两处各做一次轻量映射：
//!
//! | 方向 | 映射 |
//! |---|---|
//! | 请求进入虚拟层 | `<根>` → `""`；`<根>/agent/x` → `agent/x` |
//! | 结果回到消费者 | `agent/x` → `<根>/agent/x`（只翻**已填的**条目地址） |
//!
//! 物理层不需要映射：它的地址本来就是根名之外的样子。
//!
//! ## 动作在 ctx 上
//!
//! 本门面是**纯分流**：动作标识（`vdfs.list` / `vdfs.stat` / …）住在请求 ctx 的
//! 动作标记桶上（`payload_key()`），`addr` 是唯一需要翻译的坐标。虚拟半只对两类
//! 动作加工：list 结果的条目地址翻展示口径；watch 的 sink 包一层展示口径翻译。
//! 其余动作（含读 / 写 / 删 / 动作透传）原样递给根插件，一个字节都不碰。
//!
//! ## 本层不认识目录清单
//!
//! 根目录下有多少子目录、叫什么，由容器与注册决定；本文件只做前缀分流，
//! 新增一类资源不需要改动这里任何一行。

use super::physical::PhysicalFs;
use std::path::PathBuf;
use std::sync::Arc;
use symbio_plugin_api::vdfs_has_parent_segment;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_normalize_path;
use symbio_plugin_api::vdfs_path_within;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::{
    respond, ActionRequest, Plugin, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginInvokeResponse, PluginPayload, VdfsAccess, VdfsChange, VdfsChangeSink, VdfsError,
    VdfsItem, VdfsNode, VdfsResult, VDFS_PARENT_ADDR, VDFS_SINK,
};

/// 虚拟根目录的字面名字：系统资源统一在此目录之下。
///
/// **全项目唯一一处根名字面量**——VAP 的方案前缀，因此只允许写在这里。
/// 其余代码要么从根响应取运行期地址，要么经 `strip_vap_scheme` 消费/拼接
/// URI；方案前缀由 normalize 统一小写。
///
/// - 其它插件要印可编辑地址 → 用**上下文父地址**拼相对地址（core 的
///   `absolute_addr`，转发时容器已写入父地址），本插件之外无人认识这个名字；
/// - 前端要进入地址空间 → `vdfs` + [`vdfs_list::Request::ACTION_KEY`]，
///   回包里的 `path` 即根地址，前端把它当**运行期数据**持有。
///
/// 根名同时经 `AddrRootDecl` 静态声明（编译期随二进制生效，容器装配子插件
/// 前即可读取）。
pub const VAP_ADDR_ROOT: &str = symbio_plugin_api::VAP_SCHEME;

/// 规范化后的地址落在哪一半
#[derive(Debug, Clone, PartialEq, Eq)]
enum Half {
    /// 虚拟层：树内相对路径（`""` = 根目录）
    Virtual(String),
    /// 物理层：`""` = 工作目录根；相对段从工作目录起算；`/` 打头 = 文件系统绝对
    Physical(String),
}

/// 规范化地址：折叠空段与 `.`、拒绝 `..` 穿越、**保留首部绝对锚点**。
///
/// **不强加前导 `/`**——虚拟地址以根名（`vap://`）打头、物理相对地址以名字打头，
/// 形态各异，统一成「根名 + 以 `/` 分隔的段序列」即可。唯一的例外是**锚点**：
/// 首部的 `/` 不是可折叠的分隔符，它是操作系统的绝对锚点，与 `docs` 是两个
/// 不同的位置，必须原样带到下游。裁决与平台语义见
///
/// - `""` / `"."` → `""`（工作目录根）
/// - `"vap://"` / `"vap:///"` → `"vap://"`（虚拟根；根名的 `//` 是方案分隔）
/// - `"vap://agent/"` → `"vap://agent"`
/// - `"src//main.rs"` → `"src/main.rs"`（段内空折叠）
/// - `"/docs"` → `"/docs"`（文件系统绝对：POSIX 的 `/docs`、Windows 的 `<工作目录盘符>:\docs`）
/// - `"//srv/share"` → `"//srv/share"`（UNC 形态的两个斜杠同样是锚点，只认前两个）
/// - 含 `..` 段 → [`VdfsError::Invalid`]
pub fn normalize_addr(raw: &str) -> VdfsResult<String> {
    if vdfs_has_parent_segment(raw) {
        return Err(VdfsError::invalid(format!(
            "VDFS 地址不允许向上穿越：{raw}"
        )));
    }
    Ok(vdfs_normalize_path(raw))
}

/// 规范化地址 → 那一半
///
/// 根名是方案前缀：任何以 `vap://` 打头的地址都是虚拟地址（与 `http://` 同类）。
/// 锚点地址（`/` 打头）同理永不虚拟——根名前面还有斜杠，`strip_prefix` 必然落空，
/// 于是走物理分支；这正是要的：`/vap://x` 说的是磁盘上的目录，不是系统资源。
fn half_of(addr: &str) -> Half {
    let addr = vdfs_normalize_path(addr);
    if vdfs_path_within(&addr, VAP_ADDR_ROOT) {
        Half::Virtual(symbio_plugin_api::strip_vap_scheme(&addr).to_string())
    } else {
        Half::Physical(addr)
    }
}

/// 虚拟层树内口径 → 对外展示地址（`agent/x` → `<根>/agent/x`）
///
/// 拼接规则复用机制层的那一份（`join_addr`），本插件只提供根名——「根 + 相对」
/// 的实现于是只有一处，本门面与其它插件的展示地址不会有第二种拼法。
/// 根是方案形态，`join_addr` 知道 `//` 属于根名：`agent/x` → `vap://agent/x`。
pub fn to_display(root_rel: &str) -> String {
    symbio_plugin_api::join_addr(VAP_ADDR_ROOT, root_rel)
}

/// 统一文件系统：虚拟根 + 物理磁盘，对外是一张脸
pub struct UnifiedFs {
    /// 虚拟层根（组合容器；`None` = 无容器登记，降级为空目录）
    ///
    /// 门面由 `resolve_fs` **按请求**构造（一次调用即丢弃），不跨插件重建存活；
    /// 根实例来自能力行 / 父容器，不是缓存的兄弟引用（清除条件：门面若改为长驻，
    /// 须改为调用时取根）。
    // plugin-entry-allow E-007: 同上——按请求构造，不跨插件重建存活。
    virtual_root: Option<Arc<dyn Plugin>>,
    /// 物理层（磁盘真实文件）
    physical: Arc<PhysicalFs>,
}

impl UnifiedFs {
    /// 为物理层注入宿主保护的存储根；绝对路径直读不得绕过虚拟层的投影。
    pub fn with_protected_roots(
        virtual_root: Option<Arc<dyn Plugin>>,
        protected_roots: Vec<PathBuf>,
    ) -> Self {
        Self::with_physical(
            virtual_root,
            Arc::new(PhysicalFs::with_protected_roots(protected_roots)),
        )
    }

    /// 显式注入物理层（测试可换成内存实现）
    pub fn with_physical(virtual_root: Option<Arc<dyn Plugin>>, physical: Arc<PhysicalFs>) -> Self {
        Self {
            virtual_root,
            physical,
        }
    }

    /// 唯一入口：按地址前缀分流（虚拟 / 物理），动作标识与载荷都在 ctx 上。
    pub async fn call(
        &self,
        addr: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let addr = normalize_addr(addr)?;
        match half_of(&addr) {
            // VAP：**完整地址原样交给父容器**，本层不剥方案前缀、也不拆插件段。
            // 容器是唯一知道拓扑的一层，它按 `vap://<插件>/<相对地址>` 转发；
            // 工具与访问层因此不再持有「剥掉 `vap://` 再拼相对路径」的第二套规则。
            Half::Virtual(v) => self.call_virtual(&addr, &v, ctx).await,
            Half::Physical(p) => self.physical.call(&p, ctx).await,
        }
    }

    /// 树内口径 → 展示口径（`agent/x` → `vap://agent/x`）。
    ///
    /// **只改非空 `path`**：空 `path` 是「实现方未填」的信号，由访问层
    /// （`actions::fill_paths`）按请求地址回填成 `<父地址><子名>`；若在这里把它
    /// 补成 `vap://`，信号即被破坏，子节点会被错认成根。
    ///
    /// 地址落在**条目**上（[`VdfsItem`]），节点本身是纯自述——本函数因此只碰
    /// `it.path`。
    fn retag(&self, items: &mut [VdfsItem]) {
        for it in items.iter_mut() {
            if !it.path.is_empty() {
                it.path = to_display(&it.path);
            }
        }
    }

    /// 虚拟半的派发：树内相对地址递给根插件（组合容器）。
    async fn call_virtual(
        &self,
        addr: &str,
        rel: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let action = ctx.payload_key().unwrap_or_default();
        // 虚拟层降级用的空语义（无容器登记时）：自身目录可列出（内容为空）、
        // 可 stat，其余地址一律 `NotFound`——「系统没有资源」与「资源为空」表现
        // 一致，消费者无需为「没有容器」写第二条分支。
        let Some(root) = self.virtual_root.clone() else {
            return match action.as_str() {
                vdfs_list::Request::ACTION_KEY if rel.is_empty() => {
                    respond(&Vec::<VdfsItem>::new())
                }
                vdfs_stat::ACTION_KEY if rel.is_empty() => {
                    respond(&VdfsNode::dir("", "系统", VdfsAccess::LIST_TRAVERSE))
                }
                _ => Err(VdfsError::not_found(rel).into()),
            };
        };

        // 地址是**绝对虚拟地址**，不是当前会话目录下的相对转发。调用 ctx 可能
        // 来自 `vap://agent/<id>` 的工具轮次；若把那个父地址带进全局组合根，下一级
        // 转发会把 setting/model 等绝对资源错接到会话目录下。只 fork 重置本次
        // 虚拟根调用，物理分支与调用方不变。
        let root_ctx = ctx.fork();
        root_ctx.set(VDFS_PARENT_ADDR, VAP_ADDR_ROOT.to_string());

        match action.as_str() {
            // list 结果的**条目地址**翻回展示口径（只翻已填的，见 `retag`）
            vdfs_list::Request::ACTION_KEY => {
                let mut items = symbio_plugin_api::vdfs_list_items(
                    root.route(addr.to_string(), root_ctx.clone()).await?,
                )?;
                self.retag(&mut items);
                respond(&items)
            }
            // watch：事件路径补成展示地址——订阅者看到的坐标系与请求时一致。
            // `map_paths` 一次覆盖全部路径（含载荷内的），不逐字段重建。
            // sink 经 ctx 键下传（组合容器转发时还会再包一层补挂载名）。
            symbio_plugin_api::vdfs_watch::ACTION_KEY => {
                if let Some(sink) = ctx.get(VDFS_SINK) {
                    let wrapped: VdfsChangeSink =
                        Arc::new(move |c: VdfsChange| sink(c.map_paths(to_display)));
                    root_ctx.set(VDFS_SINK, wrapped);
                }
                root.route(addr.to_string(), root_ctx).await
            }
            // 其余动作（stat / read / write / delete / mkdir / action / unwatch）
            // 原样递给根插件：动作与载荷都在 ctx 上，地址也是完整 VAP 地址。
            _ => root.route(addr.to_string(), root_ctx).await,
        }
    }
}

#[cfg(test)]
#[path = "fs.test.rs"]
mod tests;
