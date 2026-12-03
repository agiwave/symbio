//! MCP (Model Context Protocol) 插件实现
//!
//! ## 职责划分
//!
//! - **后端**（本插件）：MCP **配置**（CRUD）+ **客户端 transport**（stdio/http）
//! - **前端**（浏览器）：**仅**负责 MCP Server 的配置管理（CRUD UI），
//!   不实现任何 transport 客户端
//!
//! ## 系统工具机制集成
//!
//! 与 `web` 插件完全一致：
//! - 静态插件持有 `manager: Arc<McpManager>`（无状态 transport 路由器）
//! - `traverse(TRAVERSE_AVAILABLE_TOOLS)` 时遍历 `McpConfig.servers`，
//!   对每个 enabled server 调用 `manager.discover_tools` 动态发现工具，
//!   把每个工具包装为 [`McpToolCapability`] 注册到 `ctx.get(CAPABILITY_VISITOR)`
//! - agent 通过 `tool_visitor.invoke("mcp.<server>.<tool>", ctx)` 调用
//!
//! ## 存储策略
//!
//! 每个 MCP Server 是一个**目录型条目**：`<本插件目录>/<name>/server.json`
//! （主文件 `server.json` + 可选附属文件），由
//! [`DirVdfs`] 承载落盘。
//! `McpConfig` 的内存视图（`servers: HashMap<name, McpServerConfig>`）
//! 通过从磁盘加载/回写保持一致。

pub use crate::schemas::mcp_config::{McpConfig, McpServerConfig};
use async_trait::async_trait;
use std::sync::Arc;
use symbio_plugin_api::PLUGIN_ID_MCP;
use symbio_plugin_api::{
    plugin_dir_from_ctx, CapabilityMeta, Plugin, PluginDir, PluginError, PluginInvokeRequest,
    PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta, PluginPayload, VdfsCaller,
    VDFS_CALLER,
};
use symbio_providers::DirVdfs;
use tokio::sync::RwLock;
use tracing::warn;

use super::capability::McpToolCapability;
use super::manager::McpManager;

/// Server 主文件（磁盘布局：`<本插件目录>/<id>/server.json`）
const MANIFEST: &str = "server.json";

/// MCP 插件
pub struct McpPlugin {
    /// 配置 (server_name -> config)
    config: Arc<RwLock<McpConfig>>,
    /// MCP transport 路由器（无状态，跨调用共享）
    manager: Arc<McpManager>,
    /// 首次加载标志（防止 traverse 在 load_from_storage 完成前访问旧 config）
    loaded: Arc<tokio::sync::Mutex<bool>>,
    /// 本插件的目录（`<本插件目录>`）——配置文件 `PLUGIN.yml` 就在这里
    dir: PluginDir,
}

impl McpPlugin {
    /// 静态工厂：从 PluginInvokeRequest 构造 Plugin 实例
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        // 自己的目录由容器经 `PLUGIN_DIR` 告知。本插件**没有跨条目配置**——配置
        // 就是资源树（`<本插件目录>/<name>/server.json`），故不从 `PLUGIN.yml` 读
        // 任何东西，`servers` 由下面的异步加载从磁盘灌入。
        let dir = plugin_dir_from_ctx(&*ctx, PLUGIN_ID_MCP);

        let plugin = Arc::new(McpPlugin::new(McpConfig::default(), dir));

        // 启动后异步预热：从存储加载。
        //
        // 走 `ensure_loaded` 而非直调 `load_from_storage`：两者是**同一份工作的两条入口**，
        // 直接调用会各加载一次——两次磁盘读、两条「加载了 N 个 MCP Server」（本插件
        // 每次请求都会 `ensure_loaded`，与这里预热时序竞争，日志里就出现重复行）。
        // `ensure_loaded` 用「互斥 + 完成标志」把两条入口串成一次：先到者加载并置位，
        // 后到者等在锁上、醒来见标志已置位即返回。
        let plugin_weak = Arc::downgrade(&plugin);
        let ctx_clone = ctx.clone();
        tokio::spawn(async move {
            if let Some(mcp) = plugin_weak.upgrade() {
                mcp.ensure_loaded(&ctx_clone).await;
            }
        });

