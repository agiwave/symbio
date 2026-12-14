//! 作用域目录存储 —— 上下文唯一作用域键（`AGENT_KEY`）的**当前磁盘后端**。
//!
//! `ScopeDirVdfs` 把一个固定目录当作 VDFS 子树根：调用方只给相对地址
//! （`AGENTS.md`、`MEMORY.md`、`SKILL.md`…），本类型负责把地址落到根下，
//! 并挡住 `..` 与绝对路径。它同时是一个 [`Plugin`]——作用域读写走
//! route + vdfs 动作（契约住 `symbio_plugin_api` 的 `Vdfs*Request`），后端换成
//! 内存 / 网络时插件无感——这正是  把「目录字符串」换成「存储接口」的收益。
//!
//! ## 为什么不放 vdfs 插件的 `physical.rs`
//!
//! 物理半的根随每次请求走 ctx 参数进来（`WORKDIR`）；作用域存储的根**绑在实例上**
//! （`AGENT_KEY` 的值里就带着它），两者生命周期与所有权不同，故独立实现，
//! 不复用那半边。
//!
//! ## 受控的物理根
//!
//! [`ScopeDirVdfs::physical_root`] 仅供宿主 / 执行层（`shell` 的 cwd）
//! 使用，**不对扩展插件暴露**——插件拿到的是 `Arc<dyn Plugin>`，没有这个方法。
//! 这样「进程执行环境」能拿到真实目录，而「插件存数据」只走抽象接口。

use async_trait::async_trait;
use base64::Engine as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use symbio_platform::kernel::vdfs::{
    vdfs_has_parent_segment, VdfsAccess, VdfsResult, VdfsValidationError,
};
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    respond, respond_empty, ActionRequest, Plugin, PluginError, PluginInvokeRequest,
    PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta, PluginPayload, VdfsContent,
    VdfsError, VdfsItem, VdfsNode,
};
use symbio_plugin_api::{vdfs_export, vdfs_import, vdfs_test};

/// 单次读取上限（与 `PhysicalFs` 同一口径，避免超大文件打爆响应）。
const MAX_FILE_SIZE: u64 = 10 * 1024 * 1024;
/// 单次列举上限。
const MAX_LIST_ENTRIES: usize = 2000;

/// 绑定到一个固定根的 VDFS provider。
#[derive(Debug, Clone)]
pub struct ScopeDirVdfs {
    root: PathBuf,
    /// 变更广播频道（约定 = 作用域名，`memory` / `agent` / `workspace`）
    kind: String,
}

