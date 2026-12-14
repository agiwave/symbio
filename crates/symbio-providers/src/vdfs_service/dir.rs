//! 目录型集中实现——**一个条目 = 一个可下钻的目录**
//!
//! 磁盘布局与单文件型一致（`<homedir>/plugins/<category>/<id>/<manifest>`），
//! 拓扑上的区别是**这一型把条目内部也放进地址空间**：
//!
//! ```text
//! <根>/skill            条目清单（每个条目一个目录节点）
//! <根>/skill/demo       条目内部（SKILL.md / scripts/… 原样可浏览）
//! <根>/skill/demo/SKILL.md
//! ```
//!
//! 条目内容仍由**主文件**承载（`read(<id>)` = 读 `<id>/<manifest>`）——主文件名
//! 是构造时**声明**的，不是机制去看目录里有什么猜出来的。
//!
//! 适用：一个资源就是一包文件的场景——Skill（`SKILL.md` + `scripts/`）、
//! MCP Server（`server.json` + 附属文件）。

use super::entry;
use async_trait::async_trait;
use std::path::PathBuf;
use std::sync::Arc;
use symbio_platform::kernel::vdfs::{
    vdfs_has_parent_segment, VdfsAccess, VdfsContent, VdfsError, VdfsNode, VdfsResult,
};
use symbio_platform::sdk::vdfs::changes::vdfs_notify_change;
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    respond, respond_empty, ActionRequest, Plugin, PluginError, PluginInvokeRequest,
    PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta, PluginPayload, VdfsItem,
};
use symbio_plugin_api::{vdfs_export, vdfs_import, vdfs_test};

/// 列目录上限（与物理层同一口径，避免超大目录打爆响应）
const MAX_LIST_ENTRIES: usize = 2000;

/// 目录型条目存储（同时是一个可直接挂载的 `Plugin`，vdfs 动作走 route 分发）
#[derive(Debug, Clone)]
pub struct DirVdfs {
    /// 变更广播频道键 = vdfs 子目录名（约定 = 插件名）
    kind: String,
    /// 类别根目录
    base: PathBuf,
    /// 条目主文件名（`SKILL.md` / `server.json`）
    manifest: String,
    /// 挂载根的展示标题
    label: String,
}

impl DirVdfs {
    /// 显式指定类别根
    ///
    /// 根**必须由调用方给**（生产上就是插件自己的目录，来自父插件经 `PLUGIN_DIR`
    /// 传下的 `PluginDir`）。早先这里有 `for_category(kind)` 按插件名反推落位，
    /// 那是让插件猜自己被放在哪，已去掉。
    pub fn at(
        base: impl Into<PathBuf>,
        kind: impl Into<String>,
        manifest: impl Into<String>,
    ) -> Self {
        let kind = kind.into();
        Self {
            label: kind.clone(),
            kind,
            base: base.into(),
            manifest: manifest.into(),
        }
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// 条目目录（`<base>/<id>`）
    pub fn entry_dir(&self, id: &str) -> PathBuf {
        entry::entry_dir(&self.base, id)
    }

    /// 条目内某个文件的绝对路径
    pub fn inner_path(&self, id: &str, rel: &str) -> PathBuf {
        self.entry_dir(id).join(rel)
    }

    /// 条目内相对路径 → 绝对路径，**并校验它不逃出条目目录**。
    ///
    /// `inner_path` 是裸拼接口径：条目 id 由
    /// `safe_segment` 保证安全，但 `rel` 此前**未经任何
    /// 校验**。虚拟地址只以 `/` 分段，因此合法的 `rel` 必须既不含 `..` 段
    /// （`\` 也是分隔符，见 [`vdfs_has_parent_segment`]），也不含 `\`——否则
    /// Windows 会把 `demo/..\..\escaped.txt` 解析到条目目录之外，而
    /// `remove_inner` 用的是 `remove_dir_all`。
    ///
    /// 这是**纵深防御**：访问层的 `crates/symbio-plugin-vdfs/src/fs.rs::normalize_addr` 已拦一道，
    /// 但 provider 可能经其它访问路径被复用（解包、直接构造），不能假设上游
    /// 一定校验过。
    async fn checked_inner(&self, id: &str, rel: &str) -> VdfsResult<PathBuf> {
        if vdfs_has_parent_segment(rel) || rel.contains('\\') || rel.starts_with('/') {
            return Err(VdfsError::invalid(format!(
                "条目内路径不允许向上穿越、含反斜杠或绝对路径：{rel}"
            )));
        }
        entry::checked_inner_path(&self.base, id, rel).await
    }

    // ==================== 条目级原语 ====================

    /// 条目清单（每个条目取其主文件；读失败降级不阻断列表）
    pub async fn entries(&self) -> VdfsResult<Vec<entry::Entry>> {
        let _guard = entry::mutation_guard(&self.base).await;
        let ids = entry::list_entry_ids(&self.base).await?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            out.push(entry::read_entry_tolerant_locked(&self.base, &id, &self.manifest).await);
        }
        Ok(out)
    }

