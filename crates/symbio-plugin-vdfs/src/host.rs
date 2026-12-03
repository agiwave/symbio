//! VDFS 访问层（vdfs 插件侧）—— 「地址 + 动作」的机械翻译与组合
//!
//! ## 本层职责
//!
//! 1. **前端链路**：把落到本插件的 vdfs 调用翻译成对**统一文件系统**（[`UnifiedFs`]）
//!    的子调用，结果装进线上形状；
//! 2. **LLM 链路**：同一份翻译经 [`super::tools`] 暴露为工具。
//!
//! ```text
//! 前端 / LLM ──vdfs/<地址> + 动作──▶ 本层 ──▶ UnifiedFs（地址分流）──▶ 虚拟层 / 物理层
//! ```
//!
//! ## 本层不认识目录拓扑
//!
//! 虚拟层根归**组合容器**所有：容器在 route 上直接应答 vdfs 动作，把自己登记为
//! 根（`Registry::put` 上的挂载族根行 `CapabilityRow::mount_root`，见
//! `crates/symbio-plugin-composite/src/vdfs.rs`）。本层只取这个根、交给门面，把
//! **规范化后的地址**原样递过去——根之下有多少类别、叫什么，本层完全不知道、
//! 也不必知道。于是「新增资源 = 新增一个注册」不需要改动本层任何一行。
//!
//! 地址规则（根名前缀 = 虚拟，其余 = 磁盘）也不在本层：它在 [`UnifiedFs`]，
//! 两条链路共用同一个实例；根名本身只归 [`super::fs::VDFS_ADDR_ROOT`] 一处。
//!
//! ## 动作在 ctx 上，地址在 route 参数上
//!
//! 调用 = `route(<资源地址>)` + `payload_key()` 上的动作标识 + 可选载荷桶。
//! 外层 `vdfs` 插件段已由容器消费；资源地址以 `vfs://` 区分虚拟层，其余走物理层。
//! 本层按动作分发（[`handle`]），每个动作 handler 把地址原样交给 [`UnifiedFs::call`]，
//! 需要**子调用**的组合操作（list_at 的 stat 自查、edit 的 read+write、search 与
//! tree 的递归 list）fork 出子 ctx、写入对应动作契约后发起。
//!
//! ## 根从哪来
//!
//! - **LLM 链路**：`ctx` 已携带 `CAPABILITY_VISITOR`（编排方 `attach_capabilities`
//!   注入），容器在那次广播里把根注册了进去，直接 `capability_vdfs_root()` 即可；
//! - **前端链路**：`ctx` 无能力管理器，父插件（组合容器）本身就是根。
//!
//! 两条链路取到的是**同一个根**。取不到（无组合容器）时虚拟层降级为**空目录**
//! 而非报错——「系统没有资源」与「资源为空」表现一致，前端与 LLM 都不必特判；
//! 物理层与它无关，照常可用。

pub use super::fs::{normalize_addr, UnifiedFs, VDFS_ADDR_ROOT};
use super::protocol::{VdfsEditResponse, VdfsSearchResult, VdfsTreeResponse};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use symbio_plugin_api::vdfs_action;
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_edit;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_mkdir;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_root;
use symbio_plugin_api::vdfs_search;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_tree;
use symbio_plugin_api::vdfs_unwatch;
use symbio_plugin_api::vdfs_watch;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    payload_as, plugin_error_as_vdfs, respond, vdfs_derive_ext, ActionRequest, Plugin, PluginError,
    PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse, PluginPayload,
    SuccessResponse, CAPABILITY_VISITOR, EVENT_BUS_KIND_VDFS,
};
use symbio_plugin_api::{
    VdfsAccess, VdfsChange, VdfsChangeSink, VdfsContent, VdfsError, VdfsItem, VdfsNode, VdfsResult,
    VDFS_SINK,
};

// 变更事件的 `kind` 不自持：取自词表的家 `symbio_plugin_api::event_bus::EVENT_BUS_KIND_VDFS`
// （前端 `subscribe({ kind: 'vdfs' })`，见 004-PROTOCOLS.md §事件总线频道）。

const HOST_VDFS_PROTECTED_ROOTS: &str = "vdfs_protected_roots";

pub(crate) fn protected_roots(ctx: &Arc<dyn PluginInvokeRequest>) -> Vec<PathBuf> {
    ctx.get_raw(HOST_VDFS_PROTECTED_ROOTS)
        .and_then(|value| value.downcast::<Vec<String>>().ok())
        .map(|roots| roots.iter().map(PathBuf::from).collect())
        .unwrap_or_default()
}

