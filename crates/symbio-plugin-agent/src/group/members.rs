//! `chat_members`：群聊成员发现、邀请与受控创建。
//!
//! 这是 agent 在群聊轮次里扩编的唯一入口。候选来自房间工作区已经发现的参与方，
//! 邀请是向房间成员集合的一次标准写入；新会话走本插件的具名创建路径，ID 由宿主生成，
//! 不接受路径、主体、模型或权限字段。

use super::round::CHAT_ROOM_ADR;
use crate::plugin::AgentPlugin;
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{Arc, Weak};
use symbio_platform::sdk::keys::TRUSTED_VDFS_WRITE;
use symbio_plugin_api::vdfs_body_of;
use symbio_plugin_api::{
    action_call, missing_caller, port_result, CapabilityCategory, CapabilityMeta,
    CapabilityRiskLevel, PluginError, PluginInvokeRequest, PluginInvokeRequestExt, PortExecContext,
    PortExecutor, PortInput, PortOutcome, VdfsCaller, VdfsContent, VDFS_CALLER, WORKDIR,
};

const MAX_TITLE_CHARS: usize = 80;
const MAX_DESCRIPTION_CHARS: usize = 500;
const MAX_INSTRUCTIONS_CHARS: usize = 12_000;

pub struct ChatMembersTool {
    plugin: Weak<AgentPlugin>,
    /// 本轮已经成功创建的角色，键为 title + 指令。工具实例随轮次注册与释放，
    /// 因此不跨轮保存，也不构成成员注册表。
    created: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

impl ChatMembersTool {
    pub fn new(plugin: Weak<AgentPlugin>) -> Self {
        Self {
            plugin,
            created: Default::default(),
        }
    }

    pub fn meta(&self) -> CapabilityMeta {
        CapabilityMeta {
            name: "chat_members".to_string(), // special-case-allow SC-006: 群聊成员管理的公开协议工具名；工具身份归注册表，行为由本插件声明
            description: "查看当前群聊成员和可邀请的智能体，或邀请已有智能体入群。\
                需要新角色时用 create_and_invite：提供 title（名称）、description（一句话职责）、\
                instructions（角色与工作要求），宿主会创建新智能体并加入当前房间，返回的 \
                agent_adr 可直接用于 post_message.mentions。\
                先 list 查看完整地址；invite 只接受 list 中可加入的智能体地址。\
                新成员从加入后的消息开始接收，不会回放加入前的讨论。"
                .to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "invite", "create_and_invite"],
                        "description": "list=列成员与候选；invite=邀请已有智能体；create_and_invite=创建新角色并入群"
                    },
                    "principal_adr": {
                        "type": "string",
                        "description": "invite 时必填：候选智能体的完整主体地址"
                    },
                    "title": { "type": "string", "description": "create_and_invite 必填：新智能体名称" },
                    "description": { "type": "string", "description": "create_and_invite 必填：新智能体的一句话职责" },
                    "instructions": { "type": "string", "description": "create_and_invite 必填：新智能体的角色指令与工作要求，应包含具体任务边界与完成后用 post_message 汇报" }
                },
                "required": ["action"]
            }),
            category: Some(CapabilityCategory::Chat),
            risk: Some(CapabilityRiskLevel::Medium),
            ..Default::default()
        }
    }
}

#[async_trait]
impl PortExecutor for ChatMembersTool {
    async fn execute(&self, exec: PortExecContext, input: PortInput) -> PortOutcome {
        let Some(ctx) = exec.ctx else {
            return missing_caller();
        };
        port_result(self.run(input.payload, ctx).await)
    }
}

#[derive(Debug, Deserialize)]
struct PrincipalView {
    principal_adr: String,
    #[serde(default)]
    title: String,
}

#[derive(Debug, Deserialize)]
struct MemberView {
    principal: PrincipalView,
    #[serde(default)]
    description: String,
}

#[derive(Debug, Deserialize)]
struct ParticipantView {
    principal: PrincipalView,
    #[serde(default)]
    description: String,
}

#[derive(Debug, Deserialize, Default)]
struct WorkspaceView {
    #[serde(default)]
    members: Vec<MemberView>,
    #[serde(default)]
    participants: Vec<ParticipantView>,
}

