//! 会话地址面的**目录域**：根清单、单个会话条目、记忆、子会话、工作目录。
//!
//! 从 `vdfs_provider` 分出来的判据是「这一段错了谁会红」：本文件出错，红的是
//! **目录与清单那几面**（前端列不出会话、子会话下不去、工作目录读不到、
//! 记忆格空了），而不是转写内容，也不是路由本身。域内怎么读写由这里自己决定，
//! 「路径 → 域」的映射只在 `vdfs_provider` 那一处。
//!
//! 与 `vdfs_provider` 的分工是形状上的：那边只回答「这个地址归哪个域」，
//! 这边回答「这个域对这个请求给出什么值」——值一律转发既有会话能力，不新造协议。

use super::*;
use symbio_platform::kernel::vdfs::{
    VdfsAccess, VdfsActionResult, VdfsContent, VdfsContext, VdfsError, VdfsNewType, VdfsNode,
    VdfsRequest, VdfsResponse, VdfsResult, VdfsWriteResponse, VDFS_ACTION_ABORT,
};
use symbio_plugin_api::vdfs_from_plugin_error;

impl SessionPlugin {
    /// 挂载根：会话清单 / 根节点 / 新建（名字由 provider 生成）。
    pub(super) async fn root_at(
        &self,
        ctx: &VdfsContext,
        path: &str,
        req: VdfsRequest,
    ) -> VdfsResult<VdfsResponse> {
        match req {
            VdfsRequest::List { .. } => {
                let (limit, before) = window_params(ctx);
                // 清单里**只有会话**——配置文件是文档，它进设置菜单走的是
                // CONFIGURABLE_VISITOR 那条通道，不该在会话清单里再出现一次
                // （否则列表底部会多一个「设置」项）。
                //
                // **本清单即工作区清单**：只列活跃会话，同一工作区只留最近一条
                // （见 `types::active_workspace_sessions`）。投影在截页**之前**做，
                // 否则被折叠掉的条目会占掉一页的名额，用户看到的页长与游标就对不上；
                // 因此这里取全量、投影、再按游标截页。
                let all = self
                    .list_sessions_window(None, None)
                    .await
                    .map_err(vdfs_from_plugin_error)?;
                let projected = super::super::types::active_workspace_sessions(all);
                let start = before
                    .and_then(|cursor| projected.iter().position(|s| s.id == cursor))
                    .map(|i| i + 1)
                    .unwrap_or(0);
                let sessions: Vec<_> = projected
                    .into_iter()
                    .skip(start)
                    .take(limit.map(|n| n as usize).unwrap_or(usize::MAX))
                    .collect();
                // 选项定义与「是哪个会话」无关 ⇒ 一次算好，清单里逐项复用
                let schema = self.session_schema().await;
                let mut nodes = self.nodes_of_sessions(&sessions, &schema).await;
                // **本清单即工作区清单**（一个工作区一个活跃会话）：条目名用工作区的
                // 短目录名，而不是会话自己的话题标题——用户在这一层找的是「哪个项目」。
                // 没有 workdir 的会话属于默认工作区。标题已承担工作区名，标签里那份
                // 同名标签随之收掉（同一事实不在一张卡片上出现两次）。
                for n in &mut nodes {
                    let base = n
                        .attributes
                        .get("metadata")
                        .and_then(super::super::types::workdir_basename);
                    n.title = base
                        .clone()
                        .unwrap_or_else(|| DEFAULT_WORKSPACE_NAME.to_string());
                    if let Some(base) = base {
                        if let Some(tags) = n
                            .attributes
                            .get_mut("meta_tags")
                            .and_then(serde_json::Value::as_array_mut)
                        {
                            tags.retain(|t| t.as_str() != Some(base.as_str()));
                        }
                    }
                }
                Ok(VdfsResponse::list(nodes))
            }
            VdfsRequest::Stat => {
                // 自身根：**名字留空**——provider 不知道自己的挂载名，由使用方回填。
                //
                // 根的自述里带着「可新建类型」：根下可新建「会话」，类型定义带**选项
                // schema**（运行期汇流，见 [`Self::session_schema`]）。它是本插件自述中
                // 唯一动态的部分，因此随**根节点自述**一起给出（容器合成挂载点节点时
                // 向本 provider 发一次 `Stat("")` 取走 `new_type`），而不是 trait 上的
                // 另一个方法——。
                //
                // ⚠️ 代价要认：`session_schema()` 会做一次全项目广播（options 收集，
                // 含 agent 目录扫描），因此**列 / stat 会话挂载根**比 stat 某个会话贵。
                // 这与从前相同（容器合成根节点时就要取这份自述），只是取法统一了。
                Ok(VdfsResponse::Stat(
                    VdfsNode::dir("", "会话", VdfsAccess::LIST).with_new_type(Some(
                        VdfsNewType::new(EXT_SESSION, "会话")
                            .with_description("新建会话")
                            .with_schema_opt(self.session_schema().await),
                    )),
                ))
            }
            VdfsRequest::Read => Err(VdfsError::invalid(format!("该路径不可读取内容：{path}"))),
            VdfsRequest::Write { content } => {
                // 挂载根 = 「新建一个会话，名字由 provider 生成」。
                //
                // 写目录自身没有可覆盖的目标，因此 `create` 是唯一合法意图
                // （见 `VdfsRequest::Write` 的两种目标形态）；缺它即报错，
                // 不静默落成「一次无意义的写」。
                if !content.create {
                    return Err(VdfsError::invalid(
                        "写会话挂载根需要 create 意图：目录自身没有可覆盖的目标",
                    ));
                }
                self.session_upsert(ctx, path, &content).await
            }
            VdfsRequest::Delete { .. } => {
                Err(VdfsError::Forbidden("会话挂载根不可删除".to_string()))
            }
            req @ (VdfsRequest::Watch { .. } | VdfsRequest::Unwatch) => {
                self.dispatch_watch(path, req).await
            }
            _ => Err(VdfsError::NotImplemented),
        }
    }