impl ScopeDirVdfs {
    /// 由根路径构造。根必须是绝对路径（构造方保证；这里不读全局 homedir）。
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            kind: String::new(),
        }
    }

    /// 带广播频道构造（供需要变更通知的作用域）。
    pub fn with_notify_kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = kind.into();
        self
    }

    /// 受控的物理根 —— 只给宿主 / 执行层，不给扩展插件。
    pub fn physical_root(&self) -> &Path {
        &self.root
    }

    /// 相对地址 → 根目录内的真实路径。
    ///
    /// `..` 段与绝对路径一律拒绝：作用域 provider 只认自己子树内的地址，
    /// 不允许调用方跳出根（这也是 FB-002 的「数据目录不是事实源」边界）。
    fn resolve(&self, path: &str) -> VdfsResult<PathBuf> {
        if vdfs_has_parent_segment(path) {
            return Err(VdfsError::Invalid(
                symbio_platform::kernel::vdfs::VdfsValidationError::new(format!(
                    "作用域地址不允许父段：`{path}`"
                )),
            ));
        }
        let rel = Path::new(path);
        if rel.is_absolute() {
            return Err(VdfsError::Forbidden(format!(
                "作用域地址必须是相对路径：`{path}`"
            )));
        }
        Ok(self.root.join(rel))
    }

    /// 读守卫：拒绝符号链接（防逃逸），解析后复验仍在根内。
    async fn guard_read(&self, target: &Path, addr: &str) -> VdfsResult<PathBuf> {
        if let Ok(meta) = tokio::fs::symlink_metadata(target).await {
            if meta.file_type().is_symlink() {
                return Err(VdfsError::Forbidden(format!("拒绝读取符号链接：`{addr}`")));
            }
        }
        let resolved = tokio::fs::canonicalize(target)
            .await
            .map_err(|e| VdfsError::not_found(format!("路径不存在：`{addr}`：{e}")))?;
        // canonicalize 已解析所有链接；复验它仍在根内（root 本身也 canonicalize 一次）
        let root = tokio::fs::canonicalize(&self.root)
            .await
            .unwrap_or_else(|_| self.root.clone());
        if !resolved.starts_with(&root) {
            return Err(VdfsError::Forbidden(format!(
                "路径解析后超出作用域：`{addr}`"
            )));
        }
        Ok(resolved)
    }

    /// 写守卫：拒绝符号链接地址；已存在目标解析后必须在根内。
    async fn guard_write(&self, target: &Path) -> VdfsResult<()> {
        if let Ok(meta) = tokio::fs::symlink_metadata(target).await {
            if meta.file_type().is_symlink() {
                return Err(VdfsError::Invalid(
                    symbio_platform::kernel::vdfs::VdfsValidationError::new(format!(
                        "拒绝写入符号链接：{}",
                        target.display()
                    )),
                ));
            }
            let resolved = tokio::fs::canonicalize(target)
                .await
                .map_err(|e| VdfsError::internal(format!("解析路径失败：{e}")))?;
            let root = tokio::fs::canonicalize(&self.root)
                .await
                .unwrap_or_else(|_| self.root.clone());
            if !resolved.starts_with(&root) {
                return Err(VdfsError::Forbidden(format!(
                    "路径解析后超出作用域：{}",
                    target.display()
                )));
            }
        }
        Ok(())
    }

    fn node_from(name: String, is_dir: bool) -> VdfsNode {
        if is_dir {
            VdfsNode::dir(name.clone(), name, VdfsAccess::dir(true, true))
        } else {
            VdfsNode::file(name.clone(), name, VdfsAccess::file(true))
        }
    }

    /// 节点的最后修改时间（Unix **毫秒**）。`VdfsNode` 有这个字段，物理后端就该填——
    /// 否则消费方（`MemoryFile::updated_at`、按时间淘汰的存档、
    /// 历史增量索引指纹）永远只能拿到 `None`。
    ///
    /// 用毫秒而不是秒：`VdfsNode::updated_at` 的约定是「秒或毫秒都可，按量级判别」
    /// （`ts < 1e12` 视为秒），毫秒在约定内。 code index 的指纹要能分辨
    /// 「同一秒内、同样长度的内容改动」，秒级会漏检，毫秒把这条缝收窄 1000 倍。
    fn updated_at_of(meta: &std::fs::Metadata) -> Option<i64> {
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
    }

    fn basename(path: &str) -> String {
        Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(path)
            .to_string()
    }

    /// 写后广播变更（有频道才广播）。
    fn notify(&self, path: &str) {
        if self.kind.is_empty() {
            return;
        }
        symbio_platform::sdk::vdfs::changes::vdfs_notify_change(path);
    }
}

impl ScopeDirVdfs {
    /// 列 `path` 目录的直接子节点（地址由分发层回填，本处留空）
    async fn list_items(&self, path: &str) -> VdfsResult<Vec<VdfsItem>> {
        let target = self.resolve(path)?;
        let resolved = self.guard_read(&target, path).await?;
        let mut rd = tokio::fs::read_dir(&resolved)
            .await
            .map_err(|e| VdfsError::invalid(format!("无法列举 `{path}`：{e}")))?;
        let mut nodes = Vec::new();
        while let Some(entry) = rd
            .next_entry()
            .await
            .map_err(|e| VdfsError::internal(format!("遍历失败：{e}")))?
        {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let Ok(meta) = entry.metadata().await else {
                continue;
            };
            let is_dir = meta.is_dir();
            let mut node = Self::node_from(name, is_dir);
            if !is_dir {
                node.size = Some(meta.len());
            }
            node.updated_at = Self::updated_at_of(&meta);
            nodes.push(VdfsItem::new(node));
            if nodes.len() >= MAX_LIST_ENTRIES {
                break;
            }
        }
        nodes.sort_by(|a, b| {
            b.node
                .is_dir()
                .cmp(&a.node.is_dir())
                .then_with(|| a.node.name.cmp(&b.node.name))
        });
        Ok(nodes)
    }

