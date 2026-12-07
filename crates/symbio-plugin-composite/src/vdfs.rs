//! 容器的 VDFS —— 组合视图的**动作分发**（vdfs.* 调用落到本容器时的语义）
//!
//! ## 职责
//!
//! 容器把子插件聚合为一棵目录树：**子插件只要在自己的 `route` 上应答资源动作
//! （`vdfs.stat` / `vdfs.list` / `vdfs.read` …，即带动作标识的调用），就以实例表里
//! 的挂载名（约定 = 插件名）成为本目录下的一个子目录**。判定「暴露与否」不靠接口
//! 查询——对本容器 route 一次 `vdfs.stat` 探测，应答即暴露（`NotFound` 即不在资源
//! 树里），容器因此不需要认识任何具体资源。
//!
//! | 职责 | 说明 |
//! |---|---|
//! | 根语义（`path == ""`） | 列自身目录 / stat / 写（= 安装）/ 注册表动词，见 [`Self::handle_root`] |
//! | 路径转发 | 首段 = 子目录名，其余 = 该子插件的**相对路径**；转发时改写当前父地址 |
//! | 卸载拦截 | 单段地址上的 `vdfs.delete` = 卸载（转注册表），先于实例表查找 |
//! | 子目录 list 过滤 | 隐藏子节点不在清单里（`with_hidden` 的发现调用除外） |
//! | watch 坐标系翻译 | 转发时把 sink 包一层「补挂载名」，子插件只见相对路径 |
//!
//! **条目地址按「请求地址」回填**（[`fill_paths`]）：地址是「某一份列表」的定位
//! （`VdfsItem::path`），按 `<请求地址>/<name>` 推导即可，**不需要知道自己的挂载前缀**
//! ——这正是 composite 可以被另一个 composite 包含还不出错的原因。列表的两种形状
//! （裸清单 / 带 `path` 的信封）都在转发返回处统一补齐，机制动作（`read` / `delete`
//! / `mkdir` / `open-container`）与检索阈值也在同一处注入，子插件不必各自重写。
//!
//! 子目录节点的**自述**（标题 / 描述 / 访问位 / 隐藏位）取自子插件的
//! [`PluginMeta`]——元数据的唯一来源。`new_type`（根可新建类型）**要运行期探取**：
//! 探测本身就是对子挂载点的一次 `vdfs.stat`。
//!
//! ## 资源树与插件注册表：两个视图，刻意不共用 list
//!
//! 容器的根同时是两样东西，而它们**答的不是同一个问题**：
//!
//! - **资源树**（`vdfs.list`）：`<根>` 下有哪些**可用**资源域。只有「已挂载**且**
//!   应答 vdfs 动作」的子插件在里面——`telegram` 没有 VDFS 视图，它不该在资源树里
//!   占一格；
//! - **插件注册表**（`plugin.list`）：这个智能体由**哪些插件**组成。它要的
//!   是全集：含没有 VDFS 视图的、含**已停用**的（否则用户看不到自己刚停用的那个，
//!   也就永远点不回「启用」）。
//!
//! 两件事的成员集合不同，因此不能共用一个动词——把注册表塞进 list，资源树就会
//! 多出一些点进去什么都没有的格子；把 list 收窄成注册表，没有 VDFS 的插件就会
//! 从资源树里消失。
//!
//! ## 它不是根，也没有任何「根」的概念
//!
//! composite 只是一个**恰好包含若干子目录的目录**——它可以被别的目录包含，
//! 子插件本身也可以是另一个 composite（嵌套时它同样只是普通一层）。当前它
//! 充当整个 `<根>` 的服务者，**只是装配时的安排**（使用方把它登记进了
//! 挂载族的根位），不是本模块的属性；本文件不出现任何「根级别」
//! 的概念与代码（`path == ""` 只是「本目录自身」，任何目录都可能是别的目录的子目录）。
//!
//! ## 访问层
//!
//! 本视图由两条通道暴露给访问层：
//! - **LLM 链路**：容器在 `traverse` 里经 `Registry::put` 的根行
//!   （`CapabilityRow::mount_root`）登记**自己**（容器本身就是根插件）；
//! - **系统 / 前端链路**：调用方把**地址本身**当 route（`path = "vap://agent/…"`，
//!   没有 `vdfs/` 这类入口段），首段即子目录名，带动作标识的调用整体转入本模块。
//!
//! 两条通道最终落到**同一个 `route` 入口**；拓扑知识因此不落在访问层。
//!
//! ## 为什么子插件逐个单独广播
//!
//! 一次广播把整棵树都收进同一个收集器，就无法区分某个声明是谁注册的。
//! 逐个向子插件广播、每个子插件配一个独立收集器，得到的必然是该子插件自己的
//! 注册项——目录名因此天然归属于「注册它的那个子插件」。

