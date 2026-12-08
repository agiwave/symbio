//! 插件契约的**内核面**：Plugin trait、请求上下文、信封与错误（ C2b）。
//!
//! 宿主侧的目录、清单、遍历端点仍在 `crate::sdk::plugin`；内核只装签名类型。

pub mod error;
mod response;
mod transport;

pub use error::{PluginError, PluginErrorCode, PluginInvokeResponse};
pub use response::{SimpleResponse, SuccessResponse};
pub use transport::{
    PluginChannel, PluginFrame, PluginMessageWire, PluginPayload, PluginPayloadWire,
};
// 锁辅助函数：宿主侧同样复用，故在子模块内公开；模块根不重导出（见 error.rs::lock_read）。
use error::{lock_read, lock_write};

use crate::kernel::keys::{SymbioKey, CONFIG};
use crate::kernel::vdfs::VdfsAccess;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, RwLock, Weak};

/// 插件的**出厂自述**—— 两半，消费方式**不同**
///
/// | 半 | 字段 | 消费方式 |
/// |---|---|---|
/// | **身份** | `id` / `name` / `description` / `version` / `author` | 装配期**一次性投影**进 `PLUGIN.yml`（`PluginDir::seed_identity`），此后运行期读 manifest |
/// | **挂载点呈现** | `order` / `icon` / `hidden` / `root_access` | 运行期读：`composite/vdfs.rs` 合成挂载点目录节点、`composite/registry.rs` 排序 |
///
/// 为什么分两半：**身份必须常在**（「这个插件叫什么」与它开没开无关，停用的插件
/// 也要能在列表里显示名字），而**挂载点呈现只在挂载时成立**（没有挂载点，
/// `order` / `hidden` 无从谈起）。前者因此落进 `PLUGIN.yml`（跟着目录走），
/// 后者留在本结构（跟着构造物走）。
///
/// `name` 是**挂载点标题**（同时是插件展示名）：它投影成 manifest 的 `plugin_title`，
/// 运行期的目录节点标题取自那里。
///
/// 无 VDFS 挂载的插件，挂载点呈现那半保持缺省，无副作用。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginMeta {
    pub id: String,
    /// 挂载点标题（VDFS 目录节点的 `title`；同时是插件展示名）
    pub name: String,
    pub description: Option<String>,
    pub version: Option<String>,
    pub author: Option<String>,
    /// 导航排序（小者靠前；缺省 100）
    #[serde(default = "default_meta_order")]
    pub order: i32,
    /// 图标的 SVG 图元内容（插件自给、使用方直接渲染；缺省无）
    ///
    /// 值就是一段 SVG 图元串（如 `<path d="..."/>`），不是图标名——前端不持有图形资产，
    /// 拿这段内容直接画。装配期经 `PluginDir::seed_identity` 投影进 manifest。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// 挂载点在父目录列表中的隐藏位（缺省不隐藏；语义与 `VdfsNode::hidden` 一致）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// 挂载点（根目录）的访问位（缺省「可列目录」）
    #[serde(default = "default_meta_root_access")]
    pub root_access: VdfsAccess,
    // 注：挂载点根下「可新建类型」（`VdfsNode::new_type`）**有意不在这里**——
    // agent 的表单 schema 需要运行期汇流（options 广播），而本结构是同步纯数据。
    // 它挂在**根节点自己的自述**上，由容器向 provider 发一次 `Stat` 现场取
    //。
}

fn default_meta_order() -> i32 {
    100
}

fn default_meta_root_access() -> VdfsAccess {
    VdfsAccess::LIST
}

impl Default for PluginMeta {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            description: None,
            version: None,
            author: None,
            order: default_meta_order(),
            icon: None,
            hidden: false,
            root_access: default_meta_root_access(),
        }
    }
}

impl PluginMeta {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            ..Default::default()
        }
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = Some(version.into());
        self
    }

    pub fn with_author(mut self, author: impl Into<String>) -> Self {
        self.author = Some(author.into());
        self
    }

    /// 导航排序（小者靠前）
    pub fn with_order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    /// 设置图标：传入 SVG 图元内容串（不是名字），由插件自己决定图形
    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// 挂载点隐藏位（在父目录列表中不显示；可达性不受影响）
    pub fn with_hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    /// 挂载点（根目录）访问位
    pub fn with_root_access(mut self, access: VdfsAccess) -> Self {
        self.root_access = access;
        self
    }
}

