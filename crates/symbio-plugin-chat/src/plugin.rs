use crate::model::*;
use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;
use symbio_plugin_api::{
    action_call, plugin_dir_from_ctx, plugin_error_as_vdfs, respond, respond_empty,
    vdfs_notify_change, vdfs_unwatch_changes, vdfs_watch_changes, ActionRequest, AdrNewType,
    DetailAction, DetailCondition, DetailDefinition, Plugin, PluginDir, PluginError,
    PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta, PluginPayload,
    VdfsAccess, VdfsChange, VdfsChangeSink, VdfsContent, VdfsError, VdfsItem, VdfsNode, VdfsResult,
    VDFS_SINK,
};

use crate::actions;
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_mkdir;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_unwatch;
use symbio_plugin_api::vdfs_watch;
use symbio_plugin_api::vdfs_write;
use tokio::sync::Mutex;

const PLUGIN_ID: &str = "chat";
const ROOT_FILE: &str = "room.json";
/// 房间条目的**呈现扩展名**：前端据此选中群聊工作区渲染器（与 `agent` 同一分工）。
///
/// 房间不是一张表单：它是「消息流 + 成员 + 输入面」组成的工作区，与单人会话
/// 同构。`form` 只留给**新建草稿**（那时确实只有「群聊名称」一个字段可问）。
pub const EXT_ROOM: &str = "room";
const NOTIFY_TIMEOUT: Duration = Duration::from_secs(5);
/// 一条消息的正文上限（字节）
const MAX_TEXT_BYTES: usize = 64 * 1024;
/// 一条消息最多几张图。
///
/// 与输入区的前端上限同值（`ChatInputArea.MAX_IMAGES`）：用户在前端看到的限制就是
/// 后端的限制，否则第 5 张图会在发送时才被拒，白打一遍字。
const MAX_IMAGES: usize = 10;
/// 单张图片上限（与前端 `MAX_IMAGE_BYTES` 同值）
const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
/// 单条消息的图片合计上限。
///
/// 图片不进消息文件、只进附件目录，所以这里限的是**一次上行载荷**（base64 已经
/// 膨胀 4/3），不是房间的体积。
const MAX_IMAGES_TOTAL_BYTES: usize = 24 * 1024 * 1024;
/// 一条消息最多 @ 多少位成员。
const MAX_MENTIONS: usize = 20;
/// 去重只看自己最近几条消息：模型的复读通常紧邻，也会隔着几句话说回原话。
const DEDUPE_RECENT_SELF_MESSAGES: usize = 8;
/// 群聊气泡：挂载点与房间列表共用同一份自报图标。
const ICON_CHAT: &str = r#"<path d="M22 11.5a9.4 9.4 0 0 1-10.2 9.3 10 10 0 0 1-3.8-.7L2 22l2.3-6.6A9.4 9.4 0 0 1 12.5 2.4a9.4 9.4 0 0 1 9.5 9.1z"/><path d="M8 11.5h.01M12 11.5h.01M16 11.5h.01"/>"#;
/// 房间内「消息」区段的自报图标（后端即图标 owner）。
const ICON_MESSAGES: &str = r#"<path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/>"#;

pub struct ChatPlugin {
    store: crate::store::Store,
    router: Option<Weak<dyn Plugin>>,
    /// 按房间串行的写锁。
    ///
    /// 原先是一把全局锁：任一成员的写（流式展示帧、进度）都会阻塞其它成员和其它
    /// 房间。房间只是共享环境、成员各自驱动，写路径只需要对**同一房间**串行。
    rooms: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    deleted: Mutex<HashSet<String>>,
}

/// 房间事件通知的两种动作；动作键由契约层给出，这里的枚举只做内部分支。
#[derive(Clone, Copy)]
enum RoomEvent {
    Notify,
    Deleted,
}