    /// 单个条目（主文件必须存在，否则 `NotFound`）
    pub async fn entry(&self, id: &str) -> VdfsResult<entry::Entry> {
        entry::read_entry(&self.base, id, &self.manifest).await
    }

    /// 条目主文件原文
    pub async fn read_text(&self, id: &str) -> VdfsResult<String> {
        Ok(self.entry(id).await?.raw.unwrap_or_default())
    }

    /// 写条目主文件（原子落盘）+ 变更广播；返回是否为**新建**
    pub async fn write_text(&self, id: &str, text: &str) -> VdfsResult<bool> {
        let created = entry::write_entry(&self.base, id, &self.manifest, text).await?;
        self.announce(id, created);
        Ok(created)
    }

    /// 写 JSON 主文件（`to_string_pretty`）+ 变更广播
    ///
    /// 主文件不是 JSON 的资源（如 `SKILL.md` 是 Markdown）必须用
    /// `write_text`：把纯文本包成 JSON 值会写上引号、
    /// 并把换行转义成字面 `\n`，文件被静默写坏而写入报成功。
    pub async fn write_json(&self, id: &str, value: &serde_json::Value) -> VdfsResult<bool> {
        let text = serde_json::to_string_pretty(value)
            .map_err(|e| VdfsError::internal(format!("序列化主文件失败：{e}")))?;
        self.write_text(id, &text).await
    }

    /// 删除条目目录 + 变更广播（磁盘上已无目录时告警而非报错——**幂等**）
    pub async fn remove(&self, id: &str) -> VdfsResult<()> {
        match entry::remove_entry(&self.base, id).await {
            Ok(()) => {}
            Err(VdfsError::NotFound(_)) => {
                symbio_platform::sdk::plugin_warn!(
                    &self.kind,
                    "磁盘上已无条目 {id} 目录，仅清理内存"
                );
            }
            Err(e) => return Err(e),
        }
        vdfs_notify_change(&entry::entry_adr(&self.kind, id));
        Ok(())
    }

    pub fn exists(&self, id: &str) -> bool {
        entry::entry_exists(&self.base, id)
    }

    /// 整包导入（zip）：解到条目目录，**整目录覆盖**
    pub async fn import_pack(&self, id: &str, bytes: &[u8]) -> VdfsResult<bool> {
        let lock = entry::mutation_lock(&self.base);
        let _guard = lock.lock().await;
        entry::validate_base(&self.base).await?;
        let existed = self.exists(id);
        super::pack::extract_pack(&self.entry_dir(id), bytes).await?;
        self.announce(id, !existed);
        Ok(!existed)
    }

    /// 整包导出：条目目录打成 zip（顶层目录名 = id，可原样导回）
    pub async fn export_pack(&self, id: &str) -> VdfsResult<super::pack::VdfsPack> {
        let lock = entry::mutation_lock(&self.base);
        let _guard = lock.lock().await;
        let dir = entry::validate_entry_tree(&self.base, id).await?;
        let bytes = super::pack::zip_dir(&dir, id).map_err(|e| VdfsError::Internal(e.0))?;
        Ok(super::pack::VdfsPack::new(id, &bytes))
    }

    /// 路径 → 条目 id（剥呈现扩展名）
    pub fn id_of(&self, path: &str) -> String {
        entry::id_of(path, &self.kind)
    }

    /// 新建地址 → 整包导入的建议名（再剥 `.zip`）
    pub fn pack_name_of(&self, path: &str) -> String {
        entry::pack_name_of(path, &self.kind)
    }

