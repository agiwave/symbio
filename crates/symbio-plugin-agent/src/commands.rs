//! 智能体与消息的**变更入口**（agent 域内的写语义）
//!
//! 「改写一条消息 / 截断 / 清空 / 切换分支 / 新建或覆盖一个智能体 / 删除智能体」
//! 这六件事——**它们的实现住在这里**，是「谁能改智能体」这个问题的唯一答案。
//!
//! ## 它不是什么
//!
//! 不是第二条协议：VDFS（`<根>/agent` 的 `write` / `delete` / `action`）与
//! 编排入口（`chat/send` 的落库）都只是**调用方**，最终都落到本文件的五个方法上。
//! 从前它们住在 `plugin/vdfs_provider.rs`（随旧路由整体迁到 VDFS 时的落点），
//! 于是**适配层持有写语义**：改一条消息的合法边界要去协议适配文件里找，
//! 写路径的守卫也没法在一处收口。本域把它们收回来，provider 只留
//! 「按 path 定位资源域 → 翻译请求 → 委托本域 → 投递变更」。
//!
//! ## 为什么领域层里会出现 `impl AgentPlugin`
//!
//! 六个方法都是 `AgentPlugin` 的方法（它们要握手头的存储单例、活跃状态表与
//! 转写出口）。Rust 允许 inherent impl 分散在 crate 内任意模块，本仓一贯如此
//! （`orchestrator/` / `chat_loop/` / `plugin/vdfs_provider.rs` 都各有自己的块）。
//! 因此本域**唯一**允许引用汇编层的符号是 `AgentPlugin` **类型本身**：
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

use super::chat_agent::MessageChange;
use super::paths::agent_id_from_new_path;
use super::plugin::vdfs_provider::VdfsReply;
use super::plugin::AgentPlugin;
use super::types::Agent;
use serde_json::{json, Value};
use std::sync::Arc;
use symbio_platform::kernel::chat::chat_node as cm;
use symbio_platform::kernel::plugin::{PluginError, PluginInvokeRequest, PluginInvokeRequestExt};
use symbio_plugin_api::clock_now_ms;

use symbio_platform::kernel::vdfs::{VdfsContent, VdfsError, VdfsResult};
use symbio_platform::sdk::keys::{
    MODE, MODEL_ADR, RISK_LEVEL, SANDBOX_ADR, TOOL_VDFS_WRITE, TRUSTED_VDFS_WRITE, WORKDIR,
};
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{plugin_error_as_vdfs, VdfsCaller, VDFS_CALLER};

/// 工具面凭据（`TOOL_VDFS_WRITE`）唯一可写的字段：角色的身份声明。
/// 新建与改任共用这一份白名单；沙箱 / 模型 / 风险 / 工作目录 / 主体等姿态与
/// 身份键不在此列——模型写进来就是提权，运行姿态由框架从创建者 ctx 继承。
const TOOL_ROLE_KEYS: &[&str] = &["title", "description", "instructions"];

impl AgentPlugin {
    // ==================== 智能体本体：新建 / 覆盖 ====================

    /// 智能体写入（`<id>` 具名覆盖 / 挂载根新建）——**同一份 upsert 实现**。
    ///
    /// 覆盖分支的浅合并与 `agent/update` 路由**共用**
    /// [`Agent::merge_metadata_object`]（不是"语义相同"，是同一份代码）。
    /// 新建分支另有一层优先级（路径名 → 显式 `title`）。
    pub(crate) async fn agent_upsert(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        path: &str,
        content: &VdfsContent,
    ) -> VdfsResult<VdfsReply> {
        let caller = ctx.get(VDFS_CALLER);
        let manager = caller == Some(VdfsCaller::Manager);
        let internal_create =
            caller == Some(VdfsCaller::Model) && ctx.get(TRUSTED_VDFS_WRITE).is_some();
        // 工具面创建/改任：模型的 `vdfs_write(create=true)`（如群聊里增补角色、
        // 编排方调整成员职责）。它只能新建具名智能体或改任既有具名智能体，
        // 且只写角色字段（[`TOOL_ROLE_KEYS`]），运行姿态仍由本域定。
        let tool_create = caller == Some(VdfsCaller::Model) && ctx.get(TOOL_VDFS_WRITE).is_some();
        if !manager && !internal_create && !tool_create {
            return Err(VdfsError::Forbidden(
                "只有管理界面或智能体内部编排可以写智能体 metadata".into(),
            ));
        }
        let text = content.text.as_deref().unwrap_or("");
        let value: Value = if text.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(text)
                .map_err(|e| VdfsError::invalid(format!("智能体写入需要合法 JSON：{e}")))?
        };
        let obj = value
            .as_object()
            .ok_or_else(|| VdfsError::invalid("智能体写入需要 JSON 对象"))?;