// ==================== 统一文件系统 ====================

/// 取本次调用的统一文件系统（前端链路入口）。
///
/// - `ctx` 已带能力管理器（LLM 链路）→ 直接用其中的根（`Registry` 收集）；
/// - 否则（前端链路）→ 父插件（组合容器）本身就是根。两条链路拿到的是
///   同一个根实例；都取不到时降级为空目录（见 [`UnifiedFs`] 的虚拟半降级）。
pub async fn resolve_fs(
    parent: Option<&Arc<dyn Plugin>>,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> UnifiedFs {
    let protected_roots = protected_roots(ctx);
    let root = match ctx.get(CAPABILITY_VISITOR) {
        Some(visitor) => symbio_plugin_api::capability_vdfs_root(&*visitor).await,
        None => None,
    };
    UnifiedFs::with_protected_roots(root.or_else(|| parent.cloned()), protected_roots)
}

// ==================== 变更投递 ====================

/// 构造变更投递器：接到全局事件总线，下发前端（`kind = EVENT_BUS_KIND_VDFS`）。
///
/// 信封与实现方侧形状重合（本层只补 `map_paths` 挂载名），**原样**投上总线——
/// 不再有一个「换信封」的翻译层。
fn event_bus_sink() -> VdfsChangeSink {
    Arc::new(move |change: VdfsChange| {
        let data = serde_json::to_value(&change).unwrap_or(serde_json::Value::Null);
        symbio_plugin_api::EventBus::try_publish(EVENT_BUS_KIND_VDFS, None, data);
    })
}

// ==================== 地址回填（兜底） ====================

/// 子节点地址（`base` = 父目录地址）。
///
/// 地址是**展示口径**的：`base` 为空即工作目录根，子节点直接是裸名字
/// （`README.md`）；虚拟根下则是 `<根>/<名字>`。两条链路同一形态——
/// 父地址从请求里来，因此这里不需要知道根叫什么。
///
/// **父地址的绝对锚点原样带走**：`/docs` 的子项还是 `/` 打头的地址，不会退化成
/// 工作目录相对的写法（拼接规则全项目只有一份，见 core 的 `join_addr`）。
fn child_path(base: &str, name: &str) -> String {
    symbio_plugin_api::join_addr(base, name)
}

/// 条目在**本次列表**里的地址。
///
/// 实现方没填就按 `<父地址>/<name>` 推导——[`VdfsNode::name`] 就是父节点内的
/// 路径段，所以这条推导总是成立；实现方填了（地址不在本目录下，如设置页条目
/// 指向插件自己的配置文档）就用它填的。这条规则在**一处**实现，`list` / `tree` /
/// `search` 三处消费共用——各写一份必然各漏一份。
fn item_addr(base: &str, item: &VdfsItem) -> String {
    if item.path.is_empty() {
        child_path(base, &item.node.name)
    } else {
        item.path.clone()
    }
}

/// 兜底回填：条目地址按 [`item_addr`] 补，节点上的 `ext` / `title` 按 `name` 补。
///
/// 门面与虚拟层根本身已回填，这里是**协议通用兜底**——任何实现方都可以
/// 只填 `name` 与 `access`，其余由访问层补全。
fn fill_paths(base: &str, items: &mut [VdfsItem]) {
    for it in items.iter_mut() {
        it.path = item_addr(base, it);
        if it.node.ext.is_none() {
            it.node.ext = vdfs_derive_ext(&it.node.name);
        }
        if it.node.title.is_empty() {
            it.node.title = it.node.name.clone();
        }
    }
}

/// 目录自身节点的兜底（实现方未应答 stat 时）
fn dir_self(addr: &str) -> VdfsNode {
    // 两个根（工作目录根 / 虚拟根）都没有名字，都印成 `.`——根名是方案前缀，
    // 末段切出来是空串，不能拿它当名字。
    let name = if addr.is_empty() || addr == VDFS_ADDR_ROOT {
        ".".to_string()
    } else {
        addr.rsplit('/').next().unwrap_or(addr).to_string()
    };
    VdfsNode::dir(name.clone(), name, VdfsAccess::dir(true, true))
}

// ==================== 内置动作（机制唯一实现） ====================
//
// 详情右上角的按钮由**节点自述**（`schema.actions`）决定，前端只渲染、只把
// `(id, payload)` 交回。这里补的是**与资源无关**的那几个默认动作：任何可写
// 节点都能被删除，因此「删除」通常不写在实现方的定义里，而由访问层按
// 访问位 `w` 给**单实例 schema** 补一次——与「实现方只声明自己特有的动作」
// 同一分工。唯一的例外由实现方自己声明（`VdfsNode::undeletable`）：单例
// 资源的 `Delete` 恒被拒绝，补出来就是死路。
//
// 例外是**定义被多处投递**的实现方（如会话：清单条目的 `schema` 与目录
// `new_type.schema` 是同一份，要求逐字节相同）：机制动作必须由它写进定义，
// 单侧注入会破坏「一处真相、两处投递」。故 `new_type.schema` 在这里只补执行侧。
//
// 动作的执行也在本层收口（见 [`action`]）：内置动词的后续效果（刷新列表 /
// 清空选中 / 跳转）由后端回答（`data.effects`），前端不认识任何具体动作。

/// 机制内置动作标识：删除（任何可写节点）
const ACTION_DELETE: &str = "delete";
/// 机制内置动作标识：进入节点内部（纯导航）
const ACTION_OPEN_CONTAINER: &str = "open-container";

/// 动作区（`schema.actions`）里是否已声明 `id`。
fn declares_action(schema: &serde_json::Value, id: &str) -> bool {
    schema
        .get("actions")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .any(|a| a.get("id").and_then(|v| v.as_str()) == Some(id))
        })
        .unwrap_or(false)
}