impl ChatMembersTool {
    fn remember_created(&self, key: String, agent_adr: &str) {
        self.created
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key, agent_adr.to_string());
    }

    async fn run(
        &self,
        args: Value,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> Result<Value, PluginError> {
        let plugin = self.plugin.upgrade().ok_or_else(|| {
            PluginError::InternalError("智能体工具的宿主插件已被释放".to_string())
        })?;
        let router = plugin.group_router()?;
        let room_adr = ctx.get(CHAT_ROOM_ADR).ok_or_else(|| {
            PluginError::ValidationError("chat_members 只能在群聊轮次中使用".to_string())
        })?;
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match action {
            "list" => {
                reject_extra(&args, &["action"])?;
                let workspace = read_workspace(&router, &ctx, &room_adr).await?;
                Ok(json!({
                    "room_adr": room_adr,
                    "members": workspace.members.iter().map(|member| json!({
                        "principal_adr": member.principal.principal_adr,
                        "title": member.principal.title,
                        "description": member.description,
                    })).collect::<Vec<_>>(),
                    "invitable_agents": invitable_agents(
                        &workspace,
                        ctx.get(super::round::CHAT_MEMBER_ADR).as_deref(),
                    ),
                }))
            }
            "invite" => {
                reject_extra(&args, &["action", "principal_adr"])?;
                let principal_adr = required_address(&args)?;
                let workspace = read_workspace(&router, &ctx, &room_adr).await?;
                if workspace
                    .members
                    .iter()
                    .any(|member| member.principal.principal_adr == principal_adr)
                {
                    return Ok(json!({
                        "principal_adr": principal_adr,
                        "invited": false,
                        "already_member": true,
                    }));
                }
                if !workspace
                    .participants
                    .iter()
                    .any(|candidate| candidate.principal.principal_adr == principal_adr)
                    || !crate::identity::is_agent_adr(&principal_adr)
                {
                    return Err(PluginError::ValidationError(format!(
                        "{principal_adr} 不在可邀请的智能体候选中；先 list 获取完整地址"
                    )));
                }
                invite(&router, &ctx, &room_adr, &principal_adr).await?;
                Ok(json!({
                    "principal_adr": principal_adr,
                    "invited": true,
                    "already_member": false,
                }))
            }
            "create_and_invite" => {
                reject_extra(&args, &["action", "title", "description", "instructions"])?;
                let title = required_text(&args, "title", MAX_TITLE_CHARS)?;
                let description = required_text(&args, "description", MAX_DESCRIPTION_CHARS)?;
                let instructions = required_text(&args, "instructions", MAX_INSTRUCTIONS_CHARS)?;
                let creation_key = format!("{title}\0{instructions}");
                let existing = {
                    let created = self
                        .created
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    created.get(&creation_key).cloned()
                };
                if let Some(existing) = existing {
                    // 上次可能创建成功但入群失败；重试同一请求只补邀请，不再创建。
                    return match invite(&router, &ctx, &room_adr, &existing).await {
                        Ok(()) => Ok(json!({
                            "created": false,
                            "already_created_this_round": true,
                            "invited": true,
                            "agent_adr": existing,
                            "title": title,
                            "next": "不要再创建同职责角色；直接用 post_message 的 mentions 点名这个地址。",
                        })),
                        Err(error) => Ok(json!({
                            "created": false,
                            "already_created_this_round": true,
                            "invited": false,
                            "agent_adr": existing,
                            "title": title,
                            "join_error": error.to_string(),
                            "next": "角色已经存在，不要重复创建；修正候选或入群错误后重试 invite。",
                        })),
                    };
                }
                let workdir = ctx
                    .get(WORKDIR)
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        PluginError::ValidationError(
                            "当前群聊轮次没有可继承的工作目录，未创建会话".to_string(),
                        )
                    })?;
                let id = plugin.new_agent_id().await;
                let agent_adr = super::member_adr(&id);
                let metadata = json!({
                    "title": title,
                    "description": description,
                    "instructions": instructions,
                    "enabled": true,
                    "auto_reply": true,
                    "workdir": workdir,
                });
                let mut content = VdfsContent::text(
                    serde_json::to_string(&json!({
                        "title": title,
                        "metadata": metadata,
                    }))
                    .map_err(|error| PluginError::InternalError(error.to_string()))?,
                );
                content.create = true;
                let create_ctx = ctx.fork();
                // 仅这次宿主内部创建持有可信写标记；模型参数不能提供或伪造它。
                create_ctx.set(VDFS_CALLER, VdfsCaller::Model);
                create_ctx.set(TRUSTED_VDFS_WRITE, ());
                plugin
                    .agent_upsert(&create_ctx, &agent_adr, &content)
                    .await
                    .map_err(|error| {
                        PluginError::InternalError(format!("创建智能体 {id} 失败：{error}"))
                    })?;
                // 从这里起agent已经存在：即使入群失败，也要让同轮重试复用该地址。
                self.remember_created(creation_key, &agent_adr);
                match invite(&router, &ctx, &room_adr, &agent_adr).await {
                    Ok(()) => Ok(json!({
                        "created": true,
                        "invited": true,
                        "agent_adr": agent_adr,
                        "title": title,
                    })),
                    Err(error) => Ok(json!({
                        "created": true,
                        "invited": false,
                        "agent_adr": agent_adr,
                        "title": title,
                        "join_error": error.to_string(),
                        "next": "智能体已创建但尚未入群；可用 invite 重试邀请这个地址。",
                    })),
                }
            }
            other => Err(PluginError::ValidationError(format!(
                "未知 action={other:?}；只支持 list / invite / create_and_invite"
            ))),
        }
    }
}

