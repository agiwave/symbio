//! 智能体地址面的**路由、订阅与共享读值**。
//!
//! 职责：
//! - [`AgentPlugin::handle_actions`] 是唯一入口（`route` 在 `payload_key()` 以 `vdfs.`
//!   起头时整体转入）：**先按 `path` 定位资源域，再按动作执行操作**——每个域各有一个
//!   `*_at` 方法，handle_actions 只做路由，不碰任何域内读写。「这个地址归哪个域」的问题
//!   只在这一处有答案；域内怎么读写在各自的文件里：
//!   目录面 [`vdfs_catalog`]、转写面 [`vdfs_messages`]、收件箱面 [`vdfs_inbox`]
//!   （分文件的判据是「那一段错了谁会红」，各自的模块头写着它红的那一面）；
//! - 线上动作（`payload_key()` + 契约载荷桶）与域内操作枚举 [`VdfsOp`] 的翻译、
//!   以及域响应到线上载荷的装配，都收在本文件——契约形状不进域文件；
//! - 本文件另带**跨域共用的读值**（`transcript_of` / `runtime_of` / `nodes_of_agents` …）
//!   与订阅表（`watch` / `unwatch`）：它们服务的是「同一个值在几个域里长一样」，
//!   红的是**几面同时**，因此留在路由这一处，不跟着域分散；
//! - 写侧：**本文件不实现任何写语义**——各域方法把 `Write` / `Delete` / `Action` 翻译成
//!   对 `commands` 的调用（消息改写 / 截断 / 清空、会话新建 /
//!   覆盖 / 删除），再把变更投进这里的订阅表。写语义归 `commands`，调用身份与资源域的
//!   权限边界由各域入口收窄。

use super::actions;
use super::*;
use crate::stats_reading::present_message;
use symbio_platform::kernel::chat::chat_node as cm;
use symbio_platform::kernel::plugin::ActionRequest;
use symbio_platform::kernel::vdfs::{VdfsChangeSink, VdfsError, VdfsNode, VdfsResult};
use symbio_plugin_api::action::Outcome;
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_mkdir;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_unwatch;
use symbio_plugin_api::vdfs_watch;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    plugin_error_as_vdfs, respond, respond_empty, VdfsCaller, VdfsContent, VdfsItem, VDFS_CALLER,
    VDFS_SINK,
};

/// 域内操作枚举（线上动作的域内落点）。
///
/// 契约类型（`symbio_plugin_api` 的 `Vdfs*Request`）与 [`VdfsOp`] 的翻译只在
/// 这一处：各域方法继续按枚举分支执行，线上形状不进域文件。带负载动作的载荷桶缺席时
/// list / delete 按缺省处理（全量 / 非递归，与访问层转发语义一致）；write / action
/// 的载荷就是操作语义本身，缺席 ⇒ 拒绝。
pub(crate) enum VdfsOp {
    List,
    Stat,
    Read,
    Write {
        content: VdfsContent,
    },
    Delete,
    Mkdir,
    Action {
        action: String,
        payload: Option<Value>,
    },
    Watch {
        sink: VdfsChangeSink,
    },
    Unwatch,
}

/// 域响应（**线上形状的唯一装配点**收在 [`respond_vdfs`]）：
/// stat → `VdfsNode`、list → `Vec<VdfsItem>`、read → `VdfsContent`、
/// write → `vdfs_write::Response`、action → `action::Outcome`、
/// delete / mkdir / watch / unwatch → 空载荷。
pub(crate) enum VdfsReply {
    List(Vec<VdfsItem>),
    Stat(VdfsNode),
    Read(VdfsContent),
    Write(vdfs_write::Response),
    Post(symbio_plugin_api::message_post::Response),
    Action(Outcome),
    Unit,
}

