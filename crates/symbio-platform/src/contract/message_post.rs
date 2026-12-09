//! 动作：把一条消息交给一个容器（`message.post`）。
//!
//! 跨插件动作：chat 在房间地址上实现（追加日志 + 扇出），agent 在智能体地址上
//! 实现（写入收件箱 + 空闲起轮）。**信封只有一个，准入规则各归 owner。**
//!
//! 地址决定容器，容器决定字段含义：`mentions` / `quote` 只在房间地址上有意义，
//! 出现在智能体地址上是调用方搞错了容器，必须报错而不是丢弃——见
//! [DE-063](../../../../docs/003-design/063-消息投递.md "DE-063-消息投递") §3。
//!
//! Corresponding Frontend: packages/ui/src/schemas/message_post.ts

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 动作：把一条消息交给一个容器。
pub const ACTION_KEY: &str = "message.post";

/// 随消息上传的一张图片（只出现在请求里，落盘后变成消息附件）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageUpload {
    pub mime: String,
    /// 不含 `data:` 前缀的标准 base64。
    pub b64: String,
    #[serde(default)]
    pub name: Option<String>,
}

/// 一条待投递的消息。
///
/// `deny_unknown_fields` 是**身份防线**：旧载荷带的 `principal_adr` 会当场报错，
/// 而不是被忽略后回落到本机用户——后者会让身份悄悄变成用户，且全程没有信号。
///
/// **控制面声明不进这个信封**：`workdir` / 来源主体 / 触发声明都是 ctx 键
/// （`metadata`），由宿主入口展开。放进载荷等于给运行参数开第二条来源，
/// 且模型能填的字段里就多了一个「这一轮是自主触发的」。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// 正文。纯文本：**不承载节点 JSON**（节点身份由宿主铸，见 [`Request::author_adr`]）。
    #[serde(default)]
    pub text: String,
    /// 上传的图片。房间落成附件；智能体转成 `ContentPart::ImageUrl`（data URL）。
    #[serde(default)]
    pub images: Vec<ImageUpload>,
    /// 作者主体地址。只在房间地址上合法，且由可信编排面注入；模型参数里没有这一项。
    #[serde(default)]
    pub author_adr: Option<String>,
    /// 唤醒名单（= 提及）。**只在房间地址上合法**。
    #[serde(default)]
    pub mentions: Vec<String>,
    /// 引用目标消息 id。**只在房间地址上合法**。
    #[serde(default)]
    pub quote: Option<String>,
    /// 调用方的对账键。**只在智能体地址上合法**（收件箱条目名 = 幂等键）。
    #[serde(default)]
    pub id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Response {
    /// 消息自己的地址末段：房间消息 id / 收件箱条目 id。
    pub id: String,
    /// 房间内唯一顺序锚；收件箱没有顺序锚，缺席。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
}

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}
