//! 智能体地址面的**收件箱域**：`<根>/agent/<id>/inbox`（运行中会话的在途事件）。
//!
//! 从 `vdfs_provider` 分出来的判据是「这一段错了谁会红」：本文件出错，红的是
//! **正在跑的这一轮看得见什么**——补充没进箱、中止没被接住、Expand 骨架读空。
//! 它与转写域的区别是生命周期：收件箱是**运行态小状态机**的读数（会话一停就清空），
//! 转写是事实源的渲染；把两者混在一处，最先被碰坏的是「停了还在不在」这条判据。
//!
//! 写面只有一条：`message.post`（[`AgentPlugin::post_inbox`]）。`vdfs.write` 到同一
//! 地址已关闭——两个写面并存时，「消息是谁发的、为什么开这一轮」各有一套来源。

use super::vdfs_provider::{VdfsOp, VdfsReply};
use super::*;
use crate::active::InboxItem;
use serde_json::Value;
use symbio_platform::kernel::chat::chat_node as cm;
use symbio_platform::kernel::vdfs::{VdfsContent, VdfsError, VdfsNode, VdfsResult};
use symbio_platform::sdk::plugin::fact_source::FACT_SOURCE;

use super::actions;
use symbio_plugin_api::action::Outcome;
use symbio_plugin_api::{message_post, VdfsCaller, VDFS_CALLER};

impl AgentPlugin {
    /// 收件箱（`<id>/inbox[/iid]`）：**待消费**的用户消息。
    pub(super) async fn inbox_at(
        &self,
        _ctx: &Arc<dyn PluginInvokeRequest>,
        path: &str,
        id: &str,
        iid: Option<&str>,
        req: VdfsOp,
    ) -> VdfsResult<VdfsReply> {
        match req {
            VdfsOp::List => match iid {
                // 收件箱：**待消费**的用户消息（已消费的那些在转写里，不在这）
                None => {
                    self.agent_of(id).await?;
                    Ok(VdfsReply::list(
                        self.inbox_items(id)
                            .await
                            .iter()
                            .map(inbox_item_node)
                            .collect::<Vec<VdfsNode>>(),
                    ))
                }
                Some(_) => Err(VdfsError::not_found(format!(
                    "收件箱条目是列表项，没有子项：{path}"
                ))),
            },
            VdfsOp::Stat => match iid {
                // 收件箱目录：形状与 `list` 同源；条目：队列里那一条（出队即消失）
                None => {
                    self.agent_of(id).await?;
                    Ok(VdfsReply::Stat(inbox_dir_node()))
                }
                Some(iid) => {
                    self.agent_of(id).await?;
                    self.inbox_items(id)
                        .await
                        .iter()
                        .find(|i| i.id == iid)
                        .map(inbox_item_node)
                        .map(VdfsReply::Stat)
                        .ok_or_else(|| {
                            VdfsError::not_found(format!(
                                "收件箱里没有待消费条目：{iid}（已出队的那条在转写里）"
                            ))
                        })
                }
            },
            VdfsOp::Read => match iid {
                // 收件箱条目：正文就是那条待发消息（与消息节点同一投影口径，
                // 它就是一条消息——差的只是"还没被消费"）
                Some(iid) => {
                    self.agent_of(id).await?;
                    let message = self
                        .inbox_items(id)
                        .await
                        .iter()
                        .find(|i| i.id == iid)
                        .map(|i| i.message.clone())
                        .ok_or_else(|| {
                            VdfsError::not_found(format!("收件箱里没有待消费条目：{iid}"))
                        })?;
                    Ok(VdfsReply::Read(VdfsContent::text(message_text(&message))))
                }
                None => Err(VdfsError::invalid(format!("该路径不可读取内容：{path}"))),
            },
            // 写面已关闭（DE-063 §5）：投递只有一个入口。
            //
            // 收件箱的写体只认正文，而投递要携带的东西不止正文（谁发的、为什么开
            // 这一轮）；两套说法会让身份有两个来源。消息由 `message.post` 进来、
            // 由宿主铸身份，收件箱只是它的落点（[`AgentPlugin::post_inbox`]）。
            VdfsOp::Write { .. } => Err(VdfsError::Forbidden(format!(
                "收件箱不接受 vdfs.write：投递走 action(智能体地址, \"{post}\")：{path}",
                post = message_post::ACTION_KEY,
            ))),
            VdfsOp::Delete => match iid {
                // 收件箱条目：**取消排队**（尚未被消费的那条）。
                //
                // 找不到就是"已出队"（它已经变成一条真消息了）或本来就没有——两种
                // 都报 `NotFound`：`delete` 的语义是"这条队列项没了"，不能报成成功。
                Some(iid) => {
                    self.agent_of(id).await?;
                    if self.cancel_inbox_item(id, iid).await {
                        Ok(VdfsReply::Unit)
                    } else {
                        Err(VdfsError::not_found(format!(
                            "收件箱里没有待消费条目 {iid}\
                             （已出队的那条已是会话里的消息，中止请走 \
                             action(会话地址, \"{abort}\")）：{path}",
                            abort = actions::ABORT
                        )))
                    }
                }
                None => Err(VdfsError::Forbidden(format!(
                    "收件箱不可整体删除：清空待消费队列请用 action(\"{clear}\")：{path}",
                    clear = actions::CLEAR,
                ))),
            },
            // 收件箱的 `clear`：**只取消还没被消费的**。已出队的那条已经是会话里的
            // 消息，中止它走 `action(<智能体地址>, "abort")`（与删除条目同款分界）。
            VdfsOp::Action { action, .. } if iid.is_none() && action == actions::CLEAR => {
                self.agent_of(id).await?;
                let ids = self.clear_inbox(id).await;
                Ok(VdfsReply::Action(Outcome {
                    ok: true,
                    message: format!("已取消 {} 条待消费消息", ids.len()),
                    data: Some(json!(ids)),
                }))
            }
            req @ (VdfsOp::Watch { .. } | VdfsOp::Unwatch) => self.dispatch_watch(path, req).await,
            _ => Err(VdfsError::NotImplemented),
        }
    }