impl VdfsReply {
    /// 节点清单 → 域响应（元素按 `Into<VdfsItem>` 逐项转换）
    pub(crate) fn list<I, T>(nodes: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<VdfsItem>,
    {
        Self::List(nodes.into_iter().map(Into::into).collect())
    }
}

/// 线上动作（`payload_key()` + 载荷桶）→ 域内操作枚举。
fn action_request(ctx: &Arc<dyn PluginInvokeRequest>) -> VdfsResult<VdfsOp> {
    match ctx.payload_key().as_deref() {
        Some(vdfs_list::Request::ACTION_KEY) => Ok(VdfsOp::List),
        Some(vdfs_stat::ACTION_KEY) => Ok(VdfsOp::Stat),
        Some(vdfs_read::ACTION_KEY) => Ok(VdfsOp::Read),
        Some(vdfs_write::Request::ACTION_KEY) => Ok(VdfsOp::Write {
            content: ctx
                .payload::<vdfs_write::Request>()
                .map_err(plugin_error_as_vdfs)?
                .content,
        }),
        // 会话域的删除一律单条 / 空目录，递归语义由 delete 契约自带、域内不读
        Some(vdfs_delete::Request::ACTION_KEY) => Ok(VdfsOp::Delete),
        Some(vdfs_mkdir::ACTION_KEY) => Ok(VdfsOp::Mkdir),
        Some(symbio_plugin_api::message_post::ACTION_KEY) => {
            let request = ctx
                .payload::<symbio_plugin_api::message_post::Request>()
                .map_err(plugin_error_as_vdfs)?;
            Ok(VdfsOp::Action {
                action: symbio_plugin_api::message_post::ACTION_KEY.to_string(),
                payload: Some(serde_json::to_value(request).map_err(|error| {
                    VdfsError::internal(format!("序列化 message.post 请求失败：{error}"))
                })?),
            })
        }
        Some(actions::abort::ACTION_KEY) => Ok(VdfsOp::Action {
            action: actions::ABORT.to_string(),
            payload: ctx
                .payload::<actions::abort::Request>()
                .map_err(plugin_error_as_vdfs)?
                .payload,
        }),
        Some(actions::clear::ACTION_KEY) => Ok(VdfsOp::Action {
            action: actions::CLEAR.to_string(),
            payload: ctx
                .payload::<actions::clear::Request>()
                .map_err(plugin_error_as_vdfs)?
                .payload,
        }),
        Some(actions::list_inbox::ACTION_KEY) => Ok(VdfsOp::Action {
            action: actions::list_inbox::ACTION_KEY.to_string(),
            payload: ctx
                .payload::<actions::list_inbox::Request>()
                .map_err(plugin_error_as_vdfs)?
                .payload,
        }),
        Some(actions::update_message::ACTION_KEY) => Ok(VdfsOp::Action {
            action: actions::update_message::ACTION_KEY.to_string(),
            payload: ctx
                .payload::<actions::update_message::Request>()
                .map_err(plugin_error_as_vdfs)?
                .payload,
        }),
        Some(actions::truncate::ACTION_KEY) => Ok(VdfsOp::Action {
            action: actions::TRUNCATE.to_string(),
            payload: ctx
                .payload::<actions::truncate::Request>()
                .map_err(plugin_error_as_vdfs)?
                .payload,
        }),
        Some(actions::expand_skeleton::ACTION_KEY) => Ok(VdfsOp::Action {
            action: actions::EXPAND_SKELETON.to_string(),
            payload: ctx
                .payload::<actions::expand_skeleton::Request>()
                .map_err(plugin_error_as_vdfs)?
                .payload,
        }),
        Some(actions::switch_branch::ACTION_KEY) => Ok(VdfsOp::Action {
            action: actions::SWITCH_BRANCH.to_string(),
            payload: ctx
                .payload::<actions::switch_branch::Request>()
                .map_err(plugin_error_as_vdfs)?
                .payload,
        }),
        Some(actions::retry_subtree::ACTION_KEY) => Ok(VdfsOp::Action {
            action: actions::RETRY_SUBTREE.to_string(),
            payload: ctx
                .payload::<actions::retry_subtree::Request>()
                .map_err(plugin_error_as_vdfs)?
                .payload,
        }),
        Some(actions::retry_compaction::ACTION_KEY) => Ok(VdfsOp::Action {
            action: actions::RETRY_COMPACTION.to_string(),
            payload: ctx
                .payload::<actions::retry_compaction::Request>()
                .map_err(plugin_error_as_vdfs)?
                .payload,
        }),
        Some(actions::answer::ACTION_KEY) => Ok(VdfsOp::Action {
            action: actions::ANSWER.to_string(),
            payload: ctx
                .payload::<actions::answer::Request>()
                .map_err(plugin_error_as_vdfs)?
                .payload,
        }),
        Some(actions::approve::ACTION_KEY) => Ok(VdfsOp::Action {
            action: actions::APPROVE.to_string(),
            payload: ctx
                .payload::<actions::approve::Request>()
                .map_err(plugin_error_as_vdfs)?
                .payload,
        }),
        Some(actions::reject::ACTION_KEY) => Ok(VdfsOp::Action {
            action: actions::REJECT.to_string(),
            payload: ctx
                .payload::<actions::reject::Request>()
                .map_err(plugin_error_as_vdfs)?
                .payload,
        }),
        Some(actions::retry::ACTION_KEY) => Ok(VdfsOp::Action {
            action: actions::RETRY.to_string(),
            payload: ctx
                .payload::<actions::retry::Request>()
                .map_err(plugin_error_as_vdfs)?
                .payload,
        }),
        Some(actions::supply::ACTION_KEY) => Ok(VdfsOp::Action {
            action: actions::SUPPLY.to_string(),
            payload: ctx
                .payload::<actions::supply::Request>()
                .map_err(plugin_error_as_vdfs)?
                .payload,
        }),
        Some(vdfs_watch::ACTION_KEY) => Ok(VdfsOp::Watch {
            // 缺席即静默：没有编排方的 watch 收到请求后无处投递，但订阅本身成立
            // （机制口径）；传空 sink 也把登记做完。
            sink: ctx
                .get(VDFS_SINK)
                .unwrap_or_else(|| Arc::new(|_: symbio_platform::kernel::vdfs::VdfsChange| {})),
        }),
        Some(vdfs_unwatch::ACTION_KEY) => Ok(VdfsOp::Unwatch),
        _ => Err(VdfsError::NotImplemented),
    }
}

/// 域响应 → 线上载荷（**响应形状的唯一装配点**）：
/// stat → `VdfsNode`、list → `Vec<VdfsItem>`、read → `VdfsContent`、
/// write → `vdfs_write::Response`、action → `action::Outcome`、
/// delete / mkdir / watch / unwatch → 空载荷。
pub(super) fn respond_vdfs(resp: VdfsReply) -> PluginInvokeResponse<PluginPayload> {
    match resp {
        VdfsReply::List(items) => respond(&items),
        VdfsReply::Stat(node) => respond(&node),
        VdfsReply::Read(content) => respond(&content),
        VdfsReply::Write(w) => respond(&w),
        VdfsReply::Post(p) => respond(&p),
        VdfsReply::Action(a) => respond(&a),
        VdfsReply::Unit => respond_empty(),
    }
}

impl AgentPlugin {
    /// 动作表的唯一入口：**先按 `path` 定位资源域，再按动作执行操作**。
    ///
    /// `route` 在带动作标识时整体转入；`path` 是**子树内相对
    /// 地址**（`""` = 本插件根，转发方已规范化）。
    ///
    /// 配置文件（`PLUGIN.yml`）是文档不是会话——先判路径再分流操作；其余全部经
    /// [`parse_agent_path`] 定域，各域逻辑在按域分文件的 `*_at` 方法里（见模块头）。
    pub(crate) async fn handle_actions(
        self: &Arc<Self>,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let path = path.strip_prefix('/').unwrap_or(path);
        // 跨插件动作：作用在插件根（成员发现、房间事件通知），没有地址域语义，
        // 但和资源动作同走这张表——动作标识是唯一的动词来源，不另开入口。
        match ctx.payload_key().as_deref() {
            // 只读读数：作用在智能体地址上（身份从 ctx 的 AGENT_KEY 取），不解析地址域。
            // 它们从 path 路由搬进 adr/action——调用方只需持有会话 adr，不必知道
            // 「stats/changes」由哪个插件处理（地址即路由，见 DE-012 / DE-005）。
            Some(actions::stats::ACTION_KEY) => return self.handle_stats(ctx.clone()).await,
            Some(actions::changes::ACTION_KEY) => return self.handle_changes(ctx.clone()).await,
            Some(symbio_plugin_api::participants_list::ACTION_KEY) => {
                return Ok(PluginPayload::new(
                    &crate::group::participants(self, ctx).await?,
                ));
            }
            Some(symbio_plugin_api::chat_notify::ACTION_KEY) => {
                let notice: symbio_plugin_api::chat_notify::Request = ctx.payload()?;
                let plugin = self.clone();
                let ctx = ctx.clone();
                let room_adr = notice.room_adr;
                tokio::spawn(async move { plugin.schedule_group(&ctx, &room_adr).await });
                return Ok(PluginPayload::new(&serde_json::json!({ "ok": true })));
            }
            Some(symbio_plugin_api::chat_room_deleted::ACTION_KEY) => {
                let notice: symbio_plugin_api::chat_room_deleted::Request = ctx.payload()?;
                let plugin = self.clone();
                let room_adr = notice.room_adr;
                tokio::spawn(async move { plugin.delete_group_room_work(&room_adr).await });
                return Ok(PluginPayload::new(&serde_json::json!({ "ok": true })));
            }
            _ => {}
        }
        let req = action_request(ctx)?;
        // 配置文件优先：`PLUGIN.yml` 是文档，不是会话
        if path == PLUGIN_FILE {
            return respond_vdfs(self.plugin_file_at(ctx, path, req).await?);
        }
        let resp = match parse_agent_path(path)? {
            VdfsAgentPath::Root => self.root_at(ctx, path, req).await,
            VdfsAgentPath::Agent(id) => self.agent_at(ctx, path, id, req).await,
            VdfsAgentPath::Messages { id, mid } => self.messages_at(ctx, path, id, mid, req).await,
            VdfsAgentPath::Inbox { id, iid } => self.inbox_at(ctx, path, id, iid, req).await,
            VdfsAgentPath::SubAgents(id) => self.sub_agents_at(path, id, req).await,
            VdfsAgentPath::SubAgent { id, sub } => self.sub_agent_at(path, id, sub, req).await,
            VdfsAgentPath::Workdir { id, rel } => self.workdir_at(path, id, rel, req).await,
            VdfsAgentPath::ToolArchives { id, rel } => {
                self.tool_archives_at(path, id, rel, req).await
            }
            VdfsAgentPath::History { id, rel } => self.history_at(path, id, rel, req).await,
            VdfsAgentPath::Definition(id) => self.definition_at(ctx, path, id, req).await,
            VdfsAgentPath::Status(id) => self.status_at(path, id, req).await,
        }?;
        respond_vdfs(resp)
    }

