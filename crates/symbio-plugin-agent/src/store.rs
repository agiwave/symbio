use super::model::{AgentDefinition, ConversationImage, ConversationState, ImageUpload};
use serde::{de::DeserializeOwned, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use symbio_plugin_api::chat_node::ChatNode;
use tokio::sync::Mutex;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// 智能体定义文件名（智能体目录下）。**每个智能体就是一个目录**：
/// `<插件目录>/<id>/agent.json`。没有集中清单——一份 `agents.json` 会让「一个
/// 智能体」分裂成清单里的一行与目录里的对话两份互不拥有的状态，删除 / 新建
/// 也就有了两条写路径。
pub const AGENT_FILE: &str = "agent.json";
/// 对话目录名（智能体目录下）。节点按 `NNNNNNNN.message` 顺序编号。
pub const CONVERSATION_DIR: &str = "conversation";
/// 对话状态文件名（智能体目录下）。
pub const STATE_FILE: &str = "state.json";
/// 对话里的图片目录（对话目录下）。段名是跨插件共享词汇（群聊房间同一段）。
pub use symbio_plugin_api::SEG_ATTACHMENTS as ATTACHMENTS_DIR;

/// 现在（毫秒）。时间戳只有一处来源：落盘状态与节点上的 `created_at` 必须同源。
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 图片 MIME → 落盘扩展名（只影响人看目录时的辨识度，展示用 MIME 另存）。
fn image_extension(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        _ => "bin",
    }
}