// PluginInvokeRequest Trait & PluginSimpleRequest

/// 动作标记键 —— ctx 上「本次调用携带的是哪个 Action」的**标记桶**。
///
/// 它**不是一个 [`SymbioKey`]**：值类型固定为 `String`（动作标识），但读写双方
/// 都不按 [`SymbioKey`] 的形状走——写入随 [`PluginInvokeRequestExt::set_payload`]
/// 一并发生，读取走 [`PluginInvokeRequestExt::payload_key`]。故是纯字符串常量。
///
/// 标记与载荷是**两个桶**：标记住这里（值 = `ActionRequest::ACTION_KEY` 的字面量），
/// 载荷住**以动作标识命名**的桶。调用方 `set_payload(SomeRequest)` 一次写两格；
/// key-only 动作（无参数）只写标记格。route 实现先读 `payload_key()` 分发动作，
/// 再用 `payload::<T>()` 从对应桶取负载——标记桶回答「是谁」，载荷桶回答「带什么」。
///
/// 线上信封同源：入站侧（网关 / worker 宿主）从 metadata 的 `action` 字段设置
/// 本标记，并把 body JSON 存进该动作桶——`PluginSimpleRequest::from_parts` 是
/// 两侧共用的装配点。
///
/// 只有一个定义处，读写双方都引它——`grep-audit` 的 S-009 拦的正是「绕开常量写裸
/// 字符串 `"action"`」那种形态。
pub const PLUGIN_ACTION_KEY: &str = "action";

/// 路径路由的**通用请求体桶**（非资源协议：`classify/decide` / `hook/fire` …）。
///
/// 「地址 + 动作」信封用动作桶（见 [`ActionRequest::ACTION_KEY`]）；而这些按 `path`
/// 分派的既有路由没有动作标识，HTTP body 只能落一个与路径无关的桶——route 实现仍用
/// [`PluginInvokeRequestExt::payload`] 取它（该方法先找动作桶，再回退到这里）。
///
/// 与 `PLUGIN_ACTION_KEY` 同一条规则：只有一个定义处，禁止绕开常量写裸 `"payload"`。
pub const PLUGIN_PAYLOAD_KEY: &str = "payload";

/// Action 请求 —— **带负载的调用契约**与它在 ctx 上的桶键的绑定。
///
/// 一个「动作」= 地址（[`Plugin::route`] 的 `path` 参数）加动作标识（`ACTION_KEY`）
/// 加可选负载。实现方是契约层（`crate::contract`）的请求结构体：`ACTION_KEY` 既是
/// ctx 扩展桶里的**载荷桶名**，也是 [`PLUGIN_ACTION_KEY`] 标记桶里的**动作标识**——
/// 一个事实一个 owner，读写双方都从类型上拿到它，不写第二份字面量。
///
/// 为什么是 trait 常量而不是每类型一份 `impl fn`：`payload::<T>()` 的 bound 要靠它
/// 在编译期定位桶名；转发方（容器 / 作用域代理）不读负载，只经
/// [`PluginInvokeRequestExt::payload_key`] 读标记——两边不需要互相认识对方的类型。
pub trait ActionRequest: Clone + Send + Sync + 'static {
    /// 本动作的标识与 ctx 载荷桶键（如 `"vdfs.list"`）。
    const ACTION_KEY: &'static str;
}

mod into_payload_sealed {
    /// 密封 [`super::IntoPayload`] 的实现集：只有 Action 契约与动作标识字符串两种形态。
    pub trait Sealed {}
}

