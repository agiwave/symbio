//! 内存型集中实现——**一个条目 = 内存里一条记录**，不落盘
//!
//! 存在的理由：**清单的真相源不止磁盘一种**。规范 §13.4 早就点明了这条差异——
//! 「model 的列表来自内存」。旧写法是每个插件自己拿 `RwLock<HashMap<..>>` 再手写
//! 一遍列 / 读 / 写 / 删 / 广播；本型把这份 plumbing 收进来，语义与磁盘两型
//! **完全同构**（同一套 vdfs 动作、同一条 `vdfs_notify_change` 广播频道），
//! 因此消费者分不清也不必分清条目住在哪儿。
//!
//! 典型用法：
//!
//! - **内存清单**：运行期注册表直接作为挂载点内容（无 IO、无漂移）；
//! - **磁盘镜像**：启动时 `DirVdfs` /
//!   `SingleFileVdfs` 灌入，写盘成功后回灌
//!   ——列表读走内存，落盘走另一型。

use super::entry;
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};
use symbio_platform::kernel::plugin::error::{lock_read, lock_write};
use symbio_platform::kernel::vdfs::{VdfsAccess, VdfsError, VdfsResult};
use symbio_platform::sdk::clock::clock_now_ms;
use symbio_platform::sdk::vdfs::changes::vdfs_notify_change;
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    respond, respond_empty, ActionRequest, Plugin, PluginError, PluginInvokeRequest,
    PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta, PluginPayload, VdfsContent, VdfsItem,
    VdfsNode,
};
use symbio_plugin_api::{vdfs_export, vdfs_import, vdfs_test};

/// 一条内存条目
#[derive(Debug, Clone)]
struct MemEntry {
    text: String,
    updated_at: i64,
}

/// 内存型条目存储（同时是一个可直接挂载的 `Plugin`，vdfs 动作走 route 分发）
///
/// 克隆是**浅克隆**（同一张表）——与磁盘两型「多处构造、指向同一目录」的
/// 语义对齐：provider 会被每次 `traverse` 重新构造一份，共享同一份状态才能
/// 让订阅与投递天然配对。
#[derive(Debug, Clone)]
pub struct MemoryVdfs {
    kind: String,
    label: String,
    entries: Arc<RwLock<BTreeMap<String, MemEntry>>>,
}

impl MemoryVdfs {
    /// 建一个内存型挂载底座；`kind` = vdfs 子目录名 = 广播频道键
    pub fn new(kind: impl Into<String>) -> Self {
        let kind = kind.into();
        let label = kind.clone();
        Self {
            kind,
            label,
            entries: Arc::new(RwLock::new(BTreeMap::new())),
        }
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// 条目 id 清单（按名升序——`BTreeMap` 天然有序）
    pub fn ids(&self) -> Vec<String> {
        lock_read(&self.entries).keys().cloned().collect()
    }

    /// 条目原文（不存在 → `None`）
    pub fn get(&self, id: &str) -> Option<String> {
        lock_read(&self.entries).get(id).map(|e| e.text.clone())
    }

    /// 条目写入时间（Unix 毫秒；不存在 → `None`）
    pub fn updated_at(&self, id: &str) -> Option<i64> {
        lock_read(&self.entries).get(id).map(|e| e.updated_at)
    }

    /// 写条目（新建或覆盖）+ 变更广播；返回是否为**新建**
    pub fn set(&self, id: &str, text: impl Into<String>) -> bool {
        let created = {
            let mut table = lock_write(&self.entries);
            created_of(
                &mut table,
                id,
                MemEntry {
                    text: text.into(),
                    updated_at: clock_now_ms(),
                },
            )
        };
        vdfs_notify_change(&entry::entry_adr(&self.kind, id));
        created
    }

    /// 整表替换（静默）——启动时从磁盘镜像一份清单的标准动作
    ///
    /// 没有磁盘时间戳时按当前时刻算；要**保留**条目的更新时间（清单镜像）用
    /// [`Self::replace_all_stamped`]，否则整份清单会显示成「刚刚」。
    pub fn replace_all(&self, items: impl IntoIterator<Item = (String, String)>) {
        self.replace_all_stamped(items.into_iter().map(|(id, text)| (id, text, None)));
    }

    /// 整表替换（静默），逐条带**来源时间戳**（Unix 秒或毫秒，原样存）。
    ///
    /// 从磁盘镜像清单时用本方法：条目的「更新时间」属于那条资源，不属于进程。
    /// 传 `None` 的条目回退到当前时刻（例如本地刚生成的、还没有文件时间戳的条目）。
    pub fn replace_all_stamped(
        &self,
        items: impl IntoIterator<Item = (String, String, Option<i64>)>,
    ) {
        let mut table = BTreeMap::new();
        let now = clock_now_ms();
        for (id, text, updated_at) in items {
            table.insert(
                id,
                MemEntry {
                    text,
                    updated_at: updated_at.unwrap_or(now),
                },
            );
        }
        *lock_write(&self.entries) = table;
    }

    /// 删除条目 + 变更广播（不存在 = `false`，不报错）
    pub fn remove(&self, id: &str) -> bool {
        let removed = lock_write(&self.entries).remove(id).is_some();
        if removed {
            vdfs_notify_change(&entry::entry_adr(&self.kind, id));
        }
        removed
    }

    /// 路径末段 → 条目 id（剥呈现扩展名，与磁盘两型同一规则）
    pub fn id_of(&self, path: &str) -> String {
        super::entry::id_of(path, &self.kind)
    }
}

/// 插入并回答「是否为新建」
fn created_of(table: &mut BTreeMap<String, MemEntry>, id: &str, e: MemEntry) -> bool {
    table.insert(id.to_string(), e).is_none()
}

// ==================== vdfs 动作分支（route 分发的实现体） ====================

impl MemoryVdfs {
    /// 列 `path` 目录的直接子节点（内存条目是叶子，只有根可列；地址由分发层回填）
    fn list_nodes(&self, path: &str) -> VdfsResult<Vec<VdfsItem>> {
        if !path.is_empty() {
            return Err(VdfsError::not_found(format!(
                "内存条目是叶子，没有子项：{path}"
            )));
        }
        let table = lock_read(&self.entries);
        Ok(table
            .iter()
            .map(|(id, e)| {
                let mut n = VdfsNode::file(id.clone(), id.clone(), VdfsAccess::READ_WRITE)
                    .with_seg(self.kind.clone());
                n.size = Some(e.text.len() as u64);
                n.updated_at = Some(e.updated_at);
                VdfsItem::new(n)
            })
            .collect())
    }