use super::composite::broadcast_collect;
use super::registry::PluginRegistry;
use std::sync::Arc;
use symbio_plugin_api::{
    action::Outcome, descend_addr, lock_read, payload_as, plugin_registry, respond, ActionRequest,
    AdrNewType, DetailDefinition, DetailField, DetailOption, Plugin, PluginDir,
    PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta, PluginPayload,
    PluginSimpleRequest, Registry, VdfsAccess, VdfsCaller, VdfsChange, VdfsChangeSink, VdfsContent,
    VdfsError, VdfsItem, VdfsNode, VdfsResult, CONFIGURABLE_VISITOR, NODE_KEY_ICON,
    TRAVERSE_AVAILABLE_TOOLS, VDFS_CALLER, VDFS_EXT_FORM, VDFS_PARENT_ADDR, VDFS_SINK,
};

use symbio_plugin_api::collectors::new_registry;

use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_mkdir;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_root;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_write;

/// 容器的 VDFS（包含子目录列表的组合视图，见模块文档）
pub struct CompositeVdfs {
    /// 插件集合：目录清单（资源树与注册表）与实例表都在它那里，
    /// 运行期启停/安装/卸载也经它执行——本视图因此没有自己的状态。
    registry: Arc<PluginRegistry>,
}

fn ensure_manager(ctx: &Arc<dyn PluginInvokeRequest>) -> VdfsResult<()> {
    if ctx.get(VDFS_CALLER) == Some(VdfsCaller::Manager) {
        Ok(())
    } else {
        Err(VdfsError::Forbidden(
            "只有管理界面可以安装、启停或卸载插件".into(),
        ))
    }
}

/// 子树内全路径 = `<子目录>/…`；任一段为空则跳过（不产生空段或多余分隔符）
fn child_path(dir: &str, rel: &str) -> String {
    match (dir.is_empty(), rel.is_empty()) {
        (true, true) => String::new(),
        (true, false) => rel.to_string(),
        (false, true) => dir.to_string(),
        (false, false) => format!("{dir}/{rel}"),
    }
}

/// 磁盘那一半：实例表未命中的地址落物理层，按工作目录 / 绝对路径解析。
///
/// 与虚拟半共用同一套动作契约，调用方不需要知道自己在树里还是盘上。相对地址的
/// 解析基准是**请求自带**的（`WORKDIR` 由编排方 / 调用方注入）：没带基准，这个
/// 地址在地址空间里就不存在——如实报 `NotFound`，让「无配置文档就折叠为投影
/// 模型」这类调用方契约照常工作，而不是内部错误。
async fn disk_half(
    ctx: &Arc<dyn PluginInvokeRequest>,
    path: &str,
) -> PluginInvokeResponse<PluginPayload> {
    if ctx
        .get(symbio_plugin_api::WORKDIR)
        .unwrap_or_default()
        .is_empty()
    {
        return Err(
            VdfsError::not_found(format!("目录不存在且物理地址缺少工作目录基准：{path}")).into(),
        );
    }
    let fs =
        symbio_providers::PhysicalFs::with_protected_roots(symbio_providers::protected_roots(ctx));
    fs.call(path, ctx).await
}

/// 变更的缺省出口：事件总线的 `vdfs` 频道。
///
/// 与前端 `subscribe({ kind: 'vdfs' })`、CLI 的单一订阅连接是同一条频道；本层接下
/// 这一跳，是因为「地址即路由」之后没有一层专门的「订阅入口」插件可以挂 sink 了。
fn bus_sink() -> VdfsChangeSink {
    Arc::new(|change: VdfsChange| {
        let data = serde_json::to_value(&change).unwrap_or(serde_json::Value::Null);
        symbio_plugin_api::EventBus::try_publish(
            symbio_plugin_api::EVENT_BUS_KIND_VDFS,
            None,
            data,
        );
    })
}

// ==================== 访问层的统一回答 ====================
//
// 这些是**访问层的机制知识**，与「哪个插件提供资源」无关：条目地址回填、
// 扩展名 / 标题兜底、目录自身节点兜底、机制内置动作（删除 / 打开）注入、
// 检索入口阈值。树归容器，所以它们住这里——属主只回答裸清单，容器统一回答
// 成前端可渲染的形状。

/// 机制内置动作标识：删除（任何可写节点）——用**线上动作键**，前端只负责转发。
const ACTION_DELETE: &str = vdfs_delete::Request::ACTION_KEY;
/// 机制内置动作标识：进入节点内部（纯导航）
const ACTION_OPEN_CONTAINER: &str = "open-container";
/// 条目数达到它才认为「这份清单值得检索」（理由见旧访问层的同名常量）。
const LIST_SEARCH_MIN_ITEMS: usize = 8;

