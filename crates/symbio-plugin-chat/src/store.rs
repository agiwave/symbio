use super::model::{
    member_key, now_ms, ImageUpload, Member, Message, MessageImage, PrincipalRef, Progress, Room,
    RoomFile, RoomSnapshot,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde::{de::DeserializeOwned, Serialize};
use std::path::{Path, PathBuf};

/// 附件目录名（房间目录下）。地址 `attachments/<消息 id>-<序号>.<ext>` 的第一段。
/// 段名是跨插件共享词汇（智能体对话同一段）。
pub use symbio_plugin_api::SEG_ATTACHMENTS as ATTACHMENTS_DIR;

/// 超过这个时长仍停在 `working` 的进度视为上一轮已中断（仅读投影，见 `snapshot`）。
pub(crate) const STALE_WORKING_MS: i64 = 10 * 60 * 1000;

/// chat owner 的地址投影；仅在本插件内部使用。
pub(crate) fn room_adr(key: &str) -> String {
    symbio_plugin_api::join_addr(symbio_plugin_api::VAP_SCHEME, &format!("chat/{key}"))
}

/// 图片 MIME → 落盘扩展名。
///
/// 只影响人在目录里看文件名时的辨识度：展示用的 MIME 随消息一起存（`MessageImage.mime`），
/// 前端拼 `data:` URL 不靠扩展名猜。认不出的 MIME 一律 `.bin`。
fn image_extension(mime: &str) -> &'static str {
    match mime.to_ascii_lowercase().as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "bin",
    }
}