    /// `PLUGIN.yml`（配置文档）：文档不是会话——先判路径再分流操作。
    async fn plugin_file_at(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        path: &str,
        req: VdfsOp,
    ) -> VdfsResult<VdfsReply> {
        match req {
            VdfsOp::Stat => Ok(VdfsReply::Stat(self.config_file.node())),
            VdfsOp::Read => Ok(VdfsReply::Read(self.config_file.read(&self.config).await?)),
            VdfsOp::Write { content } => {
                if ctx.get(VDFS_CALLER) != Some(VdfsCaller::Manager) {
                    return Err(VdfsError::Forbidden("只有管理界面可以修改会话配置".into()));
                }
                Ok(VdfsReply::Write(
                    self.config_file.apply(&self.config, &content).await?,
                ))
            }
            VdfsOp::List => Err(VdfsError::not_found(format!(
                "配置文件是文档，没有子项：{path}"
            ))),
            VdfsOp::Delete => Err(VdfsError::Forbidden("配置文件不可删除".to_string())),
            _ => Err(VdfsError::invalid(format!("该路径不可操作：{path}"))),
        }
    }
}

impl AgentPlugin {
    /// 订阅：把 sink 登记进本插件的变更订阅表（`unwatch` 时按引用计数摘除）。
    ///
    /// provider 是**变更源的持有者**，因此这里不需要轮询——写入 / 删除路径
    /// 直接投递（见 [`AgentPlugin::notify_change`]）。投递在机制层收敛为
    /// **恰好一次**：重叠订阅（清单订根 + 转写订子树）不会把同一条变更投两遍。
    ///
    /// ## 路径不在这里收敛（容易看错，特此写明）
    ///
    /// 表里的路径与投递出的路径都是 **provider 根口径**（与 `list` / `stat`
    /// 同一坐标系：`<id>`、`<id>/message/<mid>`），本方法**原样登记**、不做任何
    /// 前缀处理。
    ///
    /// 看起来「应该」把它收敛成相对被订阅 `path` 的路径，但那样反而会错：
    /// 容器的 `watch` 包装器（`CompositeVdfs`）只补**挂载名**（首段），
    /// 不是补被订阅的整条路径——它把 `(dir, rel)` 拆开，`rel` 传给了 provider，
    /// 回填时只加 `dir`。因此 provider 报出的路径必须仍是 provider 根口径，
    /// 容器补上挂载名后才是树内全路径：
    ///
    /// ```text
    /// watch("agent/abc/message") → dir = "agent", rel = "abc/message"
    /// provider 报 "abc/message/m1" → 容器补成 "agent/abc/message/m1"  ✓
    /// 若这里先剥成 "m1"        → 容器补成 "agent/m1"          ✗
    /// ```
    ///
    /// 代价是订阅者会收到兄弟子树的变更（订阅一个会话会看到别的会话的事件）；
    /// 消费者按路径前缀自行过滤即可，正确性不受影响。
    pub(super) async fn watch_at_path(&self, path: &str, sink: VdfsChangeSink) -> VdfsResult<()> {
        self.change_subs.watch(path, sink);
        Ok(())
    }