/// 地址空间根（方案常量）——本层不写根名的字面量，只经协议常量取。
fn root_addr() -> String {
    symbio_plugin_api::declared_addr_root()
        .unwrap_or(symbio_plugin_api::VAP_SCHEME)
        .to_string()
}

/// 树内相对地址 → **展示口径**（`agent/x` → `vap://agent/x`）。
///
/// 容器在内部一律用树内相对地址算（首段才是子目录名），但在**出口**必须给展示
/// 口径：条目地址、清单信封的 `path`、变更事件的路径，消费方（前端 / CLI / LLM）
/// 看到的坐标系与请求时完全一致。根只有本层知道——它就是本节点自己的地址。
fn display(rel: &str) -> String {
    symbio_plugin_api::join_addr(&root_addr(), rel)
}

/// 条目在**本次列表**里的地址：实现方没填就按 `<父地址>/<name>` 推导。
fn item_addr(base: &str, item: &VdfsItem) -> String {
    if item.path.is_empty() {
        symbio_plugin_api::join_addr(base, &item.node.name)
    } else {
        item.path.clone()
    }
}

/// 兜底回填：条目地址补全，节点上的 `ext` / `title` 按 `name` 补。
fn fill_paths(base: &str, items: &mut [VdfsItem]) {
    for it in items.iter_mut() {
        it.path = item_addr(base, it);
        if it.node.ext.is_none() {
            it.node.ext = symbio_plugin_api::vdfs_derive_ext(&it.node.name);
        }
        if it.node.title.is_empty() {
            it.node.title = it.node.name.clone();
        }
    }
}

/// 目录自身节点的兜底（属主未应答 stat 时）。
fn dir_self(addr: &str) -> VdfsNode {
    // 两个根（工作目录根 / 体系根）都没有名字，都印成 `.`。
    let name = if addr.is_empty() || addr == symbio_plugin_api::VAP_SCHEME {
        "."
    } else {
        addr.rsplit('/').next().unwrap_or(addr)
    };
    VdfsNode::dir(
        name.to_string(),
        name.to_string(),
        VdfsAccess::dir(true, true),
    )
}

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

/// 为已声明的纯前端动作补执行侧（只补不覆盖）。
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
                        "icon": "delete",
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

/// 把属主返回的裸清单包成**入口信封**，并做齐访问层的统一回答。
fn list_response(base: &str, mut items: Vec<VdfsItem>, dir: VdfsNode) -> vdfs_list::Response {
    fill_paths(base, &mut items);
    for it in items.iter_mut() {
        inject_actions(&mut it.node);
    }
    let mut node = dir;
    inject_actions(&mut node);
    node.search = Some(node.search.unwrap_or(items.len() >= LIST_SEARCH_MIN_ITEMS));
    vdfs_list::Response {
        path: base.to_string(),
        node,
        items,
    }
}

impl CompositeVdfs {
    pub fn new(registry: Arc<PluginRegistry>) -> Self {
        Self { registry }
    }

    // ==================== 调用入口 ====================

    /// 动作表的总入口（`Composite::route` 在带动作标识时整体转入）。
    /// `path` 是**树内相对地址**（`""` = 本目录自身）。
    pub async fn handle(
        &self,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // 卸载按「插件目录是否存在」判，不按「资源树里有没有它」判（见 `registry::uninstall`）。
        // 单层路径才是一次卸载；带 `/` 的是插件内部删除，照旧往下走。
        //
        // 必须**先于**实例表查找：「有目录却没挂上」的插件（装配失败 / 被停用 /
        // 旧版残留）照样出现在注册表条目里，用户点「卸载」会先被当成「目录不存在」
        // ——于是这个半成品永远删不掉。注册表自己既能处理未挂载的目录，也能给出
        // 「必需插件不可删」的准确理由，直接交给它。
        //
        // 磁盘那一半的地址（盘符 / 反斜杠 / 绝对锚点）不是插件名：它们没有正斜杠
        // 分段只是**写法**使然（Windows 反斜杠），落物理层守卫给出工作区拒绝理由，
        // 不能被当成「卸载一个叫 `C:\…` 的插件」。
        let name = path.trim_matches('/');
        let looks_like_disk_path =
            name.contains('\\') || name.contains(':') || path.starts_with('/');
        if ctx.payload_key().as_deref() == Some(vdfs_delete::Request::ACTION_KEY)
            && !name.is_empty()
            && !name.contains('/')
            && !looks_like_disk_path
        {
            ensure_manager(ctx)?;
            self.registry
                .uninstall(name)
                .await
                .map_err(VdfsError::invalid)?;
            // 删除的统一回执（与物理删除同一条契约）：空载荷会被调用方读成
            // 「没有回答」，成功也要如实回一句。
            return respond(&Outcome {
                ok: true,
                message: "已卸载".to_string(),
                data: None,
            });
        }

        if path.is_empty() {
            return self.handle_root(ctx).await;
        }
        self.forward(ctx, path).await
    }