        plugin as Arc<dyn Plugin>
    }

    /// 主构造函数
    pub fn new(config: McpConfig, dir: PluginDir) -> Self {
        Self {
            config: Arc::new(RwLock::new(config)),
            manager: Arc::new(McpManager::new()),
            loaded: Arc::new(tokio::sync::Mutex::new(false)),
            dir,
        }
    }

    /// 磁盘底座（每次现取，跟随 homedir 切换）
    ///
    /// 根 = **本插件自己的目录**（构造时由父插件经 `PLUGIN_DIR` 告知）——
    /// 这里不按插件名反推落位，插件不知道、也不该知道自己被放在哪。
    fn store(&self) -> DirVdfs {
        DirVdfs::at(self.dir.dir(), PLUGIN_ID_MCP, MANIFEST).with_label(LABEL)
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new("mcp", "MCP")
            .with_description("MCP server 配置（每项一份 server.json），是工具的唯一来源。")
            .with_version("0.3.0")
            .with_order(5)
            .with_icon(r#"<rect x="2" y="2" width="20" height="8" rx="2"/><rect x="2" y="14" width="20" height="8" rx="2"/><line x1="6" y1="6" x2="6.01" y2="6"/><line x1="6" y1="18" x2="6.01" y2="18"/>"#)
        // 「根下可新建类型」由 provider 自持（根节点自述里的 `VdfsNode::new_type`，
        // 见下方 `handle_vdfs` 的 stat 臂）——它是挂载点的动态自述，容器
        // 合成根节点时向 provider 发一次 stat 现场取，不进这份同步纯数据
    }

    /// 异步加载：从 `<本插件目录>/` 读取所有 MCP Server
    pub async fn load_from_storage(&self, _ctx: &Arc<dyn PluginInvokeRequest>) {
        let store = self.store();

        let entries = match store.entries().await {
            Ok(v) => v,
            Err(_e) => {
                symbio_plugin_api::plugin_warn!("mcp", "list mcps 失败");
                return;
            }
        };

        let mut new_servers = std::collections::HashMap::new();
        for e in &entries {
            match e
                .raw
                .as_deref()
                .and_then(|c| serde_json::from_str::<McpServerConfig>(c).ok())
            {
                Some(s) => {
                    new_servers.insert(e.id.clone(), s);
                }
                None => symbio_plugin_api::plugin_warn!("mcp", "解析 server {} 失败", e.id),
            }
        }

        let mut cfg = self.config.write().await;
        cfg.servers = new_servers;
        symbio_plugin_api::plugin_info!(
            "mcp",
            "从 <本插件目录>/ 加载了 {} 个 MCP Server",
            cfg.servers.len()
        );
    }

    /// 幂等保证：首次调用时阻塞执行 `load_from_storage`，后续调用直接返回
    ///
    /// 用于在 `route` / `traverse` 入口确保 `cfg.servers` 反映磁盘最新状态，
    /// 避免与 `build` 中 spawn 的异步加载发生时序竞争。
    async fn ensure_loaded(&self, ctx: &Arc<dyn PluginInvokeRequest>) {
        let mut guard = self.loaded.lock().await;
        if !*guard {
            self.load_from_storage(ctx).await;
            *guard = true;
        }
    }
}

/// 无装配上下文的实例（仅测试）。目录给临时目录——**不读全局系统根**。
#[cfg(test)]
impl Default for McpPlugin {
    fn default() -> Self {
        Self::new(
            McpConfig::default(),
            PluginDir::at(std::env::temp_dir().join("symbio-test/mcp"), PLUGIN_ID_MCP),
        )
    }
}