impl ChatPlugin {
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        let dir = plugin_dir_from_ctx(&*ctx, PLUGIN_ID);
        Arc::new(Self::new(dir, ctx.parent())) as Arc<dyn Plugin>
    }

    pub fn new(dir: PluginDir, router: Option<Weak<dyn Plugin>>) -> Self {
        let store = crate::store::Store::new(dir.dir());
        Self {
            store,
            router,
            rooms: Mutex::new(HashMap::new()),
            deleted: Mutex::new(HashSet::new()),
        }
    }

    /// 取房间写锁（同一房间返回同一把，不同房间互不影响）。
    async fn room_lock(&self, room: &str) -> Arc<Mutex<()>> {
        let mut rooms = self.rooms.lock().await;
        rooms
            .entry(room.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new("chat", "群聊")
            .with_description("通用群聊：房间、成员、消息与参与方接入")
            .with_version("0.1.0")
            // 导航排序：agent(1) > model(2) > chat(3) > skill(4) > mcp(5) > sandbox(6)，其余缺省。
            .with_order(3)
            // 双人气泡：与单人会话的单气泡区分，左栏第一眼就能认出这是群聊。
            .with_icon(ICON_CHAT)
            // 与**会话**同一形态：只列不钻（`lw`，没有 `t`）。房间是叶子，它的内部
            // 目录（消息 / 成员 / 参与方扩展数据）从详情的「进入下一级」进，不该在
            // 中栏铺成一棵可展开的树——那会让群聊列表长成与会话列表完全不同的一种
            // 东西（树的行 vs 卡片）。
            .with_root_access(VdfsAccess::dir(true, false))
    }

    /// 父容器根的资源清单：其它插件作为参与方来源的候选（挂载目录名）。
    ///
    /// 走「地址 + Action」通道对**容器根**发一次 `vdfs.list`（`""` = 容器根自身），
    /// 条目地址由访问层回填，这里只认节点名。
    async fn source_names(&self, host: &Arc<dyn PluginInvokeRequest>) -> VdfsResult<Vec<String>> {
        let router = self
            .router
            .as_ref()
            .and_then(Weak::upgrade)
            .ok_or_else(|| VdfsError::internal("群聊缺少父容器路由"))?;
        let response = action_call(&router, "", vdfs_list::Request::default(), host)
            .await
            .map_err(plugin_error_as_vdfs)?;
        let items = symbio_plugin_api::vdfs_list_items(response)?;
        Ok(items
            .into_iter()
            .map(|item| item.node.name)
            .filter(|name| !name.is_empty() && name != PLUGIN_ID)
            .collect())
    }

    async fn discover(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> VdfsResult<Vec<ParticipantDescriptor>> {
        let router = self
            .router
            .as_ref()
            .and_then(Weak::upgrade)
            .ok_or_else(|| VdfsError::internal("群聊缺少父容器路由"))?;
        let mut participants = Vec::new();
        for source in self.source_names(ctx).await? {
            // 参与方清单是**动作调用**：来源插件按动作标识应答，地址不再承载动词。
            let call = ctx.fork();
            call.clear_action();
            call.set_payload(symbio_plugin_api::participants_list::ACTION_KEY)
                .map_err(plugin_error_as_vdfs)?;
            match router.clone().route(source.clone(), call).await {
                Ok(response) => match response.get::<Vec<ParticipantDescriptor>>() {
                    Ok(mut found) => {
                        found.retain(|participant| {
                            let adr = participant.principal.principal_adr.trim();
                            let valid = symbio_plugin_api::principal::Principal::try_from_adr(adr)
                                .is_some();
                            if !valid {
                                symbio_plugin_api::plugin_warn!(
                                    "chat",
                                    "忽略 {source} 返回的非法主体地址：{adr}"
                                );
                            }
                            valid
                        });
                        participants.append(&mut found);
                    }
                    Err(error) => symbio_plugin_api::plugin_warn!(
                        "chat",
                        "解析 {source} 参与方清单失败：{error}"
                    ),
                },
                Err(PluginError::NotFound(_)) => {}
                Err(error) => {
                    symbio_plugin_api::plugin_warn!("chat", "收集 {source} 参与方失败：{error}")
                }
            }
        }
        participants.sort_by(|a, b| {
            b.membership
                .required
                .cmp(&a.membership.required)
                .then_with(|| a.principal.principal_adr.cmp(&b.principal.principal_adr))
        });
        Ok(participants)
    }

    async fn create_room(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        request: actions::CreateRequest,
    ) -> VdfsResult<RoomFile> {
        // **标题自动生成**：新建不问名字（群聊没有需要先填的字段），由 provider
        // 起一个能认出来是「第几个」的名字；用户随时能在头部就地重命名。
        // 显式给了标题（老客户端 / 改名）仍按 1 到 80 字符校验。
        let requested = request.title.trim().to_string();
        if requested.chars().count() > 80 {
            return Err(VdfsError::invalid("群聊标题必须为 1 到 80 个字符"));
        }
        let title = if requested.is_empty() {
            let rooms = self.store.list_rooms().await.map_err(VdfsError::internal)?;
            next_auto_room_title(&rooms)
        } else {
            requested
        };
        // 存储键只由 chat owner 生成；调用方只提交标题、成员等资源内容。
        let id = room_id_of(&title);
        if !safe_segment(&id) {
            return Err(VdfsError::invalid("群聊标题无法生成安全的存储地址"));
        }
        if self.store.root().join(&id).exists() {
            return Err(VdfsError::invalid(format!("群聊「{id}」已存在")));
        }
        let members = self
            .resolve_members(ctx, request.members.as_deref().unwrap_or_default())
            .await?;
        let created_by_principal_adr = members
            .iter()
            .find(|member| member.required)
            .map(|member| member.principal.principal_adr.clone())
            .unwrap_or_else(|| symbio_plugin_api::PRINCIPAL_SCHEDULER.to_string());
        let file = self
            .store
            .create_room(id, title, created_by_principal_adr, members)
            .await
            .map_err(VdfsError::internal)?;
        vdfs_notify_change(PLUGIN_ID, &file.storage_key);
        Ok(file)
    }

    /// 按后端发现的参与方清单解析「邀请谁」：固定 / 自动加入的成员始终在场。
    async fn resolve_members(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        requested: &[String],
    ) -> VdfsResult<Vec<Member>> {
        let participants = self.discover(ctx).await?;
        let requested: HashSet<&str> = requested.iter().map(String::as_str).collect();
        let mut members = Vec::new();
        let mut seen = HashSet::new();
        for participant in participants {
            let invited = requested.contains(participant.principal.principal_adr.as_str());
            if !invited && !participant.membership.auto_join {
                continue;
            }
            if seen.insert(participant.principal.principal_adr.clone()) {
                members.push(Member::from(participant));
            }
        }
        for id in requested {
            if !seen.contains(id) {
                return Err(VdfsError::invalid(format!("参与方「{id}」不可邀请")));
            }
        }
        Ok(members)
    }

    /// 更新房间标题 / 成员（群聊快照表单的写入落点）。
    async fn update_room(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_id: &str,
        request: actions::CreateRequest,
    ) -> VdfsResult<vdfs_write::Response> {
        let title = request.title.trim().to_string();
        if title.is_empty() || title.chars().count() > 80 {
            return Err(VdfsError::invalid("群聊标题必须为 1 到 80 个字符"));
        }
        let mut file = self
            .store
            .load_room(room_id)
            .await
            .map_err(VdfsError::not_found)?;
        file.room.title = title;
        if let Some(members) = request.members.as_ref() {
            let previous: HashSet<String> = file
                .members
                .iter()
                .map(|member| member.principal.principal_adr.clone())
                .collect();
            let resolved = self.resolve_members(ctx, members).await?;
            for member in &resolved {
                let principal_adr = &member.principal.principal_adr;
                if !previous.contains(principal_adr) {
                    self.store
                        .write_watermark(room_id, principal_adr, file.room.last_seq)
                        .await
                        .map_err(VdfsError::internal)?;
                }
            }
            file.members = resolved;
        }
        self.store
            .save_room(&file)
            .await
            .map_err(VdfsError::internal)?;
        vdfs_notify_change(PLUGIN_ID, room_id);
        Ok(vdfs_write::Response {
            adr: None,
            name: None,
            created: false,
        })
    }

    pub(crate) async fn send_message(
        &self,
        _ctx: &Arc<dyn PluginInvokeRequest>,
        room_id: &str,
        request: actions::PostRequest,
    ) -> VdfsResult<Message> {
        if request.id.is_some() {
            // 房间消息的身份由 `seq` 分配：客户端 id 在房间里没有落点。静默忽略
            // 会让调用方以为"按 id 幂等"，所以这里显式拒绝（DE-063 §3.2）。
            return Err(VdfsError::invalid(
                "房间消息不接受调用方 id：消息 id 由房间按顺序分配",
            ));
        }
        let text = request.text.trim().to_string();
        if text.len() > MAX_TEXT_BYTES {
            return Err(VdfsError::invalid("消息正文不能超过 65536 字节"));
        }
        // 一张图不配字也是合法消息；两者都空才是空消息。
        if text.is_empty() && request.images.is_empty() {
            return Err(VdfsError::invalid("消息要么有正文，要么有图片"));
        }
        if request.images.len() > MAX_IMAGES {
            return Err(VdfsError::invalid(format!(
                "一条消息最多 {MAX_IMAGES} 张图片"
            )));
        }
        let mut total = 0usize;
        for image in &request.images {
            if !image.mime.to_ascii_lowercase().starts_with("image/") {
                return Err(VdfsError::invalid(format!(
                    "只接受图片：{} 不是 image/*",
                    image.mime
                )));
            }
            // base64 膨胀 4/3：先按长度估上限，免得为了量体积先解一遍码
            // （精确字节数由落盘时确定，含在 `MessageImage.size` 里）。
            let estimated = image.b64.len() / 4 * 3;
            if estimated > MAX_IMAGE_BYTES {
                return Err(VdfsError::invalid(format!(
                    "单张图片不能超过 {} MiB",
                    MAX_IMAGE_BYTES / 1024 / 1024
                )));
            }
            total += estimated;
        }
        if total > MAX_IMAGES_TOTAL_BYTES {
            return Err(VdfsError::invalid(format!(
                "一条消息的图片合计不能超过 {} MiB",
                MAX_IMAGES_TOTAL_BYTES / 1024 / 1024
            )));
        }
        let mut mentions: Vec<String> = Vec::new();
        for mention in request.mentions {
            let mention = mention.trim().to_string();
            // 空点名不是「没有点名」：调用方本意是交接，丢成空数组后这条消息
            // 看起来就是一次普通发言，接力静默断掉且无人知情（真实模型把
            // mention 填成空串，整条交接链停在那一句）。拒绝是显式的。
            if mention.is_empty() {
                return Err(VdfsError::invalid("mentions 不能包含空的主体地址"));
            }
            if mentions.contains(&mention) {
                continue;
            }
            require_principal_adr(&mention)?;
            mentions.push(mention);
        }
        if mentions.len() > MAX_MENTIONS {
            return Err(VdfsError::invalid(format!(
                "一条消息最多 @ {MAX_MENTIONS} 位成员"
            )));
        }
        let mut file = self
            .store
            .load_room(room_id)
            .await
            .map_err(VdfsError::not_found)?;
        for mention in &mentions {
            if !file
                .members
                .iter()
                .any(|member| member.principal.principal_adr == *mention)
            {
                return Err(VdfsError::invalid(format!("不能 @ 非房间成员：{mention}")));
            }
        }
        let quote = request
            .quote
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        // 消息集合只读一次：引用目标校验与「完全重复」判定共用同一份快照。
        let existing = self
            .store
            .list_messages(room_id)
            .await
            .map_err(VdfsError::internal)?;
        if let Some(quote) = &quote {
            if !existing.iter().any(|message| &message.id == quote) {
                return Err(VdfsError::invalid(format!("引用的目标消息不存在：{quote}")));
            }
        }
        if let Some(adr) = request.author_adr.as_deref() {
            require_principal_adr(adr)?;
        }
        let principal_adr = request.author_adr.unwrap_or_else(|| {
            file.members
                .iter()
                .find(|member| member.required)
                .or_else(|| file.members.first())
                .map(|member| member.principal.principal_adr.clone())
                .unwrap_or_default()
        });
        let member = file
            .members
            .iter()
            .find(|member| member.principal.principal_adr == principal_adr)
            .ok_or_else(|| forbidden("发送方不是房间成员"))?
            .clone();
        // 自己点名自己没有意义：发送方已经是这条消息的作者，把名字留在 mentions 里
        // 只会把它伪装成「一次派活」。真实模型上见过接手者把收到的点名原样回指
        // 自己（于是结果既没回流给派活人，也没被当成完成）。这里直接去掉。
        mentions.retain(|mention| *mention != member.principal.principal_adr);
        // 完全重复的消息不该在房间里长成两条：模型的重复调用、通道重试、界面双击
        // 都走同一条发送动作。判据是自己最近发出的那几条（同正文 / 同引用 / 同点名）：
        // 紧邻的复读最常见；真实模型上还见过隔着几条消息把同一段派活再发一遍
        // （接手者插了几句话，紧邻判定就失效了）。拒绝是显式的：调用方（模型 /
        // 通道 / 界面）会拿到一条错误，而不是一条悄悄没写进去的成功回执。
        if existing
            .iter()
            .filter(|message| message.principal.principal_adr == member.principal.principal_adr)
            .rev()
            .take(DEDUPE_RECENT_SELF_MESSAGES)
            .any(|message| {
                message.text == text && message.quote == quote && message.mentions == mentions
            })
        {
            return Err(VdfsError::invalid(
                "与你在这个房间里最近发过的消息重复，未重复发送",
            ));
        }
        file.members
            .retain(|member| member.principal.principal_adr != principal_adr);
        file.members.insert(0, member.clone());
        self.store
            .save_room(&file)
            .await
            .map_err(VdfsError::internal)?;
        let message = self
            .store
            .append_message(
                room_id,
                member.principal,
                text,
                request.images,
                quote,
                mentions,
            )
            .await
            .map_err(VdfsError::internal)?;
        vdfs_notify_change(
            PLUGIN_ID,
            &format!("{room_id}/messages/{}.json", message.id),
        );
        Ok(message)
    }

    async fn notify_sources(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_id: &str,
        event: RoomEvent,
    ) {
        let Ok(file) = self.store.load_room(room_id).await else {
            return;
        };
        let Some(router) = self.router.as_ref().and_then(Weak::upgrade) else {
            return;
        };
        let mut sources: Vec<String> = file
            .members
            .iter()
            .map(|member| member.source_plugin.clone())
            .collect();
        sources.sort();
        sources.dedup();
        for source in sources {
            Self::spawn_notification(
                router.clone(),
                ctx.clone(),
                source,
                &file.room.room_adr,
                event,
            );
        }
    }

    fn spawn_notification(
        router: Arc<dyn Plugin>,
        host: Arc<dyn PluginInvokeRequest>,
        source: String,
        room_adr: &str,
        event: RoomEvent,
    ) {
        let room_adr = room_adr.to_string();
        tokio::spawn(async move {
            let call = host.fork();
            let action = match event {
                RoomEvent::Notify => {
                    call.set_raw(
                        symbio_plugin_api::chat_notify::ACTION_KEY,
                        Arc::new(json!({ "room_adr": room_adr })),
                    );
                    call.set_raw(
                        symbio_plugin_api::PLUGIN_ACTION_KEY,
                        Arc::new(symbio_plugin_api::chat_notify::ACTION_KEY.to_string()),
                    );
                    symbio_plugin_api::chat_notify::ACTION_KEY
                }
                RoomEvent::Deleted => {
                    call.set_raw(
                        symbio_plugin_api::chat_room_deleted::ACTION_KEY,
                        Arc::new(json!({ "room_adr": room_adr })),
                    );
                    call.set_raw(
                        symbio_plugin_api::PLUGIN_ACTION_KEY,
                        Arc::new(symbio_plugin_api::chat_room_deleted::ACTION_KEY.to_string()),
                    );
                    symbio_plugin_api::chat_room_deleted::ACTION_KEY
                }
            };
            match tokio::time::timeout(NOTIFY_TIMEOUT, router.route(source.clone(), call)).await {
                Ok(Ok(_)) => {}
                Ok(Err(PluginError::NotFound(_))) => {}
                Ok(Err(error)) => {
                    symbio_plugin_api::plugin_warn!("chat", "通知 {source}/{action} 失败：{error}")
                }
                Err(_) => symbio_plugin_api::plugin_warn!("chat", "通知 {source}/{action} 超时"),
            }
        });
    }

    async fn ensure_room_live(&self, room_id: &str) -> VdfsResult<()> {
        if !safe_segment(room_id)
            || self.deleted.lock().await.contains(room_id)
            || !self.store.root().join(room_id).join(ROOT_FILE).is_file()
        {
            return Err(VdfsError::not_found(format!("群聊不存在：{room_id}")));
        }
        Ok(())
    }

    /// 房间资源上的具体动作。动作键由契约模块给出，地址只决定作用对象：
    /// 根地址 = 房间集合，房间 id = 某一间房。
    async fn action(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        path: &str,
        key: &str,
    ) -> PluginInvokeResponse<PluginPayload> {
        match key {
            actions::ROOMS => {
                if !path.is_empty() {
                    return Err(VdfsError::invalid("房间清单只能落在群聊根地址").into());
                }
                let rooms = self
                    .store
                    .list_rooms()
                    .await
                    .map_err(VdfsError::internal)?
                    .into_iter()
                    .map(|file| file.room)
                    .collect::<Vec<_>>();
                Ok(PluginPayload::new(&rooms))
            }
            actions::CREATE => {
                if !path.is_empty() {
                    return Err(VdfsError::invalid("创建群聊只能落在群聊根地址").into());
                }
                let request: actions::CreateRequest = ctx.payload()?;
                let file = self.create_room(ctx, request).await?;
                Ok(PluginPayload::new(&actions::CreateResponse {
                    room_adr: file.room.room_adr,
                    created: true,
                }))
            }
            actions::SNAPSHOT => {
                let room_key = room_of(path);
                let snapshot = self
                    .store
                    .snapshot(room_key)
                    .await
                    .map_err(VdfsError::not_found)?;
                Ok(PluginPayload::new(&snapshot))
            }
            actions::WATERMARK_READ => {
                let room_key = room_of(path);
                let request: actions::WatermarkReadRequest = ctx.payload()?;
                let last_seq = self
                    .store
                    .read_watermark(room_key, &request.principal_adr)
                    .await
                    .map_err(VdfsError::internal)?;
                Ok(PluginPayload::new(&actions::WatermarkResponse { last_seq }))
            }
            actions::WATERMARK_WRITE => {
                let room_key = room_of(path);
                let request: actions::WatermarkWriteRequest = ctx.payload()?;
                self.store
                    .write_watermark(room_key, &request.principal_adr, request.last_seq)
                    .await
                    .map_err(VdfsError::internal)?;
                Ok(PluginPayload::new(&serde_json::json!({})))
            }
            actions::WORK_REF => {
                let room_key = room_of(path);
                let request: actions::WorkRefRequest = ctx.payload()?;
                if !self
                    .store
                    .load_room(room_key)
                    .await
                    .map_err(VdfsError::not_found)?
                    .members
                    .iter()
                    .any(|member| member.principal.principal_adr == request.principal_adr)
                {
                    return Err(forbidden("该成员不在房间中").into());
                }
                let detail_ref = format!(
                    "{}/participant_data/{}/work.stream",
                    room_adr(room_key),
                    member_key(&request.principal_adr)
                );
                Ok(PluginPayload::new(&actions::WorkRefResponse { detail_ref }))
            }
            actions::MESSAGE_POST => {
                let room_id = room_of(path);
                if !safe_segment(room_id) {
                    return Err(VdfsError::not_found(format!("群聊不存在：{room_id}")).into());
                }
                let request: actions::PostRequest = ctx.payload()?;
                let message = self.send_message(ctx, room_id, request).await?;
                self.notify_sources(ctx, room_id, RoomEvent::Notify).await;
                Ok(PluginPayload::new(&actions::PostResponse {
                    seq: Some(message.seq),
                    id: message.id,
                }))
            }
            actions::UPDATE => {
                let room_id = room_of(path);
                if !safe_segment(room_id) {
                    return Err(VdfsError::not_found(format!("群聊不存在：{room_id}")).into());
                }
                let request: actions::UpdateRequest = ctx.payload()?;
                let title = self.update_title(room_id, &request.title).await?;
                Ok(PluginPayload::new(&actions::UpdateResponse { title }))
            }
            actions::JOIN | actions::LEAVE => {
                let room_id = room_of(path);
                if !safe_segment(room_id) {
                    return Err(VdfsError::not_found(format!("群聊不存在：{room_id}")).into());
                }
                let principal_adr = match key {
                    actions::JOIN => ctx.payload::<actions::JoinRequest>()?.principal_adr,
                    _ => ctx.payload::<actions::LeaveRequest>()?.principal_adr,
                };
                self.set_member(ctx, room_id, &principal_adr, key == actions::JOIN)
                    .await?;
                respond_empty()
            }
            actions::PROGRESS => {
                let room_id = room_of(path);
                if !safe_segment(room_id) {
                    return Err(VdfsError::not_found(format!("群聊不存在：{room_id}")).into());
                }
                let request: actions::ProgressRequest = ctx.payload()?;
                self.write_progress(room_id, request).await?;
                respond_empty()
            }
            other => Err(PluginError::NotFound(format!("[chat] 未知动作：{other:?}"))),
        }
    }

    /// 改房间标题（`chat.update`）：只改标题，不动成员；成员编辑仍走写面。
    async fn update_title(&self, room_id: &str, title: &str) -> VdfsResult<String> {
        let title = title.trim().to_string();
        if title.is_empty() || title.chars().count() > 80 {
            return Err(VdfsError::invalid("群聊标题必须为 1 到 80 个字符"));
        }
        let mut file = self
            .store
            .load_room(room_id)
            .await
            .map_err(VdfsError::not_found)?;
        file.room.title = title.clone();
        self.store
            .save_room(&file)
            .await
            .map_err(VdfsError::internal)?;
        vdfs_notify_change(PLUGIN_ID, room_id);
        Ok(title)
    }

    /// 加入 / 退出房间（`chat.join` / `chat.leave`）。
    async fn set_member(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        room_id: &str,
        principal_adr: &str,
        join: bool,
    ) -> VdfsResult<()> {
        require_principal_adr(principal_adr)?;
        // handle_actions 已在 chat.join / message.post 共用的房间锁内调用本方法，
        // 因此成员关系、初始水位和消息序号相对彼此原子推进。
        let mut file = self
            .store
            .load_room(room_id)
            .await
            .map_err(VdfsError::not_found)?;
        let participants = self.discover(ctx).await?;
        let participant = participants
            .into_iter()
            .find(|participant| participant.principal.principal_adr == principal_adr)
            .ok_or_else(|| VdfsError::not_found("参与方不存在"))?;
        if join {
            if !file
                .members
                .iter()
                .any(|member| member.principal.principal_adr == principal_adr)
            {
                // 入群前的历史不是给新成员的任务：首次加入（以及退出后重新加入）
                // 从当前末条开始投递。join 与 send 共用房间锁，因此这里读到的
                // last_seq 与水位写入之间不会插进另一条消息。重复加入不重置。
                self.store
                    .write_watermark(room_id, principal_adr, file.room.last_seq)
                    .await
                    .map_err(VdfsError::internal)?;
                file.members.push(Member::from(participant));
            }
        } else if let Some(member) = file
            .members
            .iter()
            .find(|member| member.principal.principal_adr == principal_adr)
        {
            if !member.removable {
                return Err(forbidden("该成员不可移除"));
            }
            file.members
                .retain(|member| member.principal.principal_adr != principal_adr);
        }
        self.store
            .save_room(&file)
            .await
            .map_err(VdfsError::internal)?;
        vdfs_notify_change(PLUGIN_ID, room_id);
        Ok(())
    }

    /// 写成员进度（`chat.progress`）。
    async fn write_progress(
        &self,
        room_id: &str,
        request: actions::ProgressRequest,
    ) -> VdfsResult<()> {
        require_principal_adr(&request.principal_adr)?;
        let file = self
            .store
            .load_room(room_id)
            .await
            .map_err(VdfsError::not_found)?;
        if !file
            .members
            .iter()
            .any(|member| member.principal.principal_adr == request.principal_adr)
        {
            return Err(forbidden("该成员不在房间中"));
        }
        if request.status.chars().count() > 40 || request.text.len() > 4096 {
            return Err(VdfsError::invalid("进度状态或文本超长"));
        }
        let progress = Progress {
            status: request.status,
            text: request.text,
            updated_at: now_ms(),
            detail_ref: request.detail_ref,
        };
        self.store
            .write_progress(room_id, &request.principal_adr, &progress)
            .await
            .map_err(VdfsError::internal)?;
        vdfs_notify_change(PLUGIN_ID, room_id);
        Ok(())
    }

    async fn list(
        &self,
        _ctx: &Arc<dyn PluginInvokeRequest>,
        path: &str,
    ) -> VdfsResult<Vec<VdfsItem>> {
        if path.is_empty() {
            // 房间条目**只描述自己**（标题 / 消息数 / 动作），不掺参与方候选：
            // 候选是详情页里「邀请谁」的事，读房间地址时才去发现。列清单顺手发现
            // 参与方会把「列房间」变成一次跨插件的扇出，而收益只是填一份表单。
            return Ok(self
                .store
                .list_rooms()
                .await
                .map_err(VdfsError::internal)?
                .into_iter()
                .map(|file| VdfsItem::new(room_node(&file)))
                .collect());
        }
        let mut segments = path.split('/');
        let room_id = segments.next().unwrap_or_default();
        let rest: Vec<&str> = segments.collect();
        match rest.as_slice() {
            [] => Ok(vec![
                VdfsItem::new(
                    VdfsNode::file(ROOT_FILE, "群聊快照", VdfsAccess::READ).with_ext("json"),
                ),
                VdfsItem::new(
                    VdfsNode::dir("messages", "消息", VdfsAccess::LIST_TRAVERSE)
                        .with_icon(ICON_MESSAGES),
                ),
                VdfsItem::new(VdfsNode::dir("members", "成员", VdfsAccess::LIST)),
                VdfsItem::new(VdfsNode::dir(
                    "participant_data",
                    "参与方扩展数据",
                    VdfsAccess::LIST_WRITE_TRAVERSE,
                )),
                // 消息里的图片就住在这个目录：列得出来、读得到，但**不可写**
                // （图片只能随消息一起发，不能单独往房间里塞字节）。
                VdfsItem::new(VdfsNode::dir(
                    crate::store::ATTACHMENTS_DIR,
                    "图片",
                    VdfsAccess::LIST_TRAVERSE,
                )),
            ]),
            ["messages"] => Ok(self
                .store
                .list_messages(room_id)
                .await
                .map_err(VdfsError::internal)?
                .into_iter()
                .map(|message| VdfsItem::new(message_node(&message)))
                .collect()),
            ["members"] => {
                let file = self
                    .store
                    .load_room(room_id)
                    .await
                    .map_err(VdfsError::not_found)?;
                Ok(file
                    .members
                    .into_iter()
                    .map(|member| VdfsItem::new(member_node(&member)))
                    .collect())
            }
            ["participant_data", rest @ ..] => list_files(
                &self.store.root().join(room_id).join("participant_data"),
                rest,
            )
            .await
            .map(|nodes| nodes.into_iter().map(VdfsItem::new).collect())
            .map_err(VdfsError::internal),
            [crate::store::ATTACHMENTS_DIR, rest @ ..] => list_files(
                &self
                    .store
                    .root()
                    .join(room_id)
                    .join(crate::store::ATTACHMENTS_DIR),
                rest,
            )
            .await
            .map(|nodes| nodes.into_iter().map(VdfsItem::new).collect())
            .map_err(VdfsError::internal),
            _ => Err(VdfsError::not_found(format!("路径不存在：{path}"))),
        }
    }

    async fn stat(&self, _ctx: &Arc<dyn PluginInvokeRequest>, path: &str) -> VdfsResult<VdfsNode> {
        if path.is_empty() {
            // 只列不钻（`lwt` → `lw`）：见 `metadata()` 的说明。
            let mut node =
                VdfsNode::dir("", "群聊", VdfsAccess::dir(true, false)).with_ext(PLUGIN_ID);
            // **点「新建」直接落成**（`direct`）：群聊没有要先填的东西，标题由
            // provider 自动生成，之后随时能在头部重命名。摆一张只问名字的草稿页，
            // 只是把「起名」这一步挡在使用之前。
            node.new_type = Some(Box::new(
                AdrNewType::new("chat-room", "群聊")
                    .with_description("点一下即可建好，标题自动生成，之后可随时重命名")
                    .with_icon(ICON_CHAT)
                    .with_direct(),
            ));
            return Ok(node);
        }
        if path == ROOT_FILE {
            return Ok(VdfsNode::file(ROOT_FILE, "群聊清单", VdfsAccess::READ).with_ext("json"));
        }
        let mut segments = path.split('/');
        let room_id = segments.next().unwrap_or_default();
        let rest: Vec<&str> = segments.collect();
        match rest.as_slice() {
            [] => {
                let file = self
                    .store
                    .load_room(room_id)
                    .await
                    .map_err(VdfsError::not_found)?;
                Ok(room_node(&file))
            }
            [ROOT_FILE] => {
                Ok(VdfsNode::file(ROOT_FILE, "群聊快照", VdfsAccess::READ_WRITE).with_ext("json"))
            }
            ["messages"] => Ok(VdfsNode::dir("messages", "消息", VdfsAccess::LIST_TRAVERSE)
                .with_icon(ICON_MESSAGES)),
            ["members"] => Ok(VdfsNode::dir("members", "成员", VdfsAccess::LIST)),
            ["participant_data", rest @ ..] => {
                stat_file(
                    &self.store.root().join(room_id).join("participant_data"),
                    rest,
                )
                .await
            }
            _ => {
                if rest.first() == Some(&"messages") && rest.len() == 2 {
                    let seq = rest[1]
                        .trim_end_matches(".json")
                        .parse::<u64>()
                        .map_err(|_| VdfsError::not_found(format!("路径不存在：{path}")))?;
                    let message = self
                        .store
                        .list_messages(room_id)
                        .await
                        .map_err(VdfsError::internal)?
                        .into_iter()
                        .find(|message| message.seq == seq)
                        .ok_or_else(|| VdfsError::not_found("消息不存在"))?;
                    return Ok(message_node(&message));
                }
                Err(VdfsError::not_found(format!("路径不存在：{path}")))
            }
        }
    }

    async fn read(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        path: &str,
    ) -> VdfsResult<VdfsContent> {
        if path == ROOT_FILE {
            let snapshot = RootSnapshot {
                rooms: self
                    .store
                    .list_rooms()
                    .await
                    .map_err(VdfsError::internal)?
                    .into_iter()
                    .map(|file| file.room)
                    .collect(),
                participants: self.discover(ctx).await?,
            };
            return Ok(VdfsContent::text(
                serde_json::to_string_pretty(&snapshot)
                    .map_err(|e| VdfsError::internal(e.to_string()))?,
            )
            .with_mime("application/json"));
        }
        let mut segments = path.split('/');
        let room_id = segments.next().unwrap_or_default();
        let rest: Vec<&str> = segments.collect();
        match rest.as_slice() {
            // 房间地址 = **工作区载荷**：消息、成员、可邀请候选一次读全（见
            // `RoomWorkspace`）。前端 `room` 渲染器据此铺一页界面，与单人会话
            // 面板同一个形态；原始快照仍在 `room.json`（同一份数据，另一处形状）。
            [] => {
                let snapshot = self
                    .store
                    .snapshot(room_id)
                    .await
                    .map_err(VdfsError::not_found)?;
                // 候选只用于「邀请谁」：某个参与方来源临时故障时，房间本身仍该
                // 打得开——降级成空候选，错误进日志，不要把它变成「房间读不到」。
                let mut participants = match self.discover(ctx).await {
                    Ok(found) => found,
                    Err(error) => {
                        symbio_plugin_api::plugin_warn!(
                            "chat",
                            "读群聊 {room_id} 时收集参与方失败，邀请候选降级为空：{error}"
                        );
                        Vec::new()
                    }
                };
                // 「可加入」由**这里**定：已是成员的不再是候选。让前端拿两份清单做差集
                // 等于把这条判据搬进渲染器，界面还得替后端解释「为什么这个人不能加」。
                let joined: HashSet<&str> = snapshot
                    .members
                    .iter()
                    .map(|member| member.principal.principal_adr.as_str())
                    .collect();
                participants.retain(|candidate| {
                    !joined.contains(candidate.principal.principal_adr.as_str())
                });
                let workspace = RoomWorkspace::new(snapshot, participants);
                Ok(VdfsContent::text(
                    serde_json::to_string_pretty(&workspace)
                        .map_err(|e| VdfsError::internal(e.to_string()))?,
                )
                .with_mime("application/json"))
            }
            [ROOT_FILE] => {
                let snapshot = self
                    .store
                    .snapshot(room_id)
                    .await
                    .map_err(VdfsError::not_found)?;
                Ok(VdfsContent::text(
                    serde_json::to_string_pretty(&snapshot)
                        .map_err(|e| VdfsError::internal(e.to_string()))?,
                )
                .with_mime("application/json"))
            }
            ["participant_data", rest @ ..] => {
                read_file(
                    &self.store.root().join(room_id).join("participant_data"),
                    rest,
                )
                .await
            }
            // 消息里的图片：二进制按 `VdfsContent::binary` 交回（前端用消息里记的
            // MIME 拼 data URL），因此这里不猜类型、也不做任何转换。
            [crate::store::ATTACHMENTS_DIR, rest @ ..] => {
                read_file(
                    &self
                        .store
                        .root()
                        .join(room_id)
                        .join(crate::store::ATTACHMENTS_DIR),
                    rest,
                )
                .await
            }
            _ => Err(VdfsError::invalid("该路径不是可读文件")),
        }
    }

    async fn write(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
        path: &str,
        content: &VdfsContent,
    ) -> VdfsResult<vdfs_write::Response> {
        if path == ROOT_FILE {
            let value: Value =
                serde_json::from_slice(content.text.as_deref().unwrap_or_default().as_bytes())
                    .map_err(|e| VdfsError::invalid(format!("群聊清单不可写：{e}")))?;
            return Err(VdfsError::invalid(format!("群聊清单不可写：{value}")));
        }
        if path.is_empty() {
            let request: actions::CreateRequest =
                serde_json::from_slice(content.text.as_deref().unwrap_or_default().as_bytes())
                    .map_err(|e| VdfsError::invalid(format!("创建群聊参数错误：{e}")))?;
            let file = self.create_room(ctx, request).await?;
            return Ok(vdfs_write::Response {
                adr: None,
                name: Some(file.storage_key),
                created: true,
            });
        }
        if !path.contains('/') {
            // 表单节点本身就落在房间地址上：写入 = 改标题 / 成员。
            let request: actions::CreateRequest =
                serde_json::from_slice(content.text.as_deref().unwrap_or_default().as_bytes())
                    .map_err(|e| VdfsError::invalid(format!("群聊参数错误：{e}")))?;
            return self.update_room(ctx, path, request).await;
        }
        let mut segments = path.split('/');
        let room_id = segments.next().unwrap_or_default();
        let rest: Vec<&str> = segments.collect();
        match rest.as_slice() {
            [ROOT_FILE] => {
                // 兼容既有调用：只提交 title 的老客户端仍写 room.json。
                let request: actions::CreateRequest =
                    serde_json::from_slice(content.text.as_deref().unwrap_or_default().as_bytes())
                        .map_err(|e| VdfsError::invalid(format!("群聊快照格式错误：{e}")))?;
                self.update_room(ctx, room_id, request).await
            }
            ["participant_data", rest @ ..] => {
                let created = write_file(
                    &self.store.root().join(room_id).join("participant_data"),
                    rest,
                    content,
                )
                .await?;
                vdfs_notify_change(PLUGIN_ID, path);
                Ok(vdfs_write::Response {
                    adr: None,
                    name: None,
                    created,
                })
            }
            _ => Err(forbidden("消息与成员由群聊动作维护")),
        }
    }

    /// 动作分发：按动作标识（`ctx.payload_key()`）分派，`path` 是地址参数。
    ///
    /// `path` 是**子树内相对地址**（`""` = 插件根），与旧 provider dispatch 的
    /// path 语义一致；动作与负载在 ctx 上（契约请求 / 动作标识）。各分支与旧
    /// `VdfsProvider::dispatch` 逐分支一致，信封换成「契约 + respond」。
    async fn handle_actions(
        &self,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let path = path.trim_matches('/');
        match ctx.payload_key().as_deref() {
            Some(vdfs_list::Request::ACTION_KEY) => respond(&self.list(ctx, path).await?),
            Some(vdfs_stat::ACTION_KEY) => respond(&self.stat(ctx, path).await?),
            Some(vdfs_read::ACTION_KEY) => respond(&self.read(ctx, path).await?),
            Some(vdfs_write::Request::ACTION_KEY) => {
                let req: vdfs_write::Request = ctx.payload()?;
                let lock = self.room_lock(room_of(path)).await;
                let _guard = lock.lock().await;
                if path.contains('/') {
                    let room_id = path.split('/').next().unwrap_or_default();
                    self.ensure_room_live(room_id).await?;
                } else if self.deleted.lock().await.contains(path) {
                    return Err(VdfsError::not_found(format!("群聊不存在：{path}")).into());
                }
                let response = self.write(ctx, path, &req.content).await?;
                respond(&response)
            }
            Some(vdfs_delete::Request::ACTION_KEY) => {
                let req: vdfs_delete::Request = ctx.payload().unwrap_or_default();
                if !req.recursive {
                    return Err(VdfsError::invalid("删除群聊必须递归删除").into());
                }
                if path.is_empty() || path == ROOT_FILE || !safe_segment(path) {
                    return Err(forbidden("只能删除完整群聊房间").into());
                }
                let lock = self.room_lock(path).await;
                let _guard = lock.lock().await;
                self.deleted.lock().await.insert(path.to_string());
                let result = self.store.delete_room(path).await;
                if result.is_err() {
                    self.deleted.lock().await.remove(path);
                }
                let members = result.map_err(VdfsError::not_found)?;
                drop(_guard);
                vdfs_notify_change(PLUGIN_ID, path);
                let sources: HashSet<String> = match self.source_names(ctx).await {
                    Ok(sources) => sources.into_iter().collect(),
                    Err(error) => {
                        symbio_plugin_api::plugin_warn!(
                            PLUGIN_ID,
                            "删除群聊 {path} 时无法枚举来源，回退通知当前成员：{error}"
                        );
                        members
                            .into_iter()
                            .map(|member| member.source_plugin)
                            .collect()
                    }
                };
                if let Some(router) = self.router.as_ref().and_then(Weak::upgrade) {
                    for source in sources {
                        Self::spawn_notification(
                            router.clone(),
                            ctx.clone(),
                            source,
                            &room_adr(path),
                            RoomEvent::Deleted,
                        );
                    }
                }
                respond_empty()
            }
            Some(vdfs_mkdir::ACTION_KEY) => {
                let lock = self.room_lock(room_of(path)).await;
                let _guard = lock.lock().await;
                let mut segments = path.split('/');
                let room_id = segments.next().unwrap_or_default();
                self.ensure_room_live(room_id).await?;
                let rest: Vec<&str> = segments.collect();
                if rest.first() != Some(&"participant_data") {
                    return Err(forbidden("只能创建参与方扩展目录").into());
                }
                let target = self.store.root().join(room_id).join("participant_data");
                for segment in rest.iter().skip(1) {
                    if !safe_segment(segment) {
                        return Err(VdfsError::invalid("扩展目录名非法").into());
                    }
                }
                let relative = rest[1..].join("/");
                tokio::fs::create_dir_all(target.join(relative))
                    .await
                    .map_err(|e| VdfsError::internal(format!("创建扩展目录失败：{e}")))?;
                vdfs_notify_change(PLUGIN_ID, path);
                respond_empty()
            }
            Some(
                key @ (actions::ROOMS
                | actions::SNAPSHOT
                | actions::WATERMARK_READ
                | actions::WATERMARK_WRITE
                | actions::WORK_REF
                | actions::CREATE
                | actions::MESSAGE_POST
                | actions::UPDATE
                | actions::JOIN
                | actions::LEAVE
                | actions::PROGRESS),
            ) => {
                let lock = self.room_lock(room_of(path)).await;
                let _guard = lock.lock().await;
                let response = self.action(ctx, path, key).await;
                drop(_guard);
                response
            }
            Some(vdfs_watch::ACTION_KEY) => {
                // sink 缺席即静默：没有编排方时订阅照记（空壳 sink，投递无出口）
                let sink: VdfsChangeSink = ctx
                    .get(VDFS_SINK)
                    .unwrap_or_else(|| Arc::new(|_: VdfsChange| {}) as VdfsChangeSink);
                vdfs_watch_changes(PLUGIN_ID, path, sink).await?;
                respond_empty()
            }
            Some(vdfs_unwatch::ACTION_KEY) => {
                vdfs_unwatch_changes(PLUGIN_ID, path).await?;
                respond_empty()
            }
            other => Err(PluginError::NotFound(format!("[chat] 未知动作：{other:?}"))),
        }
    }
}

#[async_trait]
impl Plugin for ChatPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // 「地址 + 动作」调用：核心 `vdfs.*` 与群聊自己的 `chat.*` 都从这里进。
        // 回车由 handle_actions 按动作键分发；不认识的键返回 NotFound。
        if ctx.payload_key().is_some() {
            return self.handle_actions(&path, &ctx).await;
        }
        Err(PluginError::NotFound(format!("[chat] 未知路由：{path}")))
    }
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID, ChatPlugin::build, dyn Plugin);

