use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentDefinition {
    /// 条目标识 = 存储目录名。**由 provider 按地址回填**，不在详情表单里出现
    /// （通用表单只提交字段值，因此反序列化不能要求它）。
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub auto_reply: bool,
}

fn default_true() -> bool {
    true
}

impl Default for AgentDefinition {
    fn default() -> Self {
        Self::default_assistant()
    }
}

impl AgentDefinition {
    pub fn default_assistant() -> Self {
        Self {
            id: "assistant".into(),
            name: "助手".into(),
            description: "默认协同智能体".into(),
            instructions: "你是群聊中的协作智能体。请结合历史消息回答与你的职责有关的内容；无需回复时只输出 [NO_REPLY]。".into(),
            enabled: true,
            auto_reply: true,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_empty()
            || self.id.len() > 80
            || self.id == "."
            || self.id == ".."
            || self.id.contains(['/', '\\', '\0'])
        {
            return Err("智能体标识非法".into());
        }
        if self.name.trim().is_empty() || self.name.chars().count() > 60 {
            return Err("智能体名称必须为 1 到 60 个字符".into());
        }
        if self.description.chars().count() > 300 {
            return Err("智能体介绍不能超过 300 个字符".into());
        }
        if self.instructions.len() > 32 * 1024 {
            return Err("智能体指令不能超过 32 KiB".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Participant {
    pub principal: Principal,
    pub source_plugin: String,
    pub description: String,
    pub detail_ref: String,
    pub membership: Membership,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Principal {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Membership {
    pub auto_join: bool,
    pub required: bool,
    pub removable: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Notification {
    pub room_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RoomSnapshot {
    pub room: Room,
    pub members: Vec<Value>,
    pub messages: Vec<RoomMessage>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Room {
    pub title: String,
    #[serde(default)]
    pub last_seq: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RoomMessage {
    pub seq: u64,
    pub principal: Principal,
    pub text: String,
}