// ==================== VDFS 挂载点（`<根>/mcp`） ====================
//
// 本插件在 route 上**直接应答 vdfs 动作**（`ctx.payload_key()` 以 `vdfs.` 起头）：
// VDFS 是唯一协议、唯一地址空间，列 / 读 / 写 / 删 / 动作的语义都在这里表达。
//
// 存储走 `providers::DirVdfs`（一个 server = 一个目录，主文件
// `server.json`）——条目寻址、原子写、mtime、整包 zip、变更广播都在集中实现里。
// 本模块只剩 **mcp 特有的三件事**：详情定义随节点下发、transport 必填项校验、
// 写后把 server 回灌进内存 config 与 manager 缓存。

use symbio_plugin_api::{
    respond, respond_empty, vdfs_action, ActionRequest, VdfsAccess, VdfsChange, VdfsChangeSink,
    VdfsContent, VdfsError, VdfsItem, VdfsNewType, VdfsNode, VdfsResult, VDFS_EXT_FORM, VDFS_SINK,
    VDFS_STATUS_ACTIVE, VDFS_STATUS_DISABLED, VDFS_STATUS_UNKNOWN,
};
use symbio_plugin_api::{vdfs_from_plugin_error, vdfs_unwatch_changes, vdfs_watch_changes};

use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_mkdir;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_unwatch;
use symbio_plugin_api::vdfs_watch;
use symbio_plugin_api::vdfs_write;

const LABEL: &str = "MCP";

/// 路径末段 → 条目 id（去掉 `.mcp` 呈现扩展名）
fn id_of(path: &str) -> String {
    symbio_providers::vdfs_id_of(path, PLUGIN_ID_MCP)
}

/// 目标地址 → 条目 id（`write` 与测试共用的**唯一**判据）。
///
/// 末段非空 ⇒ 名字由使用方给；地址为空 ⇒ **使用方没给名字**（写挂载点目录自身，
/// 即「点新建 → 在详情页填好 → 保存」），id 由本插件生成。目录自身没有可覆盖的
/// 目标，所以必须带 `create` 意图（见 [`VdfsContent::create`]）。
fn resolve_id(path: &str, create: bool) -> VdfsResult<String> {
    if !path.trim_matches('/').is_empty() {
        return Ok(id_of(path));
    }
    if !create {
        return Err(VdfsError::invalid(format!(
            "写{LABEL}挂载根需要 create 意图：目录自身没有可覆盖的目标"
        )));
    }
    Ok(symbio_providers::vdfs_auto_id(PLUGIN_ID_MCP))
}

/// 主文件原文 → VDFS 节点（`ext = form` + 详情定义随节点 `schema` 下发）
///
/// `server.json` **没有展示名字段**（`McpServerConfig` 只有 transport 相关字段），
/// 因此标题就是条目 id——与原摘要口径一致；`transport` 进 `attributes` 供列表
/// 卡片直接呈现，副标题取 `command` / `url`。
/// 详情定义（JSON 形态）——**唯一出处**：节点 `schema` 与新建类型 `schema` 都读它，
/// 因此「点新建」的草稿表单与「选中一项」的详情表单是同一张。
fn detail_definition() -> serde_json::Value {
    serde_json::to_value(super::detail::mcp_detail_definition()).unwrap_or(serde_json::Value::Null)
}

fn ensure_manager(ctx: &Arc<dyn PluginInvokeRequest>) -> VdfsResult<()> {
    if ctx.get(VDFS_CALLER) != Some(VdfsCaller::Manager) {
        return Err(VdfsError::Forbidden(
            "只有管理界面可以修改或执行 MCP Server 配置".into(),
        ));
    }
    Ok(())
}

fn redacted_server_url(raw: &str) -> VdfsResult<String> {
    let mut url = url::Url::parse(raw)
        .map_err(|e| VdfsError::internal(format!("MCP Server URL 无法安全投影: {e}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(VdfsError::internal(
            "MCP Server URL 无法安全投影：仅支持 HTTP(S)",
        ));
    }
    url.set_username("")
        .and_then(|_| url.set_password(None))
        .map_err(|_| VdfsError::internal("MCP Server URL userinfo 投影失败"))?;
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.to_string())
}