fn forbidden(message: &str) -> VdfsError {
    VdfsError::Forbidden(message.to_string())
}

/// 跨 chat 动作只接受当前完整主体地址；不识别裸名、`kind:name` 或相对地址。
fn require_principal_adr(adr: &str) -> VdfsResult<()> {
    let adr = adr.trim();
    symbio_plugin_api::principal::Principal::try_from_adr(adr)
        .map(|_| ())
        .ok_or_else(|| VdfsError::invalid(format!("非法主体地址：{adr}")))
}

/// 写路径的串行粒度：所有写入口都以房间 id 作为首段。
fn room_of(path: &str) -> &str {
    path.split('/').next().unwrap_or_default()
}

/// owner 内部存储键到完整资源地址的唯一投影；调用方只原样持有结果。
fn room_adr(key: &str) -> String {
    crate::store::room_adr(key)
}

/// 自动标题的下一个序号。
///
/// 从**现有标题**里取已用的最大序号 + 1，而不是房间数 + 1：房间可以被重命名、
/// 删除，数量与「最大序号」不是一回事。数到 `3` 时若列表里已有「群聊 3」（早期
/// 删改留下的），再建就会撞名——列表里两个一模一样的房间，用户分不清谁是谁。
/// 只认 `群聊 N` 这一族（用户自己起的名不参与），空列表从 1 起。
fn next_auto_room_title(rooms: &[RoomFile]) -> String {
    const PREFIX: &str = "群聊 ";
    let max = rooms
        .iter()
        .filter_map(|file| file.room.title.strip_prefix(PREFIX))
        .filter_map(|rest| rest.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    format!("{PREFIX}{}", max + 1)
}

fn room_id_of(title: &str) -> String {
    let slug: String = title
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
        .take(56)
        .collect();
    let slug = if slug.is_empty() {
        "room".to_string()
    } else {
        slug
    };
    format!("{slug}-{}", now_ms() % 1_000_000)
}

/// **房间详情**的呈现描述：没有字段，也没有「保存配置」。
///
/// 房间是**工作区资源**（`ext = room`）：详情页由前端 `room` 渲染器铺成聊天界面，
/// 字段级表单在这里没有位置。群聊也**没有配置**——标题在新建时自动生成，之后由
/// 头部那个「重命名」就地改（与会话同一个形态）。于是这里用 [`DetailDefinition::plain`]
/// 而不是 `form`：`form` 骨架自带一条「保存配置」，而这一页根本没有可保存的东西，
/// 摆出来只会让人以为漏填了什么。
///
/// 定义仍要下发，因为动作区由**节点自述**决定——「进入下一级」进的是房间同名目录
/// （消息 / 成员 / 参与方扩展数据），与会话的内部结构同一分工。「删除」不在这里
/// 声明：由访问层按访问位 `w` 补（单实例 schema 注入，见 `symbio-plugin-vdfs`）。
fn room_definition() -> DetailDefinition {
    let mut definition = DetailDefinition::plain("群聊");
    definition.actions.push(DetailAction {
        id: "open-container".to_string(),
        label: "进入下一级".to_string(),
        style: "primary".to_string(),
        when: Some(DetailCondition {
            key: "is_existing".to_string(),
            equals: Some(Value::Bool(true)),
            ..Default::default()
        }),
        ..Default::default()
    });
    definition
}

/// 房间条目节点：**工作区资源**（`ext = room`），点一下就是群聊界面。
///
/// 与智能体节点同一形态：标题 / 摘要 / 相对时间由节点投影，`schema` 只声明动作，
/// 正文（消息与成员）由前端在详情页读一次房间地址（`read`）取全。
fn room_node(file: &crate::model::RoomFile) -> VdfsNode {
    let room = &file.room;
    let mut node = VdfsNode::file(&file.storage_key, &room.title, VdfsAccess::READ_WRITE)
        .with_ext(EXT_ROOM)
        .with_icon(ICON_CHAT);
    // 房间没有运行态（`status` 空串 = 列表上不画状态点）：它是容器，落在里面的
    // 活跃状态属于成员，不属于房间本身。
    node.status = String::new();
    node.description = room.last_message.clone();
    // 老房间文件没有 `updated_at`（0）⇒ 退回创建时间；有消息的房间用它自己那一格，
    // 否则「昨天聊过」在列表上会显示成「创建于上周」。
    node.updated_at = Some(if room.updated_at > 0 {
        room.updated_at
    } else {
        room.created_at
    });
    node.schema = serde_json::to_value(room_definition()).ok();
    node.attributes
        .insert("message_count".into(), json!(room.message_count));
    node.attributes
        .insert("last_seq".into(), json!(room.last_seq));
    // 清单卡片上的标签由后端定口径（前端只渲染 `meta_tags`，不加解释）。
    // 与会话卡片同一个信息密度：几人在场、聊了多少——「谁在这个房间」是群聊相对
    // 单人会话最该一眼看到的那件事。
    let mut tags = vec![format!("{} 位成员", file.members.len())];
    if room.message_count > 0 {
        tags.push(format!("{} 条消息", room.message_count));
    }
    node.attributes.insert("meta_tags".into(), json!(tags));
    node
}

fn message_node(message: &Message) -> VdfsNode {
    let mut node = VdfsNode::file(
        format!("{}.json", message.id),
        message
            .principal
            .title
            .clone()
            .unwrap_or_else(|| message.principal.principal_adr.clone()),
        VdfsAccess::READ,
    )
    .with_ext("message");
    node.description = Some(message.text.chars().take(120).collect());
    node.updated_at = Some(message.created_at);
    node.attributes.insert("seq".into(), json!(message.seq));
    node.attributes.insert(
        "principal".into(),
        serde_json::to_value(&message.principal).unwrap_or(Value::Null),
    );
    node
}

fn member_node(member: &Member) -> VdfsNode {
    let mut node = VdfsNode::file(
        member_key(&member.principal.principal_adr),
        member
            .principal
            .title
            .clone()
            .unwrap_or_else(|| member.principal.principal_adr.clone()),
        VdfsAccess::READ,
    )
    .with_ext("json");
    node.attributes.insert(
        "principal".into(),
        serde_json::to_value(&member.principal).unwrap_or(Value::Null),
    );
    node.attributes
        .insert("source_plugin".into(), json!(member.source_plugin));
    node.attributes
        .insert("detail_ref".into(), json!(member.detail_ref));
    if let Some(progress) = &member.progress {
        node.status = progress.status.clone();
        node.description = Some(progress.text.clone());
    }
    node
}

async fn list_files(root: &Path, rest: &[&str]) -> Result<Vec<VdfsNode>, String> {
    if rest.iter().any(|segment| !safe_segment(segment)) {
        return Err("扩展路径非法".into());
    }
    let dir = root.join(rest.join("/"));
    let mut entries = tokio::fs::read_dir(&dir)
        .await
        .map_err(|e| format!("读取扩展目录失败：{e}"))?;
    let mut nodes = Vec::new();
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|e| format!("读取扩展条目失败：{e}"))?
    {
        let metadata = entry
            .metadata()
            .await
            .map_err(|e| format!("读取扩展元数据失败：{e}"))?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".stream") {
            nodes.push(stream_file_node(&name));
        } else if metadata.is_dir() {
            nodes.push(VdfsNode::dir(&name, &name, VdfsAccess::LIST_WRITE_TRAVERSE));
        } else {
            nodes.push(extension_file_node(&name, &dir.join(&name)).await);
        }
    }
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(nodes)
}