#[derive(Debug)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub async fn read_json<T: DeserializeOwned>(&self, path: &Path) -> Result<T, String> {
        let text = tokio::fs::read_to_string(path)
            .await
            .map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("解析 {} 失败：{e}", path.display()))
    }

    pub async fn write_json<T: Serialize>(&self, path: &Path, value: &T) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("创建 {} 失败：{e}", parent.display()))?;
        }
        let text = serde_json::to_vec_pretty(value)
            .map_err(|e| format!("序列化 {} 失败：{e}", path.display()))?;
        let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
        tokio::fs::write(&tmp, text)
            .await
            .map_err(|e| format!("写入 {} 失败：{e}", tmp.display()))?;
        tokio::fs::rename(&tmp, path)
            .await
            .map_err(|e| format!("替换 {} 失败：{e}", path.display()))
    }

    /// 全部房间（含成员）——列表节点要带成员候选，才能与详情页同一张表单。
    pub async fn list_rooms(&self) -> Result<Vec<RoomFile>, String> {
        if !self.root.exists() {
            return Ok(Vec::new());
        }
        let mut entries = tokio::fs::read_dir(&self.root)
            .await
            .map_err(|e| format!("读取群聊目录失败：{e}"))?;
        let mut rooms = Vec::new();
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| format!("读取群聊条目失败：{e}"))?
        {
            if !entry
                .file_type()
                .await
                .map_err(|e| format!("读取群聊条目类型失败：{e}"))?
                .is_dir()
            {
                continue;
            }
            let path = entry.path().join("room.json");
            if path.exists() {
                let key = entry.file_name().to_string_lossy().into_owned();
                // 单个房间文件读不出来时跳过它而不是让整个清单失败：一个残留的
                // 坏条目不该把其它房间一起挡在界面之外。
                match self.read_json::<RoomFile>(&path).await {
                    Ok(mut file) => {
                        self.hydrate(&mut file, &key);
                        rooms.push(file);
                    }
                    Err(error) => symbio_plugin_api::plugin_warn!(
                        "chat",
                        "跳过无法解析的群聊「{key}」：{error}"
                    ),
                }
            }
        }
        rooms.sort_by(|a, b| b.room.created_at.cmp(&a.room.created_at));
        Ok(rooms)
    }

    fn hydrate(&self, file: &mut RoomFile, key: &str) {
        file.storage_key = key.to_string();
        file.room.room_adr = room_adr(key);
    }

    pub async fn load_room(&self, key: &str) -> Result<RoomFile, String> {
        let mut file: RoomFile = self
            .read_json(&self.room_dir(key).join("room.json"))
            .await?;
        self.hydrate(&mut file, key);
        Ok(file)
    }

    pub async fn save_room(&self, file: &RoomFile) -> Result<(), String> {
        self.write_json(&self.room_dir(&file.storage_key).join("room.json"), file)
            .await
    }

    pub async fn create_room(
        &self,
        id: String,
        title: String,
        created_by_principal_adr: String,
        members: Vec<Member>,
    ) -> Result<RoomFile, String> {
        let created_at = now_ms();
        let storage_key = id;
        let file = RoomFile {
            storage_key: storage_key.clone(),
            room: Room {
                room_adr: String::new(),
                title,
                created_at,
                // 新房间的「最近活动」就是创建时刻；第一条消息会把它推到更晚
                updated_at: created_at,
                created_by_principal_adr,
                last_seq: 0,
                message_count: 0,
                last_message: None,
            },
            members,
        };
        self.save_room(&file).await?;
        let mut file = file;
        self.hydrate(&mut file, &storage_key);
        Ok(file)
    }

    pub async fn append_message(
        &self,
        id: &str,
        principal: PrincipalRef,
        text: String,
        uploads: Vec<ImageUpload>,
        quote: Option<String>,
        mentions: Vec<String>,
    ) -> Result<Message, String> {
        let mut file = self.load_room(id).await?;
        let messages = self.list_messages(id).await?;
        let seq = messages
            .iter()
            .map(|m| m.seq)
            .chain(std::iter::once(file.room.last_seq))
            .max()
            .unwrap_or(0)
            + 1;
        let message_id = format!("{seq:020}");
        // 图片先落盘再写消息：消息文件里只有引用，读消息的人不该等字节。
        let images = self.write_images(id, &message_id, &uploads).await?;
        let message = Message {
            id: message_id,
            seq,
            principal,
            created_at: now_ms(),
            text: text.clone(),
            images,
            quote,
            mentions,
        };
        self.write_json(&self.message_path(id, seq), &message)
            .await?;
        file.room.last_seq = seq;
        file.room.message_count += 1;
        file.room.last_message = Some(text);
        // 「最近活动」= 最后一条消息的时间：清单卡片上的相对时间读它。缺了这一格
        // 就只能退回 `created_at`，一个刚聊过的房间会被显示成「创建于几天前」。
        file.room.updated_at = message.created_at;
        self.save_room(&file).await?;
        Ok(message)
    }

    /// 把这条消息的图片写成 `attachments/<消息 id>-<序号>.<ext>`，返回引用表。
    ///
    /// 全成功才返回：一张图落盘失败就让整条消息失败，而不是留下「消息说有三张图、
    /// 目录里只有两张」的半截状态。
    async fn write_images(
        &self,
        room: &str,
        message_id: &str,
        uploads: &[ImageUpload],
    ) -> Result<Vec<MessageImage>, String> {
        if uploads.is_empty() {
            return Ok(Vec::new());
        }
        let dir = self.room_dir(room).join(ATTACHMENTS_DIR);
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| format!("创建附件目录失败：{e}"))?;
        let mut images = Vec::with_capacity(uploads.len());
        for (index, upload) in uploads.iter().enumerate() {
            let bytes = BASE64
                .decode(upload.b64.trim())
                .map_err(|e| format!("图片内容不是合法 base64：{e}"))?;
            let name = format!("{message_id}-{index}.{}", image_extension(&upload.mime));
            tokio::fs::write(dir.join(&name), &bytes)
                .await
                .map_err(|e| format!("写入附件失败：{e}"))?;
            images.push(MessageImage {
                path: format!("{ATTACHMENTS_DIR}/{name}"),
                mime: upload.mime.clone(),
                name: upload.name.clone(),
                size: bytes.len() as u64,
            });
        }
        Ok(images)
    }

    pub async fn list_messages(&self, id: &str) -> Result<Vec<Message>, String> {
        let dir = self.room_dir(id).join("messages");
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut entries = tokio::fs::read_dir(&dir)
            .await
            .map_err(|e| format!("读取消息目录失败：{e}"))?;
        let mut messages = Vec::new();
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| format!("读取消息条目失败：{e}"))?
        {
            if entry.file_name().to_string_lossy().ends_with(".json") {
                messages.push(self.read_json::<Message>(&entry.path()).await?);
            }
        }
        messages.sort_by_key(|m| m.seq);
        Ok(messages)
    }

    pub async fn snapshot(&self, id: &str) -> Result<RoomSnapshot, String> {
        let mut file = self.load_room(id).await?;
        let now = now_ms();
        for member in &mut file.members {
            member.progress = self
                .load_progress(id, &member.principal.principal_adr)
                .await?;
            // 进程重启或轮次被杀后，盘上的 working 不会有人来收尾。这里只做读投影：
            // 超时未更新的 working 展示为「上一轮已中断」，不改盘，下一次真实进度覆盖即可。
            if let Some(progress) = member.progress.as_mut() {
                if progress.status == "working"
                    && now.saturating_sub(progress.updated_at) > STALE_WORKING_MS
                {
                    progress.status = "idle".into();
                    progress.text = "上一轮已中断".into();
                }
            }
        }
        Ok(RoomSnapshot {
            room: file.room,
            members: file.members,
            messages: self.list_messages(id).await?,
        })
    }

    pub async fn write_progress(
        &self,
        room_id: &str,
        principal_adr: &str,
        progress: &Progress,
    ) -> Result<(), String> {
        self.write_json(
            &self
                .room_dir(room_id)
                .join("participant_data")
                .join(member_key(principal_adr))
                .join("progress.json"),
            progress,
        )
        .await
    }

    pub async fn load_progress(
        &self,
        room_id: &str,
        principal_adr: &str,
    ) -> Result<Option<Progress>, String> {
        let path = self
            .room_dir(room_id)
            .join("participant_data")
            .join(member_key(principal_adr))
            .join("progress.json");
        if path.exists() {
            Ok(Some(self.read_json(&path).await?))
        } else {
            Ok(None)
        }
    }

    fn participant_dir(&self, room_key: &str, principal_adr: &str) -> PathBuf {
        self.room_dir(room_key)
            .join("participant_data")
            .join(member_key(principal_adr))
    }

    fn watermark_path(&self, room_key: &str, principal_adr: &str) -> PathBuf {
        self.participant_dir(room_key, principal_adr)
            .join("agent-state.json")
    }

    pub async fn read_watermark(&self, room_key: &str, principal_adr: &str) -> Result<u64, String> {
        let path = self.watermark_path(room_key, principal_adr);
        if !path.exists() {
            return Ok(0);
        }
        let value: serde_json::Value = self.read_json(&path).await?;
        Ok(value
            .get("last_seq")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_default())
    }

    pub async fn write_watermark(
        &self,
        room_key: &str,
        principal_adr: &str,
        last_seq: u64,
    ) -> Result<(), String> {
        // 同一成员的跳过扫描与轮末完成可能先后到达；水位表示「已处理到哪里」，
        // 只能前进，不能让较慢的旧扫描把较新的完成位置写回去。
        let last_seq = last_seq.max(self.read_watermark(room_key, principal_adr).await?);
        self.write_json(
            &self.watermark_path(room_key, principal_adr),
            &serde_json::json!({ "last_seq": last_seq }),
        )
        .await
    }

    pub async fn delete_room(&self, id: &str) -> Result<Vec<Member>, String> {
        let file = self.load_room(id).await?;
        tokio::fs::remove_dir_all(self.room_dir(id))
            .await
            .map_err(|e| format!("删除群聊失败：{e}"))?;
        Ok(file.members)
    }

    fn room_dir(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    fn message_path(&self, id: &str, seq: u64) -> PathBuf {
        self.room_dir(id)
            .join("messages")
            .join(format!("{seq:020}.json"))
    }
}
