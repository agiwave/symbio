//! 智能体地址面的**目录域**：根清单、单个会话条目、记忆、子智能体、工作目录。
//!
//! 从 `vdfs_provider` 分出来的判据是「这一段错了谁会红」：本文件出错，红的是
//! **目录与清单那几面**（前端列不出会话、子智能体下不去、工作目录读不到、
//! 记忆格空了），而不是转写内容，也不是路由本身。域内怎么读写由这里自己决定，
//! 「路径 → 域」的映射只在 `vdfs_provider` 那一处。
//!
//! 与 `vdfs_provider` 的分工是形状上的：那边只回答「这个地址归哪个域」，
//! 这边回答「这个域对这个请求给出什么值」——值一律转发既有会话能力，不新造协议。

use super::actions;
use super::vdfs_provider::{VdfsOp, VdfsReply};
use super::*;
use symbio_platform::kernel::chat::chat_node as cm;
use symbio_platform::kernel::vdfs::{
    AdrNewType, VdfsAccess, VdfsContent, VdfsError, VdfsNode, VdfsResult,
};
use symbio_plugin_api::action::Outcome;
use symbio_plugin_api::plugin_error_as_vdfs;

use symbio_plugin_api::vdfs_write;

#[cfg(test)]
#[path = "vdfs_catalog.test.rs"]
mod tests;

/// 请求正文 → 收件箱写体里的 `content`（`MessageContent`）。
///
/// 图片按**上传字节**进来，落成 `data:` URL 的 `ContentPart`——与前端会话面板
/// 今天在节点里塞的形状一致，因此解析侧一行不改（`parse_inbox_message` 只认
/// `content` 字段，身份与 id 由宿主生成）。
pub(super) fn inbox_content(
    request: &symbio_plugin_api::message_post::Request,
) -> cm::MessageContent {
    if request.images.is_empty() {
        return cm::MessageContent::Text(request.text.clone());
    }
    let mut parts: Vec<cm::ContentPart> = Vec::new();
    if !request.text.is_empty() {
        parts.push(cm::ContentPart::Text {
            text: request.text.clone(),
        });
    }
    for image in &request.images {
        parts.push(cm::ContentPart::ImageUrl {
            image_url: cm::ImageUrl {
                url: format!("data:{};base64,{}", image.mime, image.b64),
                detail: None,
            },
        });
    }
    cm::MessageContent::Parts(parts)
}

/// 会话根可转发到内部消息域的动作闭集。消息 id 是消息主键，不是智能体地址。
fn is_message_targeted_action(action: &str) -> bool {
    matches!(
        action,
        actions::TRUNCATE
            | actions::EXPAND_SKELETON
            | actions::SWITCH_BRANCH
            | actions::RETRY_SUBTREE
            | actions::RETRY_COMPACTION
            | actions::ANSWER
            | actions::APPROVE
            | actions::REJECT
            | actions::RETRY
            | actions::SUPPLY
    )
}

/// 从根动作的业务载荷取出目标消息，并把定位字段与原动作参数分离。
///
/// 线上通用动作信封把业务对象放在 `payload` 中；这里只在 owner 内部解释
/// `message_id` / `target_id`，随后仍调用原消息域实现，不复制业务逻辑。
fn take_message_target(
    payload: Option<Value>,
    action: &str,
) -> VdfsResult<(String, Option<Value>)> {
    let mut object = match payload {
        Some(Value::Object(map)) => map,
        Some(Value::Null) | None => serde_json::Map::new(),
        Some(_) => {
            return Err(VdfsError::invalid(format!(
                "{action} 的会话根请求必须是 JSON 对象"
            )))
        }
    };
    let message_id = object
        .remove("message_id")
        .or_else(|| object.remove("target_id"))
        .and_then(|value| value.as_str().map(str::to_string))
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| {
            VdfsError::invalid(format!("{action} 缺少非空 message_id（或 target_id）"))
        })?;
    let payload = if object.is_empty() {
        None
    } else {
        Some(Value::Object(object))
    };
    Ok((message_id, payload))
}

impl AgentPlugin {
    /// 智能体目录里 `AGENTS.md` 的绝对路径（会话不存在 / 无目录 ⇒ NotFound）。
    async fn agent_instructions_path(&self, id: &str) -> VdfsResult<std::path::PathBuf> {
        let dir = self
            .get_store()
            .await
            .map_err(plugin_error_as_vdfs)?
            .agent_dir(id)
            .ok_or_else(|| VdfsError::not_found(format!("会话 {id} 没有数据目录")))?;
        Ok(dir.join(super::instructions::INSTRUCTION_FILE_NAME))
    }