/// [`PluginInvokeRequestExt::set_payload`] 的**载荷形态**（密封 trait，一个名字两种形态）。
///
/// - **契约形态**（`T: ActionRequest`）：写标记桶 = `T::ACTION_KEY` + 载荷 `Arc<T>`
///   存进 `T::ACTION_KEY` 桶——完整的「标识 + 负载」一次写入；
/// - **标识形态**（`&str` / `String`）：只写标记桶，不写载荷——key-only 动作
///   （stat / read / mkdir 这类「只有地址没有参数」的操作）不必为它们造空结构体，
///   调用方 `set_payload(vdfs_stat::ACTION_KEY)` 一行即可，route 侧按标记分发。
///
/// 密封是刻意的：`serde_json::Value` 等无键形状**不得**混进来——那会让「这次调用
/// 是哪个动作」重新变成读侧的猜测。
pub trait IntoPayload: into_payload_sealed::Sealed {
    /// 写入实现（对调用方隐藏；`set_payload` 是唯一入口）。
    #[doc(hidden)]
    fn write_to<S: PluginInvokeRequest + ?Sized>(self, ctx: &S);
}

impl into_payload_sealed::Sealed for &str {}
impl IntoPayload for &str {
    fn write_to<S: PluginInvokeRequest + ?Sized>(self, ctx: &S) {
        ctx.set_raw(PLUGIN_ACTION_KEY, Arc::new(self.to_string()));
    }
}

impl into_payload_sealed::Sealed for String {}
impl IntoPayload for String {
    fn write_to<S: PluginInvokeRequest + ?Sized>(self, ctx: &S) {
        ctx.set_raw(PLUGIN_ACTION_KEY, Arc::new(self));
    }
}

impl<T: ActionRequest> into_payload_sealed::Sealed for T {}
impl<T: ActionRequest> IntoPayload for T {
    fn write_to<S: PluginInvokeRequest + ?Sized>(self, ctx: &S) {
        ctx.set_raw(PLUGIN_ACTION_KEY, Arc::new(T::ACTION_KEY.to_string()));
        ctx.set_raw(T::ACTION_KEY, Arc::new(self));
    }
}

/// 信封 metadata 里的路由路径键 —— **线上协议字段**（HTTP 请求 metadata / worker
/// 信封），不是上下文键。
///
/// 路由路径在进程内是 [`Plugin::route`] 的**参数**：分形路由每过一层容器剥掉首段，
/// 剪裁后的剩余路径随调用逐层下传，不落 ctx。跨进程信封仍以 `"path"` 字段携带它，
/// 入站侧（网关 / worker 宿主）从 metadata 提取成参数。只有一个定义处，读写双方都引它。
pub const PLUGIN_PATH_KEY: &str = "path";

/// 插件上下文接口 - Symbio 架构的“血液”
///
/// 采用类型擦除模式，支持跨层级的能力注入与透传
pub trait PluginInvokeRequest: Send + Sync {
    /// 内部原始提取器
    fn get_raw(&self, key: &str) -> Option<Arc<dyn Any + Send + Sync>>;

    /// 内部原始设置器，用于支持上下文变异
    fn set_raw(&self, key: &str, value: Arc<dyn Any + Send + Sync>);

    /// 克隆一个独立的上下文副本 (用于转发请求而不影响当前链路)
    fn fork(&self) -> Arc<dyn PluginInvokeRequest>;

    /// 支持向下转型 (用于在分形层级中获取具体实现)
    fn as_any(&self) -> &dyn Any;
}

/// 插件上下文扩展 - 为开发者提供优雅的类型安全 API
pub trait PluginInvokeRequestExt: PluginInvokeRequest {
    /// 获取特定键的值或接口
    fn get<K: SymbioKey>(&self, key: K) -> Option<K::Value> {
        self.get_raw(key.name())
            .and_then(|any| any.downcast::<K::Value>().ok())
            .map(|arc| (*arc).clone())
    }

    /// 设置特定键的值或接口
    fn set<K: SymbioKey>(&self, key: K, value: K::Value) {
        self.set_raw(key.name(), Arc::new(value));
    }

    /// 获取父插件引用 (Weak)
    fn parent(&self) -> Option<std::sync::Weak<dyn crate::kernel::plugin::Plugin>> {
        self.get(PLUGIN_PARENT).flatten()
    }