fn node_of(id: &str, raw: Option<&str>) -> VdfsNode {
    let mut n = VdfsNode::file(id, id, VdfsAccess::READ_WRITE);
    n.kind = PLUGIN_ID_MCP.to_string();
    n.ext = Some(VDFS_EXT_FORM.to_string());
    n.schema = Some(detail_definition());
    let Some(server) = raw.and_then(|c| serde_json::from_str::<McpServerConfig>(c).ok()) else {
        // 坏条目降级：以 id 呈现、状态未知，但**仍在列表里**（可点开看到原文再修）
        n.status = VDFS_STATUS_UNKNOWN.to_string();
        return n;
    };
    n.status = if server.enabled {
        VDFS_STATUS_ACTIVE.to_string()
    } else {
        VDFS_STATUS_DISABLED.to_string()
    };
    n.description = server.command.clone().or_else(|| {
        server
            .url
            .as_deref()
            .and_then(|raw| redacted_server_url(raw).ok())
    });
    n.attributes.insert(
        "transport".to_string(),
        format!("{:?}", server.transport_type).to_lowercase().into(),
    );
    n
}

/// 表单 manifest → `McpServerConfig`（即 server.json 内容）——写盘前的校验/规范化。
///
/// 表单 manifest 与 server.json 同构（`type` = 传输类型），多余键（`name`/`id` 等）
/// 由 serde 忽略；此处校验 transport 必填项并序列化回规范化 JSON。
/// zip 导入路径（目录内 server.json 原文）不经过本函数。
fn validate_manifest(manifest: &serde_json::Value) -> Result<McpServerConfig, PluginError> {
    let server: McpServerConfig = serde_json::from_value(manifest.clone())
        .map_err(|e| PluginError::ValidationError(format!("MCP Server 配置无效: {e}")))?;
    match server.transport_type {
        crate::schemas::mcp_config::McpTransportType::Stdio => {
            if server.command.as_deref().unwrap_or("").trim().is_empty() {
                return Err(PluginError::ValidationError(
                    "stdio 类型必须填写 command".to_string(),
                ));
            }
        }
        _ => {
            if server.url.as_deref().unwrap_or("").trim().is_empty() {
                return Err(PluginError::ValidationError(
                    "http 类型必须填写 url".to_string(),
                ));
            }
        }
    }
    Ok(server)
}

fn restore_projected_credentials(server: &mut McpServerConfig, previous: Option<&McpServerConfig>) {
    let Some(previous) = previous else {
        return;
    };
    if server.env.is_none() {
        server.env = previous.env.clone();
    }
    if server.headers.is_none() {
        server.headers = previous.headers.clone();
    }
    if let (Some(url), Some(previous_url)) = (&server.url, &previous.url) {
        if redacted_server_url(previous_url).is_ok_and(|projected| projected == *url) {
            server.url = Some(previous_url.clone());
        }
    }
}

/// `write { create }` 的最小清单。
///
/// 校验要求 stdio 有 `command`、http 有 `url`；这里给一份 stdio 骨架，
/// 用户随后在详情里补命令参数，或改用其它传输类型。
fn new_manifest(id: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "name": id,
        "type": "stdio",
        "command": "npx",
        "args": ["-y"],
    })
}

