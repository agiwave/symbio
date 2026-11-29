//! 会话与消息的**变更入口**（session 域内的写语义）
//!
//! 「改写一条消息 / 截断 / 清空 / 切换分支 / 新建或覆盖一个会话 / 删除会话」
//! 这六件事——**它们的实现住在这里**，是「谁能改会话」这个问题的唯一答案。
//!
//! ## 它不是什么
//!
//! 不是第二条协议：VDFS（`<根>/session` 的 `write` / `delete` / `action`）与
//! 编排入口（`chat/send` 的落库）都只是**调用方**，最终都落到本文件的五个方法上。
//! 从前它们住在 `plugin/vdfs_provider.rs`（随旧路由整体迁到 VDFS 时的落点），
//! 于是**适配层持有写语义**：改一条消息的合法边界要去协议适配文件里找，
//! 写路径的守卫也没法在一处收口。本域把它们收回来，provider 只留
//! 「按 path 定位资源域 → 翻译请求 → 委托本域 → 投递变更」。
//!
//! ## 为什么领域层里会出现 `impl SessionPlugin`
//!
//! 六个方法都是 `SessionPlugin` 的方法（它们要握手头的存储单例、活跃状态表与
//! 转写出口）。Rust 允许 inherent impl 分散在 crate 内任意模块，本仓一贯如此
//! （`orchestrator/` / `chat_loop/` / `plugin/vdfs_provider.rs` 都各有自己的块）。
//! 因此本域**唯一**允许引用汇编层的符号是 `SessionPlugin` **类型本身**：
//! 不得引用 `plugin` 域的函数 / 常量——领域对「插件状态容器」的读取经它自己的
//! `pub(crate)` 字段与方法，而不是经汇编层的入口。
//!
//! ## 测试在哪
//!
//! 五个方法目前经 **VDFS 边界**被覆盖（`plugin/vdfs_provider.test.rs` 的
//! `truncate_*` / `clear_*` / `named_create_*` / `write_merges_*` 等用例）：
//! 这些操作在线上本来就是**按地址寻址**的，把它们放到 provider 那一侧观察
//! （地址 → 回执 + 变更帧）比直接调本域方法更接近真实调用面。故本域不另立
//! 测试文件，避免同一段语义被两处用例各自钉一遍（见 `docs/104-module-layout.md` §2）。

use super::chat_session::MessageChange;
use super::paths::session_id_from_new_path;
use super::plugin::SessionPlugin;
use super::types::{is_packed, workspace_key, Session};
use serde_json::{json, Value};
use symbio_platform::kernel::chat::chat_node as cm;
use symbio_platform::kernel::plugin::{PluginError, PluginInvokeRequestExt};
use symbio_plugin_api::clock_now_ms;

use symbio_platform::kernel::vdfs::{
    VdfsContent, VdfsContext, VdfsError, VdfsResponse, VdfsResult, VdfsWriteResponse,
};
use symbio_platform::sdk::keys::TRUSTED_VDFS_WRITE;
use symbio_plugin_api::{vdfs_from_plugin_error, vdfs_host_ctx, VdfsCaller, VDFS_CALLER};

/// 「重置会话」动作的标识（`action(<id>, ACTION_RESET)`）。
///
/// 会话域自有词汇：把当前会话打包归档（`metadata.packed`），并在同一工作区
/// 新建一个继承配置的活跃会话。与「删除」「清空」不同，它不销毁任何历史——
/// 旧会话整体成为备份（见 [`SessionPlugin::reset_session`]）。
pub(crate) const ACTION_RESET: &str = "reset";

impl SessionPlugin {
    // ==================== 会话本体：新建 / 覆盖 ====================

    /// 会话写入（`<id>` 具名覆盖 / 挂载根新建）——**同一份 upsert 实现**。
    ///
    /// 覆盖分支的浅合并与 `session/update` 路由**共用**
    /// [`Session::merge_metadata_object`]（不是"语义相同"，是同一份代码）。
    /// 新建分支另有一层优先级（路径名 → 显式 `title`）。
    pub(crate) async fn session_upsert(
        &self,
        ctx: &VdfsContext,
        path: &str,
        content: &VdfsContent,
    ) -> VdfsResult<VdfsResponse> {
        let host = vdfs_host_ctx(ctx)
            .map_err(|_| VdfsError::Forbidden("会话 metadata 缺少可信宿主上下文".into()))?;
        let caller = host.get(VDFS_CALLER);
        let manager = caller == Some(VdfsCaller::Manager);
        let internal_create =
            caller == Some(VdfsCaller::Model) && host.get(TRUSTED_VDFS_WRITE).is_some();
        if !manager && !internal_create {
            return Err(VdfsError::Forbidden(
                "只有管理界面或会话内部编排可以写会话 metadata".into(),
            ));
        }
        let text = content.text.as_deref().unwrap_or("");
        let value: Value = if text.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(text)
                .map_err(|e| VdfsError::invalid(format!("会话写入需要合法 JSON：{e}")))?
        };
        let obj = value
            .as_object()
            .ok_or_else(|| VdfsError::invalid("会话写入需要 JSON 对象"))?;