    fn set_parent(&self, parent: Option<std::sync::Weak<dyn crate::kernel::plugin::Plugin>>) {
        self.set(PLUGIN_PARENT, parent);
    }

    /// 获取配置信息 (Value)
    fn config(&self) -> Option<serde_json::Value> {
        self.get(CONFIG)
    }

    /// 直接将上下文中的动作负载解析为指定的强类型 T（进程内零拷贝）
    ///
    /// 从 `T::ACTION_KEY` 命名的载荷桶读取（桶位置由类型自报家门，见
    /// [`ActionRequest`]）。优先尝试原生类型转换，失败时自动回退到 JSON 反序列化。
    fn payload<T>(&self) -> Result<T, crate::kernel::plugin::PluginError>
    where
        T: ActionRequest + serde::de::DeserializeOwned,
    {
        let key = T::ACTION_KEY;
        // 三处取载荷，按优先级：
        // ① 契约自己的动作桶（`T::ACTION_KEY`）；
        // ② 路径路由的通用请求体桶（`classify/decide` 这类无动作标识的 HTTP 调用）；
        // ③ **当前动作桶**（`payload_key()`）——key-only 动作（如 `agent.stats`）的
        //    body 按 `from_parts` 的规则落在它自己名下，契约类型却是另一个动作
        //    （读方声明 `ViewerRequest`）。没有这一档，这类动作的载荷会被读成缺席。
        let any = match self.get_raw(key) {
            Some(any) => any,
            None => match self.get_raw(PLUGIN_PAYLOAD_KEY) {
                Some(any) => any,
                None => match self
                    .payload_key()
                    .and_then(|current| self.get_raw(&current))
                {
                    Some(any) => any,
                    None => {
                        return Err(crate::kernel::plugin::PluginError::ValidationError(
                            format!("Missing action payload in context: {key}"),
                        ))
                    }
                },
            },
        };

        // 优先尝试直接类型转换（零拷贝）
        if let Ok(val) = any.clone().downcast::<T>() {
            return Ok((*val).clone());
        }

        // 尝试作为 JSON Value 反序列化（线上入站的载荷以 JSON 形态住桶）
        if let Ok(json_val) = any.downcast::<serde_json::Value>() {
            return serde_json::from_value((*json_val).clone()).map_err(|e| {
                crate::kernel::plugin::PluginError::ValidationError(format!(
                    "参数反序列化失败，请核对契约类型或 Schema: {e}"
                ))
            });
        }

        Err(crate::kernel::plugin::PluginError::ValidationError(
            "Payload type mismatch".to_string(),
        ))
    }

    /// 读本次调用的**动作标识**（key-only 动作与带负载动作都经它分发）
    ///
    /// `None` = 本次调用不带 Action（纯路由调用，如遍历收集）。route 实现据此
    /// 分发：先按标记认动作，需要负载的动作再 [`Self::payload::<T>()`] 取。
    fn payload_key(&self) -> Option<String> {
        self.get_raw(PLUGIN_ACTION_KEY)
            .and_then(|any| any.downcast::<String>().ok())
            .map(|v| (*v).clone())
            // 空串 = 已显式清除（[`PluginInvokeRequestExt::clear_action`]）。
            .filter(|key| !key.is_empty())
    }

    /// 清除派生上下文继承来的动作标识，让这次调用回到**纯 path 路由**。
    ///
    /// [`PluginInvokeRequest::fork`] 会连同动作标记一起复制（转发的子调用经常需要
    /// 同一动作的载荷桶）；但兄弟插件之间的控制调用（如群聊的参与方清单）没有动作，
    /// 若不清除，接收方会把 `participants/list` 这类 path 误判成资源动作。
    fn clear_action(&self) {
        self.set_raw(PLUGIN_ACTION_KEY, Arc::new(String::new()));
    }