fn reject_extra(args: &Value, allowed: &[&str]) -> Result<(), PluginError> {
    let Some(object) = args.as_object() else {
        return Err(PluginError::ValidationError("参数必须是 JSON 对象".into()));
    };
    if let Some(field) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(PluginError::ValidationError(format!(
            "不支持参数 {field:?}；本工具只接受 {}。ID、路径、权限与模型由宿主决定",
            allowed.join(" / ")
        )));
    }
    Ok(())
}

fn required_text(args: &Value, field: &str, max_chars: usize) -> Result<String, PluginError> {
    optional_text(args, field, max_chars)?.ok_or_else(|| {
        PluginError::ValidationError(format!(
            "{field} 不能为空；请在 JSON 中提供非空字符串 {field:?}"
        ))
    })
}

fn optional_text(
    args: &Value,
    field: &str,
    max_chars: usize,
) -> Result<Option<String>, PluginError> {
    let Some(raw) = args.get(field) else {
        return Ok(None);
    };
    let value = raw
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(value) = value else {
        return Err(PluginError::ValidationError(format!(
            "{field} 必须是非空字符串"
        )));
    };
    if value.chars().count() > max_chars {
        return Err(PluginError::ValidationError(format!(
            "{field} 超过 {max_chars} 字符"
        )));
    }
    Ok(Some(value.to_string()))
}

fn required_address(args: &Value) -> Result<String, PluginError> {
    let address = required_text(args, "principal_adr", 500)?;
    symbio_plugin_api::principal::Principal::try_from_adr(&address)
        .ok_or_else(|| PluginError::ValidationError(format!("非法主体地址：{address}")))?;
    if !crate::identity::is_agent_adr(&address) {
        return Err(PluginError::ValidationError(
            "只能邀请 agent 会话地址".to_string(),
        ));
    }
    Ok(address)
}

fn invitable_agents(workspace: &WorkspaceView, self_adr: Option<&str>) -> Vec<Value> {
    let members: std::collections::HashSet<&str> = workspace
        .members
        .iter()
        .map(|member| member.principal.principal_adr.as_str())
        .collect();
    workspace
        .participants
        .iter()
        .filter(|candidate| {
            let address = candidate.principal.principal_adr.as_str();
            crate::identity::is_agent_adr(address)
                && !members.contains(address)
                && Some(address) != self_adr
        })
        .map(|candidate| {
            json!({
                "principal_adr": candidate.principal.principal_adr,
                "title": candidate.principal.title,
                "description": candidate.description,
            })
        })
        .collect()
}

async fn read_workspace(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    room_adr: &str,
) -> Result<WorkspaceView, PluginError> {
    let response = super::chat_protocol::call(
        router,
        room_adr,
        symbio_plugin_api::vdfs_read::ACTION_KEY,
        json!({}),
        ctx,
    )
    .await?;
    let content = vdfs_body_of(response)
        .map_err(|error| PluginError::InternalError(format!("读取房间成员失败：{error}")))?;
    let text = content.text.unwrap_or_default();
    serde_json::from_str(&text)
        .map_err(|error| PluginError::InternalError(format!("解析房间成员工作区失败：{error}")))
}

async fn invite(
    router: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    room_adr: &str,
    principal_adr: &str,
) -> Result<(), PluginError> {
    // 成员是房间的集合项：邀请 = 向成员集合写入主体地址（标准 VDFS 写）。
    let body = serde_json::to_string(&json!({ "principal_adr": principal_adr }))
        .map_err(|error| PluginError::InternalError(error.to_string()))?;
    action_call(
        router,
        &format!("{room_adr}/members"),
        symbio_plugin_api::vdfs_write::Request {
            content: VdfsContent::text(body),
        },
        ctx,
    )
    .await?;
    Ok(())
}

use symbio_plugin_api::Plugin;

#[cfg(test)]
#[path = "members.test.rs"]
mod tests;