    /// 读 `path` 节点的元数据
    fn stat_node(&self, path: &str) -> VdfsResult<VdfsNode> {
        if path.is_empty() {
            // 自身根：名字留空——provider 不知道自己的挂载名，由使用方回填
            return Ok(VdfsNode::dir("", self.label.clone(), VdfsAccess::LIST));
        }
        let id = self.id_of(path);
        let table = lock_read(&self.entries);
        let e = table
            .get(&id)
            .ok_or_else(|| VdfsError::NotFound(format!("未找到条目「{id}」")))?;
        let mut n =
            VdfsNode::file(id.clone(), id, VdfsAccess::READ_WRITE).with_seg(self.kind.clone());
        n.size = Some(e.text.len() as u64);
        n.updated_at = Some(e.updated_at);
        Ok(n)
    }

    /// 读 `path` 节点的内容
    fn read_content(&self, path: &str) -> VdfsResult<VdfsContent> {
        if path.is_empty() {
            return Err(VdfsError::invalid("该路径是目录，不可读取内容"));
        }
        let id = self.id_of(path);
        self.get(&id)
            .map(VdfsContent::text)
            .ok_or_else(|| VdfsError::NotFound(format!("未找到条目「{id}」")))
    }

    /// 写 `path` 节点 + 变更广播
    fn write_content(&self, path: &str, content: &VdfsContent) -> VdfsResult<vdfs_write::Response> {
        if path.is_empty() {
            return Err(VdfsError::invalid("内存条目只能写到条目地址上"));
        }
        if content.is_dir_write() {
            return Err(VdfsError::invalid(
                "内存型存储没有目录，不能按 kind=dir 写入",
            ));
        }
        if content.binary {
            return Err(VdfsError::invalid("内存型条目不支持整包导入"));
        }
        let id = self.id_of(path);
        let created = self.set(&id, content.as_text().unwrap_or_default());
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
    fn inspect(&self, path: &str, req: &vdfs_read::Request) -> VdfsResult<vdfs_read::Response> {
        let node = self.stat_node(path)?;
        let caps = node.access;
        let mut out = vdfs_read::Response::at(path, node);
        if req.wants(vdfs_read::Face::Children, caps) {
            out.children = Some(vdfs_read::Children::of(self.list_nodes(path)?));
        }
        if req.wants(vdfs_read::Face::Body, caps) {
            out.body = Some(vdfs_read::Body::of(self.read_content(path)?));
        }
        Ok(out)
    }

    fn delete_node(&self, path: &str) -> VdfsResult<()> {
        if path.is_empty() {
            return Err(VdfsError::Forbidden("不可删除挂载根".to_string()));
        }
        let id = self.id_of(path);
        if !self.remove(&id) {
            return Err(VdfsError::NotFound(format!("未找到条目「{id}」")));
        }
        Ok(())
    }
}

/// 自述（标题 / 图标 / 根访问位）已并入 PluginMeta，由持有方在 `Plugin::meta()` 提供。
#[async_trait]
impl Plugin for MemoryVdfs {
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
                respond(&self.inspect(addr, &req)?)
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                let req: vdfs_write::Request = ctx.payload()?;
                respond(&self.write_content(addr, &req.content)?)
            }
            Some(vdfs_delete::Request::ACTION_KEY) => {
                self.delete_node(addr)?;
                respond_empty()
            }
            // 内存条目是叶子：没有节点动作
            Some(vdfs_export::Request::ACTION_KEY)
            | Some(vdfs_import::Request::ACTION_KEY)
            | Some(vdfs_test::Request::ACTION_KEY) => Err(VdfsError::NotImplemented.into()),
            other => Err(PluginError::NotFound(format!(
                "内存型存储不支持的动作：{other:?}（地址 `{addr}`）"
            ))),
        }
    }
}

#[cfg(test)]
#[path = "memory.test.rs"]
mod tests;