/// 为已声明的纯前端动作补执行侧（`schema.client_action_effects`，只补不覆盖）。
///
/// `open-container` 只是「打开当前节点自己的地址页」：前端据此直接执行，
/// 不产生后端往返，实现方也不必实现一个必然 `NotImplemented` 的动作。
fn inject_frontend_effects(schema: &mut serde_json::Value) {
    if !declares_action(schema, ACTION_OPEN_CONTAINER) {
        return;
    }
    let Some(obj) = schema.as_object_mut() else {
        return;
    };
    let sidecar = obj
        .entry("client_action_effects")
        .or_insert_with(|| serde_json::json!({}));
    if let Some(map) = sidecar.as_object_mut() {
        map.entry(ACTION_OPEN_CONTAINER)
            .or_insert_with(|| serde_json::json!([{ "kind": "open" }]));
    }
}

/// 给节点自述补上**机制内置**的动作与执行侧（只补不覆盖）。
///
/// - **可写 ⇒ 有删除**：实例节点的 `schema.actions` 里补一条 `delete`（实现方
///   自己声明了更贴切的文案就保留它的；声明了 `deletable = false` 的单例资源
///   不补——它的 `Delete` 恒被实现方拒绝，给入口等于给死路）；
/// - **导航 ⇒ 纯前端**：实例与 `new_type` 的定义里，为 `open-container` 标出
///   声明式副作用（`open`）。
///
/// 只作用在**已经带 schema 的节点**上：`schema` 是实现方的自述，访问层不
/// 凭空造一份（`stat` 按设计不带定义）。`new_type.schema` 只补执行侧、不补删除
/// ——它代表尚未创建的元素，删除无从谈起。
///
/// 为什么放在 `schema` 的自由字段里：`DetailAction` 属于内核公共数据面，只许
/// 收窄；执行侧是**访问层的机制知识**，不该往内核结构里加字段。
fn inject_actions(node: &mut VdfsNode) {
    let writable = node.access.write && node.deletable;
    if let Some(schema) = node.schema.as_mut() {
        inject_frontend_effects(schema);
        if writable && !declares_action(schema, ACTION_DELETE) {
            if let Some(obj) = schema.as_object_mut() {
                let actions = obj
                    .entry("actions")
                    .or_insert_with(|| serde_json::json!([]));
                if !actions.is_array() {
                    *actions = serde_json::json!([]);
                }
                if let Some(arr) = actions.as_array_mut() {
                    arr.push(serde_json::json!({
                        "id": ACTION_DELETE,
                        "label": "删除",
                        "style": "danger",
                        "busy_label": "删除中…",
                    }));
                }
            }
        }
    }
    if let Some(schema) = node.new_type.as_mut().and_then(|t| t.schema.as_mut()) {
        inject_frontend_effects(schema);
    }
}

// ==================== 统一分发 ====================