    /// 设置本次调用的 Action（进程内零拷贝，一个名字两种形态，见 [`IntoPayload`]）
    ///
    /// 传契约请求（`T: ActionRequest`）：标记 + 载荷一次写入；传动作标识字符串：
    /// 只写标记（key-only 动作）。只保留这一种写入口——写入侧强加 `Serialize` 会
    /// 挡掉那些本就不该被序列化的进程内对象；序列化路径放在读取侧——
    /// [`PluginInvokeRequestExt::payload`] 自带"原生 downcast → JSON 反序列化"
    /// 的两段回退，需要它的地方才付这个代价。
    fn set_payload(
        &self,
        value: impl IntoPayload,
    ) -> Result<(), crate::kernel::plugin::PluginError> {
        value.write_to(self);
        Ok(())
    }
}

impl<T: PluginInvokeRequest + ?Sized> PluginInvokeRequestExt for T {}

/// 标准上下文实现
pub struct PluginSimpleRequest {
    /// 环境变量桶
    pub envs: Arc<RwLock<HashMap<String, String>>>,
    /// 万能扩展桶 (用于进程内透传复杂 Rust 对象，如 Payload, Metadata, PLUGIN_PARENT, CONFIG 等)
    pub extensions: Arc<RwLock<HashMap<String, Arc<dyn Any + Send + Sync>>>>,
}

impl PluginSimpleRequest {
    pub fn new(parent: Option<Weak<dyn Plugin>>, config: Option<Value>) -> Self {
        let mut extensions = HashMap::new();
        if let Some(p) = parent {
            extensions.insert(
                PLUGIN_PARENT.name().to_string(),
                Arc::new(Some(p)) as Arc<dyn Any + Send + Sync>,
            );
        }
        if let Some(c) = config {
            extensions.insert(
                CONFIG.name().to_string(),
                Arc::new(c) as Arc<dyn Any + Send + Sync>,
            );
        }
        Self {
            envs: Arc::new(RwLock::new(HashMap::new())),
            extensions: Arc::new(RwLock::new(extensions)),
        }
    }

    /// 由「载荷 + metadata」构造请求上下文——网关与桌面命令层**共用这一份装配**。
    ///
    /// 两处入口此前各写一份同构循环（网关的 `build_ctx` 与桌面 `route_message`）：
    /// 字符串值落 `String`（`ctx.get(SymbioKey)` 的值类型就是 `String`），其余值
    /// 落原样 JSON。两份一旦分叉，同一个路由在 HTTP 面与桌面面会看到不同的
    /// metadata，而两边都不报错——正是「同族两实现」最贵的形态。
    ///
    /// Action 装配：metadata 的 `action` 字段是本次调用的动作标识——它落标记桶
    /// （[`PLUGIN_ACTION_KEY`]，随 metadata 循环自然落 `String`），body 落**以该标识
    /// 命名的载荷桶**。route 侧 `payload_key()` 认动作、`payload::<T>()` 从桶取负载，
    /// 与进程内 `set_payload` 写出的形状完全一致。
    pub fn from_parts(payload: Value, metadata: Option<&serde_json::Map<String, Value>>) -> Self {
        let mut extensions: HashMap<String, Arc<dyn Any + Send + Sync>> = HashMap::new();
        let action = metadata.and_then(|obj| obj.get("action").and_then(Value::as_str));
        // 有动作标识 ⇒ body 落该动作桶；没有（按 path 分派的既有路由）⇒ 落通用体桶。
        // 两个桶不同时写：否则「动作桶缺席」时的回退会把别的请求体误当成本动作的负载。
        match action {
            Some(action) => {
                extensions.insert(action.to_string(), Arc::new(payload));
            }
            None => {
                extensions.insert(
                    PLUGIN_PAYLOAD_KEY.to_string(),
                    Arc::new(payload) as Arc<dyn Any + Send + Sync>,
                );
            }
        }
        if let Some(obj) = metadata {
            for (k, v) in obj {
                let value: Arc<dyn Any + Send + Sync> = match v.as_str() {
                    Some(s) => Arc::new(s.to_string()),
                    None => Arc::new(v.clone()),
                };
                extensions.insert(k.clone(), value);
            }
        }
        // 入站身份（`metadata.agent_adr`，值是智能体地址）**不在这里展开**：地址的插件段
        // 是部署身份，kernel 与 sdk 都不认识它（`V-003`）。metadata 里的原始字段已经
        // 落进上面的扩展桶，宿主一侧读它、补 `AGENT_KEY`
        // （`symbio_providers::adopt_inbound_agent`）。
        Self {
            envs: Arc::new(RwLock::new(HashMap::new())),
            extensions: Arc::new(RwLock::new(extensions)),
        }
    }