    /// 条目节点（缺省呈现：目录形态、可下钻，`ext` 由主文件名推导）
    ///
    /// **目录形态不等于没有正文**：目录型条目的正文就是 `<id>/<主文件名>`
    /// （`read_content` 按此解析），所以 `r` 位必须如实给。以前 `read` 是独立动作、
    /// 从不看访问位，这个漏报一直没人发现；合读之后 [`vdfs_read::Request::wants`]
    /// 拿访问位判断给不给 `body`，漏报会直接表现为「正文读不出来」。
    pub fn node_of(&self, e: &entry::Entry) -> VdfsNode {
        let mut n = VdfsNode::dir(e.id.clone(), e.id.clone(), VdfsAccess::dir(true, true));
        n.access.read = true;
        n = n.with_seg(self.kind.clone());
        n.updated_at = e.updated_at;
        n
    }

    // ==================== 条目内部（下钻）原语 ====================

    /// 列条目内部某个目录（`rel` 为空 = 条目根）；目录在前、各自按名升序
    pub async fn list_inner(&self, id: &str, rel: &str) -> VdfsResult<Vec<VdfsNode>> {
        let _guard = entry::mutation_guard(&self.base).await;
        self.list_inner_locked(id, rel).await
    }

    async fn list_inner_locked(&self, id: &str, rel: &str) -> VdfsResult<Vec<VdfsNode>> {
        let target = self.checked_inner(id, rel).await?;
        let mut rd = tokio::fs::read_dir(&target)
            .await
            .map_err(|e| VdfsError::not_found(format!("无法读取目录 {target:?}：{e}")))?;
        let mut nodes: Vec<VdfsNode> = Vec::new();
        while let Some(item) = rd
            .next_entry()
            .await
            .map_err(|e| VdfsError::internal(format!("遍历目录失败：{e}")))?
        {
            let Ok(name) = item.file_name().into_string() else {
                continue; // 非 UTF-8 名称无法在地址空间里表达
            };
            nodes.push(entry::tree_node(&item.path(), &name).await?);
            if nodes.len() >= MAX_LIST_ENTRIES {
                break;
            }
        }
        nodes.sort_by(|a, b| {
            b.is_dir()
                .cmp(&a.is_dir())
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(nodes)
    }

    /// 读条目内部某个文件
    pub async fn read_inner(&self, id: &str, rel: &str) -> VdfsResult<VdfsContent> {
        let _guard = entry::mutation_guard(&self.base).await;
        self.read_inner_locked(id, rel).await
    }

    async fn read_inner_locked(&self, id: &str, rel: &str) -> VdfsResult<VdfsContent> {
        let path = self.checked_inner(id, rel).await?;
        let meta = tokio::fs::symlink_metadata(&path)
            .await
            .map_err(|e| VdfsError::not_found(format!("无法读取 {path:?}：{e}")))?;
        if meta.is_dir() {
            return Err(VdfsError::Forbidden(format!(
                "目录不可读：{path:?}（请列出它的子项）"
            )));
        }
        if !meta.is_file() {
            return Err(VdfsError::Forbidden(format!(
                "拒绝读取非普通文件：{path:?}"
            )));
        }
        match tokio::fs::read_to_string(&path).await {
            // `VdfsContent::text` 已按正文长度填好 size
            Ok(text) => Ok(VdfsContent::text(text)),
            Err(_) => {
                let bytes = tokio::fs::read(&path)
                    .await
                    .map_err(|e| VdfsError::internal(format!("读取文件失败：{e}")))?;
                Ok(VdfsContent::binary(
                    super::pack::encode_b64(&bytes),
                    bytes.len() as u64,
                ))
            }
        }
    }

    /// 写条目内部某个文件（父目录自动创建）+ 变更广播
    pub async fn write_inner(&self, id: &str, rel: &str, text: &str) -> VdfsResult<bool> {
        if rel.is_empty() {
            return self.write_text(id, text).await;
        }
        let _guard = entry::mutation_guard(&self.base).await;
        entry::validate_base(&self.base).await?;
        let dir = self.entry_dir(id);
        if !self.exists(id) {
            tokio::fs::create_dir_all(&dir)
                .await
                .map_err(|e| VdfsError::internal(format!("创建条目失败：{e}")))?;
        }
        let path = self.checked_inner(id, rel).await?;
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| VdfsError::internal(format!("创建目录失败：{e}")))?;
        }
        let path = self.checked_inner(id, rel).await?;
        let created = entry::write_file_atomic(&path, text, "条目内文件").await?;
        self.announce(id, created);
        Ok(created)
    }