impl McpPlugin {
    /// vdfs 动作分发（`ctx.payload_key()` 以 `vdfs.` 起头时由 route 转入）。
    ///
    /// `path` 是子树内相对地址（"" = 挂载根，末段 = 条目 id，按呈现扩展名剥后缀）；
    /// 动作标识住 ctx 的标记桶，可选负载住以标识命名的载荷桶。
    async fn handle_vdfs(
        &self,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let key = ctx.payload_key();
        if matches!(
            key.as_deref(),
            Some(vdfs_write::Request::ACTION_KEY)
                | Some(vdfs_delete::Request::ACTION_KEY)
                | Some(vdfs_action::Request::ACTION_KEY)
        ) {
            ensure_manager(ctx)?;
        }
        match key.as_deref() {
            Some(vdfs_list::Request::ACTION_KEY) => {
                if !path.is_empty() {
                    return Err(VdfsError::not_found(format!(
                        "{LABEL}是叶子资源，没有子项：{path}"
                    ))
                    .into());
                }
                let items = self
                    .store()
                    .entries()
                    .await?
                    .iter()
                    .map(|e| VdfsItem::new(node_of(&e.id, e.raw.as_deref())))
                    .collect::<Vec<VdfsItem>>();
                respond(&items)
            }
            Some(vdfs_stat::ACTION_KEY) => {
                if path.is_empty() {
                    // 自身根：名字留空——provider 不知道自己的挂载名，由使用方回填。
                    //
                    // **根的自述里带着「可新建类型」**：根下可新建**一种**类型
                    // （MCP Server），草稿页与落成后的条目是同一张详情（`node_ext = form`
                    // + 详情定义），因此「点添加」与「选中一项」在交互上没有第二种
                    // 形态——差别只在草稿没有内容，且此时**多出一条「导入整包」动作**
                    // （[`vdfs_action::VDFS_ACTION_IMPORT`]，见 `detail::mcp_detail_definition`）。
                    // 导入**不是类型里的字段**：类型只说「这类东西落成后长什么样」
                    //。
                    //
                    // `ext = mcp` 是**呈现扩展名**（`id_of` 按它剥地址后缀），落成后的
                    // 节点 `ext = form`——两者不同，故显式声明 `node_ext` 与详情定义。
                    return respond(
                        &VdfsNode::dir("", LABEL, VdfsAccess::LIST).with_new_type(Some(
                            VdfsNewType::new(PLUGIN_ID_MCP, LABEL)
                                .with_description(
                                    "新建 MCP Server（在详情页里填好，保存时一次写入）",
                                )
                                .with_node_ext(VDFS_EXT_FORM)
                                .with_schema(detail_definition()),
                        )),
                    );
                }
                let e = self.store().entry(&id_of(path)).await?;
                respond(&node_of(&e.id, e.raw.as_deref()))
            }
            // 详情读的是**表单能填的形状**（server.json），条目内部文件走
            // `read(<id>/<rel>)` 这一真实地址（目录型天然支持）。
            Some(vdfs_read::ACTION_KEY) => {
                if path.is_empty() {
                    return Err(
                        VdfsError::invalid(format!("该路径是目录，不可读取内容：{path}")).into(),
                    );
                }
                let id = id_of(path);
                let text = self.store().read_text(&id).await?;
                // 详情读的是表单形状：name 只用于生成条目目录 id、不写入 server.json，
                // 故在读时注入 name=id，供通用渲染器 title_from=name 显示真实标题。
                // 不注入则 title_from 取不到值 → 回退「新建 MCP Server」。
                // 落盘形状不变：validate_manifest 用 serde 解析 McpServerConfig，多余键被忽略。
                let mut value: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
                    VdfsError::internal(format!("MCP Server「{id}」配置不是合法 JSON: {e}"))
                })?;
                let obj = value.as_object_mut().ok_or_else(|| {
                    VdfsError::internal(format!("MCP Server「{id}」配置不是 JSON 对象"))
                })?;
                obj.insert("name".into(), serde_json::json!(id));
                obj.insert("env".into(), serde_json::Value::Null);
                obj.insert("headers".into(), serde_json::Value::Null);
                if let Some(url) = obj.get("url") {
                    if !url.is_null() {
                        let raw = url.as_str().ok_or_else(|| {
                            VdfsError::internal(format!("MCP Server「{id}」URL 不是字符串"))
                        })?;
                        let redacted = redacted_server_url(raw)?;
                        obj.insert("url".into(), serde_json::Value::String(redacted));
                    }
                }
                let text = serde_json::to_string_pretty(&value)
                    .map_err(|e| VdfsError::internal(format!("序列化 MCP 详情失败：{e}")))?;
                respond(&VdfsContent::text(text).with_mime("application/json"))
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                let req = ctx.payload::<vdfs_write::Request>()?;
                let content = req.content;
                let store = self.store();
                // 二进制载荷**不再是创建通道**：整包导入已改走详情页动作
                // （`vdfs_action::VDFS_ACTION_IMPORT`，见上面的 `Action` 分支）。这里显式拒绝，
                // 而不是让它落到文本分支——那会报「manifest 不是合法 JSON」，
                // 让人以为是内容格式问题，而真正的原因是**用错了通道**。
                if content.binary {
                    return Err(VdfsError::invalid(format!(
                        "{}不接受二进制写入：整包导入请走 `{}` 动作",
                        LABEL,
                        vdfs_action::VDFS_ACTION_IMPORT
                    ))
                    .into());
                }
                // 无名字（写在挂载点目录自身）→ 「新建一项，名字由本插件生成」。
                // 目录自身没有可覆盖的目标，因此必须有 create 意图（见 `VdfsContent::create`）。
                let id = resolve_id(path, content.create)?;
                let text = content.as_text().unwrap_or_default();
                // `create` 只管「不存在时怎么办」，**不改变内容的处理方式**：草稿详情页
                // 填好的字段必须原样落盘。唯一例外是**内容为空**——「先建一个，随后再填」
                // 是合法形态，此时落一份最小配置。
                let manifest = if content.create && text.trim().is_empty() {
                    // 使用方只给了地址（或连名字都没有），最小配置由本插件自持
                    new_manifest(&id)
                } else {
                    serde_json::from_str::<serde_json::Value>(text)
                        .map_err(|e| VdfsError::invalid(format!("manifest 不是合法 JSON：{e}")))?
                };
                // 「条目 id 由路径承载」：编辑链路下发的 manifest 不含 id，校验前先补齐
                // （`validate_manifest` 会反序列化到 id 必填的结构体）
                let manifest = with_id(&manifest, &id);
                let previous = match store.entry(&id).await {
                    Ok(entry) => entry
                        .raw
                        .as_deref()
                        .and_then(|raw| serde_json::from_str::<McpServerConfig>(raw).ok()),
                    Err(VdfsError::NotFound(_)) => None,
                    Err(error) => return Err(error.into()),
                };
                let mut server = validate_manifest(&manifest).map_err(vdfs_from_plugin_error)?;
                restore_projected_credentials(&mut server, previous.as_ref());
                let normalized = serde_json::to_value(&server)
                    .map_err(|e| VdfsError::internal(format!("序列化 MCP 配置失败：{e}")))?;
                let created = store.write_json(&id, &normalized).await?;
                // 落盘成功后把 server 从磁盘回灌到内存 config（并失效相关缓存）
                self.reload_server_from_storage(&id).await?;
                // 名字只在**匿名写**（打在挂载根上）时才需要交回：具名写的名字是
                // 调用方自己给的（见 [`vdfs_write::Response::name`]）。
                let generated = path.trim_matches('/').is_empty().then_some(id);
                respond(&vdfs_write::Response {
                    name: generated,
                    created,
                })
            }
            Some(vdfs_delete::Request::ACTION_KEY) => {
                if path.is_empty() {
                    return Err(VdfsError::Forbidden(format!("不可删除挂载点：{path}")).into());
                }
                let store = self.store();
                let id = id_of(path);
                // 存在性校验：删除不存在的条目应报 NotFound 而非静默成功
                store.entry(&id).await?;
                store.remove(&id).await?;
                self.forget_server(&id).await;
                respond_empty()
            }
            Some(vdfs_action::Request::ACTION_KEY) => {
                let req = ctx.payload::<vdfs_action::Request>()?;
                let action = req.action;
                let payload = req.payload;
                // 「导入」落在**挂载根**上（草稿详情页那条动作就打在根上）：
                // 条目名由包的文件名推导——使用方给不了名字，也就没有「导到哪个
                // 名字下」这回事。其余动作（test / export）都作用在**已有条目**上。
                if action == vdfs_action::VDFS_ACTION_IMPORT {
                    if !path.trim_matches('/').is_empty() {
                        return Err(VdfsError::invalid(format!(
                            "「导入」只对{LABEL}挂载根可用：{path}"
                        ))
                        .into());
                    }
                    let pack = symbio_providers::VdfsUnpack::from_payload(payload.as_ref())
                        .map_err(|e| VdfsError::invalid(e.0))?;
                    let bytes = pack.bytes().map_err(|e| VdfsError::invalid(e.0))?;
                    let name = pack.name_of(PLUGIN_ID_MCP);
                    let created = self.store().import_pack(&name, &bytes).await?;
                    self.reload_server_from_storage(&name).await?;
                    return respond(&vdfs_action::Response {
                        action,
                        ok: true,
                        message: format!(
                            "{}{LABEL}「{name}」",
                            if created { "已导入" } else { "已覆盖" }
                        ),
                        data: None,
                    });
                }
                if path.is_empty() {
                    return Err(
                        VdfsError::invalid(format!("动作只对{LABEL}条目可用：{path}")).into(),
                    );
                }
                let id = id_of(path);
                // 存在性校验：对不存在的条目做动作应报 NotFound
                self.store().entry(&id).await?;
                match action.as_str() {
                    // 连接测试：stdio 握手 / http streams。连接失败映射为 ok=false（失败是
                    // **结果**，不是协议错误）
                    vdfs_action::VDFS_ACTION_TEST => {
                        let server = self.server_config(&id).await?;
                        let (ok, message, data) =
                            match self.manager.test_connection(&id, &server).await {
                                // 一行提示给能读完的（名字 / 版本 / 工具数 / 协议 / 耗时）；
                                // 整段 `instructions` 走 `data`——它是 server 自带的说明文本，
                                // 折行塞进提示会把上面几样挤掉，而它正是 `initialize` 费劲
                                // 握手取回来的东西（BUG-MR32），取回来就得有去处。
                                Ok(r) => {
                                    let message = r.success_message();
                                    let data = serde_json::json!({
                                        "tool_count": r.tool_count,
                                        "protocol_version": r.protocol_version,
                                        "server_name": r.server_name,
                                        "server_version": r.server_version,
                                        "instructions": r.instructions,
                                        "elapsed_ms": r.elapsed_ms,
                                    });
                                    (true, message, Some(data))
                                }
                                Err(e) => (false, e, None),
                            };
                        respond(&vdfs_action::Response {
                            action: action.clone(),
                            ok,
                            message,
                            data,
                        })
                    }
                    // 导出：整包打包下载（与「导入整包」互为逆向）
                    vdfs_action::VDFS_ACTION_EXPORT => {
                        let pack = self.store().export_pack(&id).await?;
                        let data = serde_json::to_value(&pack)
                            .map_err(|e| VdfsError::internal(format!("导出结果序列化失败: {e}")))?;
                        respond(&vdfs_action::Response {
                            action: action.clone(),
                            ok: true,
                            message: format!("已打包「{}」", pack.filename),
                            data: Some(data),
                        })
                    }
                    _ => Err(VdfsError::NotImplemented.into()),
                }
            }
            // 订阅出口在 ctx 的 sink 桶上；缺席（如单测直调）也完成登记，变更静默丢弃
            Some(vdfs_watch::ACTION_KEY) => {
                let sink: VdfsChangeSink = ctx
                    .get(VDFS_SINK)
                    .unwrap_or_else(|| Arc::new(|_: VdfsChange| {}));
                vdfs_watch_changes(PLUGIN_ID_MCP, path, sink).await?;
                respond_empty()
            }
            Some(vdfs_unwatch::ACTION_KEY) => {
                vdfs_unwatch_changes(PLUGIN_ID_MCP, path).await?;
                respond_empty()
            }
            // 叶子资源不提供 mkdir；其余（未知动作）按未找到拒绝
            Some(vdfs_mkdir::ACTION_KEY) => Err(VdfsError::NotImplemented.into()),
            other => Err(PluginError::NotFound(format!(
                "VDFS: 未知动作 {other:?}（地址 {path}）"
            ))),
        }
    }
}

