use serde::{Deserialize, Serialize};

pub use crate::actions::ImageUpload;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrincipalRef {
    pub principal_adr: String,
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
    /// 成员资源地址（`<房间>/members/<键>`）；只在快照投影里填充，不落 `room.json`。
    ///
    /// 成员是房间里的**集合项**：加入 = 向成员集合写入，退出 = 删除这个地址。
    /// 地址由 owner 投影，调用方只原样持有——主体地址里有 `/`，不能直接当路径段。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub adr: String,
    /// 该成员在本房间的工作流地址；只在快照投影里填充，不落 `room.json`。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub work_ref: String,
    /// 该成员在房间里的**处理进度**资源地址（`participant_data/<键>/agent-state.json`）。
    ///
    /// 只前进：标准写入取新旧较大值。同样只在快照投影里填充，不落 `room.json`。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub state_ref: String,
    /// 该成员在本房间已消费到的消息序号；只在快照/成员投影里填充，不落 `room.json`。
    ///
    /// 与 `state_ref` 指向同一份进度资源，直接投影在这一格，调度方读快照即可。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processed_seq: Option<u64>,
    #[serde(default)]
    pub auto_join: bool,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub removable: bool,
}

impl Member {
    /// 成员资源的地址投影：成员地址、工作流地址、处理进度地址。
    ///
    /// 三格都由 owner 生成，只在读取投影里填充（不落 `room.json`）：片名的存储键
    /// 是内部形状，调用方只应原样持有结果。快照、成员资源读与节点属性共用这一处。
    pub fn project(&mut self, room_adr: &str) {
        let key = member_key(&self.principal.principal_adr);
        self.adr = format!("{room_adr}/members/{key}");
        // 两类成员都有进度资源（人成员要靠它记读到哪条）：地址恒定，
        // 文件在首次写入时才落盘——和 VDFS 其它资源一样是懒创建，不是悬空引用。
        self.work_ref = format!("{room_adr}/participant_data/{key}/work.stream");
        self.state_ref = format!(
            "{room_adr}/participant_data/{key}/{}",
            crate::store::STATE_FILE
        );
    }
}

impl From<ParticipantDescriptor> for Member {
    fn from(value: ParticipantDescriptor) -> Self {
        Self {
            principal: value.principal,
            source_plugin: value.source_plugin,
            description: value.description,
            detail_ref: value.detail_ref,
            adr: String::new(),
            work_ref: String::new(),
            state_ref: String::new(),
            processed_seq: None,
            auto_join: value.membership.auto_join,
            required: value.membership.required,
            // 「能不能移出」在这里就是**唯一结论**：必留成员（房间创建者这类）一并
            // 归并进来，`leave` 的判据（`plugin.rs` 的 `removable`）与界面上的
            // 「退出」按钮因此读的是同一个布尔。否则前端得再拿 `required` 否决一次
            // ——同一条规则的第二份实现，两边一旦漂移，界面就会给出一个点了必然
            // 失败的按钮。
            removable: value.membership.removable && !value.membership.required,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Room {
    /// chat owner 生产的完整 VDFS 地址；读取时按内部存储键重新投影。
    #[serde(default)]
    pub room_adr: String,
    pub title: String,
    pub created_at: i64,
    /// 最近活动时间（最后一条消息的时间；还没有消息时等于 `created_at`）。
    ///
    /// 老房间文件里没有这一格：`0` 表示「没记过」，读者退回 `created_at`
    /// （见 `plugin.rs` 的 `room_node`）——**默认值 0 而不是 created_at**，因为
    /// serde 的默认值拿不到别的字段。
    #[serde(default)]
    pub updated_at: i64,
    pub created_by_principal_adr: String,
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
    /// chat 自己的存储目录键；不进入公共载荷，也不允许其他模块从 room_adr 推导。
    #[serde(skip)]
    pub storage_key: String,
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
/// 群聊与单人智能体一样能发图，但存法不同：房间是目录，图片就是目录里的文件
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
    pub self_principal_adr: String,
    pub members: Vec<Member>,
    pub messages: Vec<Message>,
    /// **可加入**的候选（已排除当前成员）：差集由后端做，前端不再二次过滤
    pub participants: Vec<ParticipantDescriptor>,
}

impl RoomWorkspace {
    pub fn new(snapshot: RoomSnapshot, participants: Vec<ParticipantDescriptor>) -> Self {
        Self {
            self_principal_adr: snapshot.room.created_by_principal_adr.clone(),
            room: snapshot.room,
            members: snapshot.members,
            messages: snapshot.messages,
            participants,
        }
    }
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