    /// 投递（`message.post` @ 智能体地址）：把一条消息交给收件箱。
    ///
    /// 这是收件箱**唯一的**写入入口。回执 `id` 是条目自己的名字：写目录自身时由
    /// provider 生成，调用方只能从回执得知它落成了什么（与新建会话回执返回生成的
    /// id 同一手法）；写具名条目时那个名字本来就是调用方给的。
    ///
    /// `trigger` 是**控制面声明**，来自信封 metadata（`EVENT_TRIGGER_META_KEY`），
    /// 不在投递载荷里——准入（谁有资格填）由调用方在 `vdfs_catalog` 的分支上判。
    pub(super) async fn post_inbox(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        path: &str,
        id: &str,
        iid: Option<&str>,
        request: &message_post::Request,
        trigger: Option<Value>,
    ) -> VdfsResult<message_post::Response> {
        let message = inbox_message(request, trigger);
        let item = self.deliver_inbox(ctx, path, id, iid, message).await?;
        Ok(message_post::Response {
            id: item.id,
            seq: None,
        })
    }

    /// 入队 + 开轮：收件箱写面的**全部后果**。
    ///
    /// 存在性校验先行：会话不在，就没有"它的收件箱"可写。返回的那份 `Agent` 在
    /// **触发声明**那条路上要用（自主轮的运行参数按会话自己的 metadata 推导）。
    ///
    /// 写体声明了 `meta.trigger` ⇒ 这条写入在说「这是一次自主触发」，于是它**先落
    /// 事实才准入队**：存储所有者的写窗口纪律住在 `transcript/autonomous.rs`，识别
    /// 与判据住在这条路由上。落格没成 ⇒ `Conflict` 且**队列没碰**——收件箱是 FIFO，
    /// 一条永远跑不起来的队首会把后面的用户消息一起堵死。
    async fn deliver_inbox(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        path: &str,
        id: &str,
        iid: Option<&str>,
        message: cm::ChatNode,
    ) -> VdfsResult<InboxItem> {
        let agent = self.agent_of(id).await?;
        let idle_ms = trigger_declaration(&message)?;
        let item = match idle_ms {
            Some(idle_ms) => self
                .request_autonomous_round(
                    id,
                    iid.map(str::to_string),
                    &agent.metadata,
                    message,
                    idle_ms,
                )
                .await
                .ok_or_else(|| {
                    VdfsError::Conflict(format!(
                        "自主触发未能落进事实源，本轮不开（重试归调度侧）：{path}"
                    ))
                })?,
            None => {
                // 工作目录取自**请求上下文**（与 `message.post` 入队时同一来源）：
                // 它是 `start_turn` 回退链的**第一档**（ctx > 会话 metadata > 报错），
                // 丢了它就只能靠会话 metadata——而「会话还没绑过 workdir」正是新建
                // 会话那一刻的常态。
                let workdir = ctx.get(symbio_plugin_api::WORKDIR);
                // 来源主体：同取**请求上下文**（线上入口 =
                // `metadata.source_principal`）。随条目寄存进 `params`，消费时经
                // `run_inbox_turn` 挂回执行 ctx——「这条消息是谁发的」是**数据**，
                // 轮末 `commitment.*` 的 `to` 据它取值，缺省保持本机用户。
                let source_principal = ctx
                    .get(symbio_platform::sdk::keys::SOURCE_PRINCIPAL)
                    .filter(|s| !s.trim().is_empty());
                self.enqueue_inbox(
                    id,
                    iid.map(str::to_string),
                    message,
                    agent_chat::Request {
                        source_principal,
                        ..Default::default()
                    },
                    workdir,
                )
                .await
            }
        };
        // **入队之后由本分支开轮**（同一插件内，不跨插件依赖）。
        //
        // 没有这一下，「入队」与「开轮」之间就没有人接：`agent_run` 起的子智能体
        // 只写这份 inbox、从不调 `agent/consume`，队列项会永远停在队首。
        // 写入返回前必须把开轮做完——调用方拿到的回执对应的是「这一轮已经开」，
        // 不是「这条消息被人签收了」。
        //
        // **两条分支不分家**：自主触发的分支先落触发事实（`request_autonomous_round`
        // 只入队、不落 `user.message`），开轮同样归本条分支——心跳侧没有任何消费者，
        // 少这一下则那一轮永远不开（事实链里只有触发、没有 `user.message`）。
        // 开轮单元的固定形状：`user.message` → `agent.config`（溯源指前者）。
        {
            // 事实源按**收件箱的会话 id** 取，不按调用方上下文取：
            // `agent_run` 写的是子智能体的 inbox，而调用方上下文里的
            // `FACT_SOURCE` 是**外层**的。用上下文那一份会把子智能体的
            // `user.message` / `agent.config` 落进外层 WAL——子智能体
            // 永远没有事实、也就永远不会被写口踢起驱动。
            let source = self
                .fact_source_with_bindings(id, ctx.get(symbio_plugin_api::port::PORT_BINDINGS))
                .await
                .map_err(|e| VdfsError::Internal(format!("开轮取事实源失败: {e}")))?;
            // 能力收集与开轮都按**这条消息的会话**算：fork 出独立上下文，
            // 把会话键与事实源重挂到子智能体（子插件的能力可见域据此计算）。
            let inbox_ctx = ctx.fork();
            if let Some(home) = self.scoped_home(ctx, id).await {
                inbox_ctx.set(symbio_plugin_api::AGENT_KEY, home);
            }
            inbox_ctx.set(FACT_SOURCE, Arc::clone(&source));
            let seq = self
                .consume_inbox_turn(&inbox_ctx, id, Arc::clone(&source))
                .await
                .map_err(|e| VdfsError::Internal(format!("开轮失败: {e}")))?;
            // 收尾：等这轮驱动空闲后投影终答（见 `spawn_round_closer`）。
            // 本分支的调用方可能是 CLI（自己会 `agent/project`，幂等），也可能
            // 是 `agent_run`（子智能体没有投影方——缺席就永远停在 `working`）。
            if let Some(seq) = seq {
                // 收尾任务沿用本轮开轮前的可信基底 ctx；能力收集写在独立
                // round_ctx 上，下一轮不得继承本轮端口 / 权限 / 沙箱槽。
                let next_ctx = self.get_parent().map(|_| inbox_ctx.clone());
                self.spawn_round_closer(
                    id.to_string(),
                    seq,
                    source,
                    self.drive_entry(),
                    next_ctx,
                    None,
                );
            }
        }
        Ok(item)
    }
}