        // 寻址：**具名目标的地址末段就是智能体 id**；写挂载根（无名目标）没有 id。
        // 智能体 id 从来就是路径末段原样，这里只是把「怎么从地址得到 id」收成一处
        // ——两处各写一遍，改地址方案时必漏一边。
        let named = agent_id_from_new_path(path);
        // 目标已存在吗？判据就用 `agent_of`——磁盘 / 内存 / 嵌套三种驻留它都认，
        // 不另立一份「存在性探测」（那会与寻址逻辑分叉，且漏掉内存驻留）。
        // `NotFound` 之外的错误照实上抛：一次 IO 抖动不该被讲成「智能体不存在」。
        let existing = match named.as_deref() {
            Some(id) => match self.agent_of(id).await {
                Ok(agent) => Some(agent),
                Err(VdfsError::NotFound(_)) => None,
                Err(e) => return Err(e),
            },
            None => None,
        };
        // 工具面改任：目标已存在时只开「具名」的窄口，覆盖分支里再按
        // [`TOOL_ROLE_KEYS`] 收一遍字段——姿态与身份键依旧只有管理面 / 内部编排能写。
        // 不要求 `create` 位：改任天然是覆盖语义，schema 缺省就是 create=false。
        let tool_role_update = tool_create && named.is_some() && existing.is_some();
        if !manager
            && !tool_role_update
            && (existing.is_some() || !content.create || named.is_none())
        {
            return Err(VdfsError::Forbidden(
                "智能体创建凭据只能新建或改任具名智能体，不能匿名创建；改任只能给 title / description / instructions".into(),
            ));
        }

