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
            // 同一个智能体有两种出场：单独对话（默认落点）与被邀请进群聊。指令因此
            // 不绑定某一种场合——把它写成「群聊中的智能体」会让点开就是对话的人
            // 看到一段与自己无关的自述。
            instructions: "你是与用户协作的智能体。请结合历史回答用户最新的消息；被邀请进群聊时，先判断内容是否与你的职责有关，无需回复时只输出 [NO_REPLY]。".into(),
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

/// 智能体**自己的那份对话**的状态（`<智能体目录>/state.json`）。
///
/// 这份状态回答两件事，而它们都不能从别处推：
/// - **列表卡片上的「最新动态」**：标题下面那一行与 `updated_at` 一起展示，
///   读者据此判断「这个智能体最近在做什么、我上次跟它聊到哪」；
/// - **这一轮要不要起**：`answered` 是已被回应的最后一条用户消息序号，
///   与对话里最新的用户消息一比就知道有没有待处理的输入。
///
/// 落盘而不是放内存：重启后列表仍然要显示上次活动，而内存里的进展信号一重启就没了。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConversationState {
    /// 对话里最后一个节点的序号（= 已分配的最大编号，也 = 节点条数：
    /// 编号是连续的，因此不另存一份「条数」——两份计数迟早会不一致）
    #[serde(default)]
    pub last_index: u64,
    /// 最后一次活动的时间（毫秒时间戳）
    #[serde(default)]
    pub updated_at: i64,
    /// 运行态：`working` / `active` / `failed`（空串 = 从未跑过）
    #[serde(default)]
    pub status: String,
    /// 最新动态一句话（正在做什么 / 上一次的结果）
    #[serde(default)]
    pub activity: String,
    /// 最后一条消息的正文摘要（列表卡片的描述行）
    #[serde(default)]
    pub last_message: String,
    /// 已被回应的最后一条用户消息序号：判「还有没有待处理的输入」的唯一依据
    #[serde(default)]
    pub answered: u64,
    /// 最后一条**待回应**的用户消息序号（`pending > answered` ⇒ 有活在等）
    #[serde(default)]
    pub pending: u64,
    /// 跑过多少轮（列表卡片的「N 轮对话」——按节点数说会把这轮的工具往返也算进去，
    /// 而读者关心的是「聊了几次」）
    #[serde(default)]
    pub turns: u64,
}

/// 智能体对外的静态身份（工作区载荷里的 `agent` 段）。
///
/// 不外发 `instructions`：那是提示词正文（最长 32 KiB），面板不显示它，
/// 放进每次读取的载荷只会让「打开一个对话框」多背一页文本。
#[derive(Debug, Clone, Serialize)]
pub struct AgentProfile {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub auto_reply: bool,
}

impl From<&AgentDefinition> for AgentProfile {
    fn from(value: &AgentDefinition) -> Self {
        Self {
            id: value.id.clone(),
            name: value.name.clone(),
            description: value.description.clone(),
            enabled: value.enabled,
            auto_reply: value.auto_reply,
        }
    }
}

/// 智能体地址（条目）一次 `read` 交回的**整份工作区载荷**。
///
/// 与群聊房间同一个权衡：面板只有一个加载态、一个失败重试，因此「智能体是谁 +
/// 聊了什么 + 现在在干什么」必须一次给全，而不是让界面去拼三个来源。
#[derive(Debug, Clone, Serialize)]
pub struct AgentWorkspace {
    pub agent: AgentProfile,
    /// **本机这一侧的主体 id**——「我的消息靠右」的判据（与群聊同一格）
    pub self_id: String,
    /// 按创建顺序（序号升序）的 `ChatNode` 列表：用户消息、回复、工具往返同一条流
    pub messages: Vec<Value>,
    pub status: String,
    pub activity: String,
    pub updated_at: i64,
}

/// `send` 动作的载荷：一条用户消息（文字可空，但文字与图片不能同时为空）。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SendRequest {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub images: Vec<ImageUpload>,
}

/// 一张待落盘的图片（与前端的 `ChatInputArea` 一致：base64 + MIME + 文件名）。
#[derive(Debug, Clone, Deserialize)]
pub struct ImageUpload {
    pub mime: String,
    pub b64: String,
    #[serde(default)]
    pub name: String,
}

/// 已落盘的图片**引用**（写进消息节点的 `meta.images`）。
///
/// 字节不进节点：对话里带一堆图时，「读一次对话」不应该把每张图都 base64 进来。
/// 面板按地址惰性读一次并缓存，与群聊房间的 `attachments/` 同一手法。
#[derive(Debug, Clone, Serialize)]
pub struct ConversationImage {
    /// 相对**对话目录**的地址（`attachments/<序号>-<n>.<ext>`）
    pub path: String,
    pub mime: String,
    pub name: String,
    pub size: u64,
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
