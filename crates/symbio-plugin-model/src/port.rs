//! model 端口的世界提供者（ M1）：解析与适配器构造收在 model 插件一侧。
//!
//! 环（loop）只按端口名取——provider 怎么解析（严格查 `preferred` → 落回当次
//! 生效者）、适配器怎么构造，都是这里的私事。`ModelPort` 在 traverse 里随能力
//! 目录一起装：生效者缺席 ⇒ 不登记端口绑定 ⇒ 环在调用点响亮失败（落失败事实
//! 并中止），而不是在这里猜一个别的模型。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use symbio_plugin_api::chat_node::{
    ChatNode, MessageContent, NodeKind, NodeRole, CHAT_STYLE_TAG_RUN, CHAT_STYLE_TAG_TOOL,
};
use symbio_plugin_api::context::{
    sections, Cadence, ContextRequest, ContextSection, DelegateVerdict, LiveInputs, SectionFit,
};
use symbio_plugin_api::debt::{STAMP_KEY, STAMP_ROLE};
use symbio_plugin_api::events::{
    EVENT_AGENT_CONFIG, EVENT_ARTIFACT_ADDED, EVENT_CHAT_ASSISTANT_FINAL, EVENT_MESSAGE_ADDED,
    EVENT_SCOPE_BRANCH, EVENT_SCOPE_BRANCH_SELECTED, EVENT_TOOL_CALL_REQUESTED,
    EVENT_TOOL_REQUESTED, EVENT_USER_MESSAGE,
};
use symbio_plugin_api::port::{
    PortErrorClass, PortExecContext, PortExecutor, PortFact, PortFactEmit, PortInput, PortOutcome,
    PortProvider, PortReply,
};
use symbio_plugin_api::text::{default_tokenizer, HeuristicTokenizer, Tokenizer};
use symbio_plugin_api::{
    llm_short_id, removed_ids, unselected_roots, CapabilityMeta, ClosureReason, Entity, ExecEnv,
    ExecEventSink, ExecTranscriptWriter, FactDraft, PluginError, PromptMessage, Verb, EVENT_FAILED,
    EVENT_RESPONSE,
};

use crate::provider::{ModelProvider, RoundRuntime};
use crate::round::{ModelFinishReason, RoundOutput, RoundToolCallInfo};

/// 本插件服务的端口名（提供者自己定义；契约层不认识它）。
pub(crate) const MODEL_PORT: &str = "model";

/// 压缩快照的事实种类：**已有种类**，声明 owner 是
/// `crates/symbio-plugin-agent/src/declarations.rs`。本 crate 只读、不声明；
/// 名字由 owner 的清单生成到 `plugin-api`，本 crate import 同一常量。
///
/// `message.removed` 同理：owner 是 agent，本 crate 只读。
use symbio_plugin_api::events::{EVENT_AGENT_CONSOLIDATED, EVENT_MESSAGE_REMOVED};

/// `port.model` 的提供者：当次生效者 + 完整目录（严格解析用）。
///
/// 目录 = 全部已启用的 provider（与能力目录同一批 `BoundProvider`）；生效者
/// 必然是目录一员（不在 ⇒ traverse 不注册本行，见模块文档）。`preferred`
/// 查目录不中生 ⇒ 落回生效者——降级方向只有这一处定义。
pub(crate) struct ModelPort {
    active: Arc<dyn ModelProvider>,
    catalog: Vec<Arc<dyn ModelProvider>>,
}

impl ModelPort {
    pub(crate) fn new(
        active: Arc<dyn ModelProvider>,
        catalog: Vec<Arc<dyn ModelProvider>>,
    ) -> Self {
        Self { active, catalog }
    }
}

impl PortProvider for ModelPort {
    fn ports(&self) -> Vec<String> {
        vec![MODEL_PORT.to_string()]
    }

    fn provider_id(&self) -> &str {
        self.active.provider_id()
    }

    /// 通用执行面（`DE-048`  裁决一）：一次往返的请求构造、流式帧、工具调用
    /// 累计、用量与计价、终止判定都在执行体里；环只把 `request` 载荷原样交进来。
    fn executor(&self) -> Option<Arc<dyn PortExecutor>> {
        Some(Arc::new(ModelExecutor {
            active: self.active.clone(),
            catalog: self.catalog.clone(),
        }))
    }
}

/// `request(port=model)` 的载荷（行契约由 model 插件自己持有，环不认识这些键）。
///
/// 这里只有**身份与选择**：正文输入（system prompt / messages / tools）由执行体
/// 从事实读面取——载荷不装载它们（`D` 陈述的执行体自解释）。
#[derive(Debug, serde::Deserialize)]
struct RoundTripRequest {
    /// 首选模型配置地址；不在目录 ⇒ 落回当次生效者（与内部问答同一规则）。
    #[serde(default)]
    model_adr: Option<String>,
    #[serde(default)]
    root_id: String,
    /// 记账与装配用的容器事实：`response` 载荷的 `root_id` / `principal`、
    /// `calls` 的 `call_key` 都从这里取，环不再代装配。
    #[serde(default)]
    principal: String,
}

/// 一次往返是否对读者说话：只认环盖的 `stamp.role`，不比较端口名。
fn is_reader_reply(payload: &serde_json::Value) -> bool {
    payload
        .get(STAMP_KEY)
        .and_then(|stamp| stamp.get(STAMP_ROLE))
        .and_then(serde_json::Value::as_str)
        == Some("reader")
}

