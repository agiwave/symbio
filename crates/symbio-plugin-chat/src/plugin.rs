use crate::model::*;
use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;
use symbio_plugin_api::vocab::{CHAT_NOTIFY, CHAT_ROOM_DELETED, PARTICIPANTS_LIST};
use symbio_plugin_api::{
    plugin_dir_from_ctx, vdfs_context, vdfs_host_ctx, vdfs_notify_change, vdfs_unwatch_changes,
    vdfs_watch_changes, Plugin, PluginDir, PluginError, PluginInvokeRequest,
    PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta, PluginPayload, VdfsAccess,
    VdfsActionResult, VdfsContent, VdfsContext, VdfsError, VdfsItem, VdfsNewType, VdfsNode,
    VdfsProvider, VdfsRequest, VdfsResponse, VdfsResult, VdfsWriteResponse, PATH,
};
use tokio::sync::Mutex;

const PLUGIN_ID: &str = "chat";
const ROOT_FILE: &str = "room.json";
const NOTIFY_TIMEOUT: Duration = Duration::from_secs(5);

pub struct ChatPlugin {
    store: crate::store::Store,
    router: Option<Weak<dyn Plugin>>,
    mutation: Mutex<()>,
    deleted: Mutex<HashSet<String>>,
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
            mutation: Mutex::new(()),
            deleted: Mutex::new(HashSet::new()),
        }
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new("chat", "群聊")
            .with_description("通用群聊：房间、成员、消息与参与方接入")
            .with_version("0.1.0")
            .with_root_access(VdfsAccess::LIST_TRAVERSE)
    }

    async fn source_names(&self, ctx: &VdfsContext) -> VdfsResult<Vec<String>> {
        let host = vdfs_host_ctx(ctx)?;
        let router = self
            .router
            .as_ref()
            .and_then(Weak::upgrade)
            .ok_or_else(|| VdfsError::internal("群聊缺少父容器路由"))?;
        let provider = router
            .clone()
            .get_vfs_provider()
            .ok_or_else(|| VdfsError::internal("父容器未暴露 VDFS 根"))?;
        let response = provider
            .dispatch(&vdfs_context(&host), "", VdfsRequest::List {})
            .await?;
        let items = response
            .into_list()
            .ok_or_else(|| VdfsError::internal("父容器根清单形状错误"))?;
        Ok(items
            .into_iter()
            .map(|item| item.node.name)
            .filter(|name| !name.is_empty() && name != PLUGIN_ID)
            .collect())
    }

    async fn discover(&self, ctx: &VdfsContext) -> VdfsResult<Vec<ParticipantDescriptor>> {
        let host = vdfs_host_ctx(ctx)?;
        let router = self
            .router
            .as_ref()
            .and_then(Weak::upgrade)
            .ok_or_else(|| VdfsError::internal("群聊缺少父容器路由"))?;
        let mut participants = Vec::new();
        for source in self.source_names(ctx).await? {
            let call = host.fork();
            call.set(PATH, format!("{source}/{PARTICIPANTS_LIST}"));
            call.set_payload(json!({}))
                .map_err(|e| VdfsError::internal(e.to_string()))?;
            match router.clone().route(call).await {
                Ok(response) => match response.get::<Vec<ParticipantDescriptor>>() {
                    Ok(mut found) => participants.append(&mut found),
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
                .then_with(|| a.principal.id.cmp(&b.principal.id))
        });
        Ok(participants)
    }

    async fn create_room(
        &self,
        ctx: &VdfsContext,
        id: String,
        request: CreateRoomRequest,
    ) -> VdfsResult<VdfsWriteResponse> {
        let title = request.title.trim().to_string();
        if title.is_empty() || title.chars().count() > 80 {
            return Err(VdfsError::invalid("群聊标题必须为 1 到 80 个字符"));
        }
        if !safe_segment(&id) {
            return Err(VdfsError::invalid("群聊标识含有非法路径字符"));
        }
        if self.store.root().join(&id).exists() {
            return Err(VdfsError::invalid(format!("群聊「{id}」已存在")));
        }
        let participants = self.discover(ctx).await?;
        let requested: HashSet<&str> = request.members.iter().map(String::as_str).collect();
        let mut members = Vec::new();
        let mut seen = HashSet::new();
        for participant in participants {
            let invited = requested.contains(participant.principal.id.as_str());
            if !invited && !participant.membership.auto_join {
                continue;
            }
            if seen.insert(participant.principal.id.clone()) {
                members.push(Member::from(participant));
            }
        }
        for id in requested {
            if !seen.contains(id) {
                return Err(VdfsError::invalid(format!("参与方「{id}」不可邀请")));
            }
        }
        let created_by = members
            .iter()
            .find(|member| member.required)
            .map(|member| member.principal.id.clone())
            .unwrap_or_else(|| "system".to_string());
        let file = self
            .store
            .create_room(id, title, created_by, members)
            .await
            .map_err(VdfsError::internal)?;
        vdfs_notify_change(PLUGIN_ID, &file.room.id);
        Ok(VdfsWriteResponse {
            name: Some(file.room.id),
            created: true,
        })
    }

    async fn send_message(
        &self,
        _ctx: &VdfsContext,
        room_id: &str,
        request: SendMessageRequest,
    ) -> VdfsResult<Message> {
        let text = request.text.trim().to_string();
        if text.is_empty() || text.len() > 64 * 1024 {
            return Err(VdfsError::invalid("消息必须为 1 到 65536 字节"));
        }
        let mut file = self
            .store
            .load_room(room_id)
            .await
            .map_err(VdfsError::not_found)?;
        let principal_id = request.principal_id.unwrap_or_else(|| {
            file.members
                .iter()
                .find(|member| member.required)
                .or_else(|| file.members.first())
                .map(|member| member.principal.id.clone())
                .unwrap_or_default()
        });
        let member = file
            .members
            .iter()
            .find(|member| member.principal.id == principal_id)
            .ok_or_else(|| forbidden("发送方不是房间成员"))?
            .clone();
        file.members
            .retain(|member| member.principal.id != principal_id);
        file.members.insert(0, member.clone());
        self.store
            .save_room(&file)
            .await
            .map_err(VdfsError::internal)?;
        let message = self
            .store
            .append_message(room_id, member.principal, text)
            .await
            .map_err(VdfsError::internal)?;
        vdfs_notify_change(
            PLUGIN_ID,
            &format!("{room_id}/messages/{}.json", message.id),
        );
        Ok(message)
    }

    async fn notify_sources(&self, ctx: &VdfsContext, room_id: &str, event: &str) {
        let Ok(file) = self.store.load_room(room_id).await else {
            return;
        };
        let Some(router) = self.router.as_ref().and_then(Weak::upgrade) else {
            return;
        };
        let Ok(host) = vdfs_host_ctx(ctx) else {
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
            Self::spawn_notification(router.clone(), host.clone(), source, room_id, event);
        }
    }

    fn spawn_notification(
        router: Arc<dyn Plugin>,
        host: Arc<dyn PluginInvokeRequest>,
        source: String,
        room_id: &str,
        event: &str,
    ) {
        let room_id = room_id.to_string();
        let event = event.to_string();
        tokio::spawn(async move {
            let call = host.fork();
            call.set(PATH, format!("{source}/{event}"));
            if call.set_payload(json!({ "room_id": room_id })).is_err() {
                return;
            }
            match tokio::time::timeout(NOTIFY_TIMEOUT, router.route(call)).await {
                Ok(Ok(_)) => {}
                Ok(Err(PluginError::NotFound(_))) => {}
                Ok(Err(error)) => {
                    symbio_plugin_api::plugin_warn!("chat", "通知 {source}/{event} 失败：{error}")
                }
                Err(_) => symbio_plugin_api::plugin_warn!("chat", "通知 {source}/{event} 超时"),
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

    async fn action(
        &self,
        ctx: &VdfsContext,
        path: &str,
        action: &str,
        payload: Option<&Value>,
    ) -> VdfsResult<VdfsActionResult> {
        let payload = payload.cloned().unwrap_or_else(|| json!({}));
        let result = match (path, action) {
            ("", "create") => {
                let request: CreateRoomRequest = serde_json::from_value(payload)
                    .map_err(|e| VdfsError::invalid(format!("创建群聊参数错误：{e}")))?;
                let id = room_id_of(&request.title);
                let response = self.create_room(ctx, id.clone(), request).await?;
                json!({ "id": id, "path": format!("{}/room.json", id), "created": response.created })
            }
            (room_id, "send") if safe_segment(room_id) => {
                let request: SendMessageRequest = serde_json::from_value(payload)
                    .map_err(|e| VdfsError::invalid(format!("发送消息参数错误：{e}")))?;
                let message = self.send_message(ctx, room_id, request).await?;
                json!({ "seq": message.seq, "id": message.id })
            }
            (room_id, "update") if safe_segment(room_id) => {
                let title = payload
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if title.is_empty() || title.chars().count() > 80 {
                    return Err(VdfsError::invalid("群聊标题必须为 1 到 80 个字符"));
                }
                let mut file = self
                    .store
                    .load_room(room_id)
                    .await
                    .map_err(VdfsError::not_found)?;
                file.room.title = title;
                self.store
                    .save_room(&file)
                    .await
                    .map_err(VdfsError::internal)?;
                vdfs_notify_change(PLUGIN_ID, room_id);
                json!({ "title": file.room.title })
            }
            (room_id, "join" | "leave") if safe_segment(room_id) => {
                let principal_id = payload
                    .get("principal_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let mut file = self
                    .store
                    .load_room(room_id)
                    .await
                    .map_err(VdfsError::not_found)?;
                let participants = self.discover(ctx).await?;
                let participant = participants
                    .into_iter()
                    .find(|participant| participant.principal.id == principal_id)
                    .ok_or_else(|| VdfsError::not_found("参与方不存在"))?;
                if action == "join" {
                    if !file
                        .members
                        .iter()
                        .any(|member| member.principal.id == principal_id)
                    {
                        file.members.push(Member::from(participant));
                    }
                } else if let Some(member) = file
                    .members
                    .iter()
                    .find(|member| member.principal.id == principal_id)
                {
                    if member.required || !member.removable {
                        return Err(forbidden("该成员不可移除"));
                    }
                    file.members
                        .retain(|member| member.principal.id != principal_id);
                }
                self.store
                    .save_room(&file)
                    .await
                    .map_err(VdfsError::internal)?;
                vdfs_notify_change(PLUGIN_ID, room_id);
                json!({})
            }
            (room_id, "progress") if safe_segment(room_id) => {
                let request: ProgressRequest = serde_json::from_value(payload)
                    .map_err(|e| VdfsError::invalid(format!("进度参数错误：{e}")))?;
                let file = self
                    .store
                    .load_room(room_id)
                    .await
                    .map_err(VdfsError::not_found)?;
                if !file
                    .members
                    .iter()
                    .any(|member| member.principal.id == request.principal_id)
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
                    .write_progress(room_id, &request.principal_id, &progress)
                    .await
                    .map_err(VdfsError::internal)?;
                vdfs_notify_change(PLUGIN_ID, room_id);
                json!({})
            }
            _ => return Err(VdfsError::not_found(format!("未知群聊动作：{action}"))),
        };
        Ok(VdfsActionResult {
            action: action.to_string(),
            ok: true,
            message: "操作成功".to_string(),
            data: Some(result),
        })
    }

    async fn list(&self, path: &str) -> VdfsResult<Vec<VdfsItem>> {
        if path.is_empty() {
            return Ok(self
                .store
                .list_rooms()
                .await
                .map_err(VdfsError::internal)?
                .into_iter()
                .map(|room| VdfsItem::new(room_node(&room)))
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
                VdfsItem::new(VdfsNode::dir("messages", "消息", VdfsAccess::LIST_TRAVERSE)),
                VdfsItem::new(VdfsNode::dir("members", "成员", VdfsAccess::LIST)),
                VdfsItem::new(VdfsNode::dir(
                    "participant_data",
                    "参与方扩展数据",
                    VdfsAccess::LIST_WRITE_TRAVERSE,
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
            _ => Err(VdfsError::not_found(format!("路径不存在：{path}"))),
        }
    }

    async fn stat(&self, path: &str) -> VdfsResult<VdfsNode> {
        if path.is_empty() {
            let mut node =
                VdfsNode::dir("", "群聊", VdfsAccess::LIST_WRITE_TRAVERSE).with_ext(PLUGIN_ID);
            node.new_type = Some(Box::new(
                VdfsNewType::new(PLUGIN_ID, "群聊")
                    .with_description("创建一个群聊并邀请成员")
                    .with_node_ext(PLUGIN_ID),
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
                Ok(room_node(&file.room))
            }
            [ROOT_FILE] => {
                Ok(VdfsNode::file(ROOT_FILE, "群聊快照", VdfsAccess::READ_WRITE).with_ext("json"))
            }
            ["messages"] => Ok(VdfsNode::dir("messages", "消息", VdfsAccess::LIST_TRAVERSE)),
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

    async fn read(&self, ctx: &VdfsContext, path: &str) -> VdfsResult<VdfsContent> {
        if path == ROOT_FILE {
            let snapshot = RootSnapshot {
                rooms: self.store.list_rooms().await.map_err(VdfsError::internal)?,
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
            _ => Err(VdfsError::invalid("该路径不是可读文件")),
        }
    }

    async fn write(
        &self,
        ctx: &VdfsContext,
        path: &str,
        content: &VdfsContent,
    ) -> VdfsResult<VdfsWriteResponse> {
        if path == ROOT_FILE {
            let value: Value =
                serde_json::from_slice(content.text.as_deref().unwrap_or_default().as_bytes())
                    .map_err(|e| VdfsError::invalid(format!("群聊清单不可写：{e}")))?;
            return Err(VdfsError::invalid(format!("群聊清单不可写：{value}")));
        }
        if !path.contains('/') {
            let request: CreateRoomRequest =
                serde_json::from_slice(content.text.as_deref().unwrap_or_default().as_bytes())
                    .map_err(|e| VdfsError::invalid(format!("创建群聊参数错误：{e}")))?;
            return self.create_room(ctx, path.to_string(), request).await;
        }
        let mut segments = path.split('/');
        let room_id = segments.next().unwrap_or_default();
        let rest: Vec<&str> = segments.collect();
        match rest.as_slice() {
            [ROOT_FILE] => {
                let value: Value =
                    serde_json::from_slice(content.text.as_deref().unwrap_or_default().as_bytes())
                        .map_err(|e| VdfsError::invalid(format!("群聊快照格式错误：{e}")))?;
                let title = value
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if title.is_empty() || title.chars().count() > 80 {
                    return Err(VdfsError::invalid("群聊标题必须为 1 到 80 个字符"));
                }
                let mut file = self
                    .store
                    .load_room(room_id)
                    .await
                    .map_err(VdfsError::not_found)?;
                file.room.title = title;
                self.store
                    .save_room(&file)
                    .await
                    .map_err(VdfsError::internal)?;
                vdfs_notify_change(PLUGIN_ID, path);
                Ok(VdfsWriteResponse {
                    name: None,
                    created: false,
                })
            }
            ["participant_data", rest @ ..] => {
                let created = write_file(
                    &self.store.root().join(room_id).join("participant_data"),
                    rest,
                    content,
                )
                .await?;
                vdfs_notify_change(PLUGIN_ID, path);
                Ok(VdfsWriteResponse {
                    name: None,
                    created,
                })
            }
            _ => Err(forbidden("消息与成员由群聊动作维护")),
        }
    }
}

#[async_trait]
impl VdfsProvider for ChatPlugin {
    async fn dispatch(
        &self,
        ctx: &VdfsContext,
        path: &str,
        req: VdfsRequest,
    ) -> VdfsResult<VdfsResponse> {
        let path = path.trim_matches('/');
        match req {
            VdfsRequest::List { .. } => Ok(VdfsResponse::List(self.list(path).await?)),
            VdfsRequest::Stat => Ok(VdfsResponse::Stat(self.stat(path).await?)),
            VdfsRequest::Read => Ok(VdfsResponse::Read(self.read(ctx, path).await?)),
            VdfsRequest::Write { content } => {
                let _guard = self.mutation.lock().await;
                if path.contains('/') {
                    let room_id = path.split('/').next().unwrap_or_default();
                    self.ensure_room_live(room_id).await?;
                } else if self.deleted.lock().await.contains(path) {
                    return Err(VdfsError::not_found(format!("群聊不存在：{path}")));
                }
                Ok(VdfsResponse::Write(self.write(ctx, path, &content).await?))
            }
            VdfsRequest::Delete { recursive } => {
                if !recursive {
                    return Err(VdfsError::invalid("删除群聊必须递归删除"));
                }
                if path.is_empty() || path == ROOT_FILE || !safe_segment(path) {
                    return Err(forbidden("只能删除完整群聊房间"));
                }
                let _guard = self.mutation.lock().await;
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
                if let (Some(router), Ok(host)) = (
                    self.router.as_ref().and_then(Weak::upgrade),
                    vdfs_host_ctx(ctx),
                ) {
                    for source in sources {
                        Self::spawn_notification(
                            router.clone(),
                            host.clone(),
                            source,
                            path,
                            CHAT_ROOM_DELETED,
                        );
                    }
                }
                Ok(VdfsResponse::Unit)
            }
            VdfsRequest::Mkdir => {
                let _guard = self.mutation.lock().await;
                let mut segments = path.split('/');
                let room_id = segments.next().unwrap_or_default();
                self.ensure_room_live(room_id).await?;
                let rest: Vec<&str> = segments.collect();
                if rest.first() != Some(&"participant_data") {
                    return Err(forbidden("只能创建参与方扩展目录"));
                }
                let target = self.store.root().join(room_id).join("participant_data");
                for segment in rest.iter().skip(1) {
                    if !safe_segment(segment) {
                        return Err(VdfsError::invalid("扩展目录名非法"));
                    }
                }
                let relative = rest[1..].join("/");
                tokio::fs::create_dir_all(target.join(relative))
                    .await
                    .map_err(|e| VdfsError::internal(format!("创建扩展目录失败：{e}")))?;
                vdfs_notify_change(PLUGIN_ID, path);
                Ok(VdfsResponse::Unit)
            }
            VdfsRequest::Action { action, payload } => {
                let _guard = self.mutation.lock().await;
                let response = self.action(ctx, path, &action, payload.as_ref()).await?;
                drop(_guard);
                if action == "send" {
                    self.notify_sources(ctx, path, CHAT_NOTIFY).await;
                }
                Ok(VdfsResponse::Action(response))
            }
            VdfsRequest::Watch { sink } => {
                vdfs_watch_changes(PLUGIN_ID, path, sink).await?;
                Ok(VdfsResponse::Unit)
            }
            VdfsRequest::Unwatch => {
                vdfs_unwatch_changes(PLUGIN_ID, path).await?;
                Ok(VdfsResponse::Unit)
            }
        }
    }
}

#[async_trait]
impl Plugin for ChatPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    fn get_vfs_provider(self: Arc<Self>) -> Option<Arc<dyn VdfsProvider>> {
        Some(self)
    }

    async fn route(
        self: Arc<Self>,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let path = ctx.get(PATH).unwrap_or_default();
        Err(PluginError::NotFound(format!("[chat] 未知路由：{path}")))
    }

    async fn traverse(
        self: Arc<Self>,
        _path: String,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        Ok(PluginPayload::new(&Vec::<Value>::new()))
    }
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID, ChatPlugin::build, dyn Plugin);

fn forbidden(message: &str) -> VdfsError {
    VdfsError::Forbidden(message.to_string())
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

fn room_node(room: &Room) -> VdfsNode {
    let mut node =
        VdfsNode::dir(&room.id, &room.title, VdfsAccess::LIST_TRAVERSE).with_ext("chat-room");
    node.description = room.last_message.clone();
    node.updated_at = Some(room.created_at);
    node.children = Some(4);
    node.attributes
        .insert("message_count".into(), json!(room.message_count));
    node.attributes
        .insert("last_seq".into(), json!(room.last_seq));
    node
}

fn message_node(message: &Message) -> VdfsNode {
    let mut node = VdfsNode::file(
        format!("{}.json", message.id),
        message
            .principal
            .title
            .clone()
            .unwrap_or_else(|| message.principal.id.clone()),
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
        member_key(&member.principal.id),
        member
            .principal
            .title
            .clone()
            .unwrap_or_else(|| member.principal.id.clone()),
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
