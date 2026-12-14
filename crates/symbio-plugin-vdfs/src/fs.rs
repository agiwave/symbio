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
//! | 前端要进入地址空间 | `vdfs` + [`vdfs_read::ACTION_KEY`]：**不给地址**就能列出根，回包里的 `path` 即根地址 |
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
//! 本门面是**纯分流**：动作标识（`vdfs.read` / `vdfs.write` / `vdfs.delete` / …）
//! 住在请求 ctx 的动作标记桶上（`payload_key()`），`addr` 是唯一需要翻译的坐标。
//! 虚拟半只对两类结果加工：`vdfs.read` 的 children 条目地址翻展示口径；watch 的
//! sink 包一层展示口径翻译。其余动作（含写 / 删 / 动作透传）原样递给根插件，
//! 一个字节都不碰。
//!
//! ## 本层不认识目录清单
//!
//! 根目录下有多少子目录、叫什么，由容器与注册决定；本文件只做前缀分流，
//! 新增一类资源不需要改动这里任何一行。

use super::physical::PhysicalFs;
use super::protocols::{local::LocalFs, Router};
use std::path::PathBuf;
use std::sync::Arc;
use symbio_plugin_api::vdfs_has_parent_segment;
use symbio_plugin_api::vdfs_normalize_path;
use symbio_plugin_api::{
    Plugin, PluginInvokeRequest, PluginInvokeResponse, PluginPayload, VdfsError, VdfsResult,
};

/// 虚拟根目录的字面名字：系统资源统一在此目录之下。
///
/// **全项目唯一一处根名字面量**——VAP 的方案前缀，因此只允许写在这里。
/// 其余代码要么从根响应取运行期地址，要么经 `strip_vap_scheme` 消费/拼接
/// URI；方案前缀由 normalize 统一小写。
///
/// - 其它插件要印可编辑地址 → 用**上下文父地址**拼相对地址（core 的
///   `absolute_addr`，转发时容器已写入父地址），本插件之外无人认识这个名字；
/// - 前端要进入地址空间 → `vdfs` + [`vdfs_read::ACTION_KEY`]，
///   回包里的 `path` 即根地址，前端把它当**运行期数据**持有。
///
/// 根名同时经 `AddrRootDecl` 静态声明（编译期随二进制生效，容器装配子插件
/// 前即可读取）。
pub const VAP_ADDR_ROOT: &str = symbio_plugin_api::VAP_SCHEME;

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

/// 虚拟层树内口径 → 对外展示地址（`agent/x` → `<根>/agent/x`）
///
/// 拼接规则复用机制层的那一份（`join_addr`），本插件只提供根名——「根 + 相对」
/// 的实现于是只有一处，本门面与其它插件的展示地址不会有第二种拼法。
/// 根是方案形态，`join_addr` 知道 `//` 属于根名：`agent/x` → `vap://agent/x`。
pub fn to_display(root_rel: &str) -> String {
    symbio_plugin_api::join_addr(VAP_ADDR_ROOT, root_rel)
}

/// 统一文件系统：一张脸，背后是按协议分派的实现表
///
/// 本门面自己不再实现任何协议。构造时把三个实现装进 [`Router`]，调用时只做
/// 「交给谁」这一件事；虚拟根的生命周期约束仍在调用方（按请求构造，不缓存）。
pub struct UnifiedFs {
    router: Router,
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
        let local: LocalFs = physical;
        Self {
            router: Router::new(virtual_root, local),
        }
    }

    /// 唯一入口：按地址协议分流，动作标识与载荷都在 ctx 上。
    ///
    /// 协议判定（含 URL 的早于路径规范化的特殊规则）住在 [`crate::protocols`]；
    /// 前端动作链与 LLM 工具链共用这里，不存在第二套分流。
    pub async fn call(
        &self,
        addr: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        self.router.call(addr, ctx).await
    }
}

#[cfg(test)]
#[path = "fs.test.rs"]
mod tests;
