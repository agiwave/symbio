//! 通讯录：把智能体清单渲染成模型能读的一段名单。
//!
//! ## 为什么是一段文本，而不是一个新工具
//!
//! 「还有谁可以对话」是**每轮都要知道**的事，不是偶尔查一次的事。放进工具描述，
//! 模型在**看到工具的那一刻**就知道有哪些地址可用，不需要先花一次往返去列清单
//! ——多智能体协作里最贵的失败是「不知道自己可以找谁」，而多一次往返正是它的
//! 高发路径。名单随工具描述一起走，也让「谁能被调用」与「怎么调用」在同一处。
//!
//! ## 名单是两个已有投影的拼接，不是第三份事实
//!
//! | 关系 | 来源 | 判据 |
//! |---|---|---|
//! | 平级（`peer`） | 顶层清单（`<根>/agent/*/agent.json`） | 没有 `parent_agent_adr` |
//! | 子（`child`） | 我的子目录（`<根>/<我>/agents/*/agent.json`） | 存储位置即归属 |
//!
//! 不新增注册表：清单已经是「有哪些智能体」的唯一回答，这里只换一种呈现。
//! 归属由存储位置与 `metadata.parent_agent_adr` 各自表达一次——前者决定**能读到谁**，
//! 后者决定**谁能被谁续谈**，两者不是同一件事（见 `subagent::validate_subagent_exists`）。
//!
//! ## 描述只取显式声明，不取智能体摘要
//!
//! `summary` 是对话历史里的一句话答复。把它当「职责描述」塞进工具描述，等于把
//! 别的智能体正文搬进本智能体的请求包（跨主体泄漏）。要介绍自己，智能体写
//! `metadata.description`——那是身份声明，不是转写。

use crate::store::AgentStore;
use crate::types::{is_packed, AgentSummary};

/// 通讯录的一行。
pub(crate) struct RosterEntry {
    pub adr: String,
    pub title: String,
    pub description: String,
    /// `true` = 我的子智能体（只有我能调用、随我归档）。
    pub child: bool,
}

/// 描述截断长度：一行一个智能体，超出部分对「该找谁」没有增量信息。
const DESCRIPTION_CHARS: usize = 120;

/// 收集通讯录：平级在前、我的子在后；已归档的不出现（它们不可续谈）。
///
/// 清单读不出来就返回空名单而不是报错：通讯录是**帮助模型选择**的信息，缺了它
/// 工具照常可用（地址仍可从上一轮结果里拿到），把一次清单读取故障升级成
/// 「工具不可用」不成比例。
pub(crate) async fn entries(store: &AgentStore, me_id: &str) -> Vec<RosterEntry> {
    let mut out = Vec::new();
    for summary in store
        .list_agents_window(None, None)
        .await
        .unwrap_or_default()
    {
        if is_peer(&summary, me_id) {
            out.push(entry(&summary, false));
        }
    }
    for summary in store.list_sub_agents(me_id).await.unwrap_or_default() {
        if is_packed(&summary.metadata) {
            continue;
        }
        out.push(entry(&summary, true));
    }
    out
}

/// 一条顶层记录是否进我的通讯录：不是我自己、没有归档、且没有父智能体。
///
/// 三条都是**否**才进——别人的子智能体不出现，这是「子智能体私有」在发现面上的
/// 唯一表达（可达性另算：知道地址的人仍能调用它，见 `subagent`）。
fn is_peer(summary: &AgentSummary, me_id: &str) -> bool {
    summary.id != me_id && !is_packed(&summary.metadata) && !has_parent(summary)
}

/// 别人的子智能体不在我的通讯录里：它们的归属是父智能体，不是公共资源。
fn has_parent(summary: &AgentSummary) -> bool {
    summary
        .metadata
        .get("parent_agent_adr")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .is_some_and(|parent| !parent.is_empty())
}

fn entry(summary: &AgentSummary, child: bool) -> RosterEntry {
    RosterEntry {
        adr: crate::identity::agent_adr(&summary.id),
        title: summary.title.clone(),
        description: summary
            .metadata
            .get("description")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or_default()
            .chars()
            .take(DESCRIPTION_CHARS)
            .collect(),
        child,
    }
}

/// 渲染成工具描述里的一段。空名单返回空串（调用方据此**整段不出现**：
/// 没有别人可找时，多一行「暂无」只会占工具面预算）。
pub(crate) fn render(entries: &[RosterEntry]) -> String {
    let mut lines = Vec::new();
    let peers: Vec<&RosterEntry> = entries.iter().filter(|entry| !entry.child).collect();
    if !peers.is_empty() {
        lines.push(
            "可对话的智能体（`child_agent_adr` 填地址即向它投递；`persona_id` 填它的 id 以它的人格新开私有子智能体）："
                .to_string(),
        );
        for entry in peers {
            lines.push(line(entry));
        }
    }
    let children: Vec<&RosterEntry> = entries.iter().filter(|entry| entry.child).collect();
    if !children.is_empty() {
        lines.push("你自己的子智能体（只有你能调用，随本智能体归档）：".to_string());
        for entry in children {
            lines.push(line(entry));
        }
    }
    lines.join("\n")
}

fn line(entry: &RosterEntry) -> String {
    if entry.description.is_empty() {
        format!("- 「{}」{}", entry.title, entry.adr)
    } else {
        format!("- 「{}」{}：{}", entry.title, entry.adr, entry.description)
    }
}

#[cfg(test)]
#[path = "roster.test.rs"]
mod tests;