async fn stat_file(root: &Path, rest: &[&str]) -> VdfsResult<VdfsNode> {
    if rest.is_empty() {
        return Ok(VdfsNode::dir(
            "participant_data",
            "参与方扩展数据",
            VdfsAccess::LIST_WRITE_TRAVERSE,
        ));
    }
    for segment in rest {
        if !safe_segment(segment) {
            return Err(VdfsError::invalid("扩展路径非法"));
        }
    }
    let path = root.join(rest.join("/"));
    let metadata = tokio::fs::metadata(&path)
        .await
        .map_err(|e| VdfsError::not_found(format!("扩展路径不存在：{e}")))?;
    let name = rest.last().copied().unwrap_or_default();
    if name.ends_with(".stream") {
        Ok(stream_file_node(name))
    } else if metadata.is_dir() {
        Ok(VdfsNode::dir(name, name, VdfsAccess::LIST_WRITE_TRAVERSE))
    } else {
        Ok(extension_file_node(name, &path).await)
    }
}

/// 工作流以**文件**形态呈现：目录优先于扩展名，只有文件才能进右栏按 `ext`
/// 分发。其内部 `.message` 列表由 `stream` 渲染器自行 `list` 读取。
fn stream_file_node(name: &str) -> VdfsNode {
    VdfsNode::file(name, name, VdfsAccess::READ).with_ext("stream")
}