    /// 读 `path` 节点的元数据
    async fn stat_node(&self, path: &str) -> VdfsResult<VdfsNode> {
        let target = self.resolve(path)?;
        let resolved = self.guard_read(&target, path).await?;
        let meta = tokio::fs::metadata(&resolved)
            .await
            .map_err(|e| VdfsError::not_found(format!("无法读取元数据 `{path}`：{e}")))?;
        let name = if path.is_empty() {
            self.root
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("作用域")
                .to_string()
        } else {
            Self::basename(path)
        };
        let mut node = Self::node_from(name, meta.is_dir());
        if !meta.is_dir() {
            node.size = Some(meta.len());
        }
        node.updated_at = Self::updated_at_of(&meta);
        Ok(node)
    }

    /// 读 `path` 节点的内容
    async fn read_content(&self, path: &str) -> VdfsResult<VdfsContent> {
        let target = self.resolve(path)?;
        let resolved = self.guard_read(&target, path).await?;
        let meta = tokio::fs::metadata(&resolved)
            .await
            .map_err(|e| VdfsError::not_found(format!("无法读取元数据 `{path}`：{e}")))?;
        if meta.is_dir() {
            return Err(VdfsError::Forbidden(format!(
                "`{path}` 是目录，没有正文可读"
            )));
        }
        if meta.len() > MAX_FILE_SIZE {
            return Err(VdfsError::Forbidden(format!(
                "文件过大：{} 字节（上限 {MAX_FILE_SIZE}）",
                meta.len()
            )));
        }
        let bytes = tokio::fs::read(&resolved)
            .await
            .map_err(|e| VdfsError::internal(format!("读取失败：{e}")))?;
        match String::from_utf8(bytes.clone()) {
            Ok(text) => Ok(VdfsContent::text(text)),
            // 二进制文件（索引缓存、图片…）按 b64 走 VdfsContent::binary。
            // 作用域存储若只能放文本，就挡住了  想覆盖的缓存类数据。
            Err(_) => {
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                Ok(VdfsContent::binary(b64, bytes.len() as u64))
            }
        }
    }

    /// 写 `path` 节点（不存在即创建）+ 变更广播
    async fn write_content(
        &self,
        path: &str,
        content: &VdfsContent,
    ) -> VdfsResult<vdfs_write::Response> {
        let target = self.resolve(path)?;
        self.guard_write(&target).await?;
        // 建目录与写正文是同一动作的两种载荷（`own` 面的 `kind`）
        if content.is_dir_write() {
            self.mkdir_node(path).await?;
            return Ok(vdfs_write::Response {
                adr: None,
                name: None,
                created: true,
            });
        }
        let bytes: Vec<u8> = match (&content.text, &content.b64) {
            (Some(t), _) => t.as_bytes().to_vec(),
            (None, Some(b)) => base64::engine::general_purpose::STANDARD
                .decode(b)
                .map_err(|e| {
                    VdfsError::Invalid(VdfsValidationError::new(format!("b64 解码失败：{e}")))
                })?,
            (None, None) => {
                return Err(VdfsError::invalid("写入需要 text 或 b64 之一"));
            }
        };
        let created = !target.exists();
        if let Some(parent) = target.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| VdfsError::internal(format!("创建目录失败：{e}")))?;
        }
        tokio::fs::write(&target, &bytes)
            .await
            .map_err(|e| VdfsError::internal(format!("写入失败：{e}")))?;
        self.notify(path);
        Ok(vdfs_write::Response {
            adr: None,
            name: None,
            created,
        })
    }

    /// 删除 `path` 节点 + 变更广播
    /// 三面一次给齐：自述恒有，另两面按访问位（`l` 给 children、`r` 给 body）。
    ///
    /// 三个旧动作（stat / list / read）的分支合成这一个：provider 只交出自己的
    /// 能力位，`wants` 的规则住在契约里，十几家不会各写一遍。
    async fn inspect(
        &self,
        path: &str,
        req: &vdfs_read::Request,
    ) -> VdfsResult<vdfs_read::Response> {
        let node = self.stat_node(path).await?;
        let caps = node.access;
        let mut out = vdfs_read::Response::at(path, node);
        if req.wants(vdfs_read::Face::Children, caps) {
            out.children = Some(vdfs_read::Children::of(self.list_items(path).await?));
        }
        if req.wants(vdfs_read::Face::Body, caps) {
            out.body = Some(vdfs_read::Body::of(self.read_content(path).await?));
        }
        Ok(out)
    }

    async fn delete_node(&self, path: &str, recursive: bool) -> VdfsResult<()> {
        let target = self.resolve(path)?;
        let resolved = self.guard_read(&target, path).await?;
        let meta = tokio::fs::metadata(&resolved)
            .await
            .map_err(|e| VdfsError::not_found(format!("无法访问 `{path}`：{e}")))?;
        if meta.is_dir() {
            if !recursive {
                return Err(VdfsError::invalid(format!(
                    "目录需要 recursive=true：`{path}`"
                )));
            }
            tokio::fs::remove_dir_all(&resolved)
                .await
                .map_err(|e| VdfsError::internal(format!("删除目录失败：{e}")))?;
        } else {
            tokio::fs::remove_file(&resolved)
                .await
                .map_err(|e| VdfsError::internal(format!("删除文件失败：{e}")))?;
        }
        self.notify(path);
        Ok(())
    }

    /// 在 `path` 处新建目录
    async fn mkdir_node(&self, path: &str) -> VdfsResult<()> {
        let target = self.resolve(path)?;
        self.guard_write(&target).await?;
        tokio::fs::create_dir_all(&target)
            .await
            .map_err(|e| VdfsError::internal(format!("创建目录失败：{e}")))?;
        Ok(())
    }
}

