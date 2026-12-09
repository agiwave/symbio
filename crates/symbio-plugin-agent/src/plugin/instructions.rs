//! 三级 `AGENTS.md` 的**读取与回落注入** —— 开轮装配时并入系统提示词的**唯一**人格段。
//!
//! ## 为什么是「三级一个文件」而不是三套机制
//!
//! 系统提示词曾有三份来源：插件级默认（配置字段）、智能体级（metadata 字段）、
//! 指令文件（AGENTS.md）。三者都在回答「这个智能体是谁、怎么说话」，设计重复。
//! 现在收敛为**一个文件、三级回落**：
//!
//! | 级 | 文件位置 | 角色 |
//! |---|---|---|
//! | 工作区 | `{workdir}/AGENTS.md` | 最贴近上下文，**优先覆盖** |
//! | 智能体 | `{agentdir}/AGENTS.md` | 这个智能体的人设（定义页 textarea 写它） |
//! | 插件 | `{插件目录}/AGENTS.md` | 部署期**兜底默认**人格 |
//!
//! 回落顺序固定为 **工作区 > 智能体 > 插件**：就近优先（行业惯例，AGENTS.md /
//! CLAUDE.md 同款），插件级只在上面两级都没有内容时兜底。**至多注入一段**——
//! 三级不会同时进上下文。
//!
//! ## 与记忆（`memory` 的 `MEMORY.md`）语义隔离
//!
//! AGENTS.md 是**稳定指令 / 人格**（"我是谁、我怎么做事"），一般不修改；三层记忆
//! 是**动态事实**（"我记得什么"），模型可读写、可叠加。两者物理文件不同、所有者
//! 不同、组合语义也不同（指令覆盖、记忆叠加），故本模块只读不写注入段。
//!
//! ## 读取口径
//!
//! 工作区级与智能体级经作用域插件句柄（`agent_home_of(ctx)` 的 work_store / store）
//! 以 vdfs 动作契约**现读**；插件级是本插件自己的目录（不在任何智能体作用域里），
//! 直接按文件路径现读。三级文件名统一 [`INSTRUCTION_FILE_NAME`]。

use std::path::Path;
use std::sync::Arc;
use symbio_platform::kernel::plugin::PluginInvokeRequest;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::{action_call, payload_as, Plugin, VdfsContent};

/// 三级指令文件的名字（工作区 / 智能体 / 插件目录同名）。
pub const INSTRUCTION_FILE_NAME: &str = "AGENTS.md";

/// 工作区级片段标题。
pub const WORKSPACE_TITLE: &str = "工作区指令";
/// 智能体级片段标题。
pub const AGENT_TITLE: &str = "本智能体指令";
/// 插件级（兜底默认）片段标题。
pub const PLUGIN_TITLE: &str = "插件默认指令";

/// 一条要注入的指令段（已按回落语义选定唯一一条）。
pub struct InstructionSegment {
    /// 片段标题（渲染为 `【{title}】`）
    pub title: &'static str,
    /// 正文
    pub body: String,
}

/// 按目录路径现读一个指令文件（不存在 / 空 → `None`）。
///
/// 插件级用这一条：本插件目录不在任何智能体作用域里，没有 provider 可走。
fn read_file(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(INSTRUCTION_FILE_NAME)).ok()?;
    let text = text.trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// 经作用域插件句柄现读一条指令文件（文件不存在 / 无作用域 / 空 → `None`）。
async fn read_scope(
    plugin: Option<Arc<dyn Plugin>>,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> Option<String> {
    let plugin = plugin?;
    let resp = action_call(&plugin, INSTRUCTION_FILE_NAME, vdfs_read::ACTION_KEY, ctx)
        .await
        .ok()?;
    let content = payload_as::<VdfsContent>(resp).ok()?;
    let text = content.text.unwrap_or_default().trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// 按 **工作区 > 智能体 > 插件** 回落读取三级指令，返回**至多一条**要注入的段。
///
/// `plugin_dir` 是本插件自己的目录（兜底默认人格的落点）。三级都没有 → `None`
/// （缺省不改任何一轮的提示词）。
pub async fn resolve(
    ctx: &Arc<dyn PluginInvokeRequest>,
    plugin_dir: &Path,
) -> Option<InstructionSegment> {
    // ① 工作区级：就近优先。有内容即覆盖，下面两级都不再读。
    let home = symbio_plugin_api::agent_home_of(ctx.as_ref());
    if let Some(body) = read_scope(home.as_ref().and_then(|h| h.work_store()), ctx).await {
        return Some(InstructionSegment {
            title: WORKSPACE_TITLE,
            body,
        });
    }
    // ② 智能体级：工作区级缺席时的回落。
    if let Some(body) = read_scope(home.as_ref().and_then(|h| h.store()), ctx).await {
        return Some(InstructionSegment {
            title: AGENT_TITLE,
            body,
        });
    }
    // ③ 插件级：部署期兜底默认。
    read_file(plugin_dir).map(|body| InstructionSegment {
        title: PLUGIN_TITLE,
        body,
    })
}

/// 指令段 → 提示词文本。
///
/// 极简：只写标题 + 正文，不加地址 / 上限 / 写法提示——稳定指令不归模型改写，
/// 每轮烧这些头文件是纯浪费。正文原样保留（不改一字），模型据此理解自己是谁。
pub fn render(seg: &InstructionSegment) -> String {
    format!("【{}】\n{}", seg.title, seg.body)
}

#[cfg(test)]
#[path = "instructions.test.rs"]
mod tests;