async fn extension_file_node(name: &str, path: &Path) -> VdfsNode {
    if !name.ends_with(".message") {
        return VdfsNode::file(name, name, VdfsAccess::READ_WRITE);
    }
    let mut node = VdfsNode::file(name, name, VdfsAccess::READ_WRITE).with_ext("message");
    if let Ok(bytes) = tokio::fs::read(path).await {
        if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
            for key in ["id", "principal", "type", "status", "seq", "meta"] {
                if let Some(value) = value.get(key).filter(|value| !value.is_null()) {
                    node.attributes.insert(key.into(), value.clone());
                }
            }
            let tool_call_id = value
                .get("tool_call_id")
                .or_else(|| value.get("meta").and_then(|meta| meta.get("tool_call_id")));
            if let Some(call_id) = tool_call_id.filter(|value| !value.is_null()) {
                node.attributes
                    .insert("tool_call_id".into(), call_id.clone());
            }
            if let Some(title) = value.get("title").and_then(Value::as_str) {
                node.name = title.into();
            }
            let content = value.get("content");
            let text = content
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    content.and_then(|content| content.as_array()).map(|parts| {
                        parts
                            .iter()
                            .filter_map(|part| part.get("text").and_then(Value::as_str))
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                })
                .unwrap_or_default();
            node.description = Some(text.chars().take(120).collect());
        }
    }
    node
}