/// 投递请求 → 一条待消费的用户消息（id、身份、状态由宿主铸）。
///
/// 身份恒为**本机用户**：`message.post` 的作者由宿主按入口注入，请求里没有这一项
/// （`author_adr` 在智能体地址上被拒，见 `vdfs_catalog` 的准入）。`trigger` 是唯一
/// 例外——它是控制面声明，来自信封 metadata，形状原样成为 `meta.trigger`，落库后
/// 「这一轮为什么自己跑起来」仍可在事实源里追。
fn inbox_message(request: &message_post::Request, trigger: Option<Value>) -> cm::ChatNode {
    let meta = trigger.map(|trigger| {
        serde_json::Map::from_iter([(
            symbio_platform::kernel::event::EVENT_TRIGGER_META_KEY.to_string(),
            trigger,
        )])
    });
    cm::ChatNode {
        principal: Some(
            symbio_platform::kernel::chat::principal::Principal::from_adr(
                symbio_plugin_api::PRINCIPAL_USER,
            ),
        ),
        msg_type: Some(cm::NodeKind::Body),
        content: Some(super::vdfs_catalog::inbox_content(request)),
        status: Some(cm::NodeStatus::Completed),
        timestamp: Some(symbio_plugin_api::clock_now_ms()),
        meta: meta.map(Value::Object),
        ..Default::default()
    }
}

/// 信封里的触发声明（`metadata.trigger`）：给出 ⇒ 这次投递在说「这不是人发的」。
///
/// 它住 metadata 而不是载荷：`workdir` / 来源主体 / 触发声明都是 ctx 键，由宿主入口
/// 展开；放进载荷等于给运行参数开第二条来源，且模型能填的字段里就多了一个
/// 「这一轮是自主触发的」（DE-063 §3.1）。
pub(super) fn trigger_of(ctx: &dyn PluginInvokeRequest) -> Option<Value> {
    ctx.get_raw(symbio_platform::kernel::event::EVENT_TRIGGER_META_KEY)
        .and_then(|value| value.downcast::<Value>().ok())
        .map(|value| (*value).clone())
}

/// 控制面调用方：插件间调用（`Manager`）。
///
/// 只用来判**控制面声明**（`trigger`）能不能填。`TRUSTED_VDFS_WRITE` 不在此列——
/// 那个标记的语义是「模型可以写身份字段」，不是「模型可以自己开一轮」；把两者
/// 混成一个判据，模型就借着写身份的许可拿到了自触发能力。
pub(super) fn is_control_plane(ctx: &dyn PluginInvokeRequest) -> bool {
    ctx.get(VDFS_CALLER) == Some(VdfsCaller::Manager)
}