/// manifest 缺
/// manifest 缺 `id`（或空串）时以路径段补全，已有值原样保留
///
/// 这是写入路径的不变量：`DetailForm` 的 option 绑定只回纯字段值（id 不在表单
/// 字段里），而 `McpServerConfig` 的 id 是必填 ⇒ 不补就报「missing field `id`」。
fn with_id(manifest: &serde_json::Value, id: &str) -> serde_json::Value {
    let mut m = manifest.clone();
    let missing = m
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .is_empty();
    if missing {
        if let serde_json::Value::Object(map) = &mut m {
            map.insert("id".to_string(), serde_json::json!(id));
        }
    }
    m
}

impl McpPlugin {
    /// 从存储读取并解析单个 server 配置
    async fn server_config(&self, id: &str) -> VdfsResult<McpServerConfig> {
        let content = self.store().read_text(id).await?;
        serde_json::from_str::<McpServerConfig>(&content)
            .map_err(|e| VdfsError::internal(format!("解析 {id} 配置失败: {e}")))
    }

    /// 写盘 / 删除后清理内存 config 与 manager 缓存
    async fn forget_server(&self, id: &str) {
        {
            let mut cfg = self.config.write().await;
            cfg.servers.remove(id);
        }
        self.manager.forget_server(id).await;
    }

