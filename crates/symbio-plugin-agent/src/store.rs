use super::model::AgentDefinition;
use serde::{de::DeserializeOwned, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::Mutex;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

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
        let path = self.root.join("agents.json");
        if !path.exists() {
            self.write_sync(&path, &vec![AgentDefinition::default_assistant()])?;
        }
        Ok(())
    }

    pub async fn list(&self) -> Result<Vec<AgentDefinition>, String> {
        let path = self.root.join("agents.json");
        if !path.exists() {
            return Ok(vec![AgentDefinition::default_assistant()]);
        }
        self.read_json(&path).await
    }

    pub async fn upsert(&self, agent: &AgentDefinition) -> Result<bool, String> {
        agent.validate()?;
        let _guard = self.mutation.lock().await;
        let mut agents = self.list().await?;
        let created = !agents.iter().any(|item| item.id == agent.id);
        if let Some(existing) = agents.iter_mut().find(|item| item.id == agent.id) {
            *existing = agent.clone();
        } else {
            agents.push(agent.clone());
        }
        agents.sort_by(|a, b| a.id.cmp(&b.id));
        self.write_json(&self.root.join("agents.json"), &agents)
            .await?;
        Ok(created)
    }

    pub async fn delete(&self, id: &str) -> Result<(), String> {
        if id == AgentDefinition::default_assistant().id {
            return Err("默认智能体不可删除".into());
        }
        let _guard = self.mutation.lock().await;
        let mut agents = self.list().await?;
        let before = agents.len();
        agents.retain(|agent| agent.id != id);
        if agents.len() == before {
            return Err(format!("智能体「{id}」不存在"));
        }
        self.write_json(&self.root.join("agents.json"), &agents)
            .await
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