    /// 本目录自身（`path == ""`）的根语义：按动作分发。
    async fn handle_root(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        match ctx.payload_key().as_deref() {
            // 列子挂载目录：探测合成（`vdfs.stat` 应答即暴露）。
            //
            // `vdfs.root` 与 `vdfs.list` 是**同一件事**：前者的定义就是「不给地址」，
            // 对树根列一次；根归容器，所以由容器回答，不需要任何插件代答。
            Some(a) if a == vdfs_list::Request::ACTION_KEY || a == vdfs_root::ACTION_KEY => {
                let dirs = self.children_of(ctx).await?;
                let mut items = Vec::with_capacity(dirs.len());
                for (d, p) in &dirs {
                    if let Some(node) = self.probe_child(ctx, d, p).await {
                        items.push(VdfsItem {
                            path: String::new(),
                            node,
                        });
                    }
                }
                // 隐藏属性在这里生效：`hidden` 的子目录不出现在清单里，但仍留在
                // 实例表中——目录本身照旧存在，按路径照常可寻址（见 `forward`）。
                let all = ctx
                    .payload::<vdfs_list::Request>()
                    .map(|r| r.with_hidden)
                    .unwrap_or(false);
                let items: Vec<VdfsItem> = items
                    .into_iter()
                    .filter(|it| all || !it.node.hidden)
                    .collect();
                // 裸清单在这里包成入口信封：地址回填、目录节点、机制动作、检索入口
                // 都是访问层的统一回答，属主只管交出自己那一层的内容。
                respond(&list_response(&root_addr(), items, self.self_node(&dirs)))
            }
            // 自身节点：合成的目录节点（子节点 = 各子插件子目录，由 list 探测给出）。
            Some(vdfs_stat::ACTION_KEY) => {
                let dirs = self.children_of(ctx).await?;
                let mut node = self.self_node(&dirs);
                inject_actions(&mut node);
                respond(&node)
            }
            // 本目录上的写 = **安装**：与「新建一项资源」同形（往目录里加一个东西，
            // 名字由注册表生成并经 `vdfs_write::Response::name` 交回）。
            Some(vdfs_write::Request::ACTION_KEY) => {
                ensure_manager(ctx)?;
                let req = ctx.payload::<vdfs_write::Request>()?;
                self.install_plugin(&req.content)
            }
            // 注册表动词（见下文「插件注册表（运行期）」）：列 / 启停。
            // 判据都是**载荷里的插件名**，不是路径——注册表是本目录上的视图，
            // 停用的插件在资源树里没有位置（模块文档「两个视图」）。
            Some(plugin_registry::list::ACTION_KEY) => self.list_registry(),
            Some(plugin_registry::enable::ACTION_KEY) => {
                ensure_manager(ctx)?;
                let req = ctx.payload::<plugin_registry::enable::Request>()?;
                self.set_plugin_enabled(&req.name, true).await
            }
            Some(plugin_registry::disable::ACTION_KEY) => {
                ensure_manager(ctx)?;
                let req = ctx.payload::<plugin_registry::disable::Request>()?;
                self.set_plugin_enabled(&req.name, false).await
            }
            Some(vdfs_read::ACTION_KEY) => {
                Err(VdfsError::Forbidden("目录不是可读文件；请读取其子节点".to_string()).into())
            }
            Some(vdfs_mkdir::ACTION_KEY) => {
                Err(VdfsError::invalid("目录不是可操作节点，请给出 <子目录>/... 路径").into())
            }
            _ => Err(VdfsError::invalid("目录不是可操作节点，请给出 <子目录>/... 路径").into()),
        }
    }