    /// 取消订阅：与 [`Self::watch_at_path`] 严格配对——引用计数归零才真正摘掉。
    pub(super) async fn unwatch_at_path(&self, path: &str) -> VdfsResult<()> {
        self.change_subs.unwatch(path);
        Ok(())
    }

    pub(super) async fn dispatch_watch(&self, path: &str, req: VdfsOp) -> VdfsResult<VdfsReply> {
        match req {
            VdfsOp::Watch { sink } => {
                self.watch_at_path(path, sink).await?;
                Ok(VdfsReply::Unit)
            }
            VdfsOp::Unwatch => {
                self.unwatch_at_path(path).await?;
                Ok(VdfsReply::Unit)
            }
            _ => Err(VdfsError::NotImplemented),
        }
    }

    /// 会话转写（**含在途消息**）——`<根>/agent/<id>/message` 的唯一数据源。
    ///
    /// 落库转写 ∪ 本轮在途缓冲。之所以要并上后者：流式期间消息**还没落库**
    /// （`persist_messages` 只在每轮结束时写盘），只读存储的话列表在流式期间
    /// 就是空的——`created` / `appended` 变更到达时消费者去 `list` 会一无所获，
    /// 「转写即列表」当场失效。
    ///
    /// 存在性校验在此一并完成（`agent_of`），因此调用方不必再查一次。
    ///
    /// ## 落库那份已由存储层交给真源
    ///
    /// [`Self::agent_of`] 走 `load_agent`，而存储层的 `load_messages` **只读
    /// `v2-events.wal`**（见 `store::load_messages`）。因此这里取 `agent.messages`
    /// 拿到的就是真源那一份——本函数不再自己判断
    /// 「缓存在不在、要不要重建」：那是**存储层的职责**，在插件层再判一次就是同一条
    /// 规矩的第二份口径。
    pub(super) async fn transcript_of(&self, id: &str) -> VdfsResult<Vec<cm::ChatNode>> {
        let agent = self.agent_of(id).await?;
        let live = self.live_messages_of(id).await;
        let mut messages = ordered(overlay_live(agent.messages, live));
        // 呈现投影：转写列表与智能体叶子是同一份数据的两个地址，必须给
        // 同一棵树——`agent_content` 用同一个 `flatten_whole_tree`、同一个档位，
        // 这里跟着投一次，否则流式期间两条路径分叉（`grouped` 档下即时返回、零改动）。
        let mode = self.config.read().await.presentation_tree();
        crate::config::flatten_whole_tree(&mut messages, mode);
        // 呈现派生：列表是前端读到的另一条交互出口（直播走 `Transcript::publish`，
        // 历史/切回走这里）。存储与事件里的节点不含 title/icon 也不含读数行，
        // 交付前按形状统一算出（读数口径见 ）。
        Ok(messages.into_iter().map(present_message).collect())
    }

