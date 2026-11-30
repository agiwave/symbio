use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrincipalRef {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Membership {
    #[serde(default)]
    pub auto_join: bool,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub removable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParticipantDescriptor {
    pub principal: PrincipalRef,
    pub source_plugin: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub detail_ref: String,
    #[serde(default)]
    pub membership: Membership,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Member {
    pub principal: PrincipalRef,
    pub source_plugin: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub detail_ref: String,
    #[serde(default)]
    pub auto_join: bool,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub removable: bool,
    #[serde(default)]
    pub progress: Option<Progress>,
}

impl From<ParticipantDescriptor> for Member {
    fn from(value: ParticipantDescriptor) -> Self {
        Self {
            principal: value.principal,
            source_plugin: value.source_plugin,
            description: value.description,
            detail_ref: value.detail_ref,
            auto_join: value.membership.auto_join,
            required: value.membership.required,
            removable: value.membership.removable,
            progress: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Progress {
    pub status: String,
    #[serde(default)]
    pub text: String,
    pub updated_at: i64,
    #[serde(default)]
    pub detail_ref: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Room {
    pub id: String,
    pub title: String,
    pub created_at: i64,
    pub created_by: String,
    #[serde(default)]
    pub last_seq: u64,
    #[serde(default)]
    pub message_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomFile {
    pub room: Room,
    #[serde(default)]
    pub members: Vec<Member>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub seq: u64,
    pub principal: PrincipalRef,
    pub text: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomSnapshot {
    pub room: Room,
    pub members: Vec<Member>,
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootSnapshot {
    pub rooms: Vec<Room>,
    pub participants: Vec<ParticipantDescriptor>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateRoomRequest {
    pub title: String,
    #[serde(default)]
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SendMessageRequest {
    pub text: String,
    #[serde(default)]
    pub principal_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProgressRequest {
    pub principal_id: String,
    pub status: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub detail_ref: String,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

pub fn safe_segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value != "."
        && value != ".."
        && !value.contains(['/', '\\', '\0'])
}

pub fn member_key(id: &str) -> String {
    id.as_bytes().iter().map(|b| format!("{b:02x}")).collect()
}