    /// 派生一个子上下文：`parent` 是子上下文的父引用，环境变量从 `from` 快照一份。
    ///
    /// 收口三处装配点的重复写法（`composite` 挂子插件、`home` 造 worker、`agent`
    /// 造子 Agent）。注意这两个参数**常常不是同一个对象**：容器挂子插件时父引用是
    /// 容器自己，而环境变量要顺着**外层请求上下文**继续往下传。
    ///
    /// 子上下文拿到的是环境的**副本**而非共享句柄——各子插件此后互不影响。
    /// `from` 若并非标准上下文实现，则无环境可继承（子上下文 envs 为空）。
    pub fn child_of(from: &Arc<dyn PluginInvokeRequest>, parent: Option<Weak<dyn Plugin>>) -> Self {
        let child = Self::new(parent, None);
        if let Some(src) = from.as_any().downcast_ref::<PluginSimpleRequest>() {
            *lock_write(&child.envs) = lock_read(&src.envs).clone();
        }
        child
    }
}

impl PluginInvokeRequest for PluginSimpleRequest {
    fn get_raw(&self, key: &str) -> Option<Arc<dyn Any + Send + Sync>> {
        // 1. 优先从扩展桶获取 (包括存储在此的 Payload、Metadata 等所有临时/高级对象)
        if let Ok(exts) = self.extensions.read() {
            if let Some(val) = exts.get(key) {
                return Some(Arc::clone(val));
            }
        }

        // 2. 兜底从环境变量获取 (Envs)
        if let Ok(envs) = self.envs.read() {
            if let Some(val) = envs.get(key) {
                return Some(Arc::new(val.clone()));
            }
        }

        None
    }

    fn set_raw(&self, key: &str, value: Arc<dyn Any + Send + Sync>) {
        if let Ok(mut exts) = self.extensions.write() {
            exts.insert(key.to_string(), value);
        }
    }

    fn fork(&self) -> Arc<dyn PluginInvokeRequest> {
        Arc::new(Self {
            envs: Arc::clone(&self.envs),
            extensions: Arc::new(RwLock::new(lock_read(&self.extensions).clone())),
        })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// 插件被停下的**原因**
///
/// 三态而不是一个布尔量：插件的**处置不同**——「卸载时是否保留自己的缓存 / 数据」
/// 是可恢复停用时不必做、卸载时必须当场决定的事。塞进布尔量，就会在插件里长出一堆
/// 「我这次到底是为什么被停」的旁门判断。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginStopReason {
    /// 可恢复的停用——目录与数据**都在**，随时可以再启用
    Disabled,
    /// 卸载——调用方随后会删掉插件目录
    Uninstalled,
    /// 全局收尾（进程退出 / 整棵树被丢弃）
    Shutdown,
}

#[async_trait]
pub trait Plugin: Send + Sync + 'static {
    /// 插件的**出厂自述** —— 身份（种子）+ 挂载点呈现
    ///
    /// 两半的消费方式不同，别混：
    ///
    /// - **身份**（`name` / `description` / `version` / `author`）：只在**装配期**
    ///   被读一次——容器构造出插件后经 `PluginDir::seed_identity` 投影进
    ///   `PLUGIN.yml`（键缺失才写）。此后 manifest 是权威，运行期一律读
    ///   `PluginDir::identity()`，因此**停用的插件也有身份**。
    /// - **挂载点呈现**（`order` / `icon` / `hidden` / `root_access`）：运行期读，
    ///   消费方是 `composite/vdfs.rs`（合成挂载点目录节点）与 `composite/registry.rs`
    ///   （`order` 用于排序）。它们描述「这个挂载点长什么样」，没有挂载点就无从谈起，
    ///   所以**不投影**。
    ///
    /// 其余 `.meta()` 调用点命中的都是 `Capability::meta`（能力，而非插件）。
    ///
    /// 之所以仍留在 trait 上、且身份字段**尚未删除**，是**刻意的**：删除它们需要
    /// 「**不构造也能拿到出厂身份**」的能力——一张按工厂 id 索引的静态自述注册表，
    /// 属第二期（provider 两级解析）的产物。本期先把**运行期消费路径**单源化。
    /// 若将来确认要删，请连同各 impl 一并清理，不要只删这一行声明。
    fn meta(&self) -> PluginMeta;