    /// 会话本体（`<id>`）：清单里是**叶子**，被当目录访问时是**会话内部**视图。
    pub(super) async fn session_at(
        &self,
        ctx: &VdfsContext,
        path: &str,
        id: &str,
        req: VdfsRequest,
    ) -> VdfsResult<VdfsResponse> {
        match req {
            VdfsRequest::List { .. } => {
                // 会话内部：三个虚拟子目录（会话存在性校验由 `session_of` 承担）
                let session = self.session_of(id).await?;
                Ok(VdfsResponse::list(internal_dirs(
                    super::super::workdir::workdir_of(&session).is_some(),
                )))
            }
            VdfsRequest::Stat => {
                let session = self.session_of(id).await?;
                // 呈现与清单**同源**（`session_node`）：status / ext / 更新时间 /
                // 摘要都随节点给出。缺了 `status`，运行态在这条链路上永远读不到
                // ——`stat` 正是角标的取值点（变更通知 → 重读 `stat` →
                // `status == working` ⇒ 运行中），缺它会把本地乐观置的工作态
                // 在下一次变更时立刻改回空闲。
                // 只有访问位按**目录视图**回答（只给 `l`）：stat 的结果被分发层
                // 当作「当前目录节点」，其访问位决定是否给出新建入口；
                // 会话内部不支持新建 / 建目录。
                // 只有访问位按**目录视图**回答：stat 的结果被分发层当作「当前目录
                // 节点」，它需要 `l` 才能列出内部结构、给出新建入口。读写位照实
                // 保留——它是「这个会话还能不能继续对话」的唯一表达（前端据此决定
                // 是否给输入框），归档备份在这里就是只读。
                let writable = !is_packed(&session.metadata);
                let mut n = session_node(&SessionSummary::of(&session), &self.runtime_of(id).await);
                n.access = VdfsAccess {
                    list: true,
                    ..VdfsAccess::file(writable)
                };
                Ok(VdfsResponse::Stat(n))
            }
            VdfsRequest::Read => {
                let session = self.session_of(id).await?;
                // 含在途：叶子与转写列表必须是同一份消息集合，否则前端
                // `loadMessages`（读叶子）会在流式期间看不到正在跑的那一轮。
                // 详见 `session_content` 的文档。
                let live = self.live_messages_of(id).await;
                let mode = self.config.read().await.presentation_tree();
                let events = self
                    .get_store()
                    .await
                    .map_err(vdfs_from_plugin_error)?
                    .read_events(id)
                    .map_err(VdfsError::internal)?;
                Ok(VdfsResponse::Read(session_content(
                    &session, live, &events, id, mode,
                )?))
            }
            // 会话本身（`path` 即会话 id —— 具名新建时它就是**身份**，见
            // `session_upsert` 的 `create` 分支；`id` 由地址末段给出，不再由
            // provider 另生成一个）
            VdfsRequest::Write { content } => self.session_upsert(ctx, path, &content).await,
            VdfsRequest::Delete { .. } => {
                // 存在性校验：删除不存在的会话应报 NotFound 而非静默成功
                self.session_of(id).await?;
                self.delete_session_internal(id)
                    .await
                    .map_err(vdfs_from_plugin_error)?;
                Ok(VdfsResponse::Unit)
            }
            req @ (VdfsRequest::Watch { .. } | VdfsRequest::Unwatch) => {
                self.dispatch_watch(path, req).await
            }
            // 中止（`DE-047` 驱动级信号）：**只置位、不取走**。取走之后本轮后续派发
            // （如工具行）读到的是新造的死信号——「用户按下中止、工具照常跑」。
            // 注销只在 `finish_turn` 的同一临界区做一次。
            VdfsRequest::Action { action, .. } if action == VDFS_ACTION_ABORT => {
                self.session_of(id).await?;
                let state = self.active_mgr.get_or_create(id).await;
                let ok = state.abort_current_turn().await;
                Ok(VdfsResponse::Action(VdfsActionResult {
                    action,
                    ok,
                    message: if ok {
                        "已中止在途一轮".to_string()
                    } else {
                        "会话没有在途轮次".to_string()
                    },
                    data: None,
                }))
            }
            // 重置（见 `commands::reset_session`）：把当前会话打包成备份，同工作区
            // 另起一个继承配置的新会话。守卫失败（运行中 / 已打包 / 工作区已有
            // 活跃会话）不是调用方错误，用 `ok: false` + 文案回答——动作本身
            // 已受理，只是被守卫拒绝。
            VdfsRequest::Action { action, .. }
                if action == super::super::commands::ACTION_RESET =>
            {
                self.session_of(id).await?;
                match self.reset_session(id).await {
                    Ok(new_id) => Ok(VdfsResponse::Action(VdfsActionResult {
                        action,
                        ok: true,
                        message: "已打包历史并新建会话".to_string(),
                        // `effects`：动作完成后的后续动作（前端只按 kind 执行）。
                        // 重置把旧会话归档、另建一条，故列表要刷新，选中落到新会话。
                        data: Some(serde_json::json!({
                            "id": new_id,
                            "effects": [
                                { "kind": "refresh-list" },
                                { "kind": "select", "id": new_id },
                            ],
                        })),
                    })),
                    Err(e) => Ok(VdfsResponse::Action(VdfsActionResult {
                        action,
                        ok: false,
                        message: e.to_string(),
                        data: None,
                    })),
                }
            }
            _ => Err(VdfsError::NotImplemented),
        }
    }