    /// 子挂载转发：首段 = 子目录名（实例表键），其余 = 子插件的相对地址。
    ///
    /// 转发即跨挂载边界：改写子上下文的**当前父地址**（嵌套容器自动得到
    /// `<根>/…/<名字>` 的完整挂载点；见 `symbio_platform::sdk::vdfs::address`
    /// 的改写规则）。watch 转发时包一层 sink（见 [`Self::forward`] 内注释）。
    async fn forward(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        path: &str,
    ) -> PluginInvokeResponse<PluginPayload> {
        if path.is_empty() {
            // `handle` 已把空地址分给 `handle_root`；走到这里是调用链被改坏。
            return Err(VdfsError::invalid("空地址不是子挂载").into());
        }
        let (name, rest) = path.split_once('/').unwrap_or((path, ""));

        // 快照取完即释放锁——随后要走 `await`（子插件路由），持锁跨 await
        // 会让一次慢请求阻塞整个容器。
        //
        // 实例表未命中 ⇒ **磁盘那一半**：地址不在方案根之下、首段也不是已挂载
        // 子目录，落物理层按工作目录 / 绝对路径解析。相对地址的解析基准由请求
        // 自带（`WORKDIR` 由编排方 / 调用方注入）；没带基准，这个地址在地址空间
        // 里就不存在——如实报 `NotFound`，让「无配置文档就折叠为投影模型」这类
        // 调用方契约照常工作，而不是内部错误。注意磁盘兜底必须排在本函数与
        // `handle` 的卸载拦截之后（调用顺序见 `composite.rs::route`）。
        let child = {
            let instances = lock_read(self.registry.instances());
            instances.get(name).cloned()
        };
        let Some(child) = child else {
            return disk_half(ctx, path).await;
        };

        let sub = ctx.fork();
        sub.set(
            VDFS_PARENT_ADDR,
            descend_addr(&ctx.get(VDFS_PARENT_ADDR).unwrap_or_default(), name),
        );

        // watch 转发：子插件报出的相对路径在此补成树内全路径，再交给上层 sink。
        // 用 [`VdfsChange::map_paths`] 一次覆盖全部路径（含 `node` 载荷内的路径），
        // 不逐字段重建——新增字段时不会漏转发。
        //
        // **缺省出口 = 事件总线**：调用方的编码里没有一条「谁来发布」的入口段可以挂
        // sink 了（地址即路由，容器直接是出口），所以没带 sink 的 watch 由本层接上
        // 总线频道。属主侧「缺席即静默」的兜底因此仍然成立（真的没人订阅时才静默），
        // 而不是「只要走了新路由就静默」。
        if ctx.payload_key().as_deref() == Some(symbio_plugin_api::vdfs_watch::ACTION_KEY) {
            let base: VdfsChangeSink = ctx.get(VDFS_SINK).unwrap_or_else(|| bus_sink());
            let dir = name.to_string();
            let wrapped: VdfsChangeSink =
                Arc::new(move |c: VdfsChange| base(c.map_paths(|p| display(&child_path(&dir, p)))));
            sub.set(VDFS_SINK, wrapped);
        }

        let resp = child.clone().route(rest.to_string(), sub).await?;
        let key = ctx.payload_key();
        let shape = resp.serialize().ok();

        // 写 / 建目录回执：`adr` 是**出口口径**的事实（写入节点的完整地址），属主
        // 作为树内 provider 只知道自己的相对位置、不知道根——由本层按展示口径回填
        // （与旧访问层同一条规则：有 `name` 就 `<地址>/<name>`，没有就是地址本身）。
        if matches!(
            key.as_deref(),
            Some(a) if a == vdfs_write::Request::ACTION_KEY || a == vdfs_mkdir::ACTION_KEY
        ) {
            if let Some(serde_json::Value::Object(_)) = shape {
                let mut r = payload_as::<vdfs_write::Response>(resp)?;
                if r.adr.as_deref().map(str::is_empty).unwrap_or(true) {
                    r.adr = Some(match r.name.as_deref().filter(|name| !name.is_empty()) {
                        Some(name) => display(&child_path(path, name)),
                        None => display(path),
                    });
                }
                return respond(&r);
            }
        }

        // 子挂载 list：属主只回答**裸清单**（`Vec<VdfsItem>`），容器在这里做齐访问层
        // 的统一回答——隐藏过滤、地址回填、目录节点、机制动作、检索入口。
        //
        // 若属主直接给出了入口信封（`vdfs_list::Response`：path + node + items），
        // 就不再包第二层，只补机制动作——类型擦除下按形状分流，容器仍然不认识
        // 任何具体资源，只认识「清单」这一种形状。
        if key.as_deref() == Some(vdfs_list::Request::ACTION_KEY) {
            match shape {
                Some(serde_json::Value::Array(_)) => {
                    let all = ctx
                        .payload::<vdfs_list::Request>()
                        .map(|r| r.with_hidden)
                        .unwrap_or(false);
                    let mut items = payload_as::<Vec<VdfsItem>>(resp)?;
                    if !all {
                        items.retain(|it| !it.node.hidden);
                    }
                    // 目录节点向属主探测（`Stat("")`）：挂载点自述里可能带「可新建
                    // 类型」（如 agent 目录的「新建会话」）——那是属主的动态自述，
                    // 本层合成不出，探测失败再落通用目录节点。
                    let dir = match self.probe_child(ctx, name, &child).await {
                        Some(n) => n,
                        None => dir_self(path),
                    };
                    return respond(&list_response(&display(path), items, dir));
                }
                Some(serde_json::Value::Object(_)) => {
                    let mut envelope = payload_as::<vdfs_list::Response>(resp)?;
                    if envelope.path.is_empty() {
                        envelope.path = display(path);
                    }
                    let base = envelope.path.clone();
                    fill_paths(&base, &mut envelope.items);
                    inject_actions(&mut envelope.node);
                    for it in envelope.items.iter_mut() {
                        inject_actions(&mut it.node);
                    }
                    return respond(&envelope);
                }
                _ => {}
            }
        }
        // stat：节点自述照旧，只补机制内置动作（删除 / 打开）。
        if key.as_deref() == Some(vdfs_stat::ACTION_KEY) {
            if let Some(serde_json::Value::Object(_)) = shape {
                let mut node = payload_as::<VdfsNode>(resp)?;
                inject_actions(&mut node);
                return respond(&node);
            }
        }
        Ok(resp)
    }