/// vdfs 动作统一分发入口。
///
/// `fs` 是**统一文件系统**（[`resolve_fs`] 的产物）：本层不认识它背后的虚拟层
/// 与物理层，只把地址原样递过去。动作标识从 `ctx.payload_key()` 读——`None`
/// 说明调用方没带动作（不是 vdfs 调用，路由误入），按未知动作拒绝。
pub async fn handle(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    match ctx.payload_key().as_deref() {
        Some(vdfs_root::ACTION_KEY) => root(fs, ctx).await,
        Some(vdfs_list::Request::ACTION_KEY) => list(fs, addr, ctx).await,
        Some(vdfs_tree::Request::ACTION_KEY) => tree(fs, addr, ctx).await,
        Some(vdfs_stat::ACTION_KEY) => stat(fs, addr, ctx).await,
        Some(vdfs_read::ACTION_KEY) => read(fs, addr, ctx).await,
        Some(vdfs_write::Request::ACTION_KEY) => write(fs, addr, ctx).await,
        Some(vdfs_delete::Request::ACTION_KEY) => delete(fs, addr, ctx).await,
        Some(vdfs_mkdir::ACTION_KEY) => mkdir(fs, addr, ctx).await,
        Some(vdfs_edit::Request::ACTION_KEY) => edit(fs, addr, ctx).await,
        Some(vdfs_search::Request::ACTION_KEY) => search(fs, addr, ctx).await,
        Some(vdfs_watch::ACTION_KEY) => watch(fs, addr, ctx, true).await,
        Some(vdfs_unwatch::ACTION_KEY) => watch(fs, addr, ctx, false).await,
        Some(vdfs_action::Request::ACTION_KEY) => action(fs, addr, ctx).await,
        other => Err(PluginError::NotFound(format!(
            "VDFS: 未知动作 {other:?}（地址 {addr}）"
        ))),
    }
}

/// `vdfs.root` —— **进入地址空间**：列出虚拟根，调用方不给地址。
///
/// 地址由宿主填上**自己挂的那个名字**（[`VDFS_ADDR_ROOT`]）——消费方因此不需要知道
/// 它，拿回包里的 `path` 当运行期数据即可。除此之外与 list 完全同一条路径
/// （同一个 [`list_at`]，同一套回填与展示口径）。
async fn root(
    fs: &UnifiedFs,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    // 请求载荷忽略：本动作的定义就是「不给地址」（给了也不看，免得出现两套入参）
    list_at(fs, ctx, VDFS_ADDR_ROOT.to_string(), None, None, false).await
}

/// 列表检索入口的**机制阀值**：条目数达到它才认为「这份清单值得检索」。
///
/// 为什么需要它（而不是「有内容就给搜索框」）：一屏能摆下的卡片就十来张，
/// 少于这个量时用户一眼看完，搜索框不但帮不上忙，还会被读成「可以搜库」——
/// 而它实际只筛当前这页已加载的条目（见 `packages/ui/docs/111-INTERACTION.md` 的
/// 「刻意不做」）。
///
/// 阀值住在服务端（而不是各前端），因此网页端 / 桌面端 / CLI 看到的是同一个答案；
/// 实现方若不同意，用自己的声明覆盖（[`VdfsNode::search`]）。
const LIST_SEARCH_MIN_ITEMS: usize = 8;

async fn list(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    let req: vdfs_list::Request = ctx.payload().unwrap_or_default();
    let addr = normalize_addr(addr)?;
    let before = req.before.filter(|b| !b.is_empty());
    list_at(fs, ctx, addr, req.limit, before, req.with_hidden).await
}