    /// 子会话清单目录（`<id>/sub`）。
    pub(super) async fn sub_sessions_at(
        &self,
        path: &str,
        id: &str,
        req: VdfsRequest,
    ) -> VdfsResult<VdfsResponse> {
        match req {
            VdfsRequest::List { .. } => {
                self.session_of(id).await?;
                let store = self.get_store().await.map_err(vdfs_from_plugin_error)?;
                let subs = store
                    .list_sub_sessions(id)
                    .await
                    .map_err(vdfs_from_plugin_error)?;
                // 子会话是**只读记录**：它不在会话清单里，也不能继续对话。
                // 只读由节点访问位表达（`r`），前端据此不给输入面——与归档备份
                // 同一条机制，不靠任何场景字段。
                let schema = self.session_schema().await;
                Ok(VdfsResponse::list(
                    self.nodes_of_readonly_sessions(&subs, &schema).await,
                ))
            }
            VdfsRequest::Stat => {
                self.session_of(id).await?;
                Ok(VdfsResponse::Stat(
                    super::super::workdir::sub_sessions_dir_node(),
                ))
            }
            VdfsRequest::Read => Err(VdfsError::invalid(format!("该路径不可读取内容：{path}"))),
            VdfsRequest::Write { .. } => Err(VdfsError::invalid(format!("该路径不可写入：{path}"))),
            VdfsRequest::Delete { .. } => {
                Err(VdfsError::Forbidden(format!("该路径不可删除：{path}")))
            }
            req @ (VdfsRequest::Watch { .. } | VdfsRequest::Unwatch) => {
                self.dispatch_watch(path, req).await
            }
            _ => Err(VdfsError::NotImplemented),
        }
    }