    /// 该会话本轮的在途消息（无活跃状态 ⇒ 无在途消息）
    pub(super) async fn live_messages_of(&self, id: &str) -> Vec<cm::ChatNode> {
        let active = self.active_mgr.agents.read().await;
        match active.get(id) {
            Some(st) => st.transcript.lock().await.snapshot(),
            None => Vec::new(),
        }
    }

    /// 按 id 取会话（**存在性校验**：`load_agent` 对未命中会返回空会话，
    /// 因此这里走带存在性判据的 `load_agent_checked`）
    pub(crate) async fn agent_of(&self, id: &str) -> VdfsResult<Agent> {
        self.get_store()
            .await
            .map_err(plugin_error_as_vdfs)?
            .load_agent_checked(id)
            .await
            .map_err(plugin_error_as_vdfs)?
            .ok_or_else(|| VdfsError::not_found(format!("会话不存在：{id}")))
    }

    /// 智能体清单 → VDFS 节点（携带实时运行态）
    ///
    /// 逐项取名册的运行态（不再整段持名册读锁跨过存储读取）：每一项的合并规则
    /// 由 `ActiveAgentManager::runtime_of` 单点承担。
    ///
    /// 访问位：活跃会话 `rw`、归档备份 `r`（见 [`agent_node`]）。
    pub(super) async fn nodes_of_agents(
        &self,
        agents: &[AgentSummary],
        schema: &Option<Value>,
    ) -> Vec<VdfsNode> {
        self.nodes_of_agents_with(agents, schema, agent_node).await
    }