async fn read_file(root: &Path, rest: &[&str]) -> VdfsResult<VdfsContent> {
    let node = stat_file(root, rest).await?;
    if node.access.list {
        return Err(VdfsError::invalid("目录不可读取正文"));
    }
    let bytes = tokio::fs::read(root.join(rest.join("/")))
        .await
        .map_err(|e| VdfsError::internal(format!("读取扩展文件失败：{e}")))?;
    if rest.last().is_some_and(|name| name.ends_with(".message")) {
        if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
            let text = value
                .get("content")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    value
                        .get("content")
                        .and_then(|content| content.as_array())
                        .map(|parts| {
                            parts
                                .iter()
                                .filter_map(|part| part.get("text").and_then(Value::as_str))
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                })
                .unwrap_or_default();
            return Ok(VdfsContent::text(text));
        }
    }
    if let Ok(text) = String::from_utf8(bytes.clone()) {
        Ok(VdfsContent::text(text))
    } else {
        Ok(VdfsContent::binary(
            BASE64.encode(&bytes),
            bytes.len() as u64,
        ))
    }
}

async fn write_file(root: &Path, rest: &[&str], content: &VdfsContent) -> VdfsResult<bool> {
    if rest.is_empty() {
        return Err(VdfsError::invalid("扩展文件名不能为空"));
    }
    for segment in rest {
        if !safe_segment(segment) {
            return Err(VdfsError::invalid("扩展路径非法"));
        }
    }
    let path = root.join(rest.join("/"));
    let existed = path.exists();
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| VdfsError::internal(format!("创建扩展目录失败：{e}")))?;
    }
    let bytes = if content.binary {
        BASE64
            .decode(content.b64.as_deref().unwrap_or_default())
            .map_err(|e| VdfsError::invalid(format!("扩展二进制内容非法：{e}")))?
    } else {
        content
            .text
            .as_deref()
            .unwrap_or_default()
            .as_bytes()
            .to_vec()
    };
    tokio::fs::write(&path, bytes)
        .await
        .map_err(|e| VdfsError::internal(format!("写入扩展文件失败：{e}")))?;
    Ok(!existed)
}

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