    /// 子会话本体（`<id>/sub/<sub>`）：独立会话，有自己的 id 与活跃状态。
    pub(super) async fn sub_session_at(
        &self,
        path: &str,
        id: &str,
        sub: &str,
        req: VdfsRequest,
    ) -> VdfsResult<VdfsResponse> {
        match req {
            VdfsRequest::List { .. } => Err(VdfsError::not_found(format!(
                "子会话是叶子节点，没有子项：{path}"
            ))),
            VdfsRequest::Stat => {
                let session = self.sub_session_of(id, sub).await?;
                Ok(VdfsResponse::Stat(session_node_readonly(
                    &SessionSummary::of(&session),
                    &self.runtime_of(sub).await,
                )))
            }
            VdfsRequest::Read => {
                let session = self.sub_session_of(id, sub).await?;
                // 子会话是**独立会话**（有自己的 id 与活跃状态），因此叠加的是它
                // 自己的在途缓冲，而不是父会话的——父会话的在途消息不属于它。
                let live = self.live_messages_of(&session.id).await;
                let mode = self.config.read().await.presentation_tree();
                let events = self
                    .get_store()
                    .await
                    .map_err(vdfs_from_plugin_error)?
                    .read_events(&session.id)
                    .map_err(VdfsError::internal)?;
                Ok(VdfsResponse::Read(session_content(
                    &session, live, &events, id, mode,
                )?))
            }
            VdfsRequest::Write { .. } => Err(VdfsError::invalid(format!("该路径不可写入：{path}"))),
            VdfsRequest::Delete { .. } => {
                // 子会话：先 abort 活跃任务再删（`delete_session_internal` 同语义）
                self.sub_session_of(id, sub).await?;
                self.delete_session_internal(sub)
                    .await
                    .map_err(vdfs_from_plugin_error)?;
                Ok(VdfsResponse::Unit)
            }
            req @ (VdfsRequest::Watch { .. } | VdfsRequest::Unwatch) => {
                self.dispatch_watch(path, req).await
            }
            _ => Err(VdfsError::NotImplemented),
        }
    }