    /// 会话的**定义页**（`<id>/definition`）：通用表单改名称与系统提示词。
    ///
    /// 前端不认识「重命名」：字段由节点 `schema` 声明，值由 `vdfs.read` 给出，
    /// 保存就是一次普通 `vdfs.write`。两格落点不同：
    ///
    /// - `title` ⇒ 会话 metadata（经 `agent_upsert`，写口由它守，只有管理界面能改）；
    /// - `system_prompt` ⇒ **智能体目录的 `AGENTS.md`**（`{agentdir}/AGENTS.md`），
    ///   不是 metadata。开轮时 [`super::instructions`] 按 **工作区 > 智能体 > 插件**
    ///   回落读这份文件注入人格——三级一个文件、至多一段（见 `plugin/instructions.rs`）。
    ///
    /// ## 写侧纪律：键缺席 = 不动那一格
    ///
    /// 提交载荷里**没有**某键 ⇒ 不动那一格（`title` 必填不会缺席；`system_prompt`
    /// 缺席时不碰 `AGENTS.md`，避免把用户写过的人格抹成空串）。
    pub(super) async fn definition_at(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        path: &str,
        id: &str,
        req: VdfsOp,
    ) -> VdfsResult<VdfsReply> {
        match req {
            VdfsOp::Stat => {
                self.agent_of(id).await?;
                Ok(VdfsReply::Stat(super::nodes::definition_node()))
            }
            VdfsOp::Read => {
                let agent = self.agent_of(id).await?;
                let title = AgentSummary::of(&agent).title;
                // 系统提示词现读智能体目录的 AGENTS.md（文件不存在 / 空 ⇒ 空串）。
                let system_prompt = match self.agent_instructions_path(id).await {
                    Ok(p) => std::fs::read_to_string(&p).unwrap_or_default(),
                    Err(_) => String::new(),
                };
                Ok(VdfsReply::Read(VdfsContent::text(
                    serde_json::json!({
                        "title": title,
                        "system_prompt": system_prompt.trim(),
                    })
                    .to_string(),
                )))
            }
            VdfsOp::Write { content } => {
                let raw = content.text.as_deref().unwrap_or("").trim();
                let value: Value = serde_json::from_str(raw)
                    .map_err(|e| VdfsError::invalid(format!("基本信息写入需要 JSON：{e}")))?;
                let title = value
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .ok_or_else(|| VdfsError::invalid("名称不能为空".to_string()))?
                    .to_string();
                // 名称是必填格：缺席即拒收（前端 `required` 的字段规则由 provider 在写口守住）。
                let mut forwarded = serde_json::Map::new();
                forwarded.insert("title".to_string(), Value::String(title));
                let forwarded = VdfsContent::text(Value::Object(forwarded).to_string());
                self.agent_upsert(ctx, id, &forwarded).await?;
                // 系统提示词写向 AGENTS.md：**键缺席 = 不动那份文件**（见方法文档）。
                if let Some(prompt) = value.get("system_prompt").and_then(Value::as_str) {
                    let file = self.agent_instructions_path(id).await?;
                    if let Some(parent) = file.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    std::fs::write(&file, prompt)
                        .map_err(|e| VdfsError::invalid(format!("写入 AGENTS.md 失败：{e}")))?;
                }
                Ok(VdfsReply::Read(content))
            }
            VdfsOp::Delete => Err(VdfsError::Forbidden("基本信息不可删除".to_string())),
            _ => Err(VdfsError::invalid(format!("该路径不可操作：{path}"))),
        }
    }

    /// 会话的**状态页**（`<id>/status`）：上下文水位与用量都从同一份读数出。
    ///
    /// 面板由后端现算成 `ReadingPanel` 方言，前端只排版；会话头上那格用量
    /// 因此可以从工作区撤下来，不再有两个渲染点。
    pub(super) async fn status_at(
        &self,
        path: &str,
        id: &str,
        req: VdfsOp,
    ) -> VdfsResult<VdfsReply> {
        match req {
            VdfsOp::Stat => {
                self.agent_of(id).await?;
                Ok(VdfsReply::Stat(super::nodes::status_node()))
            }
            VdfsOp::Read => {
                // 存在性由 `agent_of` 回答（含嵌套子智能体）：嵌套项不在顶层清单里，
                // 但状态页照样能读。上下文水位是清单投影，取的是 agent.json 里算好的
                // 那一份，不从裸 `Agent`（它的 messages 不随元数据落盘）重算。
                self.agent_of(id).await?;
                let summary = self
                    .list_agents_window(None, None)
                    .await
                    .ok()
                    .and_then(|all| all.into_iter().find(|s| s.id == id));
                let stats = self
                    .stats_of(id, None, symbio_plugin_api::PRINCIPAL_MAIN)
                    .await
                    .map_err(plugin_error_as_vdfs)?;
                let mut panel = stats.panel;
                // 上下文水位是清单属性同一份投影（nodes.rs 也用它）：没有记录过
                // 就不出行，与那边的「整条属性不出现」同一口径。
                if let Some(wm) = summary.as_ref().and_then(|s| s.context.as_ref()) {
                    if let Some(section) = crate::stats_reading::context_reading_of(wm) {
                        panel.sections.insert(0, section);
                    }
                }
                Ok(VdfsReply::Read(VdfsContent::text(
                    serde_json::to_string(&panel)
                        .map_err(|e| VdfsError::internal(format!("状态面板序列化失败：{e}")))?,
                )))
            }
            VdfsOp::Delete => Err(VdfsError::Forbidden("状态不可删除".to_string())),
            _ => Err(VdfsError::invalid(format!("该路径不可操作：{path}"))),
        }
    }