    /// 建条目（空目录）；已存在报冲突
    pub async fn mkdir_entry(&self, id: &str) -> VdfsResult<()> {
        let _guard = entry::mutation_guard(&self.base).await;
        entry::validate_base(&self.base).await?;
        if self.exists(id) {
            return Err(VdfsError::Conflict(format!("条目已存在：{id}")));
        }
        tokio::fs::create_dir_all(self.entry_dir(id))
            .await
            .map_err(|e| VdfsError::internal(format!("创建条目失败：{e}")))?;
        entry::checked_inner_path(&self.base, id, "").await?;
        self.announce(id, true);
        Ok(())
    }

    /// 删除条目内部某个文件 / 子目录
    pub async fn remove_inner(&self, id: &str, rel: &str) -> VdfsResult<()> {
        if rel.is_empty() {
            return self.remove(id).await;
        }
        let _guard = entry::mutation_guard(&self.base).await;
        let path = self.checked_inner(id, rel).await?;
        entry::remove_tree_no_follow(&path).await?;
        vdfs_notify_change(&entry::entry_adr(&self.kind, id));
        Ok(())
    }

    fn announce(&self, id: &str, _created: bool) {
        // 信封没有操作枚举：「新建还是更新」不再单独成字段——
        // 消费端回读即得当前状态，不需要为它保留一个分派键。
        vdfs_notify_change(&entry::entry_adr(&self.kind, id));
    }
}

// ==================== vdfs 动作分支（route 分发的实现体） ====================

impl DirVdfs {
    /// 列 `path`：空 = 条目清单，非空 = 条目内部目录（地址由分发层回填，本处留空）
    async fn list_nodes(&self, path: &str) -> VdfsResult<Vec<VdfsItem>> {
        match entry::split_rel(path) {
            None => Ok(self
                .entries()
                .await?
                .iter()
                .map(|e| VdfsItem::new(self.node_of(e)))
                .collect()),
            Some((id, rel)) => {
                let id = self.id_of(id);
                // 条目存在性先校验：不存在的条目应报 NotFound，而不是空目录
                if !self.exists(&id) {
                    return Err(VdfsError::not_found(format!("未找到条目「{id}」")));
                }
                Ok(self
                    .list_inner(&id, rel)
                    .await?
                    .into_iter()
                    .map(VdfsItem::new)
                    .collect())
            }
        }
    }

    /// 读 `path` 节点的元数据
    async fn stat_node(&self, path: &str) -> VdfsResult<VdfsNode> {
        match entry::split_rel(path) {
            // 自身根：名字留空——provider 不知道自己的挂载名，由使用方回填
            None => Ok(VdfsNode::dir("", self.label.clone(), VdfsAccess::LIST)),
            Some((id, "")) => Ok(self.node_of(&self.entry(&self.id_of(id)).await?)),
            Some((id, rel)) => {
                let id = self.id_of(id);
                let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
                let target = self.checked_inner(&id, rel).await?;
                Ok(entry::tree_node(&target, &name).await?)
            }
        }
    }

    /// 读 `path` 节点的内容
    async fn read_content(&self, path: &str) -> VdfsResult<VdfsContent> {
        let (id, rel) = entry::split_rel(path)
            .ok_or_else(|| VdfsError::invalid("该路径是目录，不可读取内容"))?;
        let id = self.id_of(id);
        if rel.is_empty() {
            Ok(VdfsContent::text(self.read_text(&id).await?))
        } else {
            self.read_inner(&id, rel).await
        }
    }

