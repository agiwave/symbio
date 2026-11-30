use super::model::{
    member_key, now_ms, Member, Message, PrincipalRef, Progress, Room, RoomFile, RoomSnapshot,
};
use serde::{de::DeserializeOwned, Serialize};
use std::path::{Path, PathBuf};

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

    pub async fn list_rooms(&self) -> Result<Vec<Room>, String> {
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
                rooms.push(self.read_json::<RoomFile>(&path).await?.room);
            }
        }
        rooms.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(rooms)
    }

    pub async fn load_room(&self, id: &str) -> Result<RoomFile, String> {
        self.read_json(&self.room_dir(id).join("room.json")).await
    }

    pub async fn save_room(&self, file: &RoomFile) -> Result<(), String> {
        self.write_json(&self.room_dir(&file.room.id).join("room.json"), file)
            .await
    }

    pub async fn create_room(
        &self,
        id: String,
        title: String,
        created_by: String,
        members: Vec<Member>,
    ) -> Result<RoomFile, String> {
        let file = RoomFile {
            room: Room {
                id,
                title,
                created_at: now_ms(),
                created_by,
                last_seq: 0,
                message_count: 0,
                last_message: None,
            },
            members,
        };
        self.save_room(&file).await?;
        Ok(file)
    }

    pub async fn append_message(
        &self,
        id: &str,
        principal: PrincipalRef,
        text: String,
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
        let message = Message {
            id: format!("{seq:020}"),
            seq,
            principal,
            created_at: now_ms(),
            text: text.clone(),
        };
        self.write_json(&self.message_path(id, seq), &message)
            .await?;
        file.room.last_seq = seq;
        file.room.message_count += 1;
        file.room.last_message = Some(text);
        self.save_room(&file).await?;
        Ok(message)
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
        for member in &mut file.members {
            member.progress = self.load_progress(id, &member.principal.id).await?;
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
        principal_id: &str,
        progress: &Progress,
    ) -> Result<(), String> {
        self.write_json(
            &self
                .room_dir(room_id)
                .join("participant_data")
                .join(member_key(principal_id))
                .join("progress.json"),
            progress,
        )
        .await
    }

    pub async fn load_progress(
        &self,
        room_id: &str,
        principal_id: &str,
    ) -> Result<Option<Progress>, String> {
        let path = self
            .room_dir(room_id)
            .join("participant_data")
            .join(member_key(principal_id))
            .join("progress.json");
        if path.exists() {
            Ok(Some(self.read_json(&path).await?))
        } else {
            Ok(None)
        }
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
