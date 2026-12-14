//! 「我在哪些群」是**派生视图**：枚举 chat 根 → 逐房间读成员清单 → 过滤出本智能体。
//!
//! 不存反向索引——一致性由「没有第二份数据」解决，而不是靠双写同步。增量维护的
//! 反向索引与房间成员表必然漂移，而漂移是静默的（[DE-067-智能体成员模型](../../../../docs/003-design/067-智能体成员模型.md) §2）。
//!
//! 呈现只有一处：写进 `post_message` 的工具描述（与 `agent_run` 把通讯录写进描述
//! 同一手法），不另开一个 LLM 可见工具。清单读不出来就整段不出现，不编造——
//! 投递仍然可用，地址也能从上一轮结果里拿到。

use std::sync::Arc;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::{action_call, join_addr, vdfs_list_items, PluginInvokeRequest, VAP_SCHEME};

use super::chat_protocol;

/// 最多扫多少个房间：清单是帮模型选地址的，不是账本。超出即如实截断。
const SCAN_LIMIT: usize = 32;

/// 我加入的房间（派生视图）。
#[derive(Debug, Default)]
pub(crate) struct MyRooms {
    pub rooms: Vec<MyRoom>,
    /// 扫到上限还有剩余 ⇒ 清单不全，描述里要如实说明。
    pub truncated: bool,
}

#[derive(Debug)]
pub(crate) struct MyRoom {
    pub adr: String,
    pub title: String,
}

impl MyRooms {
    /// 渲染进工具描述的一段文本；空清单 ⇒ 空串（整段不出现）。
    pub(crate) fn render(&self) -> String {
        if self.rooms.is_empty() {
            return String::new();
        }
        let mut lines = vec!["你加入的群聊（target_adr 用这里的房间地址）：".to_string()];
        for room in &self.rooms {
            lines.push(format!("- {}：{}", room.title, room.adr));
        }
        if self.truncated {
            lines.push(format!(
                "（只列出前 {} 个，更多房间请向用户确认地址）",
                SCAN_LIMIT
            ));
        }
        lines.join("\n")
    }
}

/// 收集本智能体加入的房间。任何一步读不出来都按「这一段不出现」处理，不报错：
/// 清单是帮模型选地址的信息，把一次读取故障升级成「工具不可用」不成比例。
pub(crate) async fn collect(
    router: &Arc<dyn symbio_plugin_api::Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    self_id: &str,
) -> MyRooms {
    let mut out = MyRooms::default();
    if self_id.is_empty() {
        return out;
    }
    let root = action_call(router, "chat", vdfs_read::Request::children_only(), ctx).await;
    let items = match root {
        Ok(response) => vdfs_list_items(response).unwrap_or_default(),
        Err(_) => return out,
    };
    for item in items {
        if out.rooms.len() >= SCAN_LIMIT {
            out.truncated = true;
            break;
        }
        let room_adr = if item.path.is_empty() {
            join_addr(VAP_SCHEME, &format!("chat/{}", item.node.name))
        } else {
            item.path.clone()
        };
        match member_titles(router, ctx, &room_adr).await {
            Ok(members) => {
                if let Some(title) = members.iter().find(|(_, adr)| adr == self_id) {
                    out.rooms.push(MyRoom {
                        adr: room_adr,
                        title: title.0.clone(),
                    });
                }
            }
            // 单个房间读不出来就跳过它：一个坏房间不该让整份清单消失。
            Err(_) => continue,
        }
    }
    out
}

/// 一个房间的成员清单：`(显示名, 主体地址)`。
async fn member_titles(
    router: &Arc<dyn symbio_plugin_api::Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    room_adr: &str,
) -> Result<Vec<(String, String)>, String> {
    let response = chat_protocol::call(
        router,
        &join_addr(room_adr, "members"),
        vdfs_read::ACTION_KEY,
        serde_json::json!({ "parts": ["children"] }),
        ctx,
    )
    .await
    .map_err(|error| format!("读取房间成员失败：{error}"))?;
    let mut out = Vec::new();
    for item in vdfs_list_items(response).map_err(|error| error.to_string())? {
        let Some(principal) = item
            .node
            .attributes
            .get("principal")
            .and_then(|value| value.get("principal_adr"))
            .and_then(|value| value.as_str())
        else {
            continue;
        };
        let title = item
            .node
            .attributes
            .get("principal")
            .and_then(|value| value.get("title"))
            .and_then(|value| value.as_str())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(principal)
            .to_string();
        out.push((title, principal.to_string()));
    }
    Ok(out)
}
