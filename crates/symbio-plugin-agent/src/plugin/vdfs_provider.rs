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
//! - 本文件另带**跨域共用的读值**（`transcript_of` / `runtime_of` / `nodes_of_agents` …）：
//!   它们服务的是「同一个值在几个域里长一样」，红的是**几面同时**，因此留在路由
//!   这一处，不跟着域分散；
//! - 写侧：**本文件不实现任何写语义**——各域方法把 `Write` / `Delete` / `Action` 翻译成
//!   对 `commands` 的调用（消息改写 / 截断 / 清空、智能体新建 /
//!   覆盖 / 删除），再把变更直投事件总线。写语义归 `commands`，调用身份与资源域的
//!   权限边界由各域入口收窄。

use super::actions;
use super::*;
use crate::stats_reading::present_message;
use symbio_platform::kernel::chat::chat_node as cm;
use symbio_platform::kernel::plugin::ActionRequest;
use symbio_platform::kernel::vdfs::{VdfsError, VdfsNode, VdfsResult};
use symbio_plugin_api::action::Outcome;
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    plugin_error_as_vdfs, respond, respond_empty, VdfsCaller, VdfsContent, VdfsItem, VDFS_CALLER,
};

/// 域内操作枚举（线上动作的域内落点）。
///
/// 契约类型（`symbio_plugin_api` 的 `Vdfs*Request`）与 [`VdfsOp`] 的翻译只在
/// 这一处：各域方法继续按枚举分支执行，线上形状不进域文件。带负载动作的载荷桶缺席时
/// list / delete 按缺省处理（全量 / 整条删除，与访问层转发语义一致）；write / action
/// 的载荷就是操作语义本身，缺席 ⇒ 拒绝。
pub(crate) enum VdfsOp {
    /// 内部动词：子项面（只由 [`AgentPlugin::inspect`] 按 `wants` 发起）
    List,
    /// 内部动词：自述面（恒发，读回包必须有 `node`）
    Stat,
    /// 内部动词：正文面（只由 [`AgentPlugin::inspect`] 按 `wants` 发起）
    Read,
    Write {
        content: VdfsContent,
    },
    Delete,
    Action {
        action: String,
        payload: Option<Value>,
    },
}

/// 域响应：`List` / `Stat` / `Read` 是**内部读动词**，只由 [`AgentPlugin::inspect`]
/// 消费并装配成 `vdfs_read::Response`，不能直接成包；线上形状的唯一装配点在
/// [`respond_vdfs`]（write / post / action / unit）。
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
        Some(vdfs_write::Request::ACTION_KEY) => Ok(VdfsOp::Write {
            content: ctx
                .payload::<vdfs_write::Request>()
                .map_err(plugin_error_as_vdfs)?
                .content,
        }),
        // 智能体域的删除一律是整条：删除没有可选深度，删一个节点就是删掉它和它的子树
        Some(vdfs_delete::ACTION_KEY) => Ok(VdfsOp::Delete),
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
        _ => Err(VdfsError::NotImplemented),
    }
}

/// 域响应 → 线上载荷（**响应形状的唯一装配点**）：
/// write → `vdfs_write::Response`、post → `message_post::Response`、
/// action → `action::Outcome`、unit → 空载荷。
///
/// `List` / `Stat` / `Read` 是内部读动词，只能由 [`AgentPlugin::inspect`] 装配成
/// `vdfs_read::Response`；走到这里说明线上出口漏了一只读动词，返回内部错误而不是
/// 回退到裸节点 / 裸清单 / 裸正文。
pub(super) fn respond_vdfs(resp: VdfsReply) -> PluginInvokeResponse<PluginPayload> {
    match resp {
        VdfsReply::Write(w) => respond(&w),
        VdfsReply::Post(p) => respond(&p),
        VdfsReply::Action(a) => respond(&a),
        VdfsReply::Unit => respond_empty(),
        VdfsReply::List(_) | VdfsReply::Stat(_) | VdfsReply::Read(_) => {
            Err(VdfsError::internal("内部读动词只能经 inspect 装配成 vdfs_read::Response").into())
        }
    }
}