/// 作用域存储同时是一个 [`Plugin`]：作用域读写走 route + vdfs 动作
/// （动作标识在 `payload_key()` 上，带负载的动作经 `payload::<T>()` 取契约请求）。
#[async_trait]
impl Plugin for ScopeDirVdfs {
    fn meta(&self) -> PluginMeta {
        let name = if self.kind.is_empty() {
            "作用域"
        } else {
            self.kind.as_str()
        };
        PluginMeta::new(name, name)
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let addr = path.as_str();
        match ctx.payload_key().as_deref() {
            Some(vdfs_read::Request::ACTION_KEY) => {
                let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
                respond(&self.inspect(addr, &req).await?)
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                let req: vdfs_write::Request = ctx.payload()?;
                respond(&self.write_content(addr, &req.content).await?)
            }
            Some(vdfs_delete::Request::ACTION_KEY) => {
                let req: vdfs_delete::Request = ctx.payload()?;
                self.delete_node(addr, req.recursive).await?;
                respond_empty()
            }
            // 节点动作是 owner 插件的自持动词，作用域存储没有
            Some(vdfs_export::Request::ACTION_KEY)
            | Some(vdfs_import::Request::ACTION_KEY)
            | Some(vdfs_test::Request::ACTION_KEY) => Err(VdfsError::NotImplemented.into()),
            other => Err(PluginError::NotFound(format!(
                "作用域存储不支持的动作：{other:?}（地址 `{addr}`）"
            ))),
        }
    }
}

/// 智能体地址段的保留字：工作区挂在智能体地址下的这一段（值归 `sdk::agent`）。
pub use symbio_platform::sdk::agent::AGENT_WORK_SEGMENT as WORK_SEGMENT;

/// 智能体地址树：`<scheme>://<智能体插件段>/<id>` 下的两个根。
///
/// - 根：智能体自己的数据目录（记忆 / 存档 / 插件私有数据）；
/// - `work/`：本智能体选中的工作区（用户目录，`WORKDIR` 的物理根）。
///
/// 两者同属一个智能体地址，按**首段**分流；工作区缺席（没选工作区）时 `work` 段
/// 报 `NotFound`，其余照常——这与智能体数据是否存在无关。
pub struct AgentHomeVdfs {
    home: Arc<ScopeDirVdfs>,
    work: Option<Arc<dyn Plugin>>,
}

impl AgentHomeVdfs {
    pub fn new(home: Arc<ScopeDirVdfs>, work: Option<Arc<dyn Plugin>>) -> Self {
        Self { home, work }
    }
}

#[async_trait]
impl Plugin for AgentHomeVdfs {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new("智能体作用域", "智能体作用域")
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let rel = path.trim_start_matches('/');
        let (seg, rest) = match rel.split_once('/') {
            Some((seg, rest)) => (seg, rest),
            None => (rel, ""),
        };
        if seg == WORK_SEGMENT {
            let Some(work) = &self.work else {
                return Err(PluginError::NotFound("本智能体没有工作区".into()));
            };
            return work.clone().route(rest.to_string(), ctx).await;
        }
        // 根列表：把 `work` 作为一条合成目录条目暴露出来（可达性与 stat 一致）。
        //
        // 合读之后这一格不再单独应答 `list`：读回包里**只有在 `children` 面被要时**
        // 才补这条合成项（`parts=[node]` 的调用拿不到 `children`，也就无需合成）。
        if rel.is_empty() && self.work.is_some() {
            if let Some(vdfs_read::Request::ACTION_KEY) = ctx.payload_key().as_deref() {
                let resp = self.home.clone().route(String::new(), ctx).await?;
                let mut out: vdfs_read::Response = symbio_plugin_api::payload_as(resp)?;
                if let Some(children) = out.children.as_mut() {
                    children.items.push(VdfsItem::new(VdfsNode::dir(
                        WORK_SEGMENT,
                        "工作区",
                        VdfsAccess::LIST_TRAVERSE,
                    )));
                }
                return respond(&out);
            }
        }
        self.home.clone().route(path, ctx).await
    }
}

