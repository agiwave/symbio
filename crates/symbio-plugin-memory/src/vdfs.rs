//! VDFS 挂载点（`<根>/memory`）—— 本插件**在 route 上应答 vdfs 动作**。
//!
//! ## 挂载根有三份记忆
//!
//! ```text
//! <根>/memory/MEMORY.md      智能体自身的记忆（rw；物理文件 = {agent_dir}/MEMORY.md）
//! <根>/memory/WORKSPACE.md   工作区记忆（rw；物理文件 = {work_dir}/MEMORY.md）
//! <根>/memory/AGENT.md     会话记忆（rw；物理文件 = {agent_dir}/MEMORY.md）
//! ```
//!
//! 三者的作用域分别来自装配位置、`ctx[WORKDIR]` 与 `ctx[AGENT_KEY]`，
//! 物理文件名统一 `MEMORY.md`机制一致、可预测。挂载名则各自点明作用域，
//! 列表里不会撞名。三者都归本插件——稳定指令 `AGENTS.md` 归 `setting`，与本挂载点
//! 无关。智能体 / 工作区两份地址不随会话变；会话那份跟着当前会话的作用域走。
//!
//! 根下**只列记忆文件**：插件配置文档（`PLUGIN.yml`）不并列——它与其它插件同一
//! 口径，进设置走 `CONFIGURABLE_VISITOR` 那条通道；但按**真实文件名**仍然可达
//! （`stat` / `read` / `write` 都认 `PLUGIN.yml`），隐藏的是「列表里的位置」，
//! 不是可达性。
//!
//! ## 挂载点标了 `hidden`：入口在设置页
//!
//! 记忆没有「列表内容」：用户要改的是闸门，不是浏览一个资源集合。
//! 因此本挂载点（[`MemoryPlugin::metadata`]）声明 `hidden`，不进左侧主导航；
//! 入口是设置页（`plugin_manager` 的 memory 条目）。地址本身照常可用——模型与
//! 深链仍走 `<根>/memory/MEMORY.md`。
//!
//! 设置页编辑的只是 `PLUGIN.yml` 这份配置文档（三层的开关与闸门）；**记忆正文不在
//! 配置里**，一律经 `<根>/memory/MEMORY.md` / `WORKSPACE.md` / `AGENT.md` 读写。
//! 稳定指令 `AGENTS.md` 归 `setting` 插件，与本挂载点无关。
//!
//! ## 节点的形状由共享实现产出
//!
//! `list` 与 `stat` 共用 [`MemoryFile::node`] 这一份形状（名称 / 标题 / kind /
//! 大小 / mtime / 描述），因此两条链路不会分叉——从前「列表里的和点开的不是同一个
//! 东西」这类 bug 在类型上就写不出来。
//!
//! ## 无工作区时工作区条目缺席
//!
//! `ctx[WORKDIR]` 缺失 / 为空 = 没有工作区 → 列表里**没有** `WORKSPACE.md`，
//! 对它的 `stat` 如实 NotFound。「没有工作区」是正常状态，不是故障。
//!
//! ## 为什么删不掉
//!
//! 记忆是**累积型**资源：`delete` 一次就抹掉全部长期事实，而抹掉之后没有任何东西
//! 能把它找回来。要清空就写入空内容——那是一次可读、可审、可撤销（有版本控制时）
//! 的显式动作。因此 `delete` 对两份记忆都明确拒绝，而不是「允许但危险」。
//! （这条与 agent 的记忆层**完全一致**，是共享实现级的约定。）

use super::memory::{self, MEMORY_FILE, PLUGIN_TITLE};
use super::plugin::MemoryPlugin;
use super::workspace::{self, MOUNT_FILE as WORKSPACE_FILE, SEGMENT_TITLE as WORKSPACE_LABEL};
use crate::memory_file::MemoryFile;
use crate::PLUGIN_ID_MEMORY;
use std::sync::Arc;
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_unwatch;
use symbio_plugin_api::vdfs_watch;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    respond, respond_empty, vdfs_notify_change, vdfs_unwatch_changes, vdfs_watch_changes,
    ActionRequest, PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse,
    PluginPayload, VdfsAccess, VdfsCaller, VdfsChange, VdfsChangeSink, VdfsContent, VdfsError,
    VdfsItem, VdfsNode, PLUGIN_FILE, VDFS_CALLER, VDFS_SINK,
};

const LABEL: &str = PLUGIN_TITLE;

/// 智能体记忆 → 节点（`list` 与 `stat` 共用同一份形状，两条链路不会分叉）
async fn agent_memory_node(store: &MemoryFile) -> VdfsNode {
    store.node(&memory::node_spec()).await
}

/// 工作区记忆 → 节点（同上，节点名 = 挂载名 `WORKSPACE.md`）
async fn workspace_memory_node(store: &MemoryFile) -> VdfsNode {
    store.node(&workspace::node_spec()).await
}