        // 新建：`create` 意图 + 目标不存在。
        //
        // `create` **只回答「不存在时怎么办」**（write 动作契约的 `create`
        // 位表）：目标已存在时它是**覆盖**，控制流因此落到下面的覆盖分支。
        // CLI 的「新建 / 改元数据」于是是同一次调用，正是旧 `agent/update`
        // 的 upsert 语义。
        //
        // id 从哪来取决于**目标形态**：
        //
        // - **具名目标**（`<根>/agent/<名字>`）：**就地创建**，名字就是 id
        //   ——这是 VDFS 的通用规则（`vdfs_service::entry::id_of` 同义：
        //   「有名字时 id 来自地址，没名字时 id 由 provider 生成」）。CLI 的
        //   「客户端指定智能体 id」正是靠它表达，不再需要一条专用路由。
        // - **目录自身**（写挂载根，无名字）：名字由 provider 生成。这是前端的
        //   「新建智能体」——它只说建在哪个目录，不说叫什么。
        if existing.is_none() && content.create {
            // 名字是不是**本插件生成的**——决定回执里要不要交回它
            // （见 [`symbio_plugin_api::vdfs_write::Response::name`]）。
            let anonymous = named.is_none();
            let id = match named {
                Some(id) => id,
                None => self.new_agent_id().await,
            };
            let mut agent = Agent::new(&id);
            let mut meta = serde_json::Map::new();
            // 使用方给的 metadata（草稿态选择的 workdir / agent / model / mode…）。
            //
            // 这里**不**走 `merge_metadata_object`：新建是"建立初始 metadata"，
            // 与"往既有 metadata 上浅合并"不是同一件事——前者还要处理
            // `created_via` 缺省填充。而 `merge_metadata_object` 服务的是
            // **覆盖**分支的浅合并语义。
            if let Some(incoming) = obj.get("metadata").and_then(Value::as_object) {
                // 工具面创建只收**角色字段**：沙箱 / 模型 / 风险 / 主体 / 工作目录
                // 这些姿态不属于「加一个角色」的语义，模型写进来就是提权。
                if tool_create {
                    if let Some(bad) = incoming
                        .keys()
                        .find(|key| !TOOL_ROLE_KEYS.contains(&key.as_str()))
                    {
                        return Err(VdfsError::Forbidden(format!(
                            "智能体内部创建不能写智能体 metadata 的其他键（{bad}）：\
                             只能给 title / description / instructions"
                        )));
                    }
                }
                for (k, v) in incoming {
                    meta.insert(k.clone(), v.clone());
                }
            }
            // 标题只认**显式** `title`（或 metadata 里的 `title` 键）：
            // 名字已经是 id，拿它当标题会让 `--agent cli18f3a2` 这类机器生成的
            // id 直接变成侧栏标题。无标题时由 `display_title` 派生一个智能体式
            // 名字（那条规则只有一处实现，使用方不预造）。
            if let Some(t) = obj.get("title").and_then(Value::as_str) {
                if !t.trim().is_empty() {
                    meta.insert("title".to_string(), Value::String(t.trim().to_string()));
                }
            }
            meta.entry("created_via".to_string())
                .or_insert_with(|| Value::String("vdfs".to_string()));
            // 模型经工具面新建的智能体（如群聊里增补角色）没有别的来源知道
            // 「默认启用、自动回复、沿用当前工作目录」这三件事：它们是群聊成员的
            // 运行前提，而模型只说得出 title / description / instructions。
            // 缺省在这里补齐（显式写了就照写），不交给调用方各自记。
            if tool_create {
                meta.insert("enabled".to_string(), Value::Bool(true));
                meta.insert("auto_reply".to_string(), Value::Bool(true));
                if let Some(workdir) = ctx.get(WORKDIR).filter(|w| !w.trim().is_empty()) {
                    meta.insert("workdir".to_string(), Value::String(workdir.to_string()));
                }
                // 运行姿态同 agent_run 登记子智能体的契约（subagent.rs）：由框架从
                // 创建者 ctx 补齐——模型侧白名单（[`TOOL_ROLE_KEYS`]）锁死了这些键写不进来，
                // 不存在提权面。不补的后果：新成员唤醒轮回落默认风险档与默认模型，
                // 撞上创建者从未遇过的审批墙，或在默认模型故障时直接失声。
                for (key, value) in [
                    ("sandbox_adr", ctx.get(SANDBOX_ADR)),
                    ("mode", ctx.get(MODE)),
                    ("risk_level", ctx.get(RISK_LEVEL)),
                    ("model_adr", ctx.get(MODEL_ADR)),
                ] {
                    if let Some(value) = value.filter(|v| !v.trim().is_empty()) {
                        meta.entry(key.to_string())
                            .or_insert_with(|| Value::String(value));
                    }
                }
            } else if internal_create {
                meta.entry("enabled".to_string())
                    .or_insert(Value::Bool(true));
                meta.entry("auto_reply".to_string())
                    .or_insert(Value::Bool(true));
                if let Some(workdir) = ctx.get(WORKDIR).filter(|w| !w.trim().is_empty()) {
                    meta.entry("workdir".to_string())
                        .or_insert_with(|| Value::String(workdir.to_string()));
                }
            }
            agent.metadata = Value::Object(meta);
            agent.updated_at = clock_now_ms();
            self.save_agent(&agent)
                .await
                .map_err(plugin_error_as_vdfs)?;
            // 创建即登记：智能体诞生的那一刻声明主体行，运行期装配点
            // 只在身份被显式改写时做幂等兜底。
            self.bind_agent_identity(&agent).await;
            self.notify_change(&id);
            return Ok(VdfsReply::Write(vdfs_write::Response {
                adr: None,
                name: anonymous.then_some(id),
                created: true,
            }));
        }

