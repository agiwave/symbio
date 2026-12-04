use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use symbio_plugin_api::hooks::HookOutput;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookConfigEntry {
    pub name: String,
    pub hook_type: HookType,
    pub command: Option<String>,
    pub url: Option<String>,
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HookType {
    Command,
    Http,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookRegistration {
    pub event: String,
    pub hooks: Vec<HookConfigEntry>,
}

impl symbio_plugin_api::ActionRequest for HookRegistration {
    /// 注册分支没有线上调用方（名单只由本插件在装配时写入内存注册表），
    /// 键名只为过 ctx 机制的类型闸。
    const ACTION_KEY: &'static str = "hook.register";
}

#[derive(Debug, Clone)]
pub struct HookExecutionResult {
    pub success: bool,
    pub output: HookOutput,
    pub error: Option<String>,
}

pub struct HookRegistry {
    hooks: HashMap<String, Vec<HookConfigEntry>>,
}

impl HookRegistry {
    pub fn new() -> Self {
        Self {
            hooks: HashMap::new(),
        }
    }

    pub async fn register(&mut self, reg: &HookRegistration) {
        self.hooks.insert(reg.event.clone(), reg.hooks.clone());
    }

    pub async fn get_hooks(&self, event: &str) -> Vec<HookConfigEntry> {
        self.hooks.get(event).cloned().unwrap_or_default()
    }

    pub async fn list_hooks(&self) -> HashMap<String, Vec<HookConfigEntry>> {
        self.hooks.clone()
    }

    /// 停用时清空注册态：
    /// 注册只活在内存里，插件被停用后不应再有一份「看起来还在」的 hooks 名单。
    pub async fn clear(&mut self) {
        self.hooks.clear();
    }
}

impl Default for HookRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "registry.test.rs"]
mod tests;
