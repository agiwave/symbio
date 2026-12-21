//! `post_message`：把一条消息交给一个容器——房间地址 ⇒ 群发言，智能体地址 ⇒ 私聊。
//!
//! 工具归 **agent**，不归 chat：发言者可能是智能体，也可能是 Telegram 等其它通道；
//! 群聊插件只提供与身份无关的 VDFS `send` 接口（发送者、引用目标、@ 名单都是接口
//! 字段），本工具只是「智能体这一种发言者」的适配层。
//!
//! **目标地址是中性参数 `target_adr`**，不由参数名暗示容器：容器本来就由地址形状
//! 决定（[DE-063-消息投递](../../../../docs/003-design/063-消息投递.md) §2）。作者身份来自智能体归属，不从模型参数读取——模型
//! 不能自报成别人。

use super::round::CHAT_ROOM_ADR;
use crate::plugin::AgentPlugin;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::{Arc, Weak};
use symbio_plugin_api::payload_as;
use symbio_plugin_api::{
    missing_caller, port_result, CapabilityCategory, CapabilityMeta, CapabilityRiskLevel,
    PluginError, PluginInvokeRequest, PluginInvokeRequestExt, PortExecContext, PortExecutor,
    PortInput, PortOutcome,
};

/// 工具自声明：成功后结束当前群聊轮次，等待下一条点名或回执。
///
/// 这是 agent 群聊轮次读取的内部行为名，不是模型协议里的工具名。
pub const END_TURN_AFTER_SUCCESS: &str = "end_turn_after_success";

pub struct PostMessageTool {
    plugin: Weak<AgentPlugin>,
    /// 「我在哪些群」的派生清单（[DE-067-智能体成员模型](../../../../docs/003-design/067-智能体成员模型.md) §2）；空 = 读不出来，整段不出现。
    rooms: String,
}

impl PostMessageTool {
    pub fn new(plugin: Weak<AgentPlugin>, rooms: String) -> Self {
        Self { plugin, rooms }
    }

    pub fn meta(&self) -> CapabilityMeta {
        let mut description = "把一条消息交给一个容器：target_adr 是房间地址 ⇒ 在群里发言\
            （全员可见，按 seq 排序）；是智能体地址 ⇒ 私聊（只有对方看见，不进任何房间）。\
            发送者由运行时自动确定（当前智能体），不能伪造。\
            群聊轮中可省略 target_adr（即本房间）；其它轮必填。\
            用 quote 引用某条消息（房间历史里的方括号 id），用 mentions 指定要 @ 的成员主体地址\
            ——这两项只在房间地址上合法，打到智能体地址上会被拒绝。\
            点名决定哪个成员会被唤醒：只 @ 接手工作的智能体；智能体之间未点名的消息不会触发新轮次，\
            交接时必须填写 mentions，不要只在正文写 @名字。\
            一轮可以多次调用发送多条消息，也可以主动发言；没有要说的就不要调用。\
            不要发「收到 / 确认」这类没有新信息的话：回执到了就进入下一步或收尾；\
            同一条人消息之后智能体连续发言有上限，到了上限发送会被拒绝。\
            回执如实标容器（container = room / agent）：投错了地方当场看得见，可以纠正。"
            .to_string();
        if !self.rooms.is_empty() {
            description.push('\n');
            description.push_str(&self.rooms);
        }
        CapabilityMeta {
            name: "post_message".to_string(), // special-case-allow SC-006: 投递动作的公开协议工具名；工具身份归注册表，行为由本插件声明
            description,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "text": {
                        "type": "string",
                        "description": "要发送的正文"
                    },
                    "target_adr": {
                        "type": "string",
                        "description": "收件容器地址：房间 ⇒ 群发言，智能体 ⇒ 私聊；在群聊轮中省略即当前房间"
                    },
                    "quote": {
                        "type": "string",
                        "description": "要引用的消息 id（房间历史每行方括号里的值，可选；只在房间地址上合法）"
                    },
                    "mentions": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "要 @ 的成员主体地址 列表（可选，必须是房间成员；只在房间地址上合法）"
                    }
                },
                "required": ["text"]
            }),
            category: Some(CapabilityCategory::Chat),
            // 发言是普通智能体行为；默认 Medium 会让每次自动回复都停在审批闸门前。
            risk: Some(CapabilityRiskLevel::Low),
            behaviors: &[END_TURN_AFTER_SUCCESS],
            ..Default::default()
        }
    }
}

#[async_trait]
impl PortExecutor for PostMessageTool {
    async fn execute(&self, exec: PortExecContext, input: PortInput) -> PortOutcome {
        let Some(ctx) = exec.ctx else {
            return missing_caller();
        };
        port_result(self.run(input.payload, ctx, exec.source).await)
    }
}