impl MemoryPlugin {
    /// 动作分发：按动作标识（`ctx.payload_key()`）分派，`path` 是地址参数。
    ///
    /// `path` 是**子树内相对地址**（`""` = 插件根），与旧 provider dispatch 的
    /// path 语义一致；动作与负载在 ctx 上（契约请求 / 动作标识，见
    /// [`ActionRequest`]）。各分支与旧 `VdfsProvider::dispatch` 逐分支一致。
    pub(crate) async fn handle_actions(
        &self,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let agent = self.store(ctx).await;
        let ws = self.workspace_store_of(ctx).await;
        match ctx.payload_key().as_deref() {
            Some(vdfs_list::Request::ACTION_KEY) => {
                if !path.is_empty() {
                    return Err(
                        VdfsError::not_found(format!("{LABEL}根下没有子目录：{path}")).into(),
                    );
                }
                // 智能体记忆恒在（装配作用域）；另两腿有作用域才列
                let mut items = vec![VdfsItem::new(agent_memory_node(&agent).await)];
                if ws.has_scope() {
                    items.push(VdfsItem::new(workspace_memory_node(&ws).await));
                }
                respond(&items)
            }
            Some(vdfs_stat::ACTION_KEY) => match path {
                // 自身根：**名字留空**——provider 不知道自己的挂载名，由使用方回填
                "" => respond(&VdfsNode::dir("", LABEL, VdfsAccess::LIST_TRAVERSE)),
                MEMORY_FILE => respond(&agent_memory_node(&agent).await),
                WORKSPACE_FILE => {
                    if !ws.has_scope() {
                        return Err(VdfsError::not_found(format!(
                            "{WORKSPACE_LABEL}不可用：当前没有工作区"
                        ))
                        .into());
                    }
                    respond(&workspace_memory_node(&ws).await)
                }
                // 配置文档按真实文件名可达（列表里不并列，见模块文档）
                PLUGIN_FILE => respond(&self.config_file().node()),
                other => Err(VdfsError::not_found(format!("未知路径：{other}")).into()),
            },
            Some(vdfs_read::ACTION_KEY) => match path {
                MEMORY_FILE => {
                    let text = agent.read().await.map_err(VdfsError::internal)?;
                    respond(&VdfsContent::text(text))
                }
                WORKSPACE_FILE => {
                    let text = ws.read().await.map_err(VdfsError::internal)?;
                    respond(&VdfsContent::text(text))
                }
                // 配置文档（设置页只存三层开关与闸门；记忆正文经各自的 MEMORY.md 读写）
                PLUGIN_FILE => {
                    let content = self.config_file().read(self.config_slot()).await?;
                    respond(&content)
                }
                other => Err(VdfsError::not_found(format!("未知路径：{other}")).into()),
            },
            Some(vdfs_write::Request::ACTION_KEY) => {
                let req: vdfs_write::Request = ctx.payload()?;
                let content = &req.content;
                match path {
                    MEMORY_FILE => {
                        if content.binary {
                            return Err(VdfsError::invalid(
                                "智能体记忆是文本文件，不接受二进制内容",
                            )
                            .into());
                        }
                        let text = content.text.as_deref().unwrap_or_default();
                        let existed = agent.exists().await;
                        // 容量闸门在共享实现里（`MemoryFile::write`）——本插件不重复实现
                        agent.write(text).await.map_err(VdfsError::invalid)?;
                        vdfs_notify_change(PLUGIN_ID_MEMORY, MEMORY_FILE);
                        respond(&vdfs_write::Response {
                            adr: None,
                            name: None,
                            created: !existed,
                        })
                    }
                    WORKSPACE_FILE => {
                        if content.binary {
                            return Err(VdfsError::invalid(
                                "工作区记忆是文本文件，不接受二进制内容",
                            )
                            .into());
                        }
                        let text = content.text.as_deref().unwrap_or_default();
                        let existed = ws.exists().await;
                        // 容量闸门在共享实现里（`MemoryFile::write`）——本插件不重复实现
                        ws.write(text).await.map_err(VdfsError::invalid)?;
                        vdfs_notify_change(PLUGIN_ID_MEMORY, WORKSPACE_FILE);
                        respond(&vdfs_write::Response {
                            adr: None,
                            name: None,
                            created: !existed,
                        })
                    }
                    // 配置文档（只存三层开关与闸门；记忆正文经各自的 MEMORY.md 读写）
                    PLUGIN_FILE => {
                        if ctx.get(VDFS_CALLER) != Some(VdfsCaller::Manager) {
                            return Err(VdfsError::Forbidden(
                                "只有管理界面可以修改记忆配置".into(),
                            )
                            .into());
                        }
                        let resp = self
                            .config_file()
                            .apply(self.config_slot(), content)
                            .await?;
                        respond(&resp)
                    }
                    other => Err(VdfsError::not_found(format!("未知路径：{other}")).into()),
                }
            }
            // 记忆**不可删除**（见模块文档）：要清空就写入空内容
            Some(vdfs_delete::Request::ACTION_KEY) => {
                if path.is_empty() {
                    return Err(VdfsError::Forbidden(format!("不可删除挂载点：{path}")).into());
                }
                Err(VdfsError::Forbidden(format!(
                    "{LABEL}不可删除（删除即丢失全部长期记忆）。\
                     如需清空，请向 `{MEMORY_FILE}` / `{WORKSPACE_FILE}` 写入空内容。"
                ))
                .into())
            }
            Some(vdfs_watch::ACTION_KEY) => {
                // sink 缺席即静默：没有编排方时订阅照记（空壳 sink，投递无出口）
                let sink: VdfsChangeSink = ctx
                    .get(VDFS_SINK)
                    .unwrap_or_else(|| Arc::new(|_: VdfsChange| {}) as VdfsChangeSink);
                vdfs_watch_changes(PLUGIN_ID_MEMORY, path, sink).await?;
                respond_empty()
            }
            Some(vdfs_unwatch::ACTION_KEY) => {
                vdfs_unwatch_changes(PLUGIN_ID_MEMORY, path).await?;
                respond_empty()
            }
            // mkdir / action 等动作对本挂载点无意义（与旧 dispatch 的兜底分支一致）
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}

#[cfg(test)]
#[path = "vdfs.test.rs"]
mod tests;