    /// 挂载根：智能体清单 / 根节点 / 新建（名字由 provider 生成）。
    pub(super) async fn root_at(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        path: &str,
        req: VdfsOp,
    ) -> VdfsResult<VdfsReply> {
        match req {
            VdfsOp::List => {
                let (limit, before) = window_params(ctx);
                // 清单里**只有会话**——配置文件是文档，它进设置菜单走的是
                // CONFIGURABLE_VISITOR 那条通道，不该在智能体清单里再出现一次
                // （否则列表底部会多一个「设置」项）。
                //
                // **本清单即工作区清单**：只列活跃会话，同一工作区只留最近一条
                // 过滤在截页**之前**做，
                // 否则被折叠掉的条目会占掉一页的名额，用户看到的页长与游标就对不上；
                // 因此这里取全量、投影、再按游标截页。
                let all = self
                    .list_agents_window(None, None)
                    .await
                    .map_err(plugin_error_as_vdfs)?;
                // 不按工作区折叠：每个 Agent 都独立列出；归档备份不进主清单。
                let projected: Vec<_> = all
                    .into_iter()
                    .filter(|s| !super::super::types::is_packed(&s.metadata))
                    .collect();
                let start = before
                    .and_then(|cursor| projected.iter().position(|s| s.id == cursor))
                    .map(|i| i + 1)
                    .unwrap_or(0);
                let agents: Vec<_> = projected
                    .into_iter()
                    .skip(start)
                    .take(limit.map(|n| n as usize).unwrap_or(usize::MAX))
                    .collect();
                // 选项定义与「是哪个会话」无关 ⇒ 一次算好，清单里逐项复用
                let schema = self.agent_schema().await;
                let nodes = self.nodes_of_agents(&agents, &schema).await;
                Ok(VdfsReply::list(nodes))
            }
            VdfsOp::Stat => {
                // 自身根：**名字留空**——provider 不知道自己的挂载名，由使用方回填。
                //
                // 根的自述里带着「可新建类型」：根下可新建「会话」，类型定义带**选项
                // schema**（运行期汇流，见 [`Self::agent_schema`]）。它是本插件自述中
                // 唯一动态的部分，因此随**根节点自述**一起给出（容器合成挂载点节点时
                // 向本 provider 发一次 `Stat("")` 取走 `new_type`），而不是 trait 上的
                // 另一个方法——。
                //
                // ⚠️ 代价要认：`agent_schema()` 会做一次全项目广播（options 收集，
                // 含 agent 目录扫描），因此**列 / stat 智能体挂载根**比 stat 某个会话贵。
                // 这与从前相同（容器合成根节点时就要取这份自述），只是取法统一了。
                Ok(VdfsReply::Stat(
                    VdfsNode::dir("", "智能体", VdfsAccess::LIST).with_new_type(Some(
                        AdrNewType::new(EXT_AGENT, "智能体")
                            .with_description("新建智能体")
                            .with_schema_opt(self.agent_schema().await),
                    )),
                ))
            }
            VdfsOp::Read => Err(VdfsError::invalid(format!("该路径不可读取内容：{path}"))),
            VdfsOp::Write { content } => {
                // 挂载根 = 「新建一个会话，名字由 provider 生成」。
                //
                // 写目录自身没有可覆盖的目标，因此 `create` 是唯一合法意图
                // （见 `VdfsOp::Write` 的两种目标形态）；缺它即报错，
                // 不静默落成「一次无意义的写」。
                if !content.create {
                    return Err(VdfsError::invalid(
                        "写会话挂载根需要 create 意图：目录自身没有可覆盖的目标",
                    ));
                }
                self.agent_upsert(ctx, path, &content).await
            }
            VdfsOp::Delete => Err(VdfsError::Forbidden("会话挂载根不可删除".to_string())),
            req @ (VdfsOp::Watch { .. } | VdfsOp::Unwatch) => self.dispatch_watch(path, req).await,
            _ => Err(VdfsError::NotImplemented),
        }
    }