/// 列表的公共体 —— `list` 与 `root` 只差「地址从哪来」。
async fn list_at(
    fs: &UnifiedFs,
    ctx: &Arc<dyn PluginInvokeRequest>,
    addr: String,
    limit: Option<u32>,
    before: Option<String>,
    with_hidden: bool,
) -> PluginInvokeResponse<PluginPayload> {
    // 有界列表 / 发现开关：装进子调用的载荷桶——实现方（含组合容器的转发逻辑）
    // 从同一个契约类型上读它们，行为与「调用方直接带了这份载荷」完全一致。
    let sub = ctx.fork();
    let _ = sub.set_payload(vdfs_list::Request {
        limit,
        before: before.clone(),
        with_hidden,
    });
    let mut items = payload_as::<Vec<VdfsItem>>(
        fs.call(vdfs_list::Request::ACTION_KEY, &addr, &sub)
            .await
            .map_err(plugin_error_as_vdfs)?,
    )?;
    fill_paths(&addr, &mut items);
    for it in items.iter_mut() {
        inject_actions(&mut it.node);
    }

    // 目录自身节点：实现方未应答 stat 时按目录形态兜底
    let stat_sub = ctx.fork();
    let _ = stat_sub.set_payload(vdfs_stat::ACTION_KEY);
    let mut node = match fs.call(vdfs_stat::ACTION_KEY, &addr, &stat_sub).await {
        Ok(payload) => match payload_as::<VdfsNode>(payload) {
            Ok(mut n) => {
                if n.title.is_empty() {
                    n.title = n.name.clone();
                }
                if n.ext.is_none() {
                    n.ext = vdfs_derive_ext(&n.name);
                }
                n
            }
            Err(_) => dir_self(&addr),
        },
        Err(_) => dir_self(&addr),
    };

    // 检索入口：**服务端统一回答**（使用方只看这一位，不各自设阈值）。
    //
    // 只有三行，但它解决的问题是「每个使用方自己判『够不够多』」——那条判断
    // 天然会分叉（网页端用 20 条、桌面端用 5 条、CLI 干脆不做），而这里的
    // 判据是全局一份。实现方若有更强的依据，用自己的声明覆盖（`Some`）。
    node.search = Some(node.search.unwrap_or(items.len() >= LIST_SEARCH_MIN_ITEMS));
    inject_actions(&mut node);

    respond(&vdfs_list::Response {
        path: addr,
        node,
        items,
    })
}

async fn stat(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    let mut n = payload_as::<VdfsNode>(
        fs.call(vdfs_stat::ACTION_KEY, addr, ctx)
            .await
            .map_err(plugin_error_as_vdfs)?,
    )?;
    if n.title.is_empty() {
        n.title = n.name.clone();
    }
    if n.ext.is_none() {
        n.ext = vdfs_derive_ext(&n.name);
    }
    inject_actions(&mut n);
    respond(&n)
}

async fn read(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    let c = payload_as::<VdfsContent>(
        fs.call(vdfs_read::ACTION_KEY, addr, ctx)
            .await
            .map_err(plugin_error_as_vdfs)?,
    )?;
    respond(&c)
}

async fn write(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    let req: vdfs_write::Request = ctx.payload().unwrap_or_default();
    // 机制级守卫：写入必须携带内容（语义级校验归实现方）
    if req.content.text.is_none() && req.content.b64.is_none() {
        return Err(VdfsError::invalid("写入需要 text 或 b64 之一作为内容").into());
    }
    let r = payload_as::<vdfs_write::Response>(
        fs.call(vdfs_write::Request::ACTION_KEY, addr, ctx)
            .await
            .map_err(plugin_error_as_vdfs)?,
    )?;
    respond(&r)
}

/// `vdfs.delete` —— 成功无产物（与 `watch` / `unwatch` 同形）。
///
/// 不回传被删地址：那是调用方给的。回包是有形的成功载荷（`SuccessResponse`）——
/// 线上信封的 `data` 不得为空，否则调用方分不清「成功」与「没有回答」。
async fn delete(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    fs.call(vdfs_delete::Request::ACTION_KEY, addr, ctx).await?;
    respond(&SuccessResponse::default())
}

async fn mkdir(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    fs.call(vdfs_mkdir::ACTION_KEY, addr, ctx).await?;
    // 与写目录自身同形：名字由实现方生成（这里是显式目录名，故为 `None`）。
    respond(&vdfs_write::Response {
        name: None,
        created: true,
    })
}