    /// 装配后、开始服务前调用一次（**同步**）
    ///
    /// 默认无操作——内置插件因此一行不改、行为与加钩子前完全一致。
    ///
    /// 为什么是**同步**的：装配路径（`HomePlugin::build` → `Composite::build` →
    /// `PluginRegistry::mount_all`）是同步的，工厂签名本身非 async，在那里 await
    /// 不可用。需要异步初始化的插件（外部插件）走另外两步：**构造时同步 spawn
    /// 子进程** + **首次调用前惰性完成 `init`**。
    fn start(&self, _ctx: Arc<dyn PluginInvokeRequest>) -> Result<(), PluginError> {
        Ok(())
    }

    /// 停用 / 卸载 / 收尾时调用（**异步**）
    ///
    /// 默认无操作。调用点一律在**移除实例之前**（停用）或**删除目录之前**（卸载）——
    /// 顺序反了就等于让插件在数据已经没了之后再去做清理；卸载时尤其致命，
    /// 这是插件**最后**一次能写盘的机会。
    ///
    /// 为什么是**异步**的：全部调用点都已在 async 上下文，而清理本身需要 await
    /// （发 shutdown 帧、等子进程退出、flush 落盘）——同步的 `Drop` 做不了这些。
    async fn stop(self: Arc<Self>, _reason: PluginStopReason) -> Result<(), PluginError> {
        Ok(())
    }

    /// 分形路由入口：接收**当前路由子路径**与一个抽象的上下文对象，按需提取参数
    ///
    /// `path` 是**参数**而不是上下文键：分形路由每过一层容器就剥掉首段，
    /// 剪裁后的剩余路径随调用逐层下传。
    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload>;

    /// 分形遍历接口：一次**广播**，容器对每个子插件各问一遍
    ///
    /// 端点经 `path` 参数传入（`TRAVERSE_AVAILABLE_TOOLS` / `TRAVERSE_AVAILABLE_OPTIONS`），
    /// 产物不走返回值——插件经 ctx 上的收集通道（`CAPABILITY_VISITOR` / `OPTION_VISITOR`）
    /// 写入，失败走 capability 错误桶。`NotFound` 是「本插件**不参与**这次收集」的
    /// 正常答复，不是失败。
    ///
    /// 默认实现返回 `NotFound`（即不参与）：大多数插件没有任何可贡献能力，照抄
    /// 一段「返回空表」的实现是纯噪音——要参与的插件才覆写本方法。
    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Err(PluginError::NotFound("本插件不参与遍历收集".to_string()))
    }
}

/// 父插件弱引用 Key（`Option<Weak<dyn Plugin>>`）—— **键与值同住**（ 根因一）
///
/// 值类型是 [`Plugin`] 的弱引用，故住本域。键名（`parent`）是 `ctx` 上的外部
/// 协议面，**不随改名而变**——Rust 侧改名 `PARENT` → `PLUGIN_PARENT` 只为对齐
/// 本域常量的 `PLUGIN_` 前缀（N-002：一个前缀只属一个域）。
pub struct PluginParentKey;
impl SymbioKey for PluginParentKey {
    type Value = Option<Weak<dyn Plugin>>;
    /// 进程内专用：`Weak<dyn Plugin>` 是进程内引用，无字符串 / JSON 形态
    const WIRE: bool = false;
    fn name(&self) -> &'static str {
        "parent"
    }
    fn parse(&self, _s: &str) -> Option<Self::Value> {
        None
    }
    fn format(&self, _v: &Self::Value) -> String {
        "weak_parent".to_string()
    }
}
pub const PLUGIN_PARENT: PluginParentKey = PluginParentKey;

#[cfg(test)]
mod tests;