#[derive(Debug)]
pub struct Store {
    root: PathBuf,
    mutation: Mutex<()>,
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            mutation: Mutex::new(()),
        }
    }

    pub fn initialize(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.root).map_err(|e| format!("创建智能体目录失败：{e}"))
    }

    pub fn ensure_default_sync(&self) -> Result<(), String> {
        self.initialize()?;
        let agent = AgentDefinition::default_assistant();
        let path = self.agent_dir(&agent.id).join(AGENT_FILE);
        if !path.exists() {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("创建智能体目录失败：{e}"))?;
            }
            self.write_sync(&path, &agent)?;
        }
        Ok(())
    }

    /// 扫目录得到全部智能体：**目录名就是 id**，定义正文来自 `<id>/agent.json`。
    ///
    /// 没有 `agent.json` 的目录不是智能体（可能是别的东西落在那儿），跳过；
    /// 单个坏定义也跳过，不让一个坏文件把整份清单打不开。
    pub async fn list(&self) -> Result<Vec<AgentDefinition>, String> {
        let mut entries = match tokio::fs::read_dir(&self.root).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(vec![AgentDefinition::default_assistant()])
            }
            Err(error) => return Err(format!("读取智能体目录失败：{error}")),
        };
        let mut agents = Vec::new();
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| format!("遍历智能体目录失败：{e}"))?
        {
            let is_dir = entry
                .file_type()
                .await
                .map(|kind| kind.is_dir())
                .unwrap_or(false);
            if !is_dir {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            let Ok(mut agent) = self
                .read_json::<AgentDefinition>(&entry.path().join(AGENT_FILE))
                .await
            else {
                continue;
            };
            // id 是目录身份，不由文件正文决定——正文缺 id 或写错都以目录为准。
            agent.id = id;
            agents.push(agent);
        }
        agents.sort_by(|a, b| a.id.cmp(&b.id));
        if agents.is_empty() {
            agents.push(AgentDefinition::default_assistant());
        }
        Ok(agents)
    }

    pub async fn upsert(&self, agent: &AgentDefinition) -> Result<bool, String> {
        agent.validate()?;
        let _guard = self.mutation.lock().await;
        let dir = self.agent_dir(&agent.id);
        let path = dir.join(AGENT_FILE);
        let created = !path.exists();
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| format!("创建智能体目录失败：{e}"))?;
        self.write_json(&path, agent).await?;
        Ok(created)
    }

    pub async fn delete(&self, id: &str) -> Result<(), String> {
        if id == AgentDefinition::default_assistant().id {
            return Err("默认智能体不可删除".into());
        }
        let _guard = self.mutation.lock().await;
        let dir = self.agent_dir(id);
        if !dir.join(AGENT_FILE).exists() {
            return Err(format!("智能体「{id}」不存在"));
        }
        tokio::fs::remove_dir_all(&dir)
            .await
            .map_err(|e| format!("删除智能体目录失败：{e}"))
    }

    // ==================== 对话：每个智能体恰好一份 ====================
    //
    // 地址：`<插件目录>/<智能体 id>/conversation/<序号>.message`（一条 `ChatNode` 一个
    // 文件），状态在 `<智能体 id>/state.json`。**不用 session 插件的会话目录**：
    // 那是另一套生命周期（打包 / 归档 / 分支 / 子会话），而这里要的只是「这个智能体
    // 与用户的一条对话」——它随着智能体一起创建、一起删除。
    //
    // 为什么一条消息一个文件而不是一个 `messages.json`：一轮执行里节点会**多次**
    // 落盘（工具请求 / 工具返回 / 正文），单文件意味着每次都要重写全量并承担读到
    // 半截文件的风险；一节点一文件让「追加」就是「新建一个文件」，读侧按编号排序
    // 即可，也不需要任何锁来保证顺序。

    pub fn agent_dir(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    pub fn conversation_dir(&self, id: &str) -> PathBuf {
        self.agent_dir(id).join(CONVERSATION_DIR)
    }

    fn state_path(&self, id: &str) -> PathBuf {
        self.agent_dir(id).join(STATE_FILE)
    }

    /// 读状态。**没有文件不是错误**：还没聊过 / 老版本落盘 — 一律是默认状态，
    /// 列表卡片因此显示「还没聊过」而不是「读取失败」。
    pub async fn read_state(&self, id: &str) -> ConversationState {
        self.read_json::<ConversationState>(&self.state_path(id))
            .await
            .unwrap_or_default()
    }

    pub async fn write_state(&self, id: &str, state: &ConversationState) -> Result<(), String> {
        // 条目目录可能还不存在（第一次对话发生在任何节点落盘之前）：
        // 状态是第一条要落盘的东西，目录由它顺带创建。
        if let Some(parent) = self.state_path(id).parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("创建智能体目录失败：{e}"))?;
        }
        self.write_json(&self.state_path(id), state).await
    }

    /// 读改写：调用方给一个闭包，锁内完成「读 → 改 → 写」。
    ///
    /// 状态是**多个写方共用的**（发送方更新待办序号、执行方更新运行态与最新动态），
    /// 各自读改写会把对方的更新覆盖掉——一次「已回复」被并发的「正在思考」抹掉，
    /// 症状是列表上永远停在「正在思考」。
    pub async fn update_state<F>(&self, id: &str, f: F) -> Result<ConversationState, String>
    where
        F: FnOnce(&mut ConversationState),
    {
        let _guard = self.mutation.lock().await;
        let mut state = self.read_state(id).await;
        f(&mut state);
        self.write_state(id, &state).await?;
        Ok(state)
    }

    /// 分配下一个节点序号（持久化）。**分配即落盘**：崩溃后不会重号，
    /// 重号会让「按序号排序」在两个人眼里给出两种顺序。
    pub async fn reserve_index(&self, id: &str) -> Result<u64, String> {
        let state = self.update_state(id, |state| state.last_index += 1).await?;
        Ok(state.last_index)
    }

    /// 写一个节点（同序号重复写 = 更新，用于流式正文与终态回填）。
    pub async fn put_node(
        &self,
        id: &str,
        index: u64,
        node: &ChatNode,
    ) -> Result<ConversationState, String> {
        let dir = self.conversation_dir(id);
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| format!("创建对话目录失败：{e}"))?;
        let path = dir.join(format!("{index:08}.message"));
        let bytes = serde_json::to_vec(node).map_err(|e| format!("序列化对话节点失败：{e}"))?;
        tokio::fs::write(&path, bytes)
            .await
            .map_err(|e| format!("写入对话节点失败：{e}"))?;
        let summary: String = node
            .content
            .as_ref()
            .map(|content| content.to_text())
            .unwrap_or_default()
            .chars()
            .take(120)
            .collect();
        self.update_state(id, |state| {
            state.last_index = state.last_index.max(index);
            state.updated_at = now_ms();
            if !summary.trim().is_empty() {
                state.last_message = summary;
            }
        })
        .await
    }

    /// 读对话节点（按序号升序）。`limit` = 只取最近 N 条（面板不需要整段历史）。
    pub async fn read_nodes(&self, id: &str, limit: usize) -> Result<Vec<ChatNode>, String> {
        Ok(self
            .read_indexed_nodes(id, limit)
            .await?
            .into_iter()
            .map(|(_, node)| node)
            .collect())
    }

    /// 同 [`Self::read_nodes`]，但**带上落盘序号**。
    ///
    /// 目录列表要按真实文件名给条目：序号会跳号（一次分号对应多个节点时只用一个号，
    /// 或删除过节点），用「第几条」伪装成文件名，点开就是「路径不存在」。
    pub async fn read_indexed_nodes(
        &self,
        id: &str,
        limit: usize,
    ) -> Result<Vec<(u64, ChatNode)>, String> {
        let dir = self.conversation_dir(id);
        let mut entries = match tokio::fs::read_dir(&dir).await {
            Ok(entries) => entries,
            // 还没聊过：空对话，不是错误
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(format!("读取对话目录失败：{error}")),
        };
        let mut files: Vec<(u64, PathBuf)> = Vec::new();
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| format!("遍历对话目录失败：{e}"))?
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(stem) = name.strip_suffix(".message") else {
                continue;
            };
            let Ok(index) = stem.parse::<u64>() else {
                continue;
            };
            files.push((index, entry.path()));
        }
        files.sort_by_key(|(index, _)| *index);
        if limit > 0 && files.len() > limit {
            files.drain(..files.len() - limit);
        }
        let mut nodes = Vec::with_capacity(files.len());
        for (index, path) in files {
            let bytes = tokio::fs::read(&path)
                .await
                .map_err(|e| format!("读取对话节点失败：{e}"))?;
            // 坏掉的一条不该让整段对话打不开：跳过它，其余照常返回。
            if let Ok(node) = serde_json::from_slice::<ChatNode>(&bytes) {
                nodes.push((index, node));
            }
        }
        Ok(nodes)
    }

    /// 落一张图片到对话目录，返回它相对对话目录的地址（消息节点里存的是引用）。
    pub async fn write_attachment(
        &self,
        id: &str,
        index: u64,
        ordinal: usize,
        upload: &ImageUpload,
    ) -> Result<ConversationImage, String> {
        use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
        let bytes = BASE64
            .decode(upload.b64.trim())
            .map_err(|e| format!("图片内容不是合法 base64：{e}"))?;
        let dir = self.conversation_dir(id).join(ATTACHMENTS_DIR);
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| format!("创建对话附件目录失败：{e}"))?;
        let name = format!("{index:08}-{ordinal}.{}", image_extension(&upload.mime));
        tokio::fs::write(dir.join(&name), &bytes)
            .await
            .map_err(|e| format!("写入对话附件失败：{e}"))?;
        Ok(ConversationImage {
            path: format!("{ATTACHMENTS_DIR}/{name}"),
            mime: upload.mime.clone(),
            name: upload.name.clone(),
            size: bytes.len() as u64,
        })
    }

    /// 删掉整个智能体目录（定义、对话、附件、状态）。删除条目之后调用时目录
    /// 可能已被 [`Self::delete`] 移除——NotFound 视为成功。
    pub async fn delete_conversation(&self, id: &str) -> Result<(), String> {
        let dir = self.agent_dir(id);
        match tokio::fs::remove_dir_all(&dir).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("删除智能体目录失败：{error}")),
        }
    }

    async fn read_json<T: DeserializeOwned>(&self, path: &std::path::Path) -> Result<T, String> {
        let text = tokio::fs::read_to_string(path)
            .await
            .map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("解析 {} 失败：{e}", path.display()))
    }

    async fn write_json<T: Serialize>(
        &self,
        path: &std::path::Path,
        value: &T,
    ) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
        let tmp = path.with_extension(format!(
            "tmp-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        tokio::fs::write(&tmp, text)
            .await
            .map_err(|e| format!("写入 {} 失败：{e}", tmp.display()))?;
        tokio::fs::rename(&tmp, path)
            .await
            .map_err(|e| format!("替换 {} 失败：{e}", path.display()))
    }

    fn write_sync<T: Serialize>(&self, path: &std::path::Path, value: &T) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| format!("写入 {} 失败：{e}", path.display()))
    }
}