/// 智能体作用域：地址 + 存储视图（`AGENT_KEY` 的值）。
///
/// 地址是身份（`<scheme>://agent/<名>`），存储视图是该地址上的可寻址面——智能体数据在根，
/// 工作区在 `work/` 段。两者都没有时视图为空（无智能体作用域）；地址仍然成立，
/// 调用方据此报「没有这一层」。
pub fn agent_home_from_addr(
    addr: &str,
    agent_dir: Option<&Path>,
    work_dir: Option<&Path>,
) -> symbio_plugin_api::AgentHome {
    let work = work_dir.map(|p| Arc::new(ScopeDirVdfs::at(p.to_path_buf())) as Arc<dyn Plugin>);
    agent_home_with_work_addr(addr, agent_dir, work)
}

/// 同 [`agent_home_from_addr`]，但工作区给的是**已建好的视图**——子智能体切身份时复用它，
/// 不必知道工作区的物理路径（工作区属于外层智能体，数据目录属于子智能体）。
pub fn agent_home_with_work_addr(
    addr: &str,
    agent_dir: Option<&Path>,
    work: Option<Arc<dyn Plugin>>,
) -> symbio_plugin_api::AgentHome {
    // 地址树里的 `work/` 段与 `work` 视图共用同一个工作区根：树内的段只做转发，
    // 不重复建第二个 ScopeDirVdfs（两份会各自持有一个根，改一处另一处看不见）。
    let tree_work = work.clone();
    let store = agent_dir.map(|dir| {
        Arc::new(AgentHomeVdfs::new(
            Arc::new(ScopeDirVdfs::at(dir.to_path_buf())),
            tree_work,
        )) as Arc<dyn Plugin>
    });
    symbio_plugin_api::AgentHome::with_work(addr, store, work)
}

/// 把作用域存储挂进请求 ctx（统一注入口）。
///
/// 智能体作用域只挂一个键（`AGENT_KEY`）：值里既有地址又有存储视图（智能体数据 + `work/`
/// 工作区），调用方不再分别取「目录」「provider」「工作区视图」。`None` 表示该作用域
/// 不存在（没选智能体）——插件读到 `None` 即降级，语义等同 `MemoryFile::absent`。
///
/// 所有注入点（宿主 drive / gather、agent 开轮收集）都走这一个函数，
/// 避免各自拼存储形态而漂移。
pub fn attach_scope_providers(
    ctx: &dyn symbio_platform::sdk::plugin::PluginInvokeRequest,
    agent: Option<symbio_plugin_api::AgentHome>,
) {
    use symbio_platform::kernel::plugin::PluginInvokeRequestExt;
    if let Some(agent) = agent {
        ctx.set(symbio_plugin_api::AGENT_KEY, agent);
    }
}

/// 只绑身份的智能体作用域：**地址 + 空视图**，用于「入站请求只声明了智能体地址」的场合。
///
/// 与 [`attach_scope_providers`] 是同一条注入通道的薄壳：身份绑好之后，存储仍由
/// 宿主在驱动 / 收集时按真实目录补（`attach_scope_providers` /
/// `attach_round_providers`）。参数是**完整地址**（`<方案>://agent/<名>`）；存储目录
/// 由调用方（部署层）按自己的目录规则给——本函数不解析地址。
pub fn attach_agent_identity(
    ctx: &dyn symbio_platform::sdk::plugin::PluginInvokeRequest,
    agent_addr: &str,
) {
    attach_scope_providers(ctx, Some(agent_home_from_addr(agent_addr, None, None)));
    // 入站地址格：宿主认识智能体地址时原样落下（与线路 metadata 同键），供装配侧回读。
    if !agent_addr.trim().is_empty() {
        use symbio_platform::kernel::plugin::PluginInvokeRequestExt;
        ctx.set(
            symbio_platform::sdk::agent::AGENT_ADR,
            agent_addr.to_string(),
        );
    }
    // **不在这里宣称主体**：这一格说的是「谁在跑」，不是「这条请求指向哪个智能体」。
    // 读别人的数时两者不同（槽里是目标、主体是请求方），由**发起方**（开轮 / 驱动 /
    // 入站网关）在知道自己是代表谁运行时写（`AGENT_PRINCIPAL`）。
}