        // 覆盖：只接受 metadata / title 两类字段（其余字段无写入语义，明确拒绝，
        // 不静默丢弃使用方的意图）。系统提示词不走这里——它住智能体目录的
        // `AGENTS.md`，由定义页的写口直接落文件（见 `plugin/vdfs_catalog.rs`）。
        //
        // 顶层多余键必须在这里拒掉：静默丢弃曾让「title 与 description /
        // instructions 平铺」写成回执成功但只有 title 落盘（实测生产），
        // 使用方以为写进去了。角色字段的正确形状是嵌在 metadata 对象里。
        if let Some(bad) = obj
            .keys()
            .find(|k| !matches!(k.as_str(), "title" | "metadata"))
        {
            return Err(VdfsError::invalid(format!(
                "智能体写入只接受 title / metadata 字段（{bad} 不是写入字段）；角色字段（title / description / instructions）请放进 metadata 对象"
            )));
        }
        let has_title = obj.contains_key("title");
        let has_meta = obj.contains_key("metadata");
        if !has_title && !has_meta {
            return Err(VdfsError::invalid(
                "智能体写入支持 metadata / title 字段；消息请走聊天协议",
            ));
        }
        let id = named.ok_or_else(|| {
            VdfsError::invalid("写智能体挂载根需要 create 意图：目录自身没有可覆盖的目标")
        })?;
        // 前面已经取过一次（存在性判据），这里复用同一份，不重复读盘
        let mut agent = match existing {
            Some(agent) => agent,
            None => self.agent_of(&id).await?,
        };
        // 改任的字段白名单：工具面凭据只收角色字段，且 metadata 必须是对象
        // （非对象会走 `merge_metadata_object` 的整体替换分支，等于清掉姿态键）。
        if tool_create {
            match value.get("metadata") {
                Some(Value::Object(meta)) => {
                    if let Some(bad) = meta
                        .keys()
                        .find(|key| !TOOL_ROLE_KEYS.contains(&key.as_str()))
                    {
                        return Err(VdfsError::Forbidden(format!(
                            "智能体改任只能写角色字段（{bad} 不在其中）：只能给 title / description / instructions"
                        )));
                    }
                }
                Some(_) => {
                    return Err(VdfsError::Forbidden(
                        "智能体改任的 metadata 必须是 JSON 对象".into(),
                    ));
                }
                None => {}
            }
        }
        // 浅合并 —— `Agent::merge_metadata_object` 是 metadata 写入的**唯一**实现。
        // 身份键（`principal_adr` / `parent_agent_adr`）若被改写，登记行随后换到新主体；
        // 其余键（title / workdir / mode…）不碰绑定面。
        let identity_touched = match value.get("metadata") {
            Some(Value::Object(meta)) => {
                meta.contains_key("principal_adr") || meta.contains_key("parent_agent_adr")
            }
            Some(_) => true,
            None => false,
        };
        agent.merge_metadata_object(&value);
        agent.updated_at = clock_now_ms();
        self.save_agent(&agent)
            .await
            .map_err(plugin_error_as_vdfs)?;
        if identity_touched {
            self.bind_agent_identity(&agent).await;
        }
        // 资源变更（标题 / metadata）走粗粒度信号：消费方重拉清单收敛。
        // 不带节点视图，见 `symbio_platform::sdk::vdfs::changes::vdfs_notify_change`。
        self.notify_change(&id);
        Ok(VdfsReply::Write(vdfs_write::Response {
            adr: None,
            name: None,
            created: false,
        }))
    }

    /// 新智能体 id —— 短 GUID（8 位十六进制）。
    ///
    /// **只在「目录自身」新建时用**（写挂载根，使用方没给名字）：具名目标的名字
    /// 就是身份，由地址给出，不走这里（见 `write` 的 `create` 分支）。
    ///
    /// ## 为什么是短 id
    ///
    /// 智能体 id 会**直接出现在用户视野里**：它是 VDFS 的目录名（`.symbio/agent/<id>`），
    /// 智能体列表、地址栏、分享时都要读它。此前用 `Uuid::new_v4().to_string()`（36 字符
    /// 带连字符），既难读也难抄。
    ///
    /// 项目早已有一致的短 id 约定，这里只是不再例外：
    /// - `symbio_platform::sdk::turn::llm_short_id()`（消息节点 id）
    /// - `vdfs_service::entry::auto_id()`（无名字新建的条目 id，`<kind>-<8位>`）
    ///
    /// 后端**没有任何地方** `Uuid::parse_str` 智能体 id（已全仓核对），因此改格式安全；
    /// 已存在的长 id 智能体照旧按原 id 寻址，不受影响。
    ///
    /// ## 碰撞
    ///
    /// 8 位十六进制 = 32 bit。桌面应用的智能体量级（数百）碰撞概率可忽略，但 id
    /// 同时是**磁盘目录名**——撞上就是新建失败，属于用户可见错误。故生成后查一次
    /// 目录，命中则重摇（上限内），把概率问题变成确定性检查。
    pub(crate) async fn new_agent_id(&self) -> String {
        let store = self.get_store().await.ok();
        for _ in 0..8 {
            let id = symbio_plugin_api::llm_short_id();
            let taken = match &store {
                Some(s) => s.agent_dir(&id).is_some(),
                None => false,
            };
            if !taken {
                return id;
            }
        }
        // 兜底：连续 8 次都撞（概率约 1e-67）时宁可长一点也要保证唯一
        uuid::Uuid::new_v4().to_string()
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
        agent_id: &str,
        mid: &str,
        patch: &cm::ChatNode,
    ) -> Result<cm::ChatNode, PluginError> {
        if patch.id != mid {
            return Err(PluginError::ValidationError(format!(
                "消息补丁的 id（{}）与地址不符（{mid}）：地址是消息身份的唯一权威",
                patch.id
            )));
        }
        let chat_agent = self.open_chat_agent(agent_id).await?;
        let mut messages = chat_agent.get_messages().await?;

        let Some(existing) = messages.iter_mut().find(|m| m.id == mid) else {
            return Err(PluginError::NotFound(format!("消息不存在: {mid}")));
        };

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
        chat_agent
            .apply(MessageChange::Edited(vec![updated.clone()]))
            .await?;
        // 变更：一条**完整消息**帧——`content` 的语义是整条替换，正是"这次编辑"
        // 要说的事（不需要先删再建：删除帧表达的是"这个节点没了"，而编辑后它还在）。
        self.active_mgr
            .transcript_apply(agent_id, updated.clone())
            .await;
        Ok(updated)
    }

    /// 从某条消息起截断（`action(<id>/message/<mid>, "truncate")` 的实现）。
    ///
    /// 消息列表已按时间 / 顺序排好序，因此只需按列表顺序定位目标，然后把
    /// 「它及其之后的所有消息」整段 `drain` 掉——无需任何 `parent_id` 级联逻辑。
    /// 这样既保证智能体消息的连续性（不会出现孤立的后半截助手回复），又足够简单直接。
    ///
    /// 目标**不存在**时返回空列表且**不发任何变更**：「什么都没删」不该在 VDFS 上
    /// 留下痕迹（发了 `truncated` 会让消费者从一条并不存在的节点起截断，把整个列表清空）。
    pub(crate) async fn truncate_messages(
        &self,
        agent_id: &str,
        mid: &str,
    ) -> Result<Vec<String>, PluginError> {
        let chat_agent = self.open_chat_agent(agent_id).await?;
        let messages = chat_agent.get_messages().await?;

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
        chat_agent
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
            self.active_mgr.transcript_apply_all(agent_id, frames).await;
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
        agent_id: &str,
        mid: &str,
        to: &str,
        actor: &str,
    ) -> Result<(), PluginError> {
        use crate::declarations::EVENT_SCOPE_BRANCH_SELECTED;
        use crate::projections::branch::{branch_candidates, branch_selected};
        use symbio_platform::kernel::event::{Entity, Verb};
        use symbio_plugin_api::events::EVENT_SCOPE_BRANCH;
        use symbio_plugin_api::FactDraft;
        let chat_agent = self.open_chat_agent(agent_id).await?;
        let messages = chat_agent.get_messages().await?;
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

        let source = self.fact_source(agent_id).await?;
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
        // 幂等键里的 `n` = 本智能体已落的分支格数：同一次选择的重复提交命中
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
        let stamped = chat_agent.get_messages().await?;
        let frames: Vec<cm::ChatNode> = candidates
            .iter()
            .filter_map(|c| stamped.iter().find(|m| m.id == *c))
            .map(symbio_platform::sdk::llm::round::llm_message_frame)
            .collect();
        self.active_mgr.transcript_apply_all(agent_id, frames).await;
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
        agent_id: &str,
        mid: &str,
        actor: &str,
    ) -> Result<cm::ChatNode, PluginError> {
        use symbio_platform::kernel::event::{Entity, Verb};
        use symbio_plugin_api::events::EVENT_SCOPE_BRANCH;
        use symbio_plugin_api::FactDraft;

        let chat_agent = self.open_chat_agent(agent_id).await?;
        let messages = chat_agent.get_messages().await?;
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
        // 两条消息一个名字——与 `new_agent_id` 一样先查再落。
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

        let source = self.fact_source(agent_id).await?;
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

    /// **绑定智能体身份**：智能体创建时登记，身份被 metadata 改写时换行。
    ///
    /// 根智能体声明主智能体缺省行；委派子智能体声明「父行 ∩ 自己的声明」——父主体的
    /// 取值与运行期 `delegating_principal_in` 共用同一份实现（
    /// [`super::chat_agent::delegating_principal_in`]），两处不会分叉成
    /// 「登记挂 A、运行期判 B」。
    ///
    /// 登记以**智能体 id** 为持有人：同一智能体换主体只替换这一条（旧行先撤），
    /// 删除智能体时整册回收（[`Self::delete_agent_internal`]）。
    async fn bind_agent_identity(&self, agent: &Agent) {
        let principal = agent
            .metadata
            .get("principal_adr")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|adr| !adr.is_empty())
            .unwrap_or(symbio_plugin_api::PRINCIPAL_MAIN)
            .to_string();
        let Ok(store) = self.get_store().await else {
            return;
        };
        match super::chat_agent::delegating_principal_in(&store, agent).await {
            Some(parent) => symbio_platform::sdk::authz::bind_inheriting(
                &crate::identity::agent_adr(&agent.id),
                &principal,
                &parent,
            ),
            None => symbio_platform::sdk::authz::bind_root(
                &crate::identity::agent_adr(&agent.id),
                &principal,
            ),
        }
    }

    /// worker 进程从持久化委派链恢复本智能体的有效身份行。
    pub(crate) async fn restore_agent_identity(&self, agent_id: &str) -> Result<(), PluginError> {
        let store = self.get_store().await?;
        let mut chain = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut current = store
            .load_agent_checked(agent_id)
            .await?
            .ok_or_else(|| PluginError::NotFound(format!("智能体不存在: {agent_id}")))?;
        loop {
            if !seen.insert(current.id.clone()) {
                return Err(PluginError::ValidationError(format!(
                    "智能体 {agent_id} 的委派链存在环"
                )));
            }
            let parent_adr = current.parent_agent_adr().map(str::to_string);
            chain.push(current);
            let Some(parent_adr) = parent_adr else {
                break;
            };
            let parent_key = crate::identity::id_of(&parent_adr).ok_or_else(|| {
                PluginError::ValidationError(format!("父智能体地址不属于 agent: {parent_adr}"))
            })?;
            current = store.load_agent_checked(parent_key).await?.ok_or_else(|| {
                PluginError::NotFound(format!("委派父智能体不存在: {parent_adr}"))
            })?;
        }

        let mut parent: Option<&Agent> = None;
        for agent in chain.iter().rev() {
            let principal = agent
                .metadata
                .get("principal_adr")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|adr| !adr.is_empty())
                .unwrap_or(symbio_plugin_api::PRINCIPAL_MAIN)
                .to_string();
            if let Some(parent) = parent {
                let parent_principal = parent
                    .metadata
                    .get("principal_adr")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|adr| !adr.is_empty())
                    .unwrap_or(symbio_plugin_api::PRINCIPAL_MAIN);
                symbio_platform::sdk::authz::bind_inheriting(
                    &crate::identity::agent_adr(&agent.id),
                    &principal,
                    parent_principal,
                );
            } else {
                symbio_platform::sdk::authz::bind_root(
                    &crate::identity::agent_adr(&agent.id),
                    &principal,
                );
            }
            parent = Some(agent);
        }
        Ok(())
    }

    /// 智能体的**全部后代 id**——删除父智能体时整棵子树一并消失，登记面按同一棵树回收。
    ///
    /// 子智能体按 `metadata.parent_agent_adr` 声明归属，存储可在父目录的 `agents/` 下嵌套；
    /// 枚举失败只跳过该层（回收尽力而为，不影响删除本身）。
    async fn descendant_agent_ids(&self, agent_id: &str) -> Vec<String> {
        let Ok(store) = self.get_store().await else {
            return Vec::new();
        };
        let mut ids = Vec::new();
        let mut stack = vec![agent_id.to_string()];
        while let Some(id) = stack.pop() {
            let Ok(children) = store.list_sub_agents(&id).await else {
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

    // ==================== 智能体本体的删除（智能体本体与子智能体两条 Delete 分支共用） ====================

    /// 删除智能体的统一内部实现（abort 活跃任务 → 清活跃条目 → 存储删除）。
    ///
    /// 唯一入口是 vdfs 动作分发的两条 delete 分支（智能体本体与 `sub_agent_at`
    /// 的子智能体），两者语义相同，共用这一份实现。
    ///
    /// ## 为什么没有第二条删除路径
    ///
    /// `agent/clear` 路由已退役（它曾是第二个消费方）——两个入口对同一件事
    /// 就是两条会各自漂移的实现，VDFS 侧本来就已经完整具备这个能力。
    pub(crate) async fn delete_agent_internal(&self, agent_id: &str) -> Result<(), PluginError> {
        // 删除前先 abort 该智能体的活跃任务
        let state = self.active_mgr.get_or_create(agent_id).await;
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
        self.active_mgr.agents.write().await.remove(agent_id);

        // 子智能体随父目录一起删除：登记面也按智能体回收，所以在删除**前**
        // 先把后代 id 记下来——删完之后磁盘上不再有可枚举的来源。
        let descendants = self.descendant_agent_ids(agent_id).await;

        let store = self.get_store().await?;
        store.delete_agent(agent_id).await?;
        // 登记行随智能体同寿：删除成功后才回收（删除失败时智能体仍在，行也该仍在）。
        symbio_platform::sdk::authz::unbind_agent(&crate::identity::agent_adr(agent_id));
        for id in descendants {
            symbio_platform::sdk::authz::unbind_agent(&crate::identity::agent_adr(&id));
        }

        // VDFS 实时链路（provider 侧变更广播 → watch 的 sink → 总线 kind="vdfs"）：
        // 前端据此把该智能体从清单移除。agent/clear 与 VDFS 删除两条删除路径共用此处。
        // 作用域按**路径前缀**分流（子智能体落在 `<aid>/subagent/…` 之下），因此这里
        // 不再需要实体时代的 `parent_id` 载荷——也不必为发事件多读一次盘。
        self.notify_change(agent_id);

        Ok(())
    }
}