    /// 会话本体（`<id>`）：清单里是**叶子**，被当目录访问时是**智能体内部**视图。
    pub(super) async fn agent_at(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        path: &str,
        id: &str,
        req: VdfsOp,
    ) -> VdfsResult<VdfsReply> {
        match req {
            VdfsOp::List => {
                // 智能体内部：三个虚拟子目录（会话存在性校验由 `agent_of` 承担）
                let agent = self.agent_of(id).await?;
                Ok(VdfsReply::list(internal_dirs(
                    super::super::workdir::workdir_of(&agent).is_some(),
                )))
            }
            VdfsOp::Stat => {
                let agent = self.agent_of(id).await?;
                // 呈现与清单**同源**（`agent_node`）：status / ext / 更新时间 /
                // 摘要都随节点给出。缺了 `status`，运行态在这条链路上永远读不到
                // ——`stat` 正是角标的取值点（变更通知 → 重读 `stat` →
                // `status == working` ⇒ 运行中），缺它会把本地乐观置的工作态
                // 在下一次变更时立刻改回空闲。
                // 只有访问位按**目录视图**回答（只给 `l`）：stat 的结果被分发层
                // 当作「当前目录节点」，其访问位决定是否给出新建入口；
                // 智能体内部不支持新建 / 建目录。
                // 只有访问位按**目录视图**回答：stat 的结果被分发层当作「当前目录
                // 节点」，它需要 `l` 才能列出内部结构、给出新建入口。读写位照实
                // 保留——它是「这个会话还能不能继续对话」的唯一表达（前端据此决定
                // 是否给输入框），归档备份在这里就是只读。
                let writable = !is_packed(&agent.metadata);
                let mut n = agent_node(&AgentSummary::of(&agent), &self.runtime_of(id).await);
                n.access = VdfsAccess {
                    list: true,
                    ..VdfsAccess::file(writable)
                };
                Ok(VdfsReply::Stat(n))
            }
            VdfsOp::Read => {
                let agent = self.agent_of(id).await?;
                // 含在途：叶子与转写列表必须是同一份消息集合，否则前端
                // `loadMessages`（读叶子）会在流式期间看不到正在跑的那一轮。
                // 详见 `agent_content` 的文档。
                let live = self.live_messages_of(id).await;
                let mode = self.config.read().await.presentation_tree();
                let events = self
                    .get_store()
                    .await
                    .map_err(plugin_error_as_vdfs)?
                    .read_events(id)
                    .map_err(VdfsError::internal)?;
                Ok(VdfsReply::Read(agent_content(
                    &agent, live, &events, id, mode,
                )?))
            }
            // 会话本身（`path` 即会话 id —— 具名新建时它就是**身份**，见
            // `agent_upsert` 的 `create` 分支；`id` 由地址末段给出，不再由
            // provider 另生成一个）
            VdfsOp::Write { content } => self.agent_upsert(ctx, path, &content).await,
            VdfsOp::Delete => {
                // 存在性校验：删除不存在的会话应报 NotFound 而非静默成功
                self.agent_of(id).await?;
                self.delete_agent_internal(id)
                    .await
                    .map_err(plugin_error_as_vdfs)?;
                Ok(VdfsReply::Unit)
            }
            req @ (VdfsOp::Watch { .. } | VdfsOp::Unwatch) => self.dispatch_watch(path, req).await,
            // 投递（`message.post`）：与房间同一个信封，落点是**收件箱**。
            //
            // 容器专属字段在这里显式拒绝：智能体地址上的消息是私聊，`mentions` /
            // `quote` 是房间字段，`author_adr` 是宿主按入口注入的——模型或第三方
            // 自报身份会把"谁发的"变成可伪造字段（DE-063 §3.2）。
            VdfsOp::Action { action, payload }
                if action == symbio_plugin_api::message_post::ACTION_KEY =>
            {
                let request: symbio_plugin_api::message_post::Request = serde_json::from_value(
                    payload.ok_or_else(|| VdfsError::invalid("message.post 缺少请求正文"))?,
                )
                .map_err(|error| VdfsError::invalid(format!("message.post 请求无效：{error}")))?;
                if !request.mentions.is_empty() || request.quote.is_some() {
                    return Err(VdfsError::invalid(
                        "智能体地址不接受 mentions / quote：在群里点名请打到房间地址",
                    ));
                }
                if request.author_adr.is_some() {
                    return Err(VdfsError::invalid(
                        "智能体地址不接受 author_adr：私聊作者由宿主按入口注入",
                    ));
                }
                if request.text.trim().is_empty() && request.images.is_empty() {
                    return Err(VdfsError::invalid("消息要么有正文，要么有图片"));
                }
                let content = inbox_content(&request);
                let mut write =
                    VdfsContent::text(serde_json::json!({ "content": content }).to_string());
                write.create = true;
                let reply = self
                    .inbox_at(
                        ctx,
                        path,
                        id,
                        request.id.as_deref(),
                        VdfsOp::Write { content: write },
                    )
                    .await?;
                // 回执的 `name` 是条目自己的 id（写具名条目时回执不带 name，调用方
                // 给的 id 就是身份）。两条都收口到同一个 `Response.id`。
                let item_id = match reply {
                    VdfsReply::Write(write) => write
                        .name
                        .or_else(|| request.id.clone())
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                Ok(VdfsReply::Post(symbio_plugin_api::message_post::Response {
                    id: item_id,
                    seq: None,
                }))
            }
            // 中止（`DE-047` 驱动级信号）：**只置位、不取走**。取走之后本轮后续派发
            // （如工具行）读到的是新造的死信号——「用户按下中止、工具照常跑」。
            // 注销只在 `finish_turn` 的同一临界区做一次。
            VdfsOp::Action { action, payload } if action == actions::ABORT => {
                self.agent_of(id).await?;
                let state = self.active_mgr.get_or_create(id).await;
                let ok = state.abort_current_turn().await;
                Ok(VdfsReply::Action(Outcome {
                    ok,
                    message: if ok {
                        "已中止在途一轮".to_string()
                    } else {
                        "会话没有在途轮次".to_string()
                    },
                    data: None,
                }))
            }
            VdfsOp::Action { action, payload } if action == actions::CLEAR => {
                self.inbox_at(ctx, path, id, None, VdfsOp::Action { action, payload })
                    .await
            }
            VdfsOp::Action { action, payload } if action == actions::list_inbox::ACTION_KEY => {
                let items = self.inbox_items(id).await;
                let entries: Vec<Value> = items
                    .iter()
                    .map(|item| {
                        let node = inbox_item_node(item);
                        json!({
                            "id": item.id,
                            "label": node.description.unwrap_or_else(|| "待发送".to_string()),
                        })
                    })
                    .collect();
                Ok(VdfsReply::Action(Outcome {
                    ok: true,
                    message: format!("{} 条待消费消息", entries.len()),
                    data: Some(json!(entries)),
                }))
            }
            VdfsOp::Action { action, payload }
                if is_message_targeted_action(&action)
                    || action == actions::update_message::ACTION_KEY =>
            {
                let (mid, payload) = take_message_target(payload, &action)?;
                if action == actions::update_message::ACTION_KEY {
                    let patch = payload
                        .as_ref()
                        .and_then(|value| value.get("patch"))
                        .cloned()
                        .ok_or_else(|| VdfsError::invalid("agent.update_message 缺少 patch"))?;
                    let content =
                        VdfsContent::text(serde_json::to_string(&patch).map_err(|error| {
                            VdfsError::invalid(format!("消息补丁序列化失败：{error}"))
                        })?);
                    return self
                        .messages_at(ctx, path, id, Some(&mid), VdfsOp::Write { content })
                        .await;
                }
                self.messages_at(
                    ctx,
                    path,
                    id,
                    Some(&mid),
                    VdfsOp::Action { action, payload },
                )
                .await
            }
            _ => Err(VdfsError::NotImplemented),
        }
    }

    /// 子智能体清单目录（`<id>/sub`）。
    pub(super) async fn sub_agents_at(
        &self,
        path: &str,
        id: &str,
        req: VdfsOp,
    ) -> VdfsResult<VdfsReply> {
        match req {
            VdfsOp::List => {
                self.agent_of(id).await?;
                let store = self.get_store().await.map_err(plugin_error_as_vdfs)?;
                let subs = store
                    .list_sub_agents(id)
                    .await
                    .map_err(plugin_error_as_vdfs)?;
                // 子智能体是**只读记录**：它不在智能体清单里，也不能继续对话。
                // 只读由节点访问位表达（`r`），前端据此不给输入面——与归档备份
                // 同一条机制，不靠任何场景字段。
                let schema = self.agent_schema().await;
                Ok(VdfsReply::list(
                    self.nodes_of_readonly_agents(&subs, &schema).await,
                ))
            }
            VdfsOp::Stat => {
                self.agent_of(id).await?;
                Ok(VdfsReply::Stat(super::super::workdir::sub_agents_dir_node()))
            }
            VdfsOp::Read => Err(VdfsError::invalid(format!("该路径不可读取内容：{path}"))),
            VdfsOp::Write { .. } => Err(VdfsError::invalid(format!("该路径不可写入：{path}"))),
            VdfsOp::Delete => Err(VdfsError::Forbidden(format!("该路径不可删除：{path}"))),
            req @ (VdfsOp::Watch { .. } | VdfsOp::Unwatch) => self.dispatch_watch(path, req).await,
            _ => Err(VdfsError::NotImplemented),
        }
    }

    /// 子智能体本体（`<id>/sub/<sub>`）：独立会话，有自己的 id 与活跃状态。
    pub(super) async fn sub_agent_at(
        &self,
        path: &str,
        id: &str,
        sub: &str,
        req: VdfsOp,
    ) -> VdfsResult<VdfsReply> {
        match req {
            VdfsOp::List => Err(VdfsError::not_found(format!(
                "子会话是叶子节点，没有子项：{path}"
            ))),
            VdfsOp::Stat => {
                let agent = self.sub_agent_of(id, sub).await?;
                Ok(VdfsReply::Stat(agent_node_readonly(
                    &AgentSummary::of(&agent),
                    &self.runtime_of(sub).await,
                )))
            }
            VdfsOp::Read => {
                let agent = self.sub_agent_of(id, sub).await?;
                // 子智能体是**独立会话**（有自己的 id 与活跃状态），因此叠加的是它
                // 自己的在途缓冲，而不是父会话的——父会话的在途消息不属于它。
                let live = self.live_messages_of(&agent.id).await;
                let mode = self.config.read().await.presentation_tree();
                let events = self
                    .get_store()
                    .await
                    .map_err(plugin_error_as_vdfs)?
                    .read_events(&agent.id)
                    .map_err(VdfsError::internal)?;
                Ok(VdfsReply::Read(agent_content(
                    &agent, live, &events, id, mode,
                )?))
            }
            VdfsOp::Write { .. } => Err(VdfsError::invalid(format!("该路径不可写入：{path}"))),
            VdfsOp::Delete => {
                // 子智能体：先 abort 活跃任务再删（`delete_agent_internal` 同语义）
                self.sub_agent_of(id, sub).await?;
                self.delete_agent_internal(sub)
                    .await
                    .map_err(plugin_error_as_vdfs)?;
                Ok(VdfsReply::Unit)
            }
            req @ (VdfsOp::Watch { .. } | VdfsOp::Unwatch) => self.dispatch_watch(path, req).await,
            _ => Err(VdfsError::NotImplemented),
        }
    }

    /// 历史打包会话（`<id>/history[/<packed>]`）：归档备份的**只读集合**。
    ///
    /// 成员判据只有两条，且都从数据推导：
    /// `metadata.packed == true` + 与锚会话**同一工作区**（`workdir` 相等；两者都
    /// 无 `workdir` = 同属默认工作区）。锚会话自己不算成员——它就是「当前」。
    ///
    /// 只读 = 写 / 删除一律拒绝：备份不是可以再编辑、可以顺手删掉的东西；要清理
    /// 备份，用会话本体的删除（那是有确认对话框的显式动作）。
    pub(super) async fn history_at(
        &self,
        path: &str,
        id: &str,
        rel: &str,
        req: VdfsOp,
    ) -> VdfsResult<VdfsReply> {
        // 锚会话存在性校验：锚不存在时把历史读成「空目录」会误导「这里没归档」
        let anchor = self.agent_of(id).await?;
        let anchor_workdir = super::super::types::workspace_key(&anchor.metadata);
        // 成员 = 该工作区里**不在活跃清单**中的会话（归档备份 + 被顶替的旧会话）。
        // 判据与主清单同源（`types::archived_workspace_agents`）：主清单看不见的
        // 才需要在这里能看见，否则旧会话会变成任何入口都到不了的孤儿。锚会话自己
        // 也不算成员——它就是「当前」。
        let archived = self.archived_agents_of(anchor_workdir.as_deref()).await?;
        match req {
            VdfsOp::List => {
                if !rel.is_empty() {
                    return Err(VdfsError::not_found(format!(
                        "历史会话是列表项，没有更深层级：{path}"
                    )));
                }
                let members: Vec<_> = archived.into_iter().filter(|s| s.id != anchor.id).collect();
                // 只读集合不挂选项定义：成员都是归档会话，没有可写的选项栏
                Ok(VdfsReply::list(
                    self.nodes_of_readonly_agents(&members, &None).await,
                ))
            }
            VdfsOp::Stat => {
                if rel.is_empty() {
                    return Ok(VdfsReply::Stat(super::history_dir_node()));
                }
                let member = self
                    .archived_member_of(id, rel, &archived, &anchor.id)
                    .await?;
                Ok(VdfsReply::Stat(agent_node_readonly(
                    &super::super::types::AgentSummary::of(&member),
                    &self.runtime_of(rel).await,
                )))
            }
            VdfsOp::Read => {
                if rel.is_empty() {
                    return Err(VdfsError::invalid(format!("该路径不可读取内容：{path}")));
                }
                let member = self
                    .archived_member_of(id, rel, &archived, &anchor.id)
                    .await?;
                // 归档会话叠加**它自己**的在途缓冲（正常为空——守卫保证了打包时
                // 没有在途轮次），与其他智能体叶子的读法同构。
                let live = self.live_messages_of(&member.id).await;
                let mode = self.config.read().await.presentation_tree();
                let events = self
                    .get_store()
                    .await
                    .map_err(plugin_error_as_vdfs)?
                    .read_events(&member.id)
                    .map_err(VdfsError::internal)?;
                Ok(VdfsReply::Read(agent_content(
                    &member, live, &events, rel, mode,
                )?))
            }
            VdfsOp::Write { .. } => Err(VdfsError::Forbidden(format!(
                "历史会话是只读备份，不可写入：{path}"
            ))),
            VdfsOp::Delete => Err(VdfsError::Forbidden(format!(
                "历史会话是只读备份，不可删除：{path}"
            ))),
            req @ (VdfsOp::Watch { .. } | VdfsOp::Unwatch) => self.dispatch_watch(path, req).await,
            _ => Err(VdfsError::NotImplemented),
        }
    }

    /// 某工作区的非活跃会话（**历史集合的成员全集**，不含锚会话的排除）。
    ///
    /// 判据只来自 `types::archived_workspace_agents`：与主清单同源、互补——
    /// 「主清单看不见的」就是「历史里看得见的」，不另立第二套归档口径。
    async fn archived_agents_of(
        &self,
        workdir: Option<&str>,
    ) -> VdfsResult<Vec<super::super::types::AgentSummary>> {
        let store = self.get_store().await.map_err(plugin_error_as_vdfs)?;
        let all = store
            .list_agents_window(None, None)
            .await
            .map_err(plugin_error_as_vdfs)?;
        Ok(super::super::types::archived_workspace_agents(
            &all, workdir,
        ))
    }

    /// 取历史集合里的一名成员（**归属校验**：必须在该集合里，且不是锚会话自己）。
    ///
    /// 与 `sub_agent_of` 同一职责：跨会话越权访问（拿别的会话 id 塞进
    /// `<id>/history/<member>`）在这里拦下，而不是把校验散给每个请求分支。
    async fn archived_member_of(
        &self,
        id: &str,
        member: &str,
        archived: &[super::super::types::AgentSummary],
        anchor_id: &str,
    ) -> VdfsResult<super::super::types::Agent> {
        if member == anchor_id || !archived.iter().any(|s| s.id == member) {
            return Err(VdfsError::not_found(format!(
                "会话 {id} 的历史里不存在打包会话 {member}"
            )));
        }
        let store = self.get_store().await.map_err(plugin_error_as_vdfs)?;
        store.load_agent(member).await.map_err(plugin_error_as_vdfs)
    }

    /// 会话工作目录（`<id>/workdir[/rel]`）：目录树与文件读写。
    pub(super) async fn workdir_at(
        &self,
        path: &str,
        id: &str,
        rel: &str,
        req: VdfsOp,
    ) -> VdfsResult<VdfsReply> {
        match req {
            VdfsOp::List => {
                let workdir = self.workdir_of(id).await?;
                // 目录树场景的实时监听（按会话 id 引用计数）
                self.workdir_watches.ensure_watch(&workdir, id);
                super::super::workdir::list_children(&workdir, Some(rel))
                    .await
                    .map_err(plugin_error_as_vdfs)
                    .map(VdfsReply::list)
            }
            VdfsOp::Stat => {
                let workdir = self.workdir_of(id).await?;
                if rel.is_empty() {
                    return Ok(VdfsReply::Stat(super::super::workdir::workdir_dir_node()));
                }
                super::super::workdir::read_node(&workdir, rel)
                    .await
                    .map_err(plugin_error_as_vdfs)
                    .map(VdfsReply::Stat)
            }
            VdfsOp::Read => {
                if rel.is_empty() {
                    return Err(VdfsError::invalid(format!("该路径不可读取内容：{path}")));
                }
                let workdir = self.workdir_of(id).await?;
                let text = super::super::workdir::read_content(&workdir, rel)
                    .await
                    .map_err(plugin_error_as_vdfs)?;
                Ok(VdfsReply::Read(VdfsContent::text(text)))
            }
            VdfsOp::Write { content } => {
                if rel.is_empty() {
                    return Err(VdfsError::invalid(format!("该路径不可写入：{path}")));
                }
                // 工作目录分支：文件写回（与列读同一份实现——路径越界校验 + 落盘）
                let workdir = self.workdir_of(id).await?;
                let text = content.text.as_deref().unwrap_or("");
                super::super::workdir::write_node(&workdir, rel, text)
                    .await
                    .map_err(plugin_error_as_vdfs)?;
                self.workdir_watches.ensure_watch(&workdir, id);
                Ok(VdfsReply::Write(vdfs_write::Response {
                    adr: None,
                    name: None,
                    created: false,
                }))
            }
            VdfsOp::Delete => {
                if rel.is_empty() {
                    return Err(VdfsError::Forbidden(format!("该路径不可删除：{path}")));
                }
                let workdir = self.workdir_of(id).await?;
                super::super::workdir::delete_node(&workdir, rel)
                    .await
                    .map_err(plugin_error_as_vdfs)?;
                Ok(VdfsReply::Unit)
            }
            VdfsOp::Watch { sink } => {
                // 工作目录子树：接入文件系统监听（文件变化经**同一张订阅表**到达本
                // sink，见 `AgentPlugin::new` 注入的 `set_vdfs_subs`）
                if let Ok(workdir) = self.workdir_of(id).await {
                    self.workdir_watches.ensure_watch(&workdir, id);
                }
                self.change_subs.watch(path, sink);
                Ok(VdfsReply::Unit)
            }
            VdfsOp::Unwatch => {
                // 与 `watch` 严格配对：引用计数归零才真正摘掉
                if let Ok(workdir) = self.workdir_of(id).await {
                    self.workdir_watches.release_watch(&workdir, id);
                }
                self.change_subs.unwatch(path);
                Ok(VdfsReply::Unit)
            }
            _ => Err(VdfsError::NotImplemented),
        }
    }

    /// 工具结果存档（`<id>/tool_archives[/<file>]`）：超长工具结果的全文存档，
    /// 只读取回。
    ///
    /// ## 为什么读段住在本插件
    ///
    /// 写入端（`symbio-plugin-tool`）把全文写进 `AGENT_KEY` 根下的
    /// `tool_archives/<file>`，占位符印出的取回地址是智能体地址面上的
    /// `<根>/agent/<aid>/tool_archives/<file>`（根名由 vdfs 插件静态声明、经运行期
    /// 数据取得）。组合 VDFS 剥掉虚拟前缀后按 `<aid>/tool_archives/<file>` 路由到
    /// 这里——本方法必须读到**与写入端同一份物理文件**，否则占位符取回会落空。
    /// 会话私有数据的存储 owner 是本插件
    /// （`agent_dir` 由本插件的 `AgentStore` 寻址），读段因此收在这里。
    ///
    /// ## 路径安全
    ///
    /// 复用 [`super::super::workdir`] 的 `resolve_under`（拒绝 `..` / 绝对路径，
    /// 并在 join 后做前缀校验）——存档根目录是 `<agent_dir>/tool_archives`，
    /// `rel` 只能是它下面的相对文件名。写 / 删一律拒绝：存档的生命周期由 L0
    /// 守卫的 `ARCHIVE_KEEP` 滚动淘汰负责，不开放外部写入面。
    pub(super) async fn tool_archives_at(
        &self,
        path: &str,
        id: &str,
        rel: &str,
        req: VdfsOp,
    ) -> VdfsResult<VdfsReply> {
        // 存在性校验：会话不存在时报 NotFound，而不是把空目录当空存档
        self.agent_of(id).await?;
        let agent_dir = self
            .get_store()
            .await
            .map_err(plugin_error_as_vdfs)?
            .agent_dir(id)
            .ok_or_else(|| VdfsError::not_found(format!("会话 {id} 没有数据目录")))?;
        let root = agent_dir.join("tool_archives");
        let root = root.to_string_lossy();

        match req {
            VdfsOp::List => super::super::workdir::list_children(&root, Some(rel))
                .await
                .map_err(plugin_error_as_vdfs)
                .map(VdfsReply::list),
            VdfsOp::Stat => {
                if rel.is_empty() {
                    return Ok(VdfsReply::Stat(super::tool_archives_dir_node()));
                }
                super::super::workdir::read_node(&root, rel)
                    .await
                    .map_err(plugin_error_as_vdfs)
                    .map(VdfsReply::Stat)
            }
            VdfsOp::Read => {
                if rel.is_empty() {
                    return Err(VdfsError::invalid(format!("该路径不可读取内容：{path}")));
                }
                let text = super::super::workdir::read_content(&root, rel)
                    .await
                    .map_err(plugin_error_as_vdfs)?;
                Ok(VdfsReply::Read(VdfsContent::text(text)))
            }
            VdfsOp::Write { .. } => Err(VdfsError::Forbidden(format!("存档不可写入：{path}"))),
            VdfsOp::Delete => Err(VdfsError::Forbidden(format!("存档不可删除：{path}"))),
            _ => Err(VdfsError::NotImplemented),
        }
    }
}