/// 入站身份展开：线路 `metadata` 声明的智能体地址经 [`AGENT_ADR`] 格落到宿主，
/// 地址由**装配侧**展开成作用域。
///
/// 从前这一步写在 `PluginSimpleRequest::from_parts` 里（kernel 认识 sdk 的智能体键、
/// 还得认识部署身份，`V-003` 两条都占）。入站上下文只有宿主会造，展开因此归宿主
/// 一侧：已有绑定就什么都不做（子树 ctx 的地址优先），没有才补地址 + 空视图。
pub fn adopt_inbound_agent(ctx: &dyn symbio_platform::sdk::plugin::PluginInvokeRequest) {
    use symbio_platform::kernel::plugin::PluginInvokeRequestExt;
    if ctx.get(symbio_plugin_api::AGENT_KEY).is_some() {
        return;
    }
    let Some(agent_addr) = ctx.get(symbio_platform::sdk::agent::AGENT_ADR) else {
        return;
    };
    if agent_addr.trim().is_empty() {
        return;
    }
    attach_agent_identity(ctx, &agent_addr);
}

/// 智能体开轮时的作用域注入：**保留 `AGENT_KEY` 的既有绑定**。
///
/// 为什么不能直接覆盖智能体作用域：开轮 ctx 可能已经是**子树 ctx**——子智能体的
/// 收件箱是经 `agent/<id>/agent/<aid>/inbox` 下钻写入的，owner 插件在下钻 / 子智能体
/// 转发时已把该子树的 `AGENT_KEY` 重挂到 `<scheme>://agent/<子 id>`（人格 / 记忆属于那个
/// 子智能体）。若再用本智能体的地址覆盖，系统树人格就会顶掉子智能体人格：T15 现场是
/// 子空间开出的轮次注入了顶层 `AGENTS.md`，而不是「评审子智能体」的。
///
/// 顶层智能体（ctx 由宿主注入，未下钻）的 `AGENT_KEY` 本来就是本智能体地址，保留它
/// 同样正确。因此这里只在**没有绑定**时补一份，把主动权留给上层插件。
pub fn attach_round_providers(
    ctx: &dyn symbio_platform::sdk::plugin::PluginInvokeRequest,
    agent: Option<symbio_plugin_api::AgentHome>,
) {
    use symbio_platform::kernel::plugin::PluginInvokeRequestExt;
    let Some(agent) = agent else { return };
    match ctx.get(symbio_plugin_api::AGENT_KEY) {
        // 已有绑定（子树 ctx）：地址与存储视图保留，只按本次开轮重挂工作区。
        Some(home) => {
            if home.work_store().is_none() && agent.work_store().is_some() {
                ctx.set(
                    symbio_plugin_api::AGENT_KEY,
                    symbio_plugin_api::AgentHome::with_work(
                        home.addr(),
                        home.store(),
                        agent.work_store(),
                    ),
                );
            }
        }
        None => ctx.set(symbio_plugin_api::AGENT_KEY, agent),
    }
}

/// 系统智能体根目录（`{homedir}`）——系统树 `AGENT_KEY` 的绑定根。
///
/// 系统树的 `memory` 实例经 `AGENT_KEY` 读写 `{homedir}/AGENTS.md`（系统智能体
/// 自身记忆）。**不是** 选中子智能体那一层的目录：那一层由子树的地址决定，
/// owner 插件在转发时按子树地址重挂 `AGENT_KEY`（子树 ctx 指向自己的地址树）。
/// 宿主与智能体开轮的注入点与「选了哪个智能体」无关——把选中那一层当根会让系统树
/// 去读子智能体的记忆（T39 回归）。
/// `homedir` 取 `SYMBIO_HOMEDIR`，缺省 `~/.symbio`。
pub fn agent_home_root() -> Option<PathBuf> {
    std::env::var("SYMBIO_HOMEDIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".symbio"))
        })
}

#[cfg(test)]
#[path = "scope.test.rs"]
mod tests;