    /// 写 `path` 节点 + 变更广播
    ///
    /// 二进制写入 = 把字节当成一个**整包**解到这个条目上。这是**存储层原语**
    /// 的语义：目录型条目没有「一份内容」可言，写字节就是解包。对外的**入口形态**
    /// 只有详情页的 `import` 动作（owner 插件在 handle_actions 里调 [`Self::import_pack`]）。
    async fn write_content(
        &self,
        path: &str,
        content: &VdfsContent,
    ) -> VdfsResult<vdfs_write::Response> {
        // 建目录与写正文是同一动作的两种载荷（`own` 面的 `kind`）
        if content.is_dir_write() {
            self.mkdir_node(path).await?;
            return Ok(vdfs_write::Response {
                adr: None,
                name: None,
                created: true,
            });
        }
        if content.binary {
            let (id, _) = entry::split_rel(path)
                .ok_or_else(|| VdfsError::invalid("整包只能导入到挂载根下的条目地址"))?;
            let name = self.pack_name_of(id);
            let bytes = super::pack::decode_b64(content.b64.as_deref().unwrap_or_default())
                .map_err(|e| VdfsError::invalid(e.0))?;
            let created = self.import_pack(&name, &bytes).await?;
            return Ok(vdfs_write::Response {
                adr: None,
                name: None,
                created,
            });
        }
        let (id, rel) = entry::split_rel(path)
            .ok_or_else(|| VdfsError::invalid("目录型条目只能写到条目地址上"))?;
        let id = self.id_of(id);
        let created = self
            .write_inner(&id, rel, content.as_text().unwrap_or_default())
            .await?;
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
            out.children = Some(vdfs_read::Children::of(self.list_nodes(path).await?));
        }
        if req.wants(vdfs_read::Face::Body, caps) {
            out.body = Some(vdfs_read::Body::of(self.read_content(path).await?));
        }
        Ok(out)
    }

    async fn delete_node(&self, path: &str, recursive: bool) -> VdfsResult<()> {
        let (id, rel) = entry::split_rel(path)
            .ok_or_else(|| VdfsError::Forbidden("不可删除挂载根".to_string()))?;
        let id = self.id_of(id);
        if rel.is_empty() {
            let _guard = entry::mutation_guard(&self.base).await;
            // 存在性校验：删不存在的条目报 NotFound，而不是静默成功
            entry::read_entry_locked(&self.base, &id, &self.manifest).await?;
            if !recursive {
                let inner = self.list_inner_locked(&id, "").await?;
                if inner.iter().any(|n| n.name != self.manifest) {
                    return Err(VdfsError::invalid(format!(
                        "条目「{id}」内部还有 {count} 个文件，需要 recursive=true",
                        count = inner.len()
                    )));
                }
            }
            entry::remove_entry_locked(&self.base, &id).await?;
            vdfs_notify_change(&entry::entry_adr(&self.kind, &id));
            return Ok(());
        }
        self.remove_inner(&id, rel).await
    }

    /// 在 `path` 处新建目录
    async fn mkdir_node(&self, path: &str) -> VdfsResult<()> {
        let (id, rel) = entry::split_rel(path)
            .ok_or_else(|| VdfsError::invalid("只能在挂载根下新建条目目录"))?;
        let id = self.id_of(id);
        if rel.is_empty() {
            return self.mkdir_entry(&id).await;
        }
        let _guard = entry::mutation_guard(&self.base).await;
        let target = self.checked_inner(&id, rel).await?;
        tokio::fs::create_dir_all(&target)
            .await
            .map_err(|e| VdfsError::internal(format!("创建目录失败：{e}")))?;
        let target = self.checked_inner(&id, rel).await?;
        let meta = tokio::fs::symlink_metadata(&target)
            .await
            .map_err(|e| VdfsError::internal(format!("复验目录失败：{e}")))?;
        if !meta.is_dir() {
            return Err(VdfsError::Forbidden("目录在创建过程中被替换".to_string()));
        }
        vdfs_notify_change(&entry::entry_adr(&self.kind, &id));
        Ok(())
    }
}

/// 目录型是一个**完整的** vdfs 动作处理方：条目内部天然就是真实文件，
/// 无呈现差异的资源可以直接把它当挂载后端（LLM 侧即可整树浏览）。
///
/// 自述（标题 / 图标 / 根访问位 / 根可新建类型）已并入 PluginMeta，
/// 由持有本 store 的插件在 `Plugin::meta()` 中提供。
#[async_trait]
impl Plugin for DirVdfs {
    fn meta(&self) -> PluginMeta {
        PluginMeta::new(self.kind.clone(), self.label.clone()).with_root_access(VdfsAccess::LIST)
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
            // 节点动作是 owner 插件的自持动词（如 export / import），本存储不接
            Some(vdfs_export::Request::ACTION_KEY)
            | Some(vdfs_import::Request::ACTION_KEY)
            | Some(vdfs_test::Request::ACTION_KEY) => Err(VdfsError::NotImplemented.into()),
            other => Err(PluginError::NotFound(format!(
                "目录型存储不支持的动作：{other:?}（地址 `{addr}`）"
            ))),
        }
    }
}

#[cfg(test)]
#[path = "dir.test.rs"]
mod tests;