    /// **只读**智能体清单（子智能体记录 / 历史打包会话）：所有项访问位都是 `r`。
    ///
    /// 与 [`Self::nodes_of_agents`] 同一份装配，差的是节点构造——只读集合里的
    /// 东西不该再被写入，于是连「可写」这个形态都不出现。
    pub(super) async fn nodes_of_readonly_agents(
        &self,
        agents: &[AgentSummary],
        schema: &Option<Value>,
    ) -> Vec<VdfsNode> {
        self.nodes_of_agents_with(agents, schema, agent_node_readonly)
            .await
    }

    async fn nodes_of_agents_with(
        &self,
        agents: &[AgentSummary],
        schema: &Option<Value>,
        build: impl Fn(&AgentSummary, &AgentRuntime) -> VdfsNode,
    ) -> Vec<VdfsNode> {
        let mut out = Vec::with_capacity(agents.len());
        for s in agents {
            let rt = self.runtime_of(&s.id).await;
            let mut n = build(s, &rt);
            // 选项定义：清单一次取全（前端零额外请求，见设计文档 §7）
            // ——与 `new_type.schema` 逐字节相同，不在单项上写运行期 sidecar。
            n.schema = schema.clone();
            out.push(n);
        }
        out
    }

    /// 运行态的**唯一读取入口**：存储交事实投影，名册交进程内缓存并合并。
    ///
    /// 事实投影只是 `Option`（无 WAL 的 v1 会话没有），名册的合并规则
    /// 决定「缓存优先、无缓存读投影」（见 `ActiveAgentManager::runtime_of`）。
    pub(crate) async fn runtime_of(&self, id: &str) -> AgentRuntime {
        // 运行态只读：用只读快照，绝不 `open` 写句柄——智能体清单常在开轮之前被前端
        // 拉取，若这里抢到写者令牌，随后 worker 落 user.message 会收到 NotTheWriter。
        let facts = match self.get_store().await {
            Ok(store) => store
                .read_events_opt(id)
                .ok()
                .flatten()
                .map(|events| crate::runtime::project(&events)),
            Err(_) => None,
        };
        self.active_mgr.runtime_of(id, facts.as_ref()).await
    }

