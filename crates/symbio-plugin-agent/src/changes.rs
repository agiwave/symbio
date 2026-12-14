//! `agent/changes` —— 本智能体「改过哪些文件」的只读出口。
//!
//! ## 它是一条投影的出口，不是新事实族
//!
//! 变更账由本插件的投影 `projections::changes::workdir_changes` 从 `artifact.added` 折出（写侧为什么
//! 不该另立 `file.*` 见该投影的模块文档）。本文件只做两件事：**取数**（本智能体快照）
//! 与**排版**（相对路径 → VDFS 地址 + 判别词 + 文案）。它不解析工具参数、不判
//! 「哪些工具算写」——那些口径只在投影里。
//!
//! ## 为什么行是呈现就绪的
//!
//! 前端需要的三件事在这里一次给全：`address`（**相对智能体容器**的地址
//! `workdir/<path>`，与智能体自己的地址拼成完整数据地址）、`label`（展示文案）、
//! `op`（判别词，给样式 / 测试用，**不是**让前端自己翻译成文案）。让前端认识
//! `vdfs_write` / `vdfs_edit` 这些名字，等于把「哪些工具算写」在两端各放一份
//! 判据，迟早分叉——前端只认这份描述。
//!
//! 为什么不带智能体 id：智能体挂在哪个空间（根 / 子智能体子树）只有**调用方**的
//! 地址知道（`<挂载目录>/<id>` 是前端已有的身份），出口只该给「智能体内部的那一段」，
//! 拼完整地址是地址代数的事，不是再抄一遍 id。
//!
//! ## 边界
//!
//! 面只覆盖智能体写族工具的**成功**调用。用户编辑器保存、shell / MCP / 其它进程
//! 的写入没有可溯源的轮归属，留在实时面（`FsWatcher` → `VdfsChange`），不入这条账。
//! 清单也不承诺重建旧内容：打开的是**当前**文件。
//!
//! ## 读侧闸
//!
//! 与 `agent/stats` 同一道：声明了读方身份且看不到本智能体内容 ⇒ **空清单**
//! （`readable: false` + 空行 = 有源但不给你看，不是「没改过」）。
//!
//! : ../../../../docs/003-design/001-核心架构.md "DE-001-核心架构"

use crate::declarations::MESSAGE_VOCAB;
use std::sync::Arc;

use serde::Serialize;

use symbio_platform::kernel::event::Event;
use symbio_platform::kernel::plugin::{
    PluginError, PluginInvokeRequest, PluginInvokeResponse, PluginPayload,
};
use symbio_platform::sdk::authz::content_visible;

use crate::projections::changes::workdir_changes;
use symbio_plugin_api::effects::FileOp;

use super::plugin::AgentPlugin;
use super::route_guard::{require_sid, viewer_of};
use super::stats_reading::content_scope_of;
use super::workdir::SEG_WORKDIR;

/// 一行变更：**呈现就绪**（前端只排版，不判读）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct ChangeRow {
    /// 工作目录内的相对路径（`/` 分隔）。
    pub path: String,
    /// **相对智能体容器**的 VDFS 地址（`workdir/<path>`）；与智能体地址拼成完整地址。
    pub address: String,
    /// 判别词（`write` / `edit` / `delete` / `mkdir`）。
    pub op: &'static str,
    /// 展示文案（动作的人话，前端不认 [`Self::op`]）。
    pub label: &'static str,
    /// 本智能体对它成功写入的次数。
    pub changes: u64,
}

/// 智能体变更清单：最近改过的在前。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct AgentChanges {
    pub agent_adr: String,
    /// 事实源在不在；`false` = 这个智能体还没跑过一轮（有据的空，不是错误）。
    pub has_wal: bool,
    /// 读方有权看这份清单。`false` + 空行 = 有源但不给看，与「没改过」分开。
    pub readable: bool,
    pub rows: Vec<ChangeRow>,
}

/// 读一份智能体事实源，出变更清单（纯函数：不碰存储、不拼路径）。
pub(crate) fn read_changes(
    agent_id: &str,
    snapshot: Option<Vec<Event>>,
    viewer: Option<&str>,
) -> AgentChanges {
    let has_wal = snapshot.is_some();
    let snapshot = snapshot.unwrap_or_default();
    let may_read = match viewer {
        None => true,
        Some(principal) => content_visible(content_scope_of(&snapshot), principal),
    };
    let rows = if may_read {
        workdir_changes(MESSAGE_VOCAB)
            .read_all(&snapshot)
            .value
            .into_iter()
            .map(|c| ChangeRow {
                address: format!("{SEG_WORKDIR}/{}", c.path),
                path: c.path,
                op: c.op.as_str(),
                label: op_label(c.op),
                changes: c.changes,
            })
            .collect()
    } else {
        Vec::new()
    };
    AgentChanges {
        agent_adr: crate::identity::agent_adr(agent_id),
        has_wal,
        readable: may_read,
        rows,
    }
}

/// 动作的展示文案——业务词汇只在这一处。
fn op_label(op: FileOp) -> &'static str {
    match op {
        FileOp::Write => "写入",
        FileOp::Edit => "编辑",
        FileOp::Delete => "删除",
        FileOp::Mkdir => "新建目录",
    }
}

impl AgentPlugin {
    pub(crate) async fn handle_changes(
        &self,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let aid = require_sid(&ctx, "agent.changes")?;
        // 载荷 = 读方身份声明（可选）；带了却解析不出 ⇒ 拒绝（fail-closed），
        // 与 `agent/stats` 同判据。
        let viewer: Option<String> = viewer_of(&ctx, "agent.changes")?;
        // 纯读数口：只读快照，不持有写者令牌（智能体 worker 才有资格写 WAL）。
        let snapshot = self
            .get_store()
            .await?
            .read_events_opt(&aid)
            .map_err(PluginError::InternalError)?;
        let changes = read_changes(&aid, snapshot, viewer.as_deref());
        Ok(PluginPayload::new(&changes))
    }
}

#[cfg(test)]
#[path = "changes.test.rs"]
mod tests;