/// `vdfs.action` —— 执行**后端侧**的节点动作（如「测试连接」「删除」）。
///
/// 本层对**资源语义**一无所知：实现方自持的动作只把 `(地址, 动作标识, 载荷)`
/// 原样转发（未实现 → `NotImplemented`）。「删除」是唯一由本层收口的机制内置
/// 动作：任何可写节点都能删，不必每个实现方再实现一遍；成功后回答
/// 「刷新列表 + 清空选中」两个后续效果。
///
/// **纯前端动作不经过这里**：导航类按钮在定义里声明 `execute = client` 与
/// 声明式 `effects`，前端直接执行，避免为一个必然 `NotImplemented` 的动作
/// 产生往返。
///
/// 结果里的 `data.effects` 是**后续动作**（前端只按 `kind` 执行），与实现方
/// 自带的 `data` 并列，互不解释。
async fn action(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    let req: vdfs_action::Request = ctx.payload().unwrap_or_default();
    if req.action.trim().is_empty() {
        return Err(VdfsError::invalid("动作标识不能为空").into());
    }

    if req.action == ACTION_DELETE {
        if addr.is_empty() {
            return Err(VdfsError::invalid("不能删除资源根").into());
        }
        // 一律 `recursive = true`：文件忽略该标记（按自身类型删），目录则允许一次
        // 删净。这样不必先 stat 判断形态——多一次分发只会在同一次动作里制造
        // 两次上下文切换（会话删除时的 worker 作用域会因此失效）。
        let sub = ctx.fork();
        let _ = sub.set_payload(vdfs_delete::Request { recursive: true });
        fs.call(vdfs_delete::Request::ACTION_KEY, addr, &sub)
            .await?;
        return respond(&vdfs_action::Response {
            action: req.action,
            ok: true,
            message: "已删除".to_string(),
            data: Some(serde_json::json!({
                "effects": [
                    { "kind": "refresh-list" },
                    { "kind": "clear-selection" },
                ],
            })),
        });
    }

    // 其余动作：原样转发（实现方自持），回包已是 vdfs_action::Response 形状。
    fs.call(vdfs_action::Request::ACTION_KEY, addr, ctx).await
}

// ==================== 组合操作（edit / search / tree）====================
//
// 实现方只出**原子动作**（list / stat / read / write / delete / mkdir / action）；
// 组合逻辑在访问层**只写一次**——前端协议入口用 [`handle`] 里的 handler，LLM 工具
// 链路（`provider::ToolVdfs`）直接调用 `edit_via` / `search_via`，任何实现方都无需
// 重复实现这些逻辑。
//
// 注意**移动不在其中**：它不是组合操作而是被整条下线了——理由见
// `symbio_plugin_api::vdfs` 的「没有 `Move`」一节（跨子树时它不是原语，
// 由外层组合才是它的正确位置；当前外层也没提供）。