    /// 会话的选项定义（`node.schema` / `new_type.schema` 的取值）。
    ///
    /// 定义与「是哪个会话」无关（见 `options::AgentPlugin::build_option_definition`），
    /// 因此清单里每一项挂的是**同一份**——`VdfsNode::schema` 是 `Value`，逐项 clone
    /// 一份即可（设计文档 §7 已量化这份重复：量级 ~2 KB/项，换前端零额外请求）。
    /// 序列化失败（理论上不会：定义里没有非字符串键的 map）退化为**不挂 schema**，
    /// 前端按「无定义」处理——选项栏为空，会话本身照常可用。
    pub(crate) async fn agent_schema(&self) -> Option<Value> {
        match serde_json::to_value(self.build_option_definition().await) {
            Ok(mut v) => {
                // 「编辑 / 状态」是纯导航，落点用**相对当前会话的子段名**说明：
                // 静态声明因此可以逐字节复用到每一项与草稿，前端按地址代数拼，
                // 不认识 definition / status 这些场景词。文件详情页沿用 VDFS 的
                // 「父目录 + 选中项」机制，所以用 reveal 而不是给文件另开地址页。
                if let Some(map) = v.as_object_mut().and_then(|o| {
                    o.entry("client_action_effects")
                        .or_insert_with(|| json!({}))
                        .as_object_mut()
                }) {
                    map.insert(
                        "edit".to_string(),
                        json!([{ "kind": "reveal", "id": super::nodes::SEG_DEFINITION }]),
                    );
                    map.insert(
                        "status".to_string(),
                        json!([{ "kind": "reveal", "id": super::nodes::SEG_STATUS }]),
                    );
                }
                Some(v)
            }
            Err(e) => {
                symbio_plugin_api::plugin_warn!("agent", "选项定义序列化失败（选项栏将为空）: {e}");
                None
            }
        }
    }

    /// 会话的工作目录（未声明 workdir ⇒ 该会话无目录树能力）
    pub(super) async fn workdir_of(&self, id: &str) -> VdfsResult<String> {
        let agent = self.agent_of(id).await?;
        super::super::workdir::workdir_of(&agent)
            .ok_or_else(|| VdfsError::not_found(format!("会话 {id} 没有工作目录")))
    }

    /// 取子智能体（**归属校验**：必须确实挂在 `id` 之下，避免跨会话越权访问）
    pub(super) async fn sub_agent_of(
        &self,
        id: &str,
        sub: &str,
    ) -> VdfsResult<super::super::types::Agent> {
        let store = self.get_store().await.map_err(plugin_error_as_vdfs)?;
        let agent = store.load_agent(sub).await.map_err(plugin_error_as_vdfs)?;
        let parent_adr = crate::identity::agent_adr(id);
        if agent.id == sub && agent.parent_agent_adr() == Some(parent_adr.as_str()) {
            Ok(agent)
        } else {
            Err(VdfsError::not_found(format!(
                "会话 {id} 下不存在子会话 {sub}"
            )))
        }
    }
}

#[cfg(test)]
#[path = "vdfs_provider.test.rs"]
mod tests;