/// 把载荷里的 `messages`（ChatNode 数组）逐条译成请求消息。
///
/// `message.added` 与 `agent.consolidated` 的载荷同一形状（都是整份/追加的节点
/// 列表），译法必须只有这一处：两处各译一遍，迟早有一处把 Notice 的摘要丢掉。
fn append_payload_nodes(messages: &mut Vec<PromptMessage>, payload: &serde_json::Value) {
    let nodes = payload
        .get("messages")
        .and_then(serde_json::Value::as_array)
        .map(|nodes| {
            nodes
                .iter()
                .filter_map(|node| serde_json::from_value::<ChatNode>(node.clone()).ok())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for node in nodes {
        // 压缩快照的摘要节点是 `Notice` 且不带 `role`：在请求里它就是一条 user 消息
        // （与转写投影对快照载体的读法一致）。
        let role = match node.node_role().unwrap_or(NodeRole::User) {
            NodeRole::User => "user",
            NodeRole::Assistant => "assistant",
            NodeRole::Tool => "tool",
            NodeRole::System => "system",
        };
        let text = node
            .content
            .as_ref()
            .map(MessageContent::to_text)
            .unwrap_or_default();
        if !text.trim().is_empty() {
            messages.push(PromptMessage {
                role: role.into(),
                text,
                tool_call_id: None,
                tool: None,
                tool_calls: None,
            });
        }
    }
}

/// [`round_input`] 的返回视图：system_prompt / tools / messages / 轮次序号 /
/// 别名表 / workdir（六格各有主，命名只为签名可读）。
type RoundInputView = (
    String,
    Vec<CapabilityMeta>,
    Vec<PromptMessage>,
    u32,
    BTreeMap<String, String>,
    Option<String>,
);

/// 一次往返的输入视图：**全从事实读**（写方是谁不问）。
///
/// - system prompt / tools / workdir：最近一条 `agent.config` 事实的同名字段
///   （无则空）；workdir 属于智能体不属于模型（DE-066 §3），缺席 ⇒ `None`；
/// - messages：`user.message`、本端口已落的 `response`、工具产物 `artifact.added`、
///   以及轮内追加的 `message.added`（含 `elision` 的省略形态）。
///
/// 返回值第四格是本轮**第几次**模型请求（0 = 首幕）：`message.added` 与省略区间
/// 都需要它之外的历史，而发言级上下文段只在首幕取一次。
fn round_input(facts: &[PortFact], events: &[symbio_plugin_api::Event]) -> RoundInputView {
    let config = facts
        .iter()
        .rev()
        .find(|fact| fact.kind == EVENT_AGENT_CONFIG);
    let system_prompt = config
        .and_then(|fact| fact.payload.get("system_prompt"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let workdir = config
        .and_then(|fact| fact.payload.get("workdir"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(str::to_string);
    let tools = config
        .and_then(|fact| fact.payload.get("tools"))
        .and_then(|value| serde_json::from_value::<Vec<CapabilityMeta>>(value.clone()).ok())
        .unwrap_or_default();
    // 装配期下发的「canonical → wire」别名表：缺字段 / 老夹具 ⇒ 空表，
    // 协议侧回退工具名本身。清单装配与四个协议读同一份数据。
    let tool_aliases = config
        .and_then(|fact| fact.payload.get("tool_aliases"))
        .and_then(|value| serde_json::from_value::<BTreeMap<String, String>>(value.clone()).ok())
        .unwrap_or_default();

    // `message.added` 的省略形态：`elision` 记的是**被取代的入库区间**（seq 闭区间）。
    // 区间是事实的身份，不在载荷里猜：`facts` 的 id 与 `events` 的 id 同源。
    let seq_of: HashMap<&str, u64> = events
        .iter()
        .filter_map(|e| e.seq.as_ref().map(|s| (e.event_id.as_str(), s.value())))
        .collect();
    let elided: Vec<(u64, u64)> = facts
        .iter()
        .filter(|fact| fact.kind == EVENT_MESSAGE_ADDED)
        .filter_map(|fact| {
            let elision = fact.payload.get("elision")?;
            Some((elision.get("from")?.as_u64()?, elision.get("to")?.as_u64()?))
        })
        .collect();

    // 被重试 / 切换换下的支：那些轮根下的产出不进请求包（转写里照留，切回去还在）。
    // 「哪一支是活的」是事实层判断，折法住在 `symbio_platform::kernel::event::branch`（DE-051
    // ）：投影、请求包裁支、这里读的是同一个函数。「还在不在」的证据与转写投影
    // 同源（`message.removed`），两处对同一份历史因此得出同一组隐藏支。
    let removed = removed_ids(events, EVENT_MESSAGE_REMOVED);
    let hidden_branches = unselected_roots(
        events,
        |id| !removed.contains(id),
        EVENT_SCOPE_BRANCH,
        EVENT_SCOPE_BRANCH_SELECTED,
    );

    let mut messages = Vec::new();
    // 被省略区间的工具结果：连它的**调用**一起不要。留一条没有结果的调用，
    // 降级路径会补一条「执行被中断」的占位 tool 消息——省略就漏了（t91）。
    let elided_calls: Vec<&str> = facts
        .iter()
        .filter(|fact| fact.kind == EVENT_ARTIFACT_ADDED)
        .filter(|fact| {
            seq_of
                .get(fact.id.as_str())
                .is_some_and(|seq| elided.iter().any(|(from, to)| (*from..=*to).contains(seq)))
        })
        .filter_map(|fact| {
            fact.payload
                .get("tool_call_id")
                .and_then(serde_json::Value::as_str)
        })
        .collect();
    // 本轮第几次模型请求（0 = 首幕）：最后一条 `user.message` 之后数应答轮。
    let mut round = 0u32;
    // 同一句话可能落两格：模型行的 `response`（环的收据）与智能体的
    // `chat.assistant.final`（轮末投影）在收束轮里带**同一个 `text_id`**——那是同一个
    // 文本节点的身份。回灌只认第一格，否则同一句话在请求里出现两次（t46 基线第 7 条）。
    let mut seen_texts: HashSet<String> = HashSet::new();
    // 压缩快照：`agent.consolidated` 的载荷是**整份消息列表**，取代它之前的一切
    //。请求视图也必须从这份列表起折——少了这一步，压缩只改对话面、
    // 模型仍读全量历史（同一段历史两个读法），而且水位只涨不落：每轮都欠一次压缩。
    let snapshot_at = facts.iter().rposition(|fact| {
        fact.kind == EVENT_AGENT_CONSOLIDATED
            && fact
                .payload
                .get("messages")
                .and_then(serde_json::Value::as_array)
                .is_some()
    });
    if let Some(index) = snapshot_at {
        append_payload_nodes(&mut messages, &facts[index].payload);
    }
    for fact in facts.iter().skip(snapshot_at.map_or(0, |index| index + 1)) {
        // 换下的支：轮根命中隐藏集的产出不进请求包。共同祖先（用户发言、轮内补充、
        // 快照基线）不带 `root_id`，因此不会被这一刀误伤。
        if let Some(root) = fact
            .payload
            .get("root_id")
            .and_then(serde_json::Value::as_str)
        {
            if hidden_branches.contains(root) {
                continue;
            }
        }
        if let Some(seq) = seq_of.get(fact.id.as_str()) {
            if elided.iter().any(|(from, to)| (*from..=*to).contains(seq)) {
                continue;
            }
        }
        match fact.kind.as_str() {
            EVENT_USER_MESSAGE => {
                round = 0;
                if let Some(text) = fact.payload.get("text").and_then(serde_json::Value::as_str) {
                    if !text.trim().is_empty() {
                        messages.push(PromptMessage {
                            role: "user".into(),
                            text: text.to_string(),
                            tool_call_id: None,
                            tool: None,
                            tool_calls: None,
                        });
                    }
                }
            }
            // 轮内追加的消息（省略说明）：id 写的是它取代的区间，这里按
            // 节点自己的身份回灌成一条普通消息——读侧不解释「为什么」。
            EVENT_MESSAGE_ADDED => append_payload_nodes(&mut messages, &fact.payload),
            EVENT_RESPONSE if is_reader_reply(&fact.payload) => {
                // 收束轮可能与 `chat.assistant.final` 同文本（见 `first_text`）。
                if !first_text(&mut seen_texts, fact) {
                    continue;
                }
                round = round.saturating_add(1);
                let text = fact
                    .payload
                    .get("text")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                // 声明里的调用身份**只取 provider 交回的 wire id**：`tool.requested` /
                // `artifact.added` / 工具结果用的都是它。载荷里的 `id`（节点身份）只作
                // 显示与链接配对，不参与任何匹配——两套 id 混用会让装配误判「结果没
                // 嵌进来」，于是多推一条降级的 assistant 复读（t3 的断点）。
                let tool_calls = fact
                    .payload
                    .get("tool_calls")
                    .and_then(serde_json::Value::as_array)
                    .map(|calls| {
                        let root = fact
                            .payload
                            .get("root_id")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        calls
                            .iter()
                            .enumerate()
                            .map(|(idx, c)| {
                                let name = c
                                    .get("name")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or("<unnamed>");
                                // 与 `dispatch_calls` 同一条兜底：provider 没给 id 时两边
                                // 必须写出同一个合成键，否则工具结果的 `tool_call_id`
                                // 与声明对不上，复读又回来。
                                let id = c
                                    .get("wire_id")
                                    .and_then(serde_json::Value::as_str)
                                    .filter(|s| !s.trim().is_empty())
                                    .or_else(|| c.get("id").and_then(serde_json::Value::as_str))
                                    .map(str::to_string)
                                    .unwrap_or_else(|| format!("call_{}_{}_{}", name, root, idx));
                                symbio_plugin_api::PromptToolCall {
                                    id,
                                    name: name.to_string(),
                                    arguments: c
                                        .get("arguments")
                                        .cloned()
                                        .unwrap_or(serde_json::Value::Null),
                                }
                            })
                            .collect::<Vec<_>>()
                    })
                    .map(|calls| {
                        calls
                            .into_iter()
                            .filter(|call| !elided_calls.contains(&call.id.as_str()))
                            .collect::<Vec<_>>()
                    })
                    .filter(|calls: &Vec<symbio_plugin_api::PromptToolCall>| !calls.is_empty());
                if !text.trim().is_empty() || tool_calls.as_ref().is_some_and(|c| !c.is_empty()) {
                    messages.push(PromptMessage {
                        role: "assistant".into(),
                        text,
                        tool_call_id: None,
                        tool: None,
                        tool_calls,
                    });
                }
            }
            // 终答也要回灌正文：收束轮可能只有 `chat.assistant.final`（没有模型行的
            // `response`）——漏了它下一轮的对话线就断一截。两格同时存在时由
            // [`first_text`] 按 `text_id` 去重，同一句只进请求一次。
            EVENT_CHAT_ASSISTANT_FINAL => {
                if !first_text(&mut seen_texts, fact) {
                    continue;
                }
                round = round.saturating_add(1);
                if let Some(text) = fact.payload.get("text").and_then(serde_json::Value::as_str) {
                    if !text.trim().is_empty() {
                        messages.push(PromptMessage {
                            role: "assistant".into(),
                            text: text.to_string(),
                            tool_call_id: None,
                            tool: None,
                            tool_calls: None,
                        });
                    }
                }
            }
            EVENT_ARTIFACT_ADDED => {
                let (Some(tool), Some(call_id)) = (
                    fact.payload.get("tool").and_then(serde_json::Value::as_str),
                    fact.payload
                        .get("tool_call_id")
                        .and_then(serde_json::Value::as_str),
                ) else {
                    continue;
                };
                let text = fact
                    .payload
                    .get("text")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                messages.push(PromptMessage {
                    role: "tool".into(),
                    text: text.to_string(),
                    tool_call_id: Some(call_id.to_string()),
                    tool: Some(tool.to_string()),
                    tool_calls: None,
                });
            }
            _ => {}
        }
    }
    (system_prompt, tools, messages, round, tool_aliases, workdir)
}

/// 这条应答事实的文本节点身份是否**首次出现**。
///
/// 收束轮把同一句终答落两格：模型行的 `response`（环的收据）与智能体的
/// `chat.assistant.final`（轮末投影），两者的 `text_id` 不变。回灌只认第一格，
/// 否则请求里同一句话出现两次。`text_id` 缺失/为空 ⇒ 没有身份可比，返回 `true`
/// （宁可重复，也不误删）。
fn first_text(seen: &mut HashSet<String>, fact: &PortFact) -> bool {
    let Some(id) = fact
        .payload
        .get("text_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return true;
    };
    seen.insert(id.to_string())
}

/// 装配侧取段：发言级段只在首幕取一次，请求级段每次请求都取。
///
/// 段身份来自 provider 自己声明的 [`ContextSection::slot`]（宿主不拼名字）；
/// 这里只做「空段过滤 + 按节奏追加」，判断仍留在 provider 侧。
fn context_sections(
    events: &[symbio_plugin_api::Event],
    tools: &[CapabilityMeta],
    principal: &str,
    round: u32,
) -> Vec<ContextSection> {
    let query = events
        .iter()
        .rev()
        .find(|e| e.kind == EVENT_USER_MESSAGE)
        .and_then(|e| e.payload.get("text").and_then(serde_json::Value::as_str));
    let base = ContextRequest {
        request_round: round,
        principal,
        query,
        facts: events,
        recall: None,
        live: None,
    };
    let mut out = Vec::new();
    if round == 0 {
        out.extend(sections(&base, Cadence::Utterance));
    }
    let live = LiveInputs {
        tools,
        // Q1 的判定归控制面；模型端口这里只负责「请求已经发出」，不代判委派。
        delegate: DelegateVerdict::NotJudged,
    };
    let with_live = ContextRequest {
        live: Some(&live),
        ..base
    };
    out.extend(sections(&with_live, Cadence::Request));
    out.retain(|section| !section.text.trim().is_empty());
    out
}

/// 单条请求消息的固定结构开销（角色 / 分隔符等）。
const PER_MESSAGE_OVERHEAD: usize = 8;

/// 估算本轮**已占用**的 token：历史消息 + 请求级固定开销（system prompt + 工具定义）。
///
/// 与段成本的计量共用 `default_tokenizer()`——预算与成本必须同一把尺；
/// 各算各的就会出现「水位说满了、段却以为自己还有空间」。
fn estimate_prompt_tokens(
    system_prompt: &str,
    tools: &[CapabilityMeta],
    messages: &[PromptMessage],
) -> usize {
    prompt_tokens_with(default_tokenizer(), system_prompt, tools, messages)
}

/// 用**指定尺子**量一次请求的输入体量（system prompt + 工具定义 + 消息）。
///
/// 为什么要能换尺子：上面那条  说的是**预算与成本**必须同尺；
/// 校准回灌的分母是唯一的例外，且必须例外——把校准后的读数当分母，观测比值就
/// 依赖当前系数，不动点解是 √(真实比值) 而不是真实比值（自反馈偏差），
/// 所以分母一律用未校准的 [`HeuristicTokenizer`]。
///
/// 量的是**发出去的那一整套**（含工具定义），不是只有消息正文：provider 报的
/// `input` 用量含它，分母少算工具定义，比值就会系统性偏大，校准系数被压下去。
fn prompt_tokens_with(
    tok: &dyn Tokenizer,
    system_prompt: &str,
    tools: &[CapabilityMeta],
    messages: &[PromptMessage],
) -> usize {
    let mut total = tok.count(system_prompt);
    for cap in tools {
        // 工具定义实际发出去的是名字 + 描述 + 参数 Schema（与 adapter 的线格式同源）。
        let schema = cap.input_schema.to_string();
        total += tok.count(&format!("{} {} {}", cap.name, cap.description, schema));
    }
    for message in messages {
        total += PER_MESSAGE_OVERHEAD;
        if !message.text.is_empty() {
            total += tok.count(&message.text);
        }
        if let Some(tool) = &message.tool {
            total += tok.count(tool);
        }
        for call in message.tool_calls.iter().flatten() {
            total += tok.count(&call.name);
            total += tok.count(&call.arguments.to_string());
        }
    }
    total
}

/// 段预算：上下文上限减去**已经被占用**的那一体（历史 + system prompt + 工具）。
///
/// 上限取本 provider 的**有效上下文**（`effective_context_tokens`，线上限与用户设置取小），
/// 与收束轮水位是同一个数——段裁剪和水位不许各认一个上限。
fn section_budget(
    system_prompt: &str,
    tools: &[CapabilityMeta],
    messages: &[PromptMessage],
    context_limit: usize,
) -> usize {
    context_limit.saturating_sub(estimate_prompt_tokens(system_prompt, tools, messages))
}

/// 一次模型往返的执行体。
struct ModelExecutor {
    active: Arc<dyn ModelProvider>,
    catalog: Vec<Arc<dyn ModelProvider>>,
}

#[async_trait::async_trait]
impl PortExecutor for ModelExecutor {
    async fn execute(&self, exec: PortExecContext, input: PortInput) -> PortOutcome {
        let request: RoundTripRequest = match serde_json::from_value(input.payload) {
            Ok(request) => request,
            Err(error) => {
                let why = format!("模型请求载荷不可读：{error}");
                // 连载荷都读不出来，这一笔也必须收口（`failed` 由执行体落格）。
                emit_outcome(
                    &exec.emit,
                    "failed-outcome".to_string(),
                    EVENT_FAILED,
                    Verb::Asserted,
                    serde_json::json!({ "status": "failed", "why": &why }),
                )
                .await;
                return PortOutcome::failed(PortErrorClass::NonRetryable, why);
            }
        };
        // 事实读面由宿主实现、环只转交：正文输入全从事实取，载荷只带身份与选择。
        let events = exec
            .reader
            .as_ref()
            .map(|reader| reader.events())
            .unwrap_or_default();
        let facts = exec
            .reader
            .as_ref()
            .map(|reader| reader.facts())
            .unwrap_or_default();
        let (system_prompt, tools, messages, round, tool_aliases, workdir) =
            round_input(&facts, &events);
        // 显式选过模型却查不到（被删除 / 停用 / 地址非法）⇒ 回落生效者，但**必须出声**：
        // 静默换模型会让用户以为还在用 A，实际应答的是 B（实测踩过：智能体指向已删除的
        // provider，界面仍显示旧地址，回答却来自默认模型）。
        let requested = request.model_adr.as_deref().filter(|adr| !adr.is_empty());
        let provider = requested
            .and_then(crate::plugin::config_id_of)
            .and_then(|id| self.catalog.iter().find(|p| p.provider_id() == id))
            .unwrap_or_else(|| {
                if let Some(adr) = requested {
                    symbio_plugin_api::plugin_warn!(
                        "model",
                        "模型地址 {adr} 未命中可用 Provider（已删除 / 已停用或地址非法），\
                         本轮回落到生效者 {}",
                        self.active.provider_id()
                    );
                }
                &self.active
            });
        // 运行期环境（DE-066 §3）：CLI 智能体续谈只在 provider 持有智能体时读回——
        // 最近一条同 provider 的 `model.cli_session` 事实；空 / 缺席 = 失效标记
        // ⇒ `None`（下轮开新智能体）。`http` 型两者都不消费，装配无副作用。
        let cli_session = if provider.cli_session_enabled() {
            latest_cli_session(&facts, provider.provider_id())
        } else {
            None
        };
        let runtime = RoundRuntime {
            cli_session,
            workdir,
        };
        // 请求构造归执行体（ 裁决一 /  裁决二）：环交进的是**值**
        // （`PromptMessage`），线格式在这里收口。
        // 段注入：发言级段与请求级段都拼在**历史之前**、`role: system`。
        //
        // 段预算：预算 = **配置上限** − 历史与固定开销。这里读 `max_context_tokens`
        // 而不是 `effective_context_tokens`：后者会发起上下文探测（四个并发 HTTP），
        // 每轮请求前多付一次出口往返，而预算只需要一个上界——旧环的 `context_limit`
        // 同样是配置值。服务端上报的较小上限由收束轮水位那一处 `effective` 承担读数。
        let context_limit = provider.max_context_tokens() as usize;
        let context = context_sections(&events, &tools, &request.principal, round);
        let budget = section_budget(&system_prompt, &tools, &messages, context_limit);
        let (context, fit) = {
            use symbio_plugin_api::text::{default_tokenizer, Tokenizer};
            let tok = default_tokenizer();
            symbio_plugin_api::context::fit_sections(context, budget, |text| tok.count(text))
        };
        let section_count = context.len() + fit.dropped.len();
        if fit.trimmed() {
            // 只在真的裁了才出声：各段皆空是常态，逐轮打印会把日志淹掉。
            symbio_plugin_api::plugin_info!(
                "model",
                "[section-budget] 预算 {} token、需求 {}、保留 {}；裁掉 {} 段（{:?}）；超界 {}",
                fit.budget,
                fit.demanded,
                fit.kept_cost,
                fit.dropped.len(),
                fit.dropped,
                fit.over()
            );
        }
        let mut prompt = Vec::with_capacity(context.len() + messages.len());
        for section in context {
            prompt.push(PromptMessage {
                role: "system".into(),
                text: section.text,
                tool_call_id: None,
                tool: None,
                tool_calls: None,
            });
        }
        prompt.extend(messages);
        let wire = wire_messages(&prompt);
        let started = std::time::Instant::now();
        // 流式增量是**瞬时帧**，不进事实表（ 两条通道）：provider 往 `env.sink()`
        // 写帧，这一出口记下节点 id 与半截正文（供 `response` / `failed` 载荷使用），
        // 再原样转发给展示出口。丢帧不影响正确性——终稿以 `response` 为准。
        let rows = Arc::new(StreamRows::new(exec.sink.clone()));
        let env = ExecEnv::new(ExecEventSink::direct(rows.clone()), exec.abort.clone());
        let mut world_kind = EVENT_FAILED;
        // 工具轮：**一次一轮一条** `tool.requested`（载荷 = 本轮调用清单）。
        let mut requested: Option<serde_json::Value> = None;
        // 本轮 CLI 侧会话 id（仅 `stdio` 型填写）：轮末据此落 `model.cli_session`。
        let mut cli_session_out: Option<String> = None;
        let outcome = match tokio::select! {
            biased;
            // 中止（`DE-047` 驱动级信号）：置位即放弃这次往返——drop 掉 future
            // 就断开 HTTP / SSE，落到下面的 `Err(PluginError::Aborted)` 分支，
            // 半截正文由 `rows.snapshot()` 留痕。工具侧的读方是同一个 `exec.abort`。
            _ = exec.abort.cancelled() => Err(PluginError::Aborted),
            result = provider
                // internal-model-allow IM-001/gate: 端口执行体转发欠债行给的工具集（ 裁决一）。
                .round_trip(&system_prompt, &wire, &tools, &tool_aliases, &request.root_id, &runtime, &env) => result,
        } {
            Ok(output) => {
                cli_session_out = output.cli_session.clone();
                // 校准回灌：provider 报了实测**输入**用量，就把「实测 / 未校准
                // 估算」交给进程内的 `CalibratedTokenizer`。断在这里校准永远停在初值 1.0，
                // 未校准启发式对 CJK 的高估（实测约 31%）无人修正，压缩预检会把本可成功的
                // 摘要请求误判成「注定超限」。缺席是正常的（协议或桩不保证给），不算缺陷；
                // 分母为 0 的情形由 `feedback` 自己忽略，这里不重复判。
                if let Some(actual) = output.usage.as_ref().and_then(|usage| usage.input) {
                    let estimated = heuristic_prompt_tokens(&system_prompt, &tools, &prompt);
                    default_tokenizer().feedback(actual as usize, estimated);
                }
                // 终答是**独立事实种类**（`chat.assistant.final`）：只有收束轮（无工具调用）
                // 才落它。债表据此排除「这一轮已答完」，而环的 `request` / `sent` / `retry`
                // 因种类不同不误命中——可重试失败后的重试轮不会被提前跳过。
                let is_final = output.tool_calls.is_empty();
                if is_final {
                    world_kind = EVENT_CHAT_ASSISTANT_FINAL;
                } else {
                    world_kind = EVENT_RESPONSE;
                }
                // 应答承载：assistant 正文 + 逐条 `tool_calls` 声明在这里组装，
                // 环只把 `messages` 按序追加、按 `links` 配对。id 取法与环侧旧实现同源
                // （wire id → 节点 id → 合成 `call_<名>_<轮>_<序号>`）。
                let mut messages: Vec<PromptMessage> = Vec::new();
                let mut links = Vec::new();
                // 派发清单只有**一份**构造：`response.calls` 与 `tool.requested.calls`
                // 读的是同一个向量。此前这里另写一遍（只挑 id/name/arguments），
                // 丢弃标记就是在那一遍里被剥掉的——同一笔调用于是带着「未执行」的
                // 正文被执行、收据还记成成功。
                let calls = dispatch_calls(&request, &output.tool_calls);
                if !output.text.trim().is_empty() {
                    messages.push(PromptMessage {
                        role: "assistant".into(),
                        text: output.text.trim().to_string(),
                        tool_call_id: None,
                        tool: None,
                        tool_calls: None,
                    });
                }
                for (index, call) in output.tool_calls.iter().enumerate() {
                    let name = call.name.as_deref().unwrap_or("<unnamed>");
                    let id = calls[index]["id"].as_str().unwrap_or_default().to_string();
                    if let Some(key) = call.id.clone().filter(|s| !s.trim().is_empty()) {
                        links.push((key, id.clone()));
                    }
                    messages.push(PromptMessage {
                        role: "assistant".into(),
                        text: format!("调用工具 {} {}", name, call.arguments),
                        tool_call_id: Some(id.clone()),
                        tool: Some(name.to_string()),
                        tool_calls: Some(vec![symbio_plugin_api::PromptToolCall {
                            id,
                            name: name.to_string(),
                            arguments: call.arguments.clone(),
                        }]),
                    });
                }
                if !calls.is_empty() {
                    requested = Some(serde_json::json!({
                        "root_id": request.root_id,
                        "calls": calls,
                    }));
                }
                // 一次往返的终稿 → `response` 载荷：正文 / 思考、节点身份、终答折叠、
                // 用量与工具调用集合展开都由执行体装配。
                let mut payload =
                    outcome_payload(&request, Some(&output), &rows.snapshot(), started, None);
                // 上下文水位：收束轮才写（中途工具轮的请求体积不代表最终水位）。
                // 实测输入用量缺席时只缺「已用」读数，段预算读数仍独立成立。
                if is_final {
                    let watermark = context_watermark(
                        &output,
                        provider.effective_context_tokens().await,
                        (section_count > 0).then_some(&fit),
                        section_count,
                    );
                    if let Some(watermark) = watermark {
                        payload["context"] = watermark;
                    }
                    // 收束格必须写明这一轮为什么停（`closure_reason_closed`）：自然结束
                    // 是 `completed`，撞长度上限是 `exhausted`。`chat.assistant.fallback`
                    // 开始写 `reason` 之后，这一段成为「所有终结格都要带 reason」的边界
                    // ——模型自己是终答的写方，这里不能空着（t47 的八条不变量）。
                    payload["reason"] = serde_json::json!(if output.finish.is_length() {
                        ClosureReason::Exhausted.as_str()
                    } else {
                        ClosureReason::Completed.as_str()
                    });
                }
                // ── 空正文收束不是「答完了」 ─────────────────────────────
                //
                // 收束轮拿不出可交付正文时仍以 `final` 收口，会把「被长度上限截断」
                // 与「模型什么都没说」压成同一条 CLI 通用兜底（t77）。判据按写侧
                // 折好的 `answer` 走：`text` 空但 `answer` 有内容 ⇒ 仍是成功收束
                // （「思考即正文」，t55）；两者都空 ⇒ 失败事实，保留已到的思考，
                // 原因如实说截断——不许放宽成「只要有字就行」。
                let answer_empty = match payload.get("answer").and_then(|v| v.as_str()) {
                    Some(answer) => answer.trim().is_empty(),
                    None => true,
                };
                if is_final && answer_empty {
                    let why = if output.finish.is_length() {
                        "模型输出在长度上限处被截断，未产出可交付正文"
                    } else {
                        "模型未产出可交付正文"
                    };
                    PortOutcome {
                        facts: vec![outcome_payload(
                            &request,
                            // 保留本轮产出：`answer` 因截断被折空，但 `reasoning`
                            // 仍是草稿——它要以**思考事实**入格，不能当没发生过。
                            Some(&output),
                            &rows.snapshot(),
                            started,
                            Some(("failed", why)),
                        )],
                        error: Some((PortErrorClass::NonRetryable, why.to_string())),
                        ..PortOutcome::ok()
                    }
                } else {
                    PortOutcome {
                        facts: vec![payload],
                        error: None,
                        // 中性承载：通用端口不认模型侧消息类型，模型插件
                        // 把自己的往返产物折成不透明值交给环，环只传递、不解释。
                        reply: PortReply {
                            messages: messages
                                .iter()
                                .map(|m| serde_json::to_value(m).unwrap_or_default())
                                .collect(),
                            links,
                        },
                        ..PortOutcome::ok()
                    }
                }
            }
            Err(PluginError::Aborted) => PortOutcome {
                // 半截产出仍要留痕：中止是这一笔的状态，不是「没有发生过」。
                facts: vec![outcome_payload(
                    &request,
                    None,
                    &rows.snapshot(),
                    started,
                    Some(("aborted", "aborted")),
                )],
                error: Some((PortErrorClass::NonRetryable, "aborted".to_string())),
                ..PortOutcome::ok()
            },
            Err(PluginError::RateLimited(why)) => PortOutcome {
                facts: vec![outcome_payload(
                    &request,
                    None,
                    &rows.snapshot(),
                    started,
                    Some(("failed", &why)),
                )],
                error: Some((PortErrorClass::Retryable, why)),
                ..PortOutcome::ok()
            },
            Err(error) => {
                let why = error.to_string();
                PortOutcome {
                    facts: vec![outcome_payload(
                        &request,
                        None,
                        &rows.snapshot(),
                        started,
                        Some(("failed", &why)),
                    )],
                    error: Some((PortErrorClass::NonRetryable, why)),
                    ..PortOutcome::ok()
                }
            }
        };
        // 收束闸 · 发言分支：主体未持 `reply.*` ⇒ 不落 `chat.assistant.final`。
        // `agent.close-scope` 以它为欠债来源（`Decl.owes.source`），不落它 ⇒ 本轮
        // 派生事实（记忆 / 任务 / 承诺）与 `agent.settled` 都不产生——拒绝要落到
        // 收束层（t73）。答案仍经 `reply` 回给调用方：收束格是记录，不是呈现。
        //
        // 判的对象取**请求上下文的主体**（主体地址的纯派生），与工具端同一取值口径；
        // 载荷里的 `principal` 是记账字段，不是授权判据。
        let gate_principal = {
            use symbio_plugin_api::PluginInvokeRequestExt;
            exec.ctx
                .as_deref()
                .and_then(|ctx| ctx.get(symbio_plugin_api::AGENT_PRINCIPAL))
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        let Some(gate_principal) = gate_principal else {
            // 主体缺失就是装配错误：**不回落** `agent/main`，也不回落 `"user"`。
            return PortOutcome::failed(
                PortErrorClass::NonRetryable,
                "模型执行体缺少智能体主体：装配层未设主体地址（拒绝回落）",
            );
        };
        let speech_denied = outcome.error.is_none()
            && world_kind == EVENT_CHAT_ASSISTANT_FINAL
            && !symbio_plugin_api::production_matrix().can_reply(&gate_principal);
        // 账：`chat.assistant.final` / `response` / `failed` 由执行体经宿主写口落格；
        // 信封（`verb`）由这里按事实种类给，键由 `emit_outcome` 按同一身份构造。
        if let Some(payload) = outcome.facts.first() {
            let kind = if outcome.error.is_none() {
                world_kind
            } else {
                EVENT_FAILED
            };
            if speech_denied {
                // 拒绝也要留痕：读者按**格位 + 载荷的语音键**配对——`(Scope, Asserted)`
                // 且 `key = chat.assistant.final`、`root_id` 归属本轮，把这一轮的答复挡在
                // 对话面之外（`rebuild::denied_speech`）。名字是本插件私有的
                // `model.speech.denied`，读者不按名字取。
                emit_outcome(
                    &exec.emit,
                    format!("deny-{}-speech", request.root_id),
                    crate::vocab::EVENT_MODEL_SPEECH_DENIED,
                    Verb::Asserted,
                    serde_json::json!({
                        "port": MODEL_PORT,
                        "key": EVENT_CHAT_ASSISTANT_FINAL,
                        "root_id": &request.root_id,
                        "detail": &request.principal,
                        "reason": "denied",
                    }),
                )
                .await;
            } else {
                let (key, verb) = if kind == EVENT_CHAT_ASSISTANT_FINAL {
                    (format!("{kind}:{}", request.root_id), Verb::Closed)
                } else {
                    (format!("{kind}-outcome"), Verb::Asserted)
                };
                emit_outcome(&exec.emit, key, kind, verb, payload.clone()).await;
            }
        }
        // 工具轮的世界事实：`tool.requested` 是组织键（一轮一条），`tool.call.requested`
        // 是逐笔债的标记（按 `calls[]` 一调用一条）。债表只问标记存在性，不读
        // `tool.requested` 的载荷。身份取本次派发的幂等键（一轮一次，跨轮天然不同），
        // 标记键再拼 `call_id`——同一 `(request_id, call_id)` 重试由事实源按 `event_id`
        // 吸收，不会长出第二条。
        if let Some(payload) = requested {
            let request_id = format!("{EVENT_TOOL_REQUESTED}:{}", exec.idempotency_key);
            emit_outcome(
                &exec.emit,
                request_id.clone(),
                EVENT_TOOL_REQUESTED,
                Verb::Asserted,
                payload.clone(),
            )
            .await;
            let markers: Vec<FactDraft> = payload["calls"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|call| {
                    let call_id = call.get("id").and_then(serde_json::Value::as_str)?;
                    Some(FactDraft {
                        key: format!("{EVENT_TOOL_CALL_REQUESTED}:{request_id}:{call_id}"),
                        kind: EVENT_TOOL_CALL_REQUESTED.to_string(),
                        entity: Entity::Scope,
                        verb: Verb::Asserted,
                        payload: serde_json::json!({
                            "request_id": request_id.clone(),
                            "call_id": call_id,
                        }),
                        produced_by: None,
                    })
                })
                .collect();
            if !markers.is_empty() {
                exec.emit.emit(markers).await;
            }
        }
        // CLI 智能体事实（DE-066 §3.1）：`stdio` 型 provider 生效时每轮恰落一条——
        // 成功 ⇒ 本轮 CLI 会话 id（下轮 `-r` 续谈）；失败 / 中止 ⇒ 失效标记（空
        // `session_id`，下轮开新 CLI 会话）。两类键不同，同轮成功 + 失效可共存，
        // 读者按 seq 取最新一条。幂等键含 `root_id`：重放被事实源吸收。
        if provider.cli_session_enabled() {
            let provider_id = provider.provider_id();
            let (key, session_id) = match cli_session_out
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
            {
                Some(id) => (
                    format!("cli-session-{}-{}", request.root_id, provider_id),
                    id.to_string(),
                ),
                None => (
                    format!("cli-session-invalid-{}-{}", request.root_id, provider_id),
                    String::new(),
                ),
            };
            emit_outcome(
                &exec.emit,
                key,
                crate::vocab::EVENT_MODEL_CLI_SESSION,
                Verb::Asserted,
                serde_json::json!({
                    "provider_id": provider_id,
                    "session_id": session_id,
                }),
            )
            .await;
        }
        outcome
    }
}

/// 读回同 provider 的最近一条 CLI 智能体 id（DE-066 §3.1）。
///
/// `session_id` 空 / 缺席 = 失效标记（CLI 报错退出时落的），折成 `None`——
/// 下轮自然开新智能体。找不到事实同样是 `None`（首轮）。
fn latest_cli_session(facts: &[PortFact], provider_id: &str) -> Option<String> {
    facts
        .iter()
        .rev()
        .find(|fact| {
            fact.kind == crate::vocab::EVENT_MODEL_CLI_SESSION
                && fact
                    .payload
                    .get("provider_id")
                    .and_then(serde_json::Value::as_str)
                    == Some(provider_id)
        })
        .and_then(|fact| {
            fact.payload
                .get("session_id")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
        })
        .map(str::to_string)
}

/// 执行体落协议事实的统一出口：键与信封由这里构造，只交载荷。
async fn emit_outcome(
    emit: &PortFactEmit,
    key: String,
    kind: &str,
    verb: Verb,
    payload: serde_json::Value,
) {
    emit.emit(vec![FactDraft {
        key,
        kind: kind.to_string(),
        entity: Entity::Scope,
        verb,
        payload,
        produced_by: None,
    }])
    .await;
}

/// 一次请求的**未校准**启发式估算：校准回灌的分母。
///
/// 为什么用原始启发式而不是 [`default_tokenizer`] 的 `count()`：把校准后的值喂回去，
/// 观测比值会依赖当前系数，数学上收敛到 √(真实比值) 而不是真实比值（自反馈偏差）。
/// 量的是 `prompt`（context 段 + 历史消息）而不是 `wire`：`wire_messages` 会把同一
/// 调用的旧工具结果只留最后一条，那已经是**裁剪后**的线格式，分母该对原始输入负责。
fn heuristic_prompt_tokens(
    system: &str,
    tools: &[CapabilityMeta],
    prompt: &[PromptMessage],
) -> usize {
    prompt_tokens_with(&HeuristicTokenizer, system, tools, prompt)
}

/// 收束轮的上下文水位（终答载荷的 `context` 格，读侧折进 Turn 骨架 `meta.context`）。
///
/// 只写**测得到**的数：`request_tokens` 取 provider 回报的实测输入用量，缺席 ⇒ 该读数
/// 缺席（不补 0）；`limit_tokens` 取本 provider 的有效上下文上限。段预算是请求构造时
/// 的真实裁决结果，独立于 provider 是否回报 usage，因此只要有段就一并交出。
///
/// `compress_tokens` 需要 provider 的 `reserved_tokens`，而 `ModelProvider` 不暴露它——
/// 按「不为读数扩 trait」留缺：读数退化成「已用 / 上限」，不自己发明阈值。
fn context_watermark(
    output: &RoundOutput,
    limit: u32,
    fit: Option<&SectionFit>,
    section_count: usize,
) -> Option<serde_json::Value> {
    let request_tokens = output.usage.as_ref().and_then(|usage| usage.input);
    if request_tokens.is_none() && fit.is_none() {
        return None;
    }
    let mut watermark = serde_json::Map::new();
    if let Some(request_tokens) = request_tokens {
        watermark.insert("request_tokens".into(), serde_json::json!(request_tokens));
    }
    if request_tokens.is_some() {
        watermark.insert("limit_tokens".into(), serde_json::json!(limit));
    }
    if let Some(fit) = fit {
        watermark.insert(
            "section_fit".into(),
            serde_json::json!({
                "budget_tokens": fit.budget,
                "demanded_tokens": fit.demanded,
                "kept_tokens": fit.kept_cost,
                "over_tokens": fit.over(),
                "kept_sections": section_count - fit.dropped.len(),
                "dropped_sections": fit.dropped.iter().map(|(slot, cost)| {
                    serde_json::json!({ "slot": slot, "tokens": cost })
                }).collect::<Vec<_>>(),
            }),
        );
    }
    Some(serde_json::Value::Object(watermark))
}

/// 一次往返写进 `response` / `failed` 的载荷（行契约归本插件）。
///
/// 键名与环侧 `output_fields` 同义：`text` / `text_id` / `reasoning` / `reasoning_id` /
/// `answer` / `answer_id` / `truncated` / `principal` / `root_id`，外加本轮的工具调用
/// 集合展开（`tool_calls` 是给环折 `LlmTurn` 的原始值，`calls` 是派发侧读的调用键）。
fn outcome_payload(
    request: &RoundTripRequest,
    output: Option<&RoundOutput>,
    stream: &serde_json::Value,
    started: std::time::Instant,
    stopped: Option<(&str, &str)>,
) -> serde_json::Value {
    let of = |key: &str| {
        stream
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    // 终稿优先取 provider 交回的全文；中止 / 未流式时落回执行体自己观测到的半截。
    let text = match output {
        Some(o) if !o.text.trim().is_empty() => o.text.clone(),
        _ => of("text"),
    };
    let reasoning = match output {
        Some(o) if !o.reasoning.trim().is_empty() => o.reasoning.clone(),
        _ => of("reasoning"),
    };
    // 节点身份由执行体持有：观测到的帧 id 优先，其次 provider 声明的子节点 id，
    // 都没有才按这一笔债的逻辑 id 合成（随事实入格，读侧不再猜）。
    let stream_id = |key: &str| stream.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let text_id = stream_id("text_id")
        .or_else(|| {
            output
                .map(|o| o.response_text_child_id.clone())
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| (!text.trim().is_empty()).then(|| format!("{}-text", request.root_id)));
    let reasoning_id = stream_id("reasoning_id")
        .or_else(|| {
            output
                .map(|o| o.reasoning_child_id.clone())
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| {
            (!reasoning.trim().is_empty()).then(|| format!("{}-reasoning", request.root_id))
        });
    // 终答折叠归执行体：有工具调用的轮次交付正文；收束轮按
    // 正文 → 截断则空 → 端口思考 → 流上思考 的顺序取值；失败轮交付半截正文。
    let answer = match output {
        Some(o) if !o.tool_calls.is_empty() => text.clone(),
        Some(o) => fold_answer(o, &reasoning),
        None => text.clone(),
    };
    let answer_id = symbio_plugin_api::event_output_text_node_id(
        &answer,
        &reasoning,
        text_id.as_deref(),
        reasoning_id.as_deref(),
        Some(&request.root_id),
    );
    let mut payload = serde_json::json!({
        "root_id": request.root_id,
        "text": text,
        "text_id": text_id,
        "reasoning": reasoning,
        "reasoning_id": reasoning_id,
        "answer": answer,
        "answer_id": answer_id,
        "truncated": output.is_some_and(|o| o.finish.is_length()),
        "principal": request.principal,
        "cost_ms": started.elapsed().as_millis() as u64,
    });
    if let Some(o) = output {
        payload["response_id"] = serde_json::json!(o.response_id);
        payload["finish"] = serde_json::json!(finish_str(&o.finish));
        payload["decision"] = serde_json::json!(if o.tool_calls.is_empty() {
            "halt"
        } else {
            "tools"
        });
        // `id` 是节点身份（流式面上那张调用卡），**不参与任何匹配**；匹配只认
        // `wire_id`（provider 交回的 tool_call_id，见 `round_input` 的声明装配）。
        payload["tool_calls"] = serde_json::json!(o
            .tool_calls
            .iter()
            .map(|call| serde_json::json!({
                "id": call.id,
                "wire_id": call.wire_id,
                "name": call.name,
                "arguments": call.arguments,
                "parse_error": call.parse_error,
                "overflow_notice": call.overflow_notice,
            }))
            .collect::<Vec<_>>());
        payload["calls"] = serde_json::json!(dispatch_calls(request, &o.tool_calls));
        // 实测用量：只写测到的那一侧；缺席不写 `usage: null`（与环侧 `output_fields`
        // 同一口径，本插件的 `ledger.rs` 按 `measured` 数条数）。
        if let Some(usage) = o.usage.as_ref() {
            if usage.input.is_some() || usage.output.is_some() {
                let mut measured = serde_json::Map::new();
                if let Some(v) = usage.input {
                    measured.insert("input".into(), serde_json::json!(v));
                }
                if let Some(v) = usage.output {
                    measured.insert("output".into(), serde_json::json!(v));
                }
                payload["usage"] = serde_json::Value::Object(measured);
            }
        }
        if let Some(spend) = o.spend.as_ref() {
            payload["spend"] = serde_json::json!({
                "amount_nano": spend.amount_nano,
                "currency": spend.currency,
            });
        }
    }
    if let Some((status, why)) = stopped {
        // 停法进载荷：重建按它定节点状态，而 `failed` 本身不区分「用户按停」
        // 与「执行体报错」——那条区分只在这一格。
        payload["status"] = serde_json::json!(status);
        payload["why"] = serde_json::json!(why);
    }
    payload
}

/// 末轮答话的取值（`final_answer` 迁入执行体）：正文 → 截断则空 →
/// 端口思考 → 流上思考。四条顺序都是判据，不是偏好。
fn fold_answer(output: &RoundOutput, stream_reasoning: &str) -> String {
    if !output.text.trim().is_empty() {
        output.text.clone()
    } else if output.finish.is_length() {
        String::new()
    } else if !output.reasoning.trim().is_empty() {
        output.reasoning.clone()
    } else {
        stream_reasoning.to_string()
    }
}

/// 本轮工具调用 → 派发侧读的调用键（`response.calls`）。
///
/// 一次调用只有一个身份：**provider 交回的 `tool_call_id`（wire）**。派发、工具债、
/// `artifact.added` 的 `tool_call_id`、下一轮提示词装配全都用它。节点 id 只在
/// provider 没给 id 时兜底，绝不参与匹配（t3：两套 id 混用导致重复复读与二次执行）。
fn dispatch_calls(
    request: &RoundTripRequest,
    tool_calls: &[RoundToolCallInfo],
) -> Vec<serde_json::Value> {
    tool_calls
        .iter()
        .enumerate()
        .map(|(idx, call)| {
            let id = call
                .wire_id
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| call.id.clone().filter(|s| !s.trim().is_empty()))
                // 与提示词装配同一条兜底（`call_<名>_<root>_<序号>`）：两处写出的
                // 调用键必须相等，否则下一轮又把「同一笔调用」认成两笔。
                .unwrap_or_else(|| {
                    let name = call.name.as_deref().unwrap_or("<unnamed>");
                    format!("call_{}_{}_{}", name, request.root_id, idx)
                });
            let mut entry = serde_json::json!({
                "id": id,
                "name": call.name.clone().unwrap_or_default(),
                "arguments": call.arguments.clone(),
            });
            // 工具卡在实时面上的节点身份（`tool_calls[].id`），与 wire id 是两套：
            // 执行方据此把「开始执行」的状态帧写到**那张卡**上（`meta.started_at`）。
            if let Some(node_id) = call.id.clone().filter(|s| !s.trim().is_empty()) {
                entry["node_id"] = serde_json::json!(node_id);
            }
            // 执行层判「不执行」的成因随清单走：`overflow_notice` 是模型侧在流收口时
            // 写下的丢弃标记（正文即反馈）。它若被派发清单剥掉，执行层就只看得到
            // 「一条普通调用」，只好照常执行并把产物记成成功——同一笔调用因此出现
            // 「结果说未执行、收据说成功」两份互相打脸的说法。
            if let Some(notice) = call.overflow_notice.as_ref() {
                entry["overflow_notice"] = serde_json::json!(notice);
            }
            entry
        })
        .collect()
}

/// 执行体的流式读数与转发口（「流」通道）。
///
/// provider 写出的每一帧是**瞬时帧**：本口记下正文 / 推理的节点 id 与（可能半截的）
/// 正文，然后原样转发给展示出口——不进事实表、不参与重放、不写幂等键。记下的读数
/// 随 `response` / `failed` 载荷交出，环不再从 `StreamNodeFacts` 桥取这一份账。
struct StreamRows {
    display: ExecEventSink,
    state: Mutex<StreamState>,
}

#[derive(Default)]
struct StreamState {
    text_id: Option<String>,
    text: String,
    reasoning_id: Option<String>,
    reasoning: String,
}

impl StreamRows {
    fn new(display: ExecEventSink) -> Self {
        Self {
            display,
            state: Mutex::new(StreamState::default()),
        }
    }

    /// 一次读、两处共用：`response` 载荷里的读数与中止时的半截正文。
    fn snapshot(&self) -> serde_json::Value {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        serde_json::json!({
            "text": state.text,
            "reasoning": state.reasoning,
            "text_id": state.text_id,
            "reasoning_id": state.reasoning_id,
        })
    }

    /// 按帧形状记账：快照（`content`）替换正文并登记 id，增量（`delta`）按 id
    /// 对上正文或推理。工具骨架帧不进这两格。
    ///
    /// 增量帧**不带 `msg_type`**（`llm_emit_delta` 只写 `id` + `delta`），因此
    /// 不能照快照那样按类型分派——否则推理增量会被记进正文格。判据改成「谁登记
    /// 过这个 id」：快照先建身份，增量按 id 找到它那一路。
    fn observe(&self, node: &ChatNode) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let StreamState {
            text_id,
            text,
            reasoning_id,
            reasoning,
        } = &mut *state;
        if let Some(delta) = node.delta.as_deref() {
            if reasoning_id.as_deref() == Some(node.id.as_str()) {
                reasoning.push_str(delta);
            } else if text_id.as_deref() == Some(node.id.as_str()) {
                text.push_str(delta);
            }
            return;
        }
        match node.msg_type {
            Some(NodeKind::Notice) => Self::snapshot_into(reasoning_id, reasoning, node),
            Some(NodeKind::Skeleton) => {}
            _ => Self::snapshot_into(text_id, text, node),
        }
    }

    fn snapshot_into(id: &mut Option<String>, body: &mut String, node: &ChatNode) {
        if let Some(MessageContent::Text(text)) = node.content.as_ref() {
            *id = Some(node.id.clone());
            *body = text.clone();
        }
    }
}

#[async_trait::async_trait]
impl ExecTranscriptWriter for StreamRows {
    async fn apply(&self, message: ChatNode) {
        self.observe(&message);
        self.display.emit(message).await;
    }
}

/// 把最小消息形态翻成 provider 线格式（ 裁决一：请求构造归执行体）。
///
/// 规则与 `ProviderLlmAdapter::generate_turn` 的线格式段落逐条同义：
/// 同一次工具调用只发**最终**那条结果；本次请求里声明过的调用用树形骨架
/// （run 根 + tool 子节点），跨轮结果降级成 assistant 文本，其余按角色直译。
fn wire_messages(messages: &[PromptMessage]) -> Vec<ChatNode> {
    // 同一次调用只把**最终**那条结果发给模型（协议侧「一次调用一条结果」）。
    let last_result_of: Vec<(String, usize)> = {
        let mut last: Vec<(String, usize)> = Vec::new();
        for (i, m) in messages.iter().enumerate() {
            if m.role != "tool" {
                continue;
            }
            if let Some(id) = &m.tool_call_id {
                match last.iter_mut().find(|(k, _)| k == id) {
                    Some(slot) => slot.1 = i,
                    None => last.push((id.clone(), i)),
                }
            }
        }
        last
    };

    let declared_call_ids: Vec<String> = messages
        .iter()
        .filter_map(|m| m.tool_calls.as_ref())
        .flat_map(|cs| cs.iter().map(|c| c.id.clone()))
        .collect();

    let mut wire: Vec<ChatNode> = Vec::with_capacity(messages.len() * 2);
    for (idx, m) in messages.iter().enumerate() {
        if m.role == "tool"
            && m.tool_call_id.as_ref().is_some_and(|id| {
                last_result_of
                    .iter()
                    .find(|(k, _)| k == id)
                    .is_some_and(|(_, at)| *at != idx)
            })
        {
            continue;
        }
        match (&m.role[..], &m.tool_calls) {
            ("assistant", Some(calls)) if !calls.is_empty() => {
                let root_id = llm_short_id();
                let root = ChatNode {
                    id: root_id.clone(),
                    principal: Some(symbio_plugin_api::principal::Principal::from_adr(
                        symbio_plugin_api::PRINCIPAL_MAIN,
                    )),
                    msg_type: Some(NodeKind::Skeleton),
                    content: Some(MessageContent::Text(m.text.clone())),
                    ..Default::default()
                }
                .with_style_tag(CHAT_STYLE_TAG_RUN);
                let mut nodes: Vec<ChatNode> = vec![root];
                for c in calls {
                    nodes.push(
                        ChatNode {
                            id: llm_short_id(),
                            parent_id: Some(root_id.clone()),
                            principal: Some(symbio_plugin_api::principal::Principal::from_adr(
                                symbio_plugin_api::PRINCIPAL_MAIN,
                            )),
                            msg_type: Some(NodeKind::Skeleton),
                            // 参数走 content（展平时从这里 re-parse）。
                            content: Some(MessageContent::Text(c.arguments.to_string())),
                            tool_call_id: Some(c.id.clone()),
                            ..Default::default()
                        }
                        .with_style_tag(CHAT_STYLE_TAG_TOOL)
                        .with_tool_name(Some(c.name.clone())),
                    );
                }
                for r in messages
                    .iter()
                    .enumerate()
                    .filter(|(_, x)| x.role == "tool")
                    .filter(|(_, x)| calls.iter().any(|c| Some(&c.id) == x.tool_call_id.as_ref()))
                    .filter(|(at, x)| {
                        x.tool_call_id.as_ref().is_some_and(|id| {
                            last_result_of
                                .iter()
                                .find(|(k, _)| k == id)
                                .is_some_and(|(_, last)| last == at)
                        })
                    })
                    .map(|(_, r)| r)
                {
                    nodes.push(ChatNode {
                        id: llm_short_id(),
                        parent_id: nodes
                            .iter()
                            .find(|n| n.tool_call_id == r.tool_call_id)
                            .map(|n| n.id.clone()),
                        principal: Some(symbio_plugin_api::principal::Principal::tool_principal(
                            "",
                        )),
                        msg_type: Some(NodeKind::Body),
                        content: Some(MessageContent::Text(r.text.clone())),
                        tool_call_id: r.tool_call_id.clone(),
                        ..Default::default()
                    });
                }
                wire.extend(nodes);
            }
            // 历史工具结果（跨轮）：降级成 assistant 文本（协议要求 tool_call_id 必须
            // 匹配本次请求里的声明，跨轮结果没有那份声明）。
            ("tool", _) if m.tool_calls.is_none() => {
                let already_nested = wire.iter().any(|n| {
                    n.is_text()
                        && n.tool_call_id == m.tool_call_id
                        && n.node_role() == Some(NodeRole::Tool)
                        && n.content.as_ref().map(|c| c.to_text()) == Some(m.text.clone())
                });
                let declared_here = m
                    .tool_call_id
                    .as_ref()
                    .is_some_and(|id| declared_call_ids.contains(id));
                if !already_nested && !declared_here {
                    wire.push(ChatNode {
                        id: llm_short_id(),
                        principal: Some(symbio_plugin_api::principal::Principal::from_adr(
                            symbio_plugin_api::PRINCIPAL_MAIN,
                        )),
                        content: Some(MessageContent::Text(format!(
                            "（此前调用工具 {} 的结果）{}",
                            m.tool.as_deref().unwrap_or("<unnamed>"),
                            m.text
                        ))),
                        ..Default::default()
                    });
                }
            }
            _ => {
                wire.push(ChatNode {
                    id: llm_short_id(),
                    principal: Some(match m.role.as_str() {
                        "assistant" => symbio_plugin_api::principal::Principal::from_adr(
                            symbio_plugin_api::PRINCIPAL_MAIN,
                        ),
                        "tool" => symbio_plugin_api::principal::Principal::tool_principal(
                            m.tool.as_deref().unwrap_or(""),
                        ),
                        "system" => symbio_plugin_api::principal::Principal::from_adr(
                            symbio_plugin_api::join_addr(
                                symbio_plugin_api::VAP_SCHEME,
                                "system/local",
                            ),
                        ),
                        _ => symbio_plugin_api::principal::Principal::from_adr(
                            symbio_plugin_api::PRINCIPAL_USER,
                        ),
                    }),
                    content: Some(MessageContent::Text(m.text.clone())),
                    tool_call_id: m.tool_call_id.clone(),
                    ..Default::default()
                });
            }
        }
    }
    wire
}

/// 一次往返的产物键名归本插件的行契约；环不解析。
fn finish_str(finish: &ModelFinishReason) -> &str {
    match finish {
        ModelFinishReason::Stop => "stop",
        ModelFinishReason::Length => "length",
        ModelFinishReason::ToolCalls => "tool_calls",
        ModelFinishReason::ContentFilter => "content_filter",
        ModelFinishReason::Other(_) => "other",
    }
}

#[cfg(test)]
#[path = "port.test.rs"]
mod tests;