impl PostMessageTool {
    async fn run(
        &self,
        args: Value,
        ctx: Arc<dyn PluginInvokeRequest>,
        _caller: String,
    ) -> Result<Value, PluginError> {
        let plugin = self.plugin.upgrade().ok_or_else(|| {
            PluginError::InternalError("智能体工具的宿主插件已被释放".to_string())
        })?;
        let router = plugin.group_router()?;
        let target = args
            .get("target_adr")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or_else(|| ctx.get(CHAT_ROOM_ADR))
            .ok_or_else(|| {
                PluginError::ValidationError(
                    "缺少 target_adr：不在群聊轮中调用时需显式指定房间或智能体地址".to_string(),
                )
            })?;
        let text = args
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if text.is_empty() {
            return Err(PluginError::ValidationError("消息正文不能为空".to_string()));
        }
        // 地址决定容器：智能体地址上是私聊，房间字段（点名 / 引用）当场拒绝，
        // 而不是被静默丢弃——「在群里点名却误填了成员地址」是最可能的一种误用。
        if crate::identity::is_agent_adr(&target) {
            let (mentions, quote) = room_fields(&args)?;
            if !mentions.is_empty() || quote.is_some() {
                return Err(PluginError::ValidationError(
                    "私聊不接受 mentions / quote：在群里点名请打到房间地址".to_string(),
                ));
            }
            return post(
                &router,
                &target,
                json!({ "text": text, "images": [] }),
                &ctx,
            )
            .await
            .map(|reply| json!({ "container": "agent", "id": reply.id }));
        }
        // 纯确认不落到房间里：回执已由框架投给派活人，再补一句「收到」只会把
        // 对方唤醒新一轮（判据与理由见 [`super::is_pure_acknowledgment`]）。
        // 这里返回「已跳过」而不是报错：报错会把模型留在同一轮里反复重试同一条
        // 确认（实测一句「收到」被拒了四次），而本轮本来就该到此为止。
        if super::is_pure_acknowledgment(&text) {
            return Ok(json!({
                "skipped": "acknowledgment",
                "note": "只有确认、没有新信息，未发出：回执已由框架送给派活人，本轮到此结束。"
            }));
        }
        let (mentions, quote) = room_fields(&args)?;
        // 发言者只能来自智能体归属：模型参数里没有这一项。群聊轮取本轮成员地址，
        // 其它轮取本智能体的智能体地址——两者同值（`member_adr(id)` 就是
        // `agent_adr(id)`，与房间无关），所以这不是放宽信任面。
        let author = agent_author(&ctx);
        if author.is_empty() {
            return Err(PluginError::ValidationError(
                "缺少调用者身份，无法确定发言者".to_string(),
            ));
        }
        // 同一条人消息之后，房间里智能体连续发言有硬上限：到顶就拒绝发送并说明
        // 为什么，而不是让两个成员在**同一轮**里把「确认/收到」来回刷下去。
        let left = super::agent_speech_budget_left(&router, &ctx, &target)
            .await
            .map_err(PluginError::InternalError)?;
        if left == 0 {
            // 与「纯确认不落房间」同一形状：报错会把模型留在同一轮里反复重试，而
            // post_message 本身就是收轮工具——拒绝之后本轮没有合法的收束路径，只能
            // 空转到超时（生产里的超时风暴即此）。返回「已跳过」按
            // END_TURN_AFTER_SUCCESS 正常收轮，等人再开口才会重新排轮。
            return Ok(json!({
                "skipped": "speech_budget",
                "note": "房间里智能体已经连续发言、人还没开口，达到硬上限：本条未发出，本轮由框架直接结束。任务未完时由派活人换一种说法重新派活再继续。"
            }));
        }
        let reply = post(
            &router,
            &target,
            json!({
                "text": text,
                "author_adr": author,
                "images": [],
                "quote": quote,
                "mentions": mentions,
            }),
            &ctx,
        )
        .await?;
        Ok(json!({ "container": "room", "id": reply.id, "seq": reply.seq }))
    }
}

/// 房间专属的两个字段：点名名单与引用目标。
fn room_fields(args: &Value) -> Result<(Vec<String>, Option<String>), PluginError> {
    let quote = match args.get("quote") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if !value.trim().is_empty() => Some(value.trim().to_string()),
        Some(_) => {
            return Err(PluginError::ValidationError(
                "quote 必须是被引用消息的 id（字符串）".to_string(),
            ))
        }
    };
    let mentions = match args.get("mentions") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_string).ok_or_else(|| {
                    PluginError::ValidationError(
                        "mentions 必须是由主体 id 组成的字符串数组".to_string(),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => {
            return Err(PluginError::ValidationError(
                "mentions 必须是字符串数组".to_string(),
            ))
        }
    };
    Ok((mentions, quote))
}

/// 作者地址：智能体归属优先，群聊轮的本轮成员地址兜底。
fn agent_author(ctx: &Arc<dyn PluginInvokeRequest>) -> String {
    let from_agent = crate::identity::agent_adr_of_ctx(ctx.as_ref());
    if !from_agent.is_empty() {
        return from_agent;
    }
    ctx.get(super::round::CHAT_MEMBER_ADR).unwrap_or_default()
}

/// 投递一个容器：同一个信封，地址决定落点。
async fn post(
    router: &Arc<dyn symbio_plugin_api::Plugin>,
    target: &str,
    payload: Value,
    ctx: &Arc<dyn PluginInvokeRequest>,
) -> Result<super::chat_protocol::PostResponse, PluginError> {
    let response = super::chat_protocol::call(
        router,
        target,
        super::chat_protocol::MESSAGE_POST,
        payload,
        ctx,
    )
    .await?;
    payload_as::<super::chat_protocol::PostResponse>(response)
        .map_err(|error| PluginError::InternalError(error.to_string()))
}
