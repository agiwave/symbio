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
            // 「能不能移出」在这里就是**唯一结论**：必留成员（房间创建者这类）一并
            // 归并进来，`leave` 的判据（`plugin.rs` 的 `removable`）与界面上的
            // 「退出」按钮因此读的是同一个布尔。否则前端得再拿 `required` 否决一次
            // ——同一条规则的第二份实现，两边一旦漂移，界面就会给出一个点了必然
            // 失败的按钮。
            removable: value.membership.removable && !value.membership.required,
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
    /// 最近活动时间（最后一条消息的时间；还没有消息时等于 `created_at`）。
    ///
    /// 老房间文件里没有这一格：`0` 表示「没记过」，读者退回 `created_at`
    /// （见 `plugin.rs` 的 `room_node`）——**默认值 0 而不是 created_at**，因为
    /// serde 的默认值拿不到别的字段。
    #[serde(default)]
    pub updated_at: i64,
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
    /// 这条消息带的图片（空 = 纯文本；`skip` 让既有消息文件的形状不变）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<MessageImage>,
    /// **引用的**那条消息 id（`None` = 普通发言）。这里存的是「被引用的消息」，
    /// 不是「回复给谁」——对象是消息，@ 的对象才是成员。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    /// 被 @ 的成员主体 id（空 = 没有点名）。只存 id，展示名由成员清单解析。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
}

/// 消息里的一张图片**引用**（字节不在消息文件里）。
///
/// 群聊与单人会话一样能发图，但存法不同：房间是目录，图片就是目录里的文件
/// （`attachments/<消息 id>-<序号>.<ext>`）。理由有两条——
/// 1. 工作区载荷是「一次读全」的：把 base64 塞进消息，每次读房间都要把所有图片
///    搬一遍，代价落在每个成员身上；
/// 2. 后端已经能按地址读二进制（`VdfsContent::binary`），前端拿 `mime` 拼 data URL
///    即可，不需要在协议里另开一条图片通道。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MessageImage {
    /// 相对房间目录的地址（前端与房间地址拼成完整地址去读）
    pub path: String,
    /// MIME（前端拼 `data:` URL 用；不在读文件时猜扩展名）
    pub mime: String,
    /// 原始文件名（展示用，可缺）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 字节数
    pub size: u64,
}

/// 发送时随消息上传的一张图片（**只出现在请求里**，落盘后变成 [`MessageImage`]）。
#[derive(Debug, Clone, Deserialize)]
pub struct ImageUpload {
    pub mime: String,
    /// 不含 `data:` 前缀的标准 base64
    pub b64: String,
    #[serde(default)]
    pub name: Option<String>,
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

/// 房间详情页（`ext = room` 工作区）**一次读全**的载荷。
///
/// 面板要同时铺出消息流、成员栏与「可加入」候选，三者分开读就是三次往返、三个
/// 各自的失败态；合成一份后「读不到房间」是一件事，面板只有一个加载与一个重试。
/// 候选在发现失败时降级为空数组——房间本身仍要打得开。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomWorkspace {
    pub room: Room,
    /// **本机这一侧的主体**（房间的创建者）——界面上「我的消息靠右」的判据。
    ///
    /// 由后端给，不让前端自己推：前端既拿不到「我是谁」，也就只能猜（比如拿
    /// 第一个成员当自己、或按名字比对）。猜错的表现是消息全跑到同一侧，而且
    /// 不会报错。
    pub self_id: String,
    pub members: Vec<Member>,
    pub messages: Vec<Message>,
    /// **可加入**的候选（已排除当前成员）：差集由后端做，前端不再二次过滤
    pub participants: Vec<ParticipantDescriptor>,
}

impl RoomWorkspace {
    pub fn new(snapshot: RoomSnapshot, participants: Vec<ParticipantDescriptor>) -> Self {
        Self {
            self_id: snapshot.room.created_by.clone(),
            room: snapshot.room,
            members: snapshot.members,
            messages: snapshot.messages,
            participants,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateRoomRequest {
    /// 调用方指定的房间标识；`None`（通用表单不提交 id）= 由 provider 按标题派生。
    ///
    /// 显式给了就必须是安全路径段：`Some("")` 按非法标识拒绝，不做静默兜底。
    #[serde(default)]
    pub id: Option<String>,
    /// 标题。直接新建只提交 `{}`（标题由 provider 自动生成），所以允许缺省；
    /// 改名 / 表单提交仍按 1..80 字符校验。
    #[serde(default)]
    pub title: String,
    /// `None` = 没提交成员字段（编辑时保留原成员）；`Some([])` = 显式清空可选成员。
    #[serde(default)]
    pub members: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SendMessageRequest {
    /// 正文；带图片时可以为空（一张图不配字也是合法消息）
    #[serde(default)]
    pub text: String,
    /// 发送者主体 id。缺省时由实现取房间的必留成员（前端旧调用）；模型工具
    /// **必须**由运行时注入，不能从参数里自报。
    #[serde(default)]
    pub principal_id: Option<String>,
    /// 随这条消息上传的图片（顺序即展示顺序）
    #[serde(default)]
    pub images: Vec<ImageUpload>,
    /// 引用的消息 id（可选）
    #[serde(default)]
    pub quote: Option<String>,
    /// 被 @ 的成员主体 id（可选）
    #[serde(default)]
    pub mentions: Vec<String>,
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