    /// 历史打包会话（`<id>/history[/<packed>]`）：重置归档的**只读集合**。
    ///
    /// 成员判据只有两条，且都从数据推导（见 `commands::reset_session`）：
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
        req: VdfsRequest,
    ) -> VdfsResult<VdfsResponse> {
        // 锚会话存在性校验：锚不存在时把历史读成「空目录」会误导「这里没归档」
        let anchor = self.session_of(id).await?;
        let anchor_workdir = super::super::types::workspace_key(&anchor.metadata);
        // 成员 = 该工作区里**不在活跃清单**中的会话（归档备份 + 被顶替的旧会话）。
        // 判据与主清单同源（`types::archived_workspace_sessions`）：主清单看不见的
        // 才需要在这里能看见，否则旧会话会变成任何入口都到不了的孤儿。锚会话自己
        // 也不算成员——它就是「当前」。
        let archived = self.archived_sessions_of(anchor_workdir.as_deref()).await?;
        match req {
            VdfsRequest::List { .. } => {
                if !rel.is_empty() {
                    return Err(VdfsError::not_found(format!(
                        "历史会话是列表项，没有更深层级：{path}"
                    )));
                }
                let members: Vec<_> = archived.into_iter().filter(|s| s.id != anchor.id).collect();
                // 只读集合不挂选项定义：成员都是归档会话，没有可写的选项栏
                Ok(VdfsResponse::list(
                    self.nodes_of_readonly_sessions(&members, &None).await,
                ))
            }
            VdfsRequest::Stat => {
                if rel.is_empty() {
                    return Ok(VdfsResponse::Stat(super::history_dir_node()));
                }
                let member = self
                    .archived_member_of(id, rel, &archived, &anchor.id)
                    .await?;
                Ok(VdfsResponse::Stat(session_node_readonly(
                    &super::super::types::SessionSummary::of(&member),
                    &self.runtime_of(rel).await,
                )))
            }
            VdfsRequest::Read => {
                if rel.is_empty() {
                    return Err(VdfsError::invalid(format!("该路径不可读取内容：{path}")));
                }
                let member = self
                    .archived_member_of(id, rel, &archived, &anchor.id)
                    .await?;
                // 归档会话叠加**它自己**的在途缓冲（正常为空——守卫保证了打包时
                // 没有在途轮次），与其他会话叶子的读法同构。
                let live = self.live_messages_of(&member.id).await;
                let mode = self.config.read().await.presentation_tree();
                let events = self
                    .get_store()
                    .await
                    .map_err(vdfs_from_plugin_error)?
                    .read_events(&member.id)
                    .map_err(VdfsError::internal)?;
                Ok(VdfsResponse::Read(session_content(
                    &member, live, &events, rel, mode,
                )?))
            }
            VdfsRequest::Write { .. } => Err(VdfsError::Forbidden(format!(
                "历史会话是只读备份，不可写入：{path}"
            ))),
            VdfsRequest::Delete { .. } => Err(VdfsError::Forbidden(format!(
                "历史会话是只读备份，不可删除：{path}"
            ))),
            req @ (VdfsRequest::Watch { .. } | VdfsRequest::Unwatch) => {
                self.dispatch_watch(path, req).await
            }
            _ => Err(VdfsError::NotImplemented),
        }
    }

    /// 某工作区的非活跃会话（**历史集合的成员全集**，不含锚会话的排除）。
    ///
    /// 判据只来自 `types::archived_workspace_sessions`：与主清单同源、互补——
    /// 「主清单看不见的」就是「历史里看得见的」，不另立第二套归档口径。
    async fn archived_sessions_of(
        &self,
        workdir: Option<&str>,
    ) -> VdfsResult<Vec<super::super::types::SessionSummary>> {
        let store = self.get_store().await.map_err(vdfs_from_plugin_error)?;
        let all = store
            .list_sessions_window(None, None)
            .await
            .map_err(vdfs_from_plugin_error)?;
        Ok(super::super::types::archived_workspace_sessions(
            &all, workdir,
        ))
    }

    /// 取历史集合里的一名成员（**归属校验**：必须在该集合里，且不是锚会话自己）。
    ///
    /// 与 `sub_session_of` 同一职责：跨会话越权访问（拿别的会话 id 塞进
    /// `<id>/history/<member>`）在这里拦下，而不是把校验散给每个请求分支。
    async fn archived_member_of(
        &self,
        id: &str,
        member: &str,
        archived: &[super::super::types::SessionSummary],
        anchor_id: &str,
    ) -> VdfsResult<super::super::types::Session> {
        if member == anchor_id || !archived.iter().any(|s| s.id == member) {
            return Err(VdfsError::not_found(format!(
                "会话 {id} 的历史里不存在打包会话 {member}"
            )));
        }
        let store = self.get_store().await.map_err(vdfs_from_plugin_error)?;
        store
            .load_session(member)
            .await
            .map_err(vdfs_from_plugin_error)
    }

    /// 会话工作目录（`<id>/workdir[/rel]`）：目录树与文件读写。
    pub(super) async fn workdir_at(
        &self,
        path: &str,
        id: &str,
        rel: &str,
        req: VdfsRequest,
    ) -> VdfsResult<VdfsResponse> {
        match req {
            VdfsRequest::List { .. } => {
                let workdir = self.workdir_of(id).await?;
                // 目录树场景的实时监听（按会话 id 引用计数）
                self.workdir_watches.ensure_watch(&workdir, id);
                super::super::workdir::list_children(&workdir, Some(rel))
                    .await
                    .map_err(vdfs_from_plugin_error)
                    .map(VdfsResponse::list)
            }
            VdfsRequest::Stat => {
                let workdir = self.workdir_of(id).await?;
                if rel.is_empty() {
                    return Ok(VdfsResponse::Stat(super::super::workdir::workdir_dir_node()));
                }
                super::super::workdir::read_node(&workdir, rel)
                    .await
                    .map_err(vdfs_from_plugin_error)
                    .map(VdfsResponse::Stat)
            }
            VdfsRequest::Read => {
                if rel.is_empty() {
                    return Err(VdfsError::invalid(format!("该路径不可读取内容：{path}")));
                }
                let workdir = self.workdir_of(id).await?;
                let text = super::super::workdir::read_content(&workdir, rel)
                    .await
                    .map_err(vdfs_from_plugin_error)?;
                Ok(VdfsResponse::Read(VdfsContent::text(text)))
            }
            VdfsRequest::Write { content } => {
                if rel.is_empty() {
                    return Err(VdfsError::invalid(format!("该路径不可写入：{path}")));
                }
                // 工作目录分支：文件写回（与列读同一份实现——路径越界校验 + 落盘）
                let workdir = self.workdir_of(id).await?;
                let text = content.text.as_deref().unwrap_or("");
                super::super::workdir::write_node(&workdir, rel, text)
                    .await
                    .map_err(vdfs_from_plugin_error)?;
                self.workdir_watches.ensure_watch(&workdir, id);
                Ok(VdfsResponse::Write(VdfsWriteResponse {
                    name: None,
                    created: false,
                }))
            }
            VdfsRequest::Delete { .. } => {
                if rel.is_empty() {
                    return Err(VdfsError::Forbidden(format!("该路径不可删除：{path}")));
                }
                let workdir = self.workdir_of(id).await?;
                super::super::workdir::delete_node(&workdir, rel)
                    .await
                    .map_err(vdfs_from_plugin_error)?;
                Ok(VdfsResponse::Unit)
            }
            VdfsRequest::Watch { sink } => {
                // 工作目录子树：接入文件系统监听（文件变化经**同一张订阅表**到达本
                // sink，见 `SessionPlugin::new` 注入的 `set_vdfs_subs`）
                if let Ok(workdir) = self.workdir_of(id).await {
                    self.workdir_watches.ensure_watch(&workdir, id);
                }
                self.change_subs.watch(path, sink);
                Ok(VdfsResponse::Unit)
            }
            VdfsRequest::Unwatch => {
                // 与 `watch` 严格配对：引用计数归零才真正摘掉
                if let Ok(workdir) = self.workdir_of(id).await {
                    self.workdir_watches.release_watch(&workdir, id);
                }
                self.change_subs.unwatch(path);
                Ok(VdfsResponse::Unit)
            }
            _ => Err(VdfsError::NotImplemented),
        }
    }

    /// 工具结果存档（`<id>/tool_archives[/<file>]`）：超长工具结果的全文存档，
    /// 只读取回。
    ///
    /// ## 为什么读段住在本插件
    ///
    /// 写入端（`symbio-plugin-tool`）把全文写进 `SESSION_VDFS` 根下的
    /// `tool_archives/<file>`，占位符印出的取回地址是会话地址面上的
    /// `<根>/session/<sid>/tool_archives/<file>`（根名由 vdfs 插件静态声明、经运行期
    /// 数据取得）。组合 VDFS 剥掉虚拟前缀后按 `<sid>/tool_archives/<file>` 路由到
    /// 这里——本方法必须读到**与写入端同一份物理文件**，否则占位符取回会落空。
    /// 会话私有数据的存储 owner 是本插件
    /// （`session_dir` 由本插件的 `SessionStore` 寻址），读段因此收在这里。
    ///
    /// ## 路径安全
    ///
    /// 复用 [`super::super::workdir`] 的 `resolve_under`（拒绝 `..` / 绝对路径，
    /// 并在 join 后做前缀校验）——存档根目录是 `<session_dir>/tool_archives`，
    /// `rel` 只能是它下面的相对文件名。写 / 删一律拒绝：存档的生命周期由 L0
    /// 守卫的 `ARCHIVE_KEEP` 滚动淘汰负责，不开放外部写入面。
    pub(super) async fn tool_archives_at(
        &self,
        path: &str,
        id: &str,
        rel: &str,
        req: VdfsRequest,
    ) -> VdfsResult<VdfsResponse> {
        // 存在性校验：会话不存在时报 NotFound，而不是把空目录当空存档
        self.session_of(id).await?;
        let session_dir = self
            .get_store()
            .await
            .map_err(vdfs_from_plugin_error)?
            .session_dir(id)
            .ok_or_else(|| VdfsError::not_found(format!("会话 {id} 没有数据目录")))?;
        let root = session_dir.join("tool_archives");
        let root = root.to_string_lossy();

        match req {
            VdfsRequest::List { .. } => super::super::workdir::list_children(&root, Some(rel))
                .await
                .map_err(vdfs_from_plugin_error)
                .map(VdfsResponse::list),
            VdfsRequest::Stat => {
                if rel.is_empty() {
                    return Ok(VdfsResponse::Stat(super::tool_archives_dir_node()));
                }
                super::super::workdir::read_node(&root, rel)
                    .await
                    .map_err(vdfs_from_plugin_error)
                    .map(VdfsResponse::Stat)
            }
            VdfsRequest::Read => {
                if rel.is_empty() {
                    return Err(VdfsError::invalid(format!("该路径不可读取内容：{path}")));
                }
                let text = super::super::workdir::read_content(&root, rel)
                    .await
                    .map_err(vdfs_from_plugin_error)?;
                Ok(VdfsResponse::Read(VdfsContent::text(text)))
            }
            VdfsRequest::Write { .. } => Err(VdfsError::Forbidden(format!("存档不可写入：{path}"))),
            VdfsRequest::Delete { .. } => {
                Err(VdfsError::Forbidden(format!("存档不可删除：{path}")))
            }
            _ => Err(VdfsError::NotImplemented),
        }
    }
}