/// 统一换行符为 `\n`（用于精确替换匹配）
fn normalize_line_endings(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// 探测原文换行符风格（CRLF 优先），替换后恢复原风格
fn find_line_ending_style(content: &str) -> &'static str {
    if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// 编辑 = `read` → 精确替换 → `write` 的组合。
///
/// `fs` + `rel` 由调用方给定（前端链路 = 门面 + 展示地址；工具链路同）；
/// 安全规则（白名单 / 拒符号链接写）经实现方的 read / write 自持生效，
/// 本函数不重复实现。
pub(crate) async fn edit_via(
    fs: &UnifiedFs,
    ctx: &Arc<dyn PluginInvokeRequest>,
    rel: &str,
    old_string: &str,
    new_string: &str,
) -> VdfsResult<VdfsEditResponse> {
    if rel.contains('\0') {
        return Err(VdfsError::invalid("无效路径：不允许 null 字节"));
    }
    if old_string.is_empty() {
        return Err(VdfsError::invalid("old_string 不能为空"));
    }

    let read_sub = ctx.fork();
    let _ = read_sub.set_payload(vdfs_read::ACTION_KEY);
    let raw = payload_as::<VdfsContent>(
        fs.call(vdfs_read::ACTION_KEY, rel, &read_sub)
            .await
            .map_err(plugin_error_as_vdfs)?,
    )?;
    let Some(raw_content) = raw.text else {
        return Err(VdfsError::invalid("仅支持编辑文本内容（二进制不可编辑）"));
    };

    // 探明原文换行符风格，规范化后做精确匹配，写回时恢复
    let line_ending = find_line_ending_style(&raw_content);
    let content = normalize_line_endings(&raw_content);
    let old_normalized = normalize_line_endings(old_string);
    let new_normalized = normalize_line_endings(new_string);

    if old_normalized == new_normalized {
        return Ok(VdfsEditResponse {
            replaced: 0,
            message: Some(format!("已检查 {rel}：内容已为最新，无需修改")),
        });
    }

    let match_count = content.matches(&old_normalized).count();
    if match_count == 0 {
        // 安全截断：取前 200 字节内的最后合法字符边界作为上下文
        let context_end = raw_content
            .char_indices()
            .map(|(idx, _)| idx)
            .rfind(|&idx| idx <= 200)
            .unwrap_or(0);
        let context = &raw_content[..context_end];
        return Err(VdfsError::invalid(format!(
            "未找到 old_string 在文件 '{rel}' 中。文件前 {context_end} 字节上下文: {context:?}"
        )));
    }
    if match_count > 1 {
        return Err(VdfsError::invalid(format!(
            "old_string 在文件 '{rel}' 中匹配 {match_count} 次；必须精确匹配一次"
        )));
    }

    let new_content = content.replacen(&old_normalized, &new_normalized, 1);
    let final_content = if line_ending == "\r\n" {
        new_content.replace('\n', "\r\n")
    } else {
        new_content
    };
    let size = final_content.len();

    let write_sub = ctx.fork();
    let _ = write_sub.set_payload(vdfs_write::Request {
        content: VdfsContent::text(final_content),
    });
    fs.call(vdfs_write::Request::ACTION_KEY, rel, &write_sub)
        .await
        .map_err(plugin_error_as_vdfs)?;

    Ok(VdfsEditResponse {
        replaced: 1,
        message: Some(format!("已编辑 {rel}：替换了 1 处（{size} 字节）")),
    })
}

/// 单次搜索返回上限
pub(crate) const MAX_SEARCH_RESULTS: usize = 1000;

/// 对 `dir` 发一次 list 子调用（发现开关关：导航口径，隐藏条目不出现）。
async fn list_children(
    fs: &UnifiedFs,
    ctx: &Arc<dyn PluginInvokeRequest>,
    dir: &str,
) -> VdfsResult<Vec<VdfsItem>> {
    let sub = ctx.fork();
    let _ = sub.set_payload(vdfs_list::Request::default());
    payload_as::<Vec<VdfsItem>>(
        fs.call(vdfs_list::Request::ACTION_KEY, dir, &sub)
            .await
            .map_err(plugin_error_as_vdfs)?,
    )
}

/// 文件名 Glob 搜索 = 递归 `list` + 模式过滤的组合。
///
/// 沿 list 子调用下钻（`t` 位控制、单分支失败跳过），对每个普通文件做
/// Glob 匹配；实现方的安全规则（访问位、路径守卫）经 list 自持生效。
///
/// `base` 为搜索基地址（空 = 工作目录根）。**模式相对于 `base`**，**结果与 `base`
/// 同坐标系**（即返回可直接再次寻址的完整地址）——两条链路、虚拟层与物理层都是
/// 这一条规则，因此 `*.rs` 在 `vfs://agent` 下与在 `src` 下含义一致。
pub(crate) async fn search_via(
    fs: &UnifiedFs,
    ctx: &Arc<dyn PluginInvokeRequest>,
    base: &str,
    pattern: &str,
) -> VdfsResult<VdfsSearchResult> {
    if pattern.starts_with('/') || pattern.starts_with('\\') {
        return Err(VdfsError::invalid(
            "不允许使用绝对路径。请使用相对 Glob 模式。",
        ));
    }
    // 与物理层、shell 策略共用同一条规则（按段判定，与分隔符无关）：
    // 原先的 `contains("../") || contains("..\\") || == ".."` 会放过 `a/..`
    // 这种 `..` 收尾的写法——三处各写一份，就必然三处各漏一处。
    if symbio_plugin_api::vdfs_has_parent_segment(pattern) {
        return Err(VdfsError::invalid(
            "不允许在 Glob 模式中使用路径遍历 ('..')。",
        ));
    }
    let pat = glob::Pattern::new(pattern)
        .map_err(|e| VdfsError::invalid(format!("无效的 Glob 模式：{e}")))?;

    let base_dir = base.trim_end_matches('/').to_string();
    let mut results: Vec<String> = Vec::new();
    let mut truncated = false;
    let mut queue: VecDeque<String> = VecDeque::new();
    queue.push_back(base.to_string());

    while let Some(dir) = queue.pop_front() {
        // 单分支失败降级：不让一棵子树拖垮整个搜索
        let children = match list_children(fs, ctx, &dir).await {
            Ok(c) => c,
            Err(e) => {
                symbio_plugin_api::plugin_warn!(
                    "vdfs",
                    "vdfs_search: 列出 {dir} 失败，已跳过: {e}"
                );
                continue;
            }
        };
        // 子地址 = 父目录 + 子名（父段的绝对锚点随之带走）；
        // 实现方显式给了地址的条目（如设置页条目指向别的挂载点）用它给的那个。
        for child in children {
            let child_addr = item_addr(&dir, &child);
            // 匹配用「相对 base 的地址」，收集用完整地址
            let rel = child_addr
                .strip_prefix(base_dir.as_str())
                .map(|s| s.trim_start_matches('/'))
                .unwrap_or(child_addr.as_str());
            if !child.node.is_dir() && pat.matches(rel) {
                results.push(child_addr.clone());
                if results.len() >= MAX_SEARCH_RESULTS {
                    truncated = true;
                    break;
                }
            }
            if child.node.access.traverse {
                queue.push_back(child_addr);
            }
        }
        if truncated {
            break;
        }
    }
    results.sort();
    Ok(VdfsSearchResult { results, truncated })
}

async fn edit(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    let req: vdfs_edit::Request = ctx.payload().unwrap_or_default();
    let addr = normalize_addr(addr)?;
    let r = edit_via(fs, ctx, &addr, &req.old_string, &req.new_string).await?;
    respond(&r)
}

async fn search(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    let req: vdfs_search::Request = ctx.payload().unwrap_or_default();
    let addr = normalize_addr(addr)?;
    let r = search_via(fs, ctx, &addr, &req.pattern).await?;
    respond(&r)
}

async fn watch(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
    subscribe: bool,
) -> PluginInvokeResponse<PluginPayload> {
    let sub = ctx.fork();
    if subscribe {
        // 订阅出口 = 事件总线：实现方报出的变更（门面已翻展示口径）原样上线。
        sub.set(VDFS_SINK, event_bus_sink());
        fs.call(vdfs_watch::ACTION_KEY, addr, &sub).await?;
    } else {
        fs.call(vdfs_unwatch::ACTION_KEY, addr, &sub).await?;
    }
    respond(&SuccessResponse::default())
}

/// 树状遍历：访问层统一实现（递归 list 子调用）。
///
/// 实现方只需应答 list，并在目录节点的 `access` 上声明 `t` 位即可被遍历；
/// 机制不含任何场景语义。这里**不需要认识目录拓扑**——地址本身就是递归的地址。
/// 深度与数量上限防爆炸，超限时 `truncated = true`。
async fn tree(
    fs: &UnifiedFs,
    addr: &str,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    let req: vdfs_tree::Request = ctx.payload().unwrap_or_default();
    let addr = normalize_addr(addr)?;
    let depth_limit = req.depth.unwrap_or(3); // 0 = 不限
    let count_limit = req.limit.unwrap_or(500).max(1) as usize;

    let mut out: Vec<VdfsItem> = Vec::new();
    let mut pending: Vec<String> = Vec::new();
    let mut truncated = false;

    // 队列元素 = (目录地址, 深度)
    let mut queue: VecDeque<(String, u32)> = VecDeque::new();
    queue.push_back((addr.clone(), 0));

    while let Some((dir, depth)) = queue.pop_front() {
        // 单分支失败降级：不让一棵子树拖垮整个遍历
        let mut children = match list_children(fs, ctx, &dir).await {
            Ok(c) => c,
            Err(e) => {
                symbio_plugin_api::plugin_warn!("vdfs", "tree: 列出 {dir} 失败，已跳过: {e}");
                continue;
            }
        };
        fill_paths(&dir, &mut children);
        for child in children.iter_mut() {
            inject_actions(&mut child.node);
        }

        let mut listed_all = true;
        for child in children {
            if out.len() >= count_limit {
                truncated = true;
                listed_all = false;
                break;
            }
            let descend =
                child.node.access.traverse && (depth_limit == 0 || depth + 1 < depth_limit);
            let path = child.path.clone();
            out.push(child);
            if descend {
                queue.push_back((path, depth + 1));
            }
        }
        // 这一层没列完 ⇒ 它是续查入口，要回给调用方而不是被静默吞掉
        if !listed_all {
            pending.push(dir.clone());
        }
        if truncated {
            break;
        }
    }

    // 配额耗尽时队列里剩下的目录**一次都没展开过**，子条目全缺，比「列了一半」更需要点名
    if truncated {
        pending.extend(queue.into_iter().map(|(addr, _)| addr));
    }

    // 截断提示由 `VdfsTreeResponse::finish` 统一给出；LLM 工具面已移除树工具，
    // 续查只推荐逐目录 `vdfs_list`，避免模型重新触发递归展开。
    respond(&VdfsTreeResponse::finish(
        out,
        truncated,
        pending,
        count_limit,
        &addr,
    ))
}

#[cfg(test)]
#[path = "host.test.rs"]
mod tests;