    /// 落盘后把单个 server 从磁盘回灌到内存 config（并失效相关缓存）
    pub async fn reload_server_from_storage(&self, name: &str) -> VdfsResult<()> {
        let server = self.server_config(name).await?;
        {
            let mut cfg = self.config.write().await;
            cfg.servers.insert(name.to_string(), server);
        }
        self.manager.invalidate_discover_cache(name).await;
        self.manager.agent_cache.remove(name).await;
        Ok(())
    }
}

#[async_trait]
impl Plugin for McpPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    async fn traverse(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        self.ensure_loaded(&ctx).await;

        if path != symbio_plugin_api::TRAVERSE_AVAILABLE_TOOLS {
            return Err(symbio_plugin_api::PluginError::NotFound(format!(
                "未知遍历路径: {path}"
            )));
        }

        // 仅当上游装上了收集器时才注册（登记的写入口径在 `register_tool_with_facts`）
        if ctx.get(symbio_plugin_api::CAPABILITY_VISITOR).is_none() {
            return Ok(PluginPayload::new(&Vec::<CapabilityMeta>::new()));
        }

        let cfg = self.config.read().await.clone();

        // 遍历已启用的 server；动态 discover 并注册
        for (name, server_cfg) in &cfg.servers {
            if !server_cfg.enabled {
                continue;
            }
            match self.manager.discover_tools(name, server_cfg).await {
                Ok(tools) => {
                    for tool in tools {
                        let tool = McpToolCapability::new(
                            name.clone(),
                            tool,
                            server_cfg.clone(),
                            self.manager.clone(),
                        );
                        let tool = Arc::new(tool);
                        let facts = tool.facts();
                        let meta = tool.meta();
                        symbio_plugin_api::collectors::register_tool_with_facts(
                            &ctx,
                            meta,
                            None,
                            Some(facts),
                            tool,
                        )
                        .await;
                    }
                }
                Err(e) => {
                    // 单个 server 失败不影响其它 server 的注册
                    warn!(server = name, error = %e, "MCP 工具发现失败，跳过该 server");
                }
            }
        }

        Ok(PluginPayload::new(&Vec::<CapabilityMeta>::new()))
    }

    /// mcp 已无自有路由：每个 MCP Server 都是 VDFS 上的一个可寻址条目
    /// （`<根>/mcp/<name>`，见 `handle_vdfs`），配置因此没有第二条入口。
    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // vdfs 动作（ctx 标记桶以 `vdfs.` 起头）：`path` 是子树内相对地址（"" = 插件根）
        if ctx.payload_key().is_some_and(|k| k.starts_with("vdfs.")) {
            return self.handle_vdfs(&path, &ctx).await;
        }
        Err(PluginError::NotFound(format!(
            "{PLUGIN_ID_MCP} 已无自有路由，请改用 VDFS 地址"
        )))
    }
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID_MCP, McpPlugin::build, dyn Plugin);

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