    // ==================== 子目录清单 ====================

    /// 现场收集：取回全部已挂载子插件 `(目录名, 插件)`，按 meta 的 `order` 升序排序
    /// （同序按目录名兜底，使结果不依赖子插件的枚举顺序）。
    ///
    /// 不缓存——子插件集合与注册内容由配置与生命周期决定，每次现取才与容器一致。
    ///
    /// 目录名是路径首段的唯一键。**唯一性由容器实例表的键保证**：`PluginRegistry`
    /// 用 `IndexMap`，键就是目录名——VDFS 侧不做重复检查，只留一条调试断言，防止
    /// `snapshot()` 将来被换成非键唯一的表。
    ///
    /// 排序仍然必要：`order` 决定 `vdfs.list` 的节点序，也决定能力收集的广播序。
    ///
    /// ## 两条收集通道，各管各的
    ///
    /// - **VDFS 子目录**：就是实例表全集——「哪个子插件有 VDFS 视图」由
    ///   [`Self::probe_child`] 的探测回答（应答即暴露），本函数不筛；
    /// - **配置声明**：独立的 `CONFIGURABLE_VISITOR` 通道——逐子插件广播一次 `traverse`，
    ///   子插件把各自的配置文档声明写回本次请求 ctx，插件管理插件据此知道「哪些
    ///   插件有配置文档」。
    async fn children_of(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> VdfsResult<Vec<(String, Arc<dyn Plugin>)>> {
        // 实例表快照（`std::sync::RwLock`：临界区只有一次遍历，没有任何 await）
        let mut collected: Vec<(String, Arc<dyn Plugin>)> = self.registry.snapshot();

        // 可配置声明通道：与 VDFS 无关，仍逐子插件广播一次 `traverse`，但只挂
        // `CONFIGURABLE_VISITOR`——配置声明自带目录名，不存在归属歧义。
        let configs: Arc<dyn Registry> = match ctx.get(CONFIGURABLE_VISITOR) {
            Some(v) => v,
            None => {
                let v: Arc<dyn Registry> = new_registry();
                ctx.set(CONFIGURABLE_VISITOR, v.clone());
                v
            }
        };

        // 配置声明：独立通道，照旧遍历（不改机制）。
        //
        // ⚠️ 必须用**干净上下文**：宿主请求里可能挂着能力 / 选项收集器，
        // 沿用 `ctx.fork()` 会让子插件把这次「只要配置声明」的广播当成
        // 完整能力收集再跑一遍——一次 VDFS 派发就会重注册工具、重拼提示词。
        // agent 子树尤其致命：它的父地址要靠容器在能力广播里续接，而配置
        // 通道没有挂载点语义，重跑后拼出的是缺失 `subagent/<id>` 的错误地址。
        for (name, child) in &collected {
            let sub = Arc::new(PluginSimpleRequest::child_of(ctx, None));
            sub.set(CONFIGURABLE_VISITOR, configs.clone());
            broadcast_collect(
                child.clone(),
                TRAVERSE_AVAILABLE_TOOLS,
                sub,
                &format!("{name} 的配置声明"),
            )
            .await;
        }

        collected.sort_by(|a, b| (a.1.meta().order, &a.0).cmp(&(b.1.meta().order, &b.0)));

        // 唯一性由注册表的**键**保证（`instances` 是 `IndexMap`，键就是目录名），
        // VDFS 侧不再逐项去重——留下断言而不是检查：谁将来把 `snapshot()` 换成
        // 非键唯一的表，调试构建会先响，而不是让某个子插件静默不可达。
        debug_assert!(
            collected
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<std::collections::HashSet<_>>()
                .len()
                == collected.len(),
            "VDFS 子目录名必须唯一：重复只可能来自注册表被换成非键唯一的表"
        );
        Ok(collected)
    }

    // ==================== 节点合成 ====================

    /// 自身节点（`""`）——合成的目录节点，子节点为各子插件子目录
    ///
    /// 它同时声明**本目录可新建什么**：一个插件（见 [`Self::install_new_type`]）。
    /// 「根接受的东西 = 一个插件」不是新增的界面概念，而是 `new_type` 机制的本来
    /// 用途——本目录就是插件根，在它下面新建一个东西，就是把一个插件装进来。
    fn self_node(&self, dirs: &[(String, Arc<dyn Plugin>)]) -> VdfsNode {
        let mut n = VdfsNode::dir(
            "",
            "系统",
            VdfsAccess {
                list: true,
                traverse: dirs.iter().any(|(_, p)| p.meta().root_access.traverse),
                ..VdfsAccess::NONE
            },
        );
        n.description = Some("系统资源；子节点为各插件子目录".to_string());
        n.new_type = self.install_new_type().map(Box::new);
        n
    }

    /// 本目录可新建的类型：**一个插件**（安装表单）
    ///
    /// 候选 = 已注册但当前未挂载的工厂（见 [`PluginRegistry::installable`]），落成
    /// 动作就是本目录上的写（见 [`Self::install_plugin`]）——表单声明与执行者同在
    /// 一处。插件管理插件**不再转发这张通用表单**：它的「添加插件」入口改为插件
    /// 市场页（候选由管理插件 的口径下发），这张声明只服务直接访问容器目录的
    /// 场景。
    fn install_new_type(&self) -> Option<AdrNewType> {
        // 节点类型名取**管理入口的角色**：这棵目录下新建的东西归属谁，是那个插件自己
        // 报的事实。没链接它就没有「新建一个插件实例」这条路——那正是「没有管理界面
        // 这个功能」的形态，不是错误。
        let manager =
            symbio_plugin_api::role_plugin(symbio_plugin_api::AssemblyRole::ManagerEntry)?;
        let options: Vec<DetailOption> = self
            .registry
            .installable()
            .into_iter()
            .map(|id| DetailOption {
                value: id.to_string(),
                label: id.to_string(),
                description: None,
            })
            .collect();
        let mut t = AdrNewType::new(manager, "插件");
        t.description = Some("从已注册的插件工厂里选一个装进本智能体".to_string());
        // 落成后是一个**定义驱动的表单**节点（与新建态同一张详情，见 `AdrNewType`）。
        t.node_ext = Some(VDFS_EXT_FORM.to_string());
        t.schema = serde_json::to_value(DetailDefinition::form(
            "添加插件",
            vec![DetailField::select(
                plugin_registry::PROVIDER_FIELD,
                "插件工厂",
                options,
                "",
            )],
        ))
        .ok();
        Some(t)
    }

    /// 子目录节点（`<dir>`）——合成的目录节点。
    ///
    /// 两类字段**两个来源**：
    ///
    /// - **身份**（`title` / `description`）来自该插件目录的 `PLUGIN.yml`
    ///   （[`PluginRegistry::dir_of`] → `PluginDir::identity`）——与插件列表同一份，
    ///   且停用也读得到（它只是不被构造）；
    /// - **挂载点呈现**（`root_access` / `hidden`）来自子插件的 `PluginMeta`：
    ///   它们描述「这个挂载点长什么样」，只有挂载了才成立。
    ///
    /// `new_type`（可新建类型）**不在其中**：它要运行期探取（见 [`Self::probe_child`]）。
    fn dir_node(registry: &PluginRegistry, dir: &str, p: &Arc<dyn Plugin>) -> VdfsNode {
        let meta: PluginMeta = p.meta();
        let identity = registry.dir_of(dir).identity();
        let mut n = VdfsNode::dir(
            dir.to_string(),
            if identity.title.is_empty() {
                dir.to_string()
            } else {
                identity.title
            },
            meta.root_access,
        );
        n.description = identity.description;
        // 图标与 manifest 走同一道严格校验 / 规范化，绝不把 `PluginMeta` 原串发上线。
        // 停用的挂载点本就不存在；非法值按未声明处理，由前端走类别兜底。
        if let Some(icon) = meta.icon.as_deref().and_then(PluginDir::normalize_svg_icon) {
            n.attributes
                .insert(NODE_KEY_ICON.to_string(), serde_json::json!(icon));
        }
        // 子目录节点：它的隐藏属性来自子插件的根声明
        n.hidden = meta.hidden;
        n
    }

    /// 探测子挂载点（一次 `vdfs.stat`）：应答即暴露，并取回它的 `new_type`。
    ///
    /// 取法与「更深层的节点在自己的 list 结果里带 [`VdfsNode::new_type`]」是**同一条
    /// 通道**，使用方不必先知道某个节点是不是目录，才能问它「你能新建什么」。
    ///
    /// 失败（含回包形状不符）按「不暴露」处理——与「没有 VDFS 视图」同一种答案，
    /// 调用方（资源树）不为「不应答 vdfs 动作的插件」写第二条分支。
    async fn probe_child(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        dir: &str,
        p: &Arc<dyn Plugin>,
    ) -> Option<VdfsNode> {
        let mut n = Self::dir_node(&self.registry, dir, p);
        let sub = ctx.fork();
        sub.set(
            VDFS_PARENT_ADDR,
            descend_addr(&ctx.get(VDFS_PARENT_ADDR).unwrap_or_default(), dir),
        );
        let _ = sub.set_payload(vdfs_stat::ACTION_KEY);
        let resp = p.clone().route(String::new(), sub).await.ok()?;
        let node = payload_as::<VdfsNode>(resp).ok()?;
        n.new_type = node.new_type;
        Some(n)
    }

    // ==================== 插件注册表（运行期） ====================
    //
    // 注册表的四个动词全部落在**本目录自己**（`path == ""`）上：列
    // （`plugin.list`）、启停（`plugin.enable` / `plugin.disable`）、写（= 安装）。
    // 卸载落在**插件目录自身**（单段地址上的 `vdfs.delete`）——「删掉这个目录」与
    // 「卸载这个插件」是同一件事。
    //
    // 为什么都挤在本目录上：容器就是**装配面**（插件根），它之下每一个子目录才是
    // 一个插件。把动词挂到子目录上会与「该插件自己的动作」抢名字（`enable` 是装配
    // 方的词，不是插件自己的动作）。
    //
    // **不发变更广播**：注册表是**装配态**，改它的人就是当前这个请求的发起者，
    // 而调用方（前端 `runAction` / `write` / `removeSelected`）在动作返回后一律
    // 重拉当前目录——它本来就会看到新状态。跨窗口同步装配态没有需求，为它接一条
    // 容器级的订阅通道，是给机制加一份没人要的能力。

    /// `plugin.list` —— 列出插件注册表（回包 `data[plugin_registry::PLUGINS_FIELD]`）
    fn list_registry(&self) -> PluginInvokeResponse<PluginPayload> {
        let entries = self.registry.entries();
        let total = entries.len();
        let enabled = entries.iter().filter(|e| e.enabled).count();
        respond(&Outcome {
            ok: true,
            message: format!("共 {total} 个插件，其中 {enabled} 个已启用"),
            data: Some(serde_json::json!({ plugin_registry::PLUGINS_FIELD: entries })),
        })
    }

    /// `plugin.enable` / `plugin.disable` —— 启停一个插件（`payload.name` = 插件名）
    ///
    /// 名称取自**载荷**而不是路径：这个动作是「对注册表里某一项做点什么」，
    /// 而注册表是本目录上的视图——路径上没有这一项（停用的插件不在资源树里，
    /// 见模块文档「两个视图」）。
    async fn set_plugin_enabled(
        &self,
        name: &str,
        enabled: bool,
    ) -> PluginInvokeResponse<PluginPayload> {
        let name = name.trim();
        if name.is_empty() {
            return Err(VdfsError::invalid(format!(
                "启停需要在载荷里给出插件名（{{\"{}\": \"…\"}}）",
                plugin_registry::NAME_FIELD
            ))
            .into());
        }
        self.registry
            .set_enabled(name, enabled)
            .await
            .map_err(VdfsError::invalid)?;
        respond(&Outcome {
            ok: true,
            message: format!("已{}「{name}」", if enabled { "启用" } else { "停用" }),
            data: None,
        })
    }

    /// 本目录上的写 —— **安装**一个插件（内容 = 安装表单的字段值）
    ///
    /// 与「新建一项资源」是同一条机制形态（写目录自身、名字由注册表生成）：
    /// 使用方只说「往这个目录里加一个插件」，加的是谁由表单字段（`provider`）决定，
    /// 落成后的名字经 [`vdfs_write::Response::name`] 交回。
    fn install_plugin(&self, content: &VdfsContent) -> PluginInvokeResponse<PluginPayload> {
        // 与「新建一项资源」同一条判据：写挂载点目录自身没有任何「已存在的目标」
        // 可覆盖，`create` 是唯一说得通的意思（见 `VdfsContent::create`）。
        if !content.create {
            return Err(
                VdfsError::invalid("写插件根需要 create 意图：目录自身没有可覆盖的目标").into(),
            );
        }
        let text = content
            .as_text()
            .ok_or_else(|| VdfsError::invalid("安装插件需要文本（JSON）内容"))?;
        let value: serde_json::Value = serde_json::from_str(text)
            .map_err(|e| VdfsError::invalid(format!("安装表单不是合法 JSON：{e}")))?;
        let provider = value
            .get(plugin_registry::PROVIDER_FIELD)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if provider.is_empty() {
            return Err(VdfsError::invalid("请选择一个插件工厂").into());
        }
        let name = self
            .registry
            .install(&provider)
            .map_err(VdfsError::invalid)?;
        respond(&vdfs_write::Response {
            adr: None,
            name: Some(name),
            created: true,
        })
    }
}

#[cfg(test)]
#[path = "vdfs.test.rs"]
mod tests;