impl AgentPlugin {
    /// 动作表的唯一入口：**先按 `path` 定位资源域，再按动作执行操作**。
    ///
    /// `route` 在带动作标识时整体转入；`path` 是**子树内相对
    /// 地址**（`""` = 本插件根，转发方已规范化）。
    ///
    /// 配置文件（`PLUGIN.yml`）是文档不是智能体——先判路径再分流操作；其余全部经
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
            // 它们从 path 路由搬进 adr/action——调用方只需持有智能体 adr，不必知道
            // 「stats/changes」由哪个插件处理（地址即路由，见 DE-012 / DE-005）。
            Some(actions::stats::ACTION_KEY) => return self.handle_stats(ctx.clone()).await,
            Some(actions::changes::ACTION_KEY) => return self.handle_changes(ctx.clone()).await,
            Some(symbio_plugin_api::chat_notify::ACTION_KEY) => {
                let notice: symbio_plugin_api::chat_notify::Request = ctx.payload()?;
                let plugin = self.clone();
                let ctx = ctx.clone();
                let room_adr = notice.room_adr;
                tokio::spawn(async move { plugin.schedule_group(&ctx, &room_adr).await });
                return respond(&Outcome::ok("已接收通知"));
            }
            _ => {}
        }
        // 读只有一个线上动作：三面由 `parts` 与节点访问位决定，域实现仍只认
        // `Stat` / `List` / `Read` 三个内部动词（见 [`Self::inspect`]）。
        if ctx.payload_key().as_deref() == Some(vdfs_read::Request::ACTION_KEY) {
            let read: vdfs_read::Request = ctx.payload().unwrap_or_default();
            return respond(&self.inspect(path, ctx, &read).await?);
        }
        let req = action_request(ctx)?;
        respond_vdfs(self.dispatch(path, ctx, req).await?)
    }

    /// 读一次给齐三面。
    ///
    /// 域内仍按 [`VdfsOp::Stat`] / [`VdfsOp::List`] / [`VdfsOp::Read`] 三个**内部
    /// 动词**实现——它们各有自己的路径解析与错误语义（消息树、转写窗口、工作区
    /// 下钻），合成一个大 match 只会把三份语义搅在一起。合的是**线上动作**：
    /// 由调用方的 `parts` 与节点的访问位决定要哪几面，装配成同一个回包。
    ///
    /// `node` 面恒取（读回包必须有自述），另两面按 `wants` 才走一次域派发。
    async fn inspect(
        self: &Arc<Self>,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
        req: &vdfs_read::Request,
    ) -> VdfsResult<vdfs_read::Response> {
        let node = match self.dispatch(path, ctx, VdfsOp::Stat).await? {
            VdfsReply::Stat(node) => node,
            _ => return Err(VdfsError::internal("Stat 未回节点自述")),
        };
        vdfs_read::Response::at(path, node)
            .with_children(req, || async {
                match self.dispatch(path, ctx, VdfsOp::List).await? {
                    VdfsReply::List(items) => Ok(items),
                    _ => Err(VdfsError::internal("List 未回子项")),
                }
            })
            .await?
            .with_body(req, || async {
                match self.dispatch(path, ctx, VdfsOp::Read).await? {
                    VdfsReply::Read(content) => Ok(content),
                    _ => Err(VdfsError::internal("Read 未回正文")),
                }
            })
            .await
    }

    /// 按地址域把**内部动词**交给对应的域实现。
    ///
    /// 只做定位与分派，不含线上动作标识——合读要对同一个地址连发两三次不同动词，
    /// 分派表因此独立成一处。
    async fn dispatch(
        self: &Arc<Self>,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
        req: VdfsOp,
    ) -> VdfsResult<VdfsReply> {
        // 配置文件优先：`PLUGIN.yml` 是文档，不是智能体
        if path == PLUGIN_FILE {
            return self.plugin_file_at(ctx, path, req).await;
        }
        // 参与方是根的**只读投影集合**（`<挂载>/participants`），不是智能体。
        // 它不进入根清单（那是给人看的智能体列表），按地址直接可达。
        if path == symbio_plugin_api::participant::SEG {
            return self.participants_at(ctx, req).await;
        }
        match parse_agent_path(path)? {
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
            VdfsAgentPath::Definition(id) => self.definition_at(ctx, path, id, req).await,
            VdfsAgentPath::Status(id) => self.status_at(path, id, req).await,
        }
    }

    /// `PLUGIN.yml`（配置文档）：文档不是智能体——先判路径再分流操作。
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
                    return Err(VdfsError::Forbidden(
                        "只有管理界面可以修改智能体配置".into(),
                    ));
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
    /// 智能体转写（**含在途消息**）——`<根>/agent/<id>/message` 的唯一数据源。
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

    /// 该智能体本轮的在途消息（无活跃状态 ⇒ 无在途消息）
    pub(super) async fn live_messages_of(&self, id: &str) -> Vec<cm::ChatNode> {
        let active = self.active_mgr.agents.read().await;
        match active.get(id) {
            Some(st) => st.transcript.lock().await.snapshot(),
            None => Vec::new(),
        }
    }

    /// 按 id 取智能体（**存在性校验**：`load_agent` 对未命中会返回空智能体，
    /// 因此这里走带存在性判据的 `load_agent_checked`）
    pub(crate) async fn agent_of(&self, id: &str) -> VdfsResult<Agent> {
        self.get_store()
            .await
            .map_err(plugin_error_as_vdfs)?
            .load_agent_checked(id)
            .await
            .map_err(plugin_error_as_vdfs)?
            .ok_or_else(|| VdfsError::not_found(format!("智能体不存在：{id}")))
    }

    /// 智能体清单 → VDFS 节点（携带实时运行态）
    ///
    /// 逐项取名册的运行态（不再整段持名册读锁跨过存储读取）：每一项的合并规则
    /// 由 `ActiveAgentManager::runtime_of` 单点承担。
    ///
    /// 访问位：活跃智能体 `rw`、归档备份 `r`（见 [`agent_node`]）。
    pub(super) async fn nodes_of_agents(
        &self,
        agents: &[AgentSummary],
        schema: &Option<Value>,
    ) -> Vec<VdfsNode> {
        self.nodes_of_agents_with(agents, schema, agent_node).await
    }

    /// **只读**智能体清单（子智能体记录 / 历史打包智能体）：所有项访问位都是 `r`。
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
    /// 事实投影只是 `Option`（无 WAL 的 v1 智能体没有），名册的合并规则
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

    /// 智能体的选项定义（`node.schema` / `new_type.schema` 的取值）。
    ///
    /// 定义与「是哪个智能体」无关（见 `options::AgentPlugin::build_option_definition`），
    /// 因此清单里每一项挂的是**同一份**——`VdfsNode::schema` 是 `Value`，逐项 clone
    /// 一份即可（设计文档 §7 已量化这份重复：量级 ~2 KB/项，换前端零额外请求）。
    /// 序列化失败（理论上不会：定义里没有非字符串键的 map）退化为**不挂 schema**，
    /// 前端按「无定义」处理——选项栏为空，智能体本身照常可用。
    pub(crate) async fn agent_schema(&self) -> Option<Value> {
        match serde_json::to_value(self.build_option_definition().await) {
            Ok(mut v) => {
                // 「编辑 / 状态」是纯导航，落点用**相对当前智能体的子段名**说明：
                // 静态声明因此可以逐字节复用到每一项与草稿，前端按地址代数拼，
                // 不认识 definition / status 这些场景词。
                //
                // `detail: true` 让前端把这次打开当作**专注详情页**：只铺表单 /
                // 读数面板与返回键，不再展开三栏资源浏览器。编辑与状态是「改一项 /
                // 看一项」，不是「进入下一级浏览目录」——两者的地址寻址相同，呈现
                // 形态不同，由 effect 声明，前端不按业务名特判。
                if let Some(map) = v.as_object_mut().and_then(|o| {
                    o.entry("client_action_effects")
                        .or_insert_with(|| json!({}))
                        .as_object_mut()
                }) {
                    map.insert(
                        "edit".to_string(),
                        json!([{ "kind": "reveal", "id": super::nodes::SEG_DEFINITION, "detail": true }]),
                    );
                    map.insert(
                        "status".to_string(),
                        json!([{ "kind": "reveal", "id": super::nodes::SEG_STATUS, "detail": true }]),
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

    /// 智能体的工作目录（未声明 workdir ⇒ 该智能体无目录树能力）
    pub(super) async fn workdir_of(&self, id: &str) -> VdfsResult<String> {
        let agent = self.agent_of(id).await?;
        super::super::workdir::workdir_of(&agent)
            .ok_or_else(|| VdfsError::not_found(format!("智能体 {id} 没有工作目录")))
    }

    /// 取子智能体（**归属校验**：必须确实挂在 `id` 之下，避免跨智能体越权访问）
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
                "智能体 {id} 下不存在子智能体 {sub}"
            )))
        }
    }
}

#[cfg(test)]
#[path = "vdfs_provider.test.rs"]
mod tests;