        // 寻址：**具名目标的地址末段就是会话 id**；写挂载根（无名目标）没有 id。
        // 会话 id 从来就是路径末段原样，这里只是把「怎么从地址得到 id」收成一处
        // ——两处各写一遍，改地址方案时必漏一边。
        let named = session_id_from_new_path(path);
        // 目标已存在吗？判据就用 `session_of`——磁盘 / 内存 / 嵌套三种驻留它都认，
        // 不另立一份「存在性探测」（那会与寻址逻辑分叉，且漏掉内存驻留）。
        // `NotFound` 之外的错误照实上抛：一次 IO 抖动不该被讲成「会话不存在」。
        let existing = match named.as_deref() {
            Some(id) => match self.session_of(id).await {
                Ok(session) => Some(session),
                Err(VdfsError::NotFound(_)) => None,
                Err(e) => return Err(e),
            },
            None => None,
        };
        if !manager && (existing.is_some() || !content.create || named.is_none()) {
            return Err(VdfsError::Forbidden(
                "会话内部创建凭据只能新建具名会话，不能覆盖或匿名创建".into(),
            ));
        }

        // 一工作区一活跃会话：**匿名新建**（UI 的「新建会话」——只说建在哪，不说
        // 叫什么）若目标工作区已有活跃会话，不建第二份，直接把既有会话的 id 交回
        // （`created: false`）。调用方按 id 选中即可，前端因此不需要认识「工作区」
        // 或「既有会话」这类业务概念——它只看到「新建返回了一个 id」。
        //
        // 具名目标是显式指定身份（CLI `--session`），不走这条：那里的语义是
        // 「在这个地址上建/改」，与「新建会话」不是同一件事。
        if existing.is_none() && content.create && named.is_none() {
            let workdir = obj
                .get("metadata")
                .and_then(|m| m.get("workdir"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let store = self.get_store().await.map_err(vdfs_from_plugin_error)?;
            let all = store
                .list_sessions_window(None, None)
                .await
                .map_err(vdfs_from_plugin_error)?;
            // 判据与主清单同源（`active_workspace_sessions`）：同一工作区键
            // （缺省 = 默认工作区）只允许一个活跃会话，已有就交回它。
            if let Some(active) = all
                .iter()
                .find(|s| !is_packed(&s.metadata) && workspace_key(&s.metadata) == workdir)
            {
                return Ok(VdfsResponse::Write(VdfsWriteResponse {
                    name: Some(active.id.clone()),
                    created: false,
                }));
            }
        }

        // 新建：`create` 意图 + 目标不存在。
        //
        // `create` **只回答「不存在时怎么办」**（`VdfsRequest::Write` 的 `create`
        // 位表）：目标已存在时它是**覆盖**，控制流因此落到下面的覆盖分支。
        // CLI 的「新建 / 改元数据」于是是同一次调用，正是旧 `session/update`
        // 的 upsert 语义。
        //
        // id 从哪来取决于**目标形态**：
        //
        // - **具名目标**（`<根>/session/<名字>`）：**就地创建**，名字就是 id
        //   ——这是 VDFS 的通用规则（`vdfs_service::entry::id_of` 同义：
        //   「有名字时 id 来自地址，没名字时 id 由 provider 生成」）。CLI 的
        //   「客户端指定会话 id」正是靠它表达，不再需要一条专用路由。
        // - **目录自身**（写挂载根，无名字）：名字由 provider 生成。这是前端的
        //   「新建会话」——它只说建在哪个目录，不说叫什么。
        if existing.is_none() && content.create {
            // 名字是不是**本插件生成的**——决定回执里要不要交回它
            // （见 [`symbio_platform::kernel::vdfs::request::VdfsWriteResponse::name`]）。
            let anonymous = named.is_none();
            let id = match named {
                Some(id) => id,
                None => self.new_session_id().await,
            };
            let mut session = Session::new(&id);
            let mut meta = serde_json::Map::new();
            // 使用方给的 metadata（草稿态选择的 workdir / agent / model / mode…）。
            //
            // 这里**不**走 `merge_metadata_object`：新建是"建立初始 metadata"，
            // 与"往既有 metadata 上浅合并"不是同一件事——前者还要处理
            // `created_via` 缺省填充。而 `merge_metadata_object` 服务的是
            // **覆盖**分支的浅合并语义。
            if let Some(incoming) = obj.get("metadata").and_then(Value::as_object) {
                for (k, v) in incoming {
                    meta.insert(k.clone(), v.clone());
                }
            }
            // 标题只认**显式** `title`（或 metadata 里的 `title` 键）：
            // 名字已经是 id，拿它当标题会让 `--session cli18f3a2` 这类机器生成的
            // id 直接变成侧栏标题。无标题时由 `display_title` 从首条消息派生
            // （那条规则只有一处实现，使用方不预造）。
            if let Some(t) = obj.get("title").and_then(Value::as_str) {
                if !t.trim().is_empty() {
                    meta.insert("title".to_string(), Value::String(t.trim().to_string()));
                }
            }
            meta.entry("created_via".to_string())
                .or_insert_with(|| Value::String("vdfs".to_string()));
            session.metadata = Value::Object(meta);
            session.updated_at = clock_now_ms();
            self.save_session(&session)
                .await
                .map_err(vdfs_from_plugin_error)?;
            // 创建即登记：会话诞生的那一刻声明主体行，运行期装配点
            // 只在身份被显式改写时做幂等兜底。
            self.bind_session_identity(&session).await;
            self.notify_change(&id);
            return Ok(VdfsResponse::Write(VdfsWriteResponse {
                name: anonymous.then_some(id),
                created: true,
            }));
        }

        // 覆盖：只接受 metadata / title 两类字段（其余字段无写入语义，明确拒绝，
        // 不静默丢弃使用方的意图）
        let has_title = obj.contains_key("title");
        let has_meta = obj.contains_key("metadata");
        if !has_title && !has_meta {
            return Err(VdfsError::invalid(
                "会话写入支持 metadata / title 字段；消息请走聊天协议",
            ));
        }
        let id = named.ok_or_else(|| {
            VdfsError::invalid("写会话挂载根需要 create 意图：目录自身没有可覆盖的目标")
        })?;
        // 前面已经取过一次（存在性判据），这里复用同一份，不重复读盘
        let mut session = match existing {
            Some(session) => session,
            None => self.session_of(&id).await?,
        };
        // 浅合并 —— `Session::merge_metadata_object` 是 metadata 写入的**唯一**实现。
        // 身份键（`agent_id` / `parent_session_id`）若被改写，登记行随后换到新主体；
        // 其余键（title / workdir / mode…）不碰绑定面。
        let identity_touched = match value.get("metadata") {
            Some(Value::Object(meta)) => {
                meta.contains_key("agent_id") || meta.contains_key("parent_session_id")
            }
            Some(_) => true,
            None => false,
        };
        session.merge_metadata_object(&value);
        session.updated_at = clock_now_ms();
        self.save_session(&session)
            .await
            .map_err(vdfs_from_plugin_error)?;
        if identity_touched {
            self.bind_session_identity(&session).await;
        }
        // 资源变更（标题 / metadata）走粗粒度信号：消费方重拉清单收敛。
        // 不带节点视图，见 `symbio_platform::sdk::vdfs::host::vdfs_notify_change`。
        self.notify_change(&id);
        Ok(VdfsResponse::Write(VdfsWriteResponse {
            name: None,
            created: false,
        }))
    }

    /// 新会话 id —— 短 GUID（8 位十六进制）。
    ///
    /// **只在「目录自身」新建时用**（写挂载根，使用方没给名字）：具名目标的名字
    /// 就是身份，由地址给出，不走这里（见 `write` 的 `create` 分支）。
    ///
    /// ## 为什么是短 id
    ///
    /// 会话 id 会**直接出现在用户视野里**：它是 VDFS 的目录名（`.symbio/session/<id>`），
    /// 会话列表、地址栏、分享时都要读它。此前用 `Uuid::new_v4().to_string()`（36 字符
    /// 带连字符），既难读也难抄。
    ///
    /// 项目早已有一致的短 id 约定，这里只是不再例外：
    /// - `symbio_platform::sdk::turn::llm_short_id()`（消息节点 id）
    /// - `vdfs_service::entry::auto_id()`（无名字新建的条目 id，`<kind>-<8位>`）
    ///
    /// 后端**没有任何地方** `Uuid::parse_str` 会话 id（已全仓核对），因此改格式安全；
    /// 已存在的长 id 会话照旧按原 id 寻址，不受影响。
    ///
    /// ## 碰撞
    ///
    /// 8 位十六进制 = 32 bit。桌面应用的会话量级（数百）碰撞概率可忽略，但 id
    /// 同时是**磁盘目录名**——撞上就是新建失败，属于用户可见错误。故生成后查一次
    /// 目录，命中则重摇（上限内），把概率问题变成确定性检查。
    pub(crate) async fn new_session_id(&self) -> String {
        let store = self.get_store().await.ok();
        for _ in 0..8 {
            let id = symbio_plugin_api::llm_short_id();
            let taken = match &store {
                Some(s) => s.session_dir(&id).is_some(),
                None => false,
            };
            if !taken {
                return id;
            }
        }
        // 兜底：连续 8 次都撞（概率约 1e-67）时宁可长一点也要保证唯一
        uuid::Uuid::new_v4().to_string()
    }

    /// 重置会话：**打包当前会话为备份，同工作区另起一个继承配置的新会话**。
    ///
    /// 「一个工作区只有一个活跃会话」的配套出口：历史不值得继续但工作区还要用
    /// 时，用户需要的是「旧账封存、从零再来」，而不是把备份删掉。做法因此是：
    ///
    /// 1. 当前会话打 `packed = true`（+ `packed_at` 秒级时间戳）——此后它从主
    ///    清单的活跃投影里消失，只在 `<id>/history` 只读集合里出现；
    /// 2. 新建一个会话，metadata **继承当前会话**（workdir / agent / model /
    ///    风险等级 / 心跳…），但**不继承**身份与内容类键（`title` 由新会话自己
    ///    从首条消息派生；`packed` / `last_message_preview` 是旧内容的投影；
    ///    `parent_session_id` 是旧会话的归属）；
    /// 3. 返回新会话 id——调用方（前端机制）据此把选中切过去。
    ///
    /// ## 守卫（三道，按序）
    ///
    /// - **运行中不重置**：在途一轮的落库还没结束，此刻打包会把半截转写封存
    ///   成备份。先中止（`action abort`）再重置。
    /// - **已打包不重置**：备份不是可以再编辑的东西，对它重置等于把备份顶替成
    ///   活跃会话，历史就丢了。
    /// - **工作区已有活跃会话不重置**：正常不变式下不可达（重置出的新会话就是
    ///   唯一活跃会话）；可达即说明不变式已破，此时再建一个只会越破越深。
    ///
    /// ## 变更发射
    ///
    /// 旧会话（`packed` 标记）与新会话各发一次粗粒度信号：前者让主清单把它摘出
    ///    活跃投影，后者让清单多出新条目。两次都不可省（见模块头「变更发射都在
    ///    这里」）。
    pub(crate) async fn reset_session(&self, id: &str) -> Result<String, PluginError> {
        let mut session = self.session_of(id).await.map_err(|e| match e {
            VdfsError::NotFound(m) => PluginError::NotFound(m),
            other => PluginError::InternalError(other.to_string()),
        })?;
        if self.runtime_of(id).await.working {
            return Err(PluginError::ValidationError(
                "会话正在运行，请先中止在途轮次再重置".to_string(),
            ));
        }
        if is_packed(&session.metadata) {
            return Err(PluginError::ValidationError(
                "已归档的备份会话不可重置".to_string(),
            ));
        }
        let workdir = super::workdir::workdir_of(&session);
        let store = self.get_store().await?;
        let all = store.list_sessions_window(None, None).await?;
        if let Some(conflict) = all.iter().find(|s| {
            s.id != session.id
                && !is_packed(&s.metadata)
                && super::workdir::workdir_of_summary(s) == workdir
        }) {
            return Err(PluginError::ValidationError(format!(
                "该工作区已有活跃会话（{}），不能重置出第二个",
                conflict.title
            )));
        }

        // 1. 打包：浅合并走 [`Session::merge_metadata_object`]（metadata 写入的
        //    唯一实现），保存即重算清单投影（`meta_tags` 会出现「已归档」）。
        let packed_at = clock_now_ms() / 1000;
        session.merge_metadata_object(&json!({ "metadata": {
            "packed": true, "packed_at": packed_at,
        } }));
        session.updated_at = clock_now_ms();
        self.save_session(&session).await?;

        // 2. 新会话：继承 metadata（排除身份与内容类键），`created_via` 记录来源。
        let new_id = self.new_session_id().await;
        let mut fresh = Session::new(&new_id);
        let mut meta = serde_json::Map::new();
        if let Some(old) = session.metadata.as_object() {
            for (k, v) in old {
                if !matches!(
                    k.as_str(),
                    "title"
                        | "packed"
                        | "packed_at"
                        | "last_message_preview"
                        | "parent_session_id"
                        | "created_via"
                ) {
                    meta.insert(k.clone(), v.clone());
                }
            }
        }
        meta.insert(
            "created_via".to_string(),
            Value::String("reset".to_string()),
        );
        fresh.metadata = Value::Object(meta);
        fresh.updated_at = clock_now_ms();
        self.save_session(&fresh).await?;
        self.bind_session_identity(&fresh).await;

        // 3. 两条粗粒度信号：旧会话摘出活跃投影、新会话进清单。
        self.notify_change(id);
        self.notify_change(&new_id);
        Ok(new_id)
    }

    // ==================== 消息的两个变更操作（VDFS 入口的实现） ====================
    //
    // 这两个方法是 `write(<id>/message/<mid>)` / `action(truncate)` 的**唯一实现**。
    // 三条 VDFS action 的逻辑是从那三条专用路由（`chat/update_message` / `chat/delete_message` /
    // 逻辑就在那三个 invoke 里——迁到 VDFS 时整体搬过来，不是重写一遍：
    // 「同一个操作两份实现」正是本轮要消灭的东西。
    //
    // 三者的**变更发射都在这里**（不留给调用方）：漏发任何一条，VDFS 视图都会
    // 残留一个已不存在的节点且永不纠正。
    //
    // 位置：本域成立后它们不再住在 `plugin/vdfs_provider.rs`（那里只留请求翻译），
    // 理由见模块头——适配层不该持有写语义。

    /// 改写单条消息（`write(<id>/message/<mid>)` 的实现）。
    ///
    /// 按**地址**定位（`mid` 即消息 id），只覆盖补丁里**提供**的字段
    /// （content / status / error / meta 等），未提供的保持不变。
    ///
    /// 补丁里的 `id` 若与地址不符即报错，不静默按地址写——调用方把消息发错了
    /// 节点是**它自己不知道的 bug**，静默写下去会把它埋掉。
    ///
    /// 补丁**不带** `id` 是合法用法：调用方 `write` 时已按地址补齐（见那里的注释），
    /// 因此到这里 `patch.id` 必然等于 `mid`，除非调用方**明确**写了一个别的 id。
    ///
    /// ## `content` 是**整体替换**，不是追加
    ///
    /// 本方法的调用方是在 VDFS 上**编辑一条已有消息**，期望的是整体替换。
    /// 流式逐帧累积走的是另一条路（帧上的 `delta` 窄增量），两者在**协议层**
    /// 就已分开，
    /// 因此这里不需要任何「合并模式」开关。
    ///
    /// （保存走 `replace_messages` 是安全的：其内部的 `assign_seq` 对**已带且单调**
    /// 的序号是原样沿用的，不会重排既有消息。）
    pub(crate) async fn patch_message(
        &self,
        session_id: &str,
        mid: &str,
        patch: &cm::ChatNode,
    ) -> Result<cm::ChatNode, PluginError> {
        if patch.id != mid {
            return Err(PluginError::ValidationError(format!(
                "消息补丁的 id（{}）与地址不符（{mid}）：地址是消息身份的唯一权威",
                patch.id
            )));
        }
        let chat_session = self.open_chat_session(session_id).await?;
        let mut messages = chat_session.get_messages().await?;

        let Some(existing) = messages.iter_mut().find(|m| m.id == mid) else {
            return Err(PluginError::NotFound(format!("消息不存在: {mid}")));
        };

        if let Some(role) = patch.legacy_role() {
            // grep-audit-allow S-014: 读边界——补丁来自客户端，可能仍按存量形态带 role；这里只承接它，不产生新身份。
            existing.role = Some(role);
        }
        if let Some(t) = &patch.msg_type {
            existing.msg_type = Some(*t);
        }
        if let Some(p) = &patch.parent_id {
            existing.parent_id = Some(p.clone());
        }
        if let Some(c) = &patch.content {
            existing.content = Some(c.clone());
        }
        if let Some(s) = &patch.status {
            existing.status = Some(s.clone());
        }
        if let Some(e) = &patch.error {
            existing.error = Some(e.clone());
        } else if patch
            .status
            .as_ref()
            .map(|s| *s != cm::NodeStatus::Failed)
            .unwrap_or(false)
        {
            // 状态不再是 Failed 时，顺带清掉旧的 error，避免残留误导。
            existing.error = None;
        }
        if let Some(ts) = patch.timestamp {
            existing.timestamp = Some(ts);
        }
        if let Some(rid) = &patch.response_id {
            existing.response_id = Some(rid.clone());
        }
        if let Some(new_meta) = &patch.meta {
            match &mut existing.meta {
                Some(existing_meta) => {
                    if let (Some(a), Some(b)) =
                        (existing_meta.as_object_mut(), new_meta.as_object())
                    {
                        for (k, v) in b {
                            a.insert(k.clone(), v.clone());
                        }
                    } else {
                        existing.meta = Some(new_meta.clone());
                    }
                }
                None => {
                    existing.meta = Some(new_meta.clone());
                }
            }
        }

        // **规范化只做一次**（·t44 抓过）：事实与帧必须是**同一条节点**。
        // 旧形态里事实落 `updated`（原样）、帧发 `llm_message_frame(&updated)`（补
        // `status: completed`）——两者对同一节点给出两种读法，于是「编辑后立刻读」
        // 与「重启后从 WAL 重建」差一个 `status` 字段。这不是视图差异，是**事实
        // 与视图不一致**：`status` 一旦缺失，重建就再也补不回来（事实源里没有它）。
        // 统一口径：规范化后的那条同时进事实与帧，重建与实时读读的是同一条。
        let updated = symbio_platform::sdk::llm::round::llm_message_frame(&existing.clone());
        // **顺序反转**（ 决策 2）：变更经唯一写入口 `apply` 落——事实先落、
        // 列表随后折叠写入。旧形态是「先写缓存、再补一条事实」，事实是事后补的，
        // 所以它天然是可选项；收进 `apply` 之后「改了列表却没落事实」表达不出来。
        chat_session
            .apply(MessageChange::Edited(vec![updated.clone()]))
            .await?;
        // 变更：一条**完整消息**帧——`content` 的语义是整条替换，正是"这次编辑"
        // 要说的事（不需要先删再建：删除帧表达的是"这个节点没了"，而编辑后它还在）。
        self.active_mgr
            .transcript_apply(session_id, updated.clone())
            .await;
        Ok(updated)
    }

    /// 从某条消息起截断（`action(<id>/message/<mid>, "truncate")` 的实现）。
    ///
    /// 消息列表已按时间 / 顺序排好序，因此只需按列表顺序定位目标，然后把
    /// 「它及其之后的所有消息」整段 `drain` 掉——无需任何 `parent_id` 级联逻辑。
    /// 这样既保证会话消息的连续性（不会出现孤立的后半截助手回复），又足够简单直接。
    ///
    /// 目标**不存在**时返回空列表且**不发任何变更**：「什么都没删」不该在 VDFS 上
    /// 留下痕迹（发了 `truncated` 会让消费者从一条并不存在的节点起截断，把整个列表清空）。
    pub(crate) async fn truncate_messages(
        &self,
        session_id: &str,
        mid: &str,
    ) -> Result<Vec<String>, PluginError> {
        let chat_session = self.open_chat_session(session_id).await?;
        let messages = chat_session.get_messages().await?;

        // 定位截断起点：被删的是「它及其之后的所有消息」——一个动作。
        let deleted_ids: Vec<String> = match messages.iter().position(|m| m.id == mid) {
            Some(i) => messages[i..].iter().map(|m| m.id.clone()).collect(),
            None => Vec::new(),
        };

        // **顺序反转**（ 决策 2）：经唯一写入口 `apply` 落。一次截断落
        // **一条** `message.removed`，区间用 `ids` 表达——逐条发事件会把一个动作拆成
        // n 条事实，n 随消息量增长，而事实网格的价值正在于「一件事一个键」。
        // 空列表不落格（`apply` 里 `removed` 自己判）：「什么都没删」不该在事实源上
        // 留下痕迹，与下面不发变更帧同一条判据。
        chat_session
            .apply(MessageChange::Removed(deleted_ids.clone()))
            .await?;
        // 变更：转写的**尾部区间**没了——逐条删除帧（`status = removed`）。协议里
        // 没有「清空重读」这种形态，而让消费端整份重读会把**保留的**消息也重传
        // 一遍：对"删掉若干条"这个动作，逐条通知恰好是更便宜的形态。回执里的
        // `deleted_ids` 是权威列表：调用方据此幂等对齐本地视图，不依赖推送。
        if !deleted_ids.is_empty() {
            let frames: Vec<cm::ChatNode> = deleted_ids
                .iter()
                .map(|id| symbio_plugin_api::llm_removed_frame(id))
                .collect();
            self.active_mgr
                .transcript_apply_all(session_id, frames)
                .await;
        }
        Ok(deleted_ids)
    }

    /// 切换分支（`action(<id>/message/<mid>, "switch_branch", {to})` 的实现）。
    ///
    /// 「同一个问题的另一支答复」是**读法**，不是新事实：它不产生消息、不开轮、
    /// 不动任何一条节点的正文，只在事实源上盖一条「这一组现在读 `to` 这一支」
    /// （[`EVENT_SCOPE_BRANCH_SELECTED`]）。重建是纯函数，所以这条事实落下之后，
    /// 「哪一支在当前历史里」从事实里读得出来——不需要某个调用方记得传参数。
    ///
    /// ## 边界：只在**同组**内跳
    ///
    /// `to` 必须是 `mid` 所在组的候选（判据取自 [`branch_candidates`]，即重建盖好的
    /// 标注，不是再算一遍组）。跨组不是「换一支读」，是跳到另一条历史——那是
    /// `truncate` / 重试各自的动作面，本动作不冒充它们。
    ///
    /// ## 为什么目标节点必须已经有 `scope.branch` 事实
    ///
    /// 那条事实是这一支**存在的记录**，也是本次选择的溯源锚（I2：断言类事件必须
    /// 带 `produced_by`，且不许悬空）。没有它 = 这一支从未诞生 = 不能选它读。
    pub(crate) async fn switch_branch(
        &self,
        session_id: &str,
        mid: &str,
        to: &str,
        actor: &str,
    ) -> Result<(), PluginError> {
        use crate::declarations::EVENT_SCOPE_BRANCH_SELECTED;
        use crate::projections::branch::{branch_candidates, branch_selected};
        use symbio_platform::kernel::event::{Entity, Verb};
        use symbio_plugin_api::events::EVENT_SCOPE_BRANCH;
        use symbio_plugin_api::FactDraft;
        let chat_session = self.open_chat_session(session_id).await?;
        let messages = chat_session.get_messages().await?;
        let target = messages
            .iter()
            .find(|m| m.id == mid)
            .ok_or_else(|| PluginError::NotFound(format!("消息不存在: {mid}")))?;
        let candidates = branch_candidates(target).ok_or_else(|| {
            PluginError::ValidationError(format!(
                "{mid} 不在任何分支组里：它没有并列的候选，也就没有「换一支读」这回事"
            ))
        })?;
        let member = candidates
            .iter()
            .find(|c| c.as_str() == to)
            .ok_or_else(|| {
                PluginError::ValidationError(format!(
                "{to} 与 {mid} 不在同一分支组（候选：{candidates:?}）：跨组跳转请用 truncate 或重试"
            ))
            })?;
        // 已经是这一支 ⇒ 什么都不做（幂等）。重复落一条选择格不改任何读法，
        // 只让事实源长出一格空转的记录。
        if messages
            .iter()
            .any(|m| &m.id == member && branch_selected(m))
        {
            return Ok(());
        }

        let source = self.fact_source(session_id).await?;
        let snapshot = source.range(0);
        let carrier = snapshot.iter().find(|e| {
            e.kind == EVENT_SCOPE_BRANCH
                && e.payload.get("into").and_then(Value::as_str) == Some(member.as_str())
        });
        // 溯源锚：优先「这一支存在」的那条事实，退化到切片末尾（与
        // `message_events::provenance` 同一条口径：退化只是把「源自哪条」读粗，
        // 而不是把这次选择丢掉）。
        let Some(anchor) = carrier
            .and_then(|e| e.seq)
            .or_else(|| snapshot.last().and_then(|e| e.seq))
            .map(|s| s.value())
        else {
            return Err(PluginError::InternalError(
                "分支选择未能入格：切片里没有可用的溯源锚".to_string(),
            ));
        };
        // 幂等键里的 `n` = 本会话已落的分支格数：同一次选择的重复提交命中
        // `Duplicate`（按下不表），而「切回去再切回来」是两次不同的动作、各有各的号。
        let n = snapshot
            .iter()
            .filter(|e| e.kind == EVENT_SCOPE_BRANCH || e.kind == EVENT_SCOPE_BRANCH_SELECTED)
            .count();
        let draft = FactDraft {
            key: format!("branch-selected-{member}-{n}"),
            kind: EVENT_SCOPE_BRANCH_SELECTED.to_string(),
            entity: Entity::Scope,
            verb: Verb::Asserted,
            payload: json!({ "selected": member }),
            produced_by: Some(anchor),
        };
        match source.append(actor.to_string(), draft) {
            Ok(_) => {}
            // 事实源按幂等键吸收重复——「同一次选择的重复提交」不是失败。
            Err(e) if e.contains("Duplicate") => {}
            Err(e) => {
                return Err(PluginError::InternalError(format!(
                    "分支选择未能入格，本次切换未生效：{e}"
                )))
            }
        }

        // 变更：组里**每个成员**的 `meta.branch` 都换了读法（`index` / `selected`
        // 跟着选中态走）。发一批完整消息帧——**不经 `apply`**：这次动作改的是选择格，
        // 不是任何一条消息，落 `message.edited` 会给一条没变过的消息开出第二个 owner。
        // 重新读一遍取**重建盖好章**的那份，交出去的就是下一次整份重读会看到的同一批节点。
        let stamped = chat_session.get_messages().await?;
        let frames: Vec<cm::ChatNode> = candidates
            .iter()
            .filter_map(|c| stamped.iter().find(|m| m.id == *c))
            .map(symbio_platform::sdk::llm::round::llm_message_frame)
            .collect();
        self.active_mgr
            .transcript_apply_all(session_id, frames)
            .await;
        Ok(())
    }

    // ==================== 分支重试 ====================

    /// 重试另开一支：校验落点是**那一支的轮锚**（用户消息节点），铸新根 id，
    /// 落一条 `scope.branch{of, into}`，返回**换上新根 id 的那条用户消息**。
    ///
    /// 开轮不在这里：本域只管写语义（「动作 → 事实」）。调用方（地址面）把返回的
    /// 节点入队并按空闲规则开轮——与 `write(<A>/inbox)` 用的是同一个开轮单元。
    pub(crate) async fn retry_branch(
        &self,
        session_id: &str,
        mid: &str,
        actor: &str,
    ) -> Result<cm::ChatNode, PluginError> {
        use symbio_platform::kernel::event::{Entity, Verb};
        use symbio_plugin_api::events::EVENT_SCOPE_BRANCH;
        use symbio_plugin_api::FactDraft;

        let chat_session = self.open_chat_session(session_id).await?;
        let messages = chat_session.get_messages().await?;
        let origin = messages
            .iter()
            .find(|m| m.id == mid)
            .ok_or_else(|| PluginError::NotFound(format!("消息不存在: {mid}")))?;
        if origin.node_role() != Some(cm::NodeRole::User) {
            return Err(PluginError::ValidationError(format!(
                "{mid} 不是一支的轮锚（用户消息节点）：重试的落点是那一支自身，\
                 不是轮内某条产出"
            )));
        }

        // 新根 id = 新一条用户消息的节点 id。它同时是转写里的地址末段，撞上就是
        // 两条消息一个名字——与 `new_session_id` 一样先查再落。
        let mut new_id = String::new();
        for _ in 0..8 {
            let candidate = symbio_plugin_api::llm_short_id();
            if !messages.iter().any(|m| m.id == candidate) {
                new_id = candidate;
                break;
            }
        }
        if new_id.is_empty() {
            new_id = uuid::Uuid::new_v4().to_string();
        }

        let source = self.fact_source(session_id).await?;
        let anchor = source
            .range(0)
            .last()
            .and_then(|e| e.seq)
            .map(|s| s.value())
            .ok_or_else(|| {
                PluginError::InternalError("重试未能入格：事实源为空，没有可用的溯源锚".to_string())
            })?;
        // 幂等键带新根 id：每按一次重试就该多一支；**不是**「切到同一支」那种可合并的
        // 重复。反过来，同一次动作重放也不会凭空多出第二条。
        let draft = FactDraft {
            key: format!("branch-{mid}-{new_id}"),
            kind: EVENT_SCOPE_BRANCH.to_string(),
            entity: Entity::Scope,
            verb: Verb::Asserted,
            payload: json!({ "of": mid, "into": new_id }),
            produced_by: Some(anchor),
        };
        source
            .append(actor.to_string(), draft)
            .map_err(|e| PluginError::InternalError(format!("分支重试未能入格：{e}")))?;

        // 新根是「同一句话再答一遍」：正文照抄；读时叠上的 `meta.branch` 不带进新事实
        // （它是呈现侧的标注，不是这条消息的内容）。
        let mut message = origin.clone();
        message.id = new_id;
        message.parent_id = None;
        message.delta = None;
        message.status = None;
        message.error = None;
        if let Some(meta) = message.meta.as_mut().and_then(Value::as_object_mut) {
            meta.remove(crate::projections::branch::META_BRANCH);
        }
        Ok(message)
    }

    // ==================== 创建即登记 ====================

    /// **绑定会话身份**：会话创建时登记，身份被 metadata 改写时换行。
    ///
    /// 根会话声明会话面缺省行；委派子会话声明「父行 ∩ 自己的声明」——父主体的
    /// 取值与运行期 `delegating_principal_in` 共用同一份实现（
    /// [`super::chat_session::delegating_principal_in`]），两处不会分叉成
    /// 「登记挂 A、运行期判 B」。
    ///
    /// 登记以**会话 id** 为持有人：同一会话换主体只替换这一条（旧行先撤），
    /// 删除会话时整册回收（[`Self::delete_session_internal`]）。
    async fn bind_session_identity(&self, session: &Session) {
        let principal = symbio_plugin_api::principal_of(
            session.metadata.get("agent_id").and_then(Value::as_str),
        );
        let Ok(store) = self.get_store().await else {
            return;
        };
        match super::chat_session::delegating_principal_in(&store, session).await {
            Some(parent) => {
                symbio_platform::sdk::authz::bind_inheriting(&session.id, &principal, &parent)
            }
            None => symbio_platform::sdk::authz::bind_root(&session.id, &principal),
        }
    }

    /// worker 进程从持久化委派链恢复本会话的有效身份行。
    pub(crate) async fn restore_session_identity(
        &self,
        session_id: &str,
    ) -> Result<(), PluginError> {
        let store = self.get_store().await?;
        let mut chain = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut current = store
            .load_session_checked(session_id)
            .await?
            .ok_or_else(|| PluginError::NotFound(format!("会话不存在: {session_id}")))?;
        loop {
            if !seen.insert(current.id.clone()) {
                return Err(PluginError::ValidationError(format!(
                    "会话 {session_id} 的委派链存在环"
                )));
            }
            let parent_id = current.parent_session_id().map(str::to_string);
            chain.push(current);
            let Some(parent_id) = parent_id else {
                break;
            };
            current = store
                .load_session_checked(&parent_id)
                .await?
                .ok_or_else(|| PluginError::NotFound(format!("委派父会话不存在: {parent_id}")))?;
        }

        let mut parent: Option<&Session> = None;
        for session in chain.iter().rev() {
            let principal = symbio_plugin_api::principal_of(
                session.metadata.get("agent_id").and_then(Value::as_str),
            );
            if let Some(parent) = parent {
                let parent_principal = symbio_plugin_api::principal_of(
                    parent.metadata.get("agent_id").and_then(Value::as_str),
                );
                symbio_platform::sdk::authz::bind_inheriting(
                    &session.id,
                    &principal,
                    &parent_principal,
                );
            } else {
                symbio_platform::sdk::authz::bind_root(&session.id, &principal);
            }
            parent = Some(session);
        }
        Ok(())
    }

    /// 会话的**全部后代 id**——删除父会话时整棵子树一并消失，登记面按同一棵树回收。
    ///
    /// 子会话按 `metadata.parent_session_id` 存在父目录的 `sessions/` 下，可能多层；
    /// 枚举失败只跳过该层（回收尽力而为，不影响删除本身）。
    async fn descendant_session_ids(&self, session_id: &str) -> Vec<String> {
        let Ok(store) = self.get_store().await else {
            return Vec::new();
        };
        let mut ids = Vec::new();
        let mut stack = vec![session_id.to_string()];
        while let Some(id) = stack.pop() {
            let Ok(children) = store.list_sub_sessions(&id).await else {
                continue;
            };
            for child in children {
                if ids.contains(&child.id) {
                    continue;
                }
                stack.push(child.id.clone());
                ids.push(child.id);
            }
        }
        ids
    }

    // ==================== 会话本体的删除（会话本体与子会话两条 Delete 分支共用） ====================

    /// 删除会话的统一内部实现（abort 活跃任务 → 清活跃条目 → 存储删除）。
    ///
    /// 唯一入口是 [`symbio_platform::kernel::vdfs::provider::VdfsProvider::dispatch`] 的两条 `Delete` 分支（会话本体
    /// 与 `sub_session_at` 的子会话），两者语义相同，共用这一份实现。
    ///
    /// ## 为什么没有第二条删除路径
    ///
    /// `session/clear` 路由已退役（它曾是第二个消费方）——两个入口对同一件事
    /// 就是两条会各自漂移的实现，VDFS 侧本来就已经完整具备这个能力。
    pub(crate) async fn delete_session_internal(
        &self,
        session_id: &str,
    ) -> Result<(), PluginError> {
        // 删除前先 abort 该会话的活跃任务
        let state = self.active_mgr.get_or_create(session_id).await;
        // 删除是终态：这里可以直接取走信号（与中止动作不同——中止只置位，
        // 因为本轮之后还有派发；删除之后没有下一笔）。
        let signal = state
            .abort_signal
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(signal) = signal {
            signal.abort();
        }
        // 清理活跃条目
        self.active_mgr.sessions.write().await.remove(session_id);

        // 子会话随父目录一起删除：登记面也按会话回收，所以在删除**前**
        // 先把后代 id 记下来——删完之后磁盘上不再有可枚举的来源。
        let descendants = self.descendant_session_ids(session_id).await;

        let store = self.get_store().await?;
        store.delete_session(session_id).await?;
        // 登记行随会话同寿：删除成功后才回收（删除失败时会话仍在，行也该仍在）。
        symbio_platform::sdk::authz::unbind_session(session_id);
        for id in descendants {
            symbio_platform::sdk::authz::unbind_session(&id);
        }

        // VDFS 实时链路（provider 侧变更广播 → watch 的 sink → 总线 kind="vdfs"）：
        // 前端据此把该会话从清单移除。session/clear 与 VDFS 删除两条删除路径共用此处。
        // 作用域按**路径前缀**分流（子会话落在 `<sid>/subsession/…` 之下），因此这里
        // 不再需要实体时代的 `parent_id` 载荷——也不必为发事件多读一次盘。
        self.notify_change(session_id);

        Ok(())
    }
}
