//! 引擎定义（`engine.json`）。
//!
//! 定义只描述**怎么启动一个引擎进程**：可执行文件、引擎类型、监听地址与附加
//! 参数。模型文件与模型名不在定义里——它们是 `model` 插件在「加载模型」时
//! 随请求传入的运行时输入。同一定义因此可以先后服务多个模型文件。

use serde::{Deserialize, Serialize};

/// llama.cpp 的 `llama-server`：参数形状由本插件翻译。
pub const KIND_LLAMA_CPP: &str = "llama_cpp";
/// 自定义命令：可执行文件与附加参数原样使用，监听地址由用户自行保证。
pub const KIND_CUSTOM: &str = "custom";

fn default_true() -> bool {
    true
}
fn default_host() -> String {
    "127.0.0.1".to_string()
}
fn default_port() -> u16 {
    8090
}
fn default_kind() -> String {
    KIND_LLAMA_CPP.to_string()
}

/// 单个引擎定义。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineConfig {
    /// 条目 id（也是引擎地址末段）
    #[serde(default)]
    pub id: String,
    /// 展示名称
    #[serde(default)]
    pub name: String,
    /// 引擎类型：`llama_cpp` / `custom`
    #[serde(default = "default_kind")]
    pub kind: String,
    /// 可执行文件路径（llama.cpp 为 `llama-server`）
    #[serde(default)]
    pub executable: String,
    /// 监听地址
    #[serde(default = "default_host")]
    pub host: String,
    /// 监听端口
    #[serde(default = "default_port")]
    pub port: u16,
    /// 附加参数（按空白切分，原样追加到命令行）
    #[serde(default)]
    pub extra_args: String,
    /// 停用的定义不参与启动，也不出现在候选里
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            kind: default_kind(),
            executable: String::new(),
            host: default_host(),
            port: default_port(),
            extra_args: String::new(),
            enabled: true,
        }
    }
}

impl EngineConfig {
    /// 引擎的 OpenAI 兼容端点。`model` 的本地 provider 用这个地址作为 `api_base`。
    pub fn endpoint(&self) -> String {
        format!("http://{}:{}/v1", self.host.trim(), self.port)
    }

    /// 启动命令参数（不含 argv[0]）。
    ///
    /// `llama_cpp` 的翻译只覆盖最小必需项：`-m` / `--host` / `--port`。其余
    /// 参数（上下文长度、并行度、GPU 层数）都属于引擎自己的知识，走
    /// `extra_args` 原样追加，不在本插件里再造一套配置面。
    pub fn launch_args(&self, model_path: &str) -> Vec<String> {
        let mut args = Vec::new();
        if self.kind == KIND_LLAMA_CPP {
            let model_path = model_path.trim();
            if !model_path.is_empty() {
                args.push("-m".to_string());
                args.push(model_path.to_string());
            }
            args.push("--host".to_string());
            args.push(self.host.trim().to_string());
            args.push("--port".to_string());
            args.push(self.port.to_string());
        }
        args.extend(
            self.extra_args
                .split_whitespace()
                .map(|arg| arg.to_string()),
        );
        args
    }

    /// 启动前的必需项。`Ok` 之外的消息直接进动作回执，不静默失败。
    pub fn validate_for_start(&self, model_path: &str) -> Result<(), String> {
        if !self.enabled {
            return Err(format!("引擎「{}」已停用", self.name));
        }
        if self.executable.trim().is_empty() {
            return Err("缺少可执行文件路径".to_string());
        }
        if self.host.trim().is_empty() {
            return Err("监听地址不能为空".to_string());
        }
        if self.port == 0 {
            return Err("监听端口不能为 0".to_string());
        }
        if self.kind == KIND_LLAMA_CPP && model_path.trim().is_empty() {
            return Err("llama.cpp 引擎必须提供模型文件路径".to_string());
        }
        if !matches!(self.kind.as_str(), KIND_LLAMA_CPP | KIND_CUSTOM) {
            return Err(format!(
                "未识别的引擎类型「{}」：支持 {KIND_LLAMA_CPP} / {KIND_CUSTOM}",
                self.kind
            ));
        }
        Ok(())
    }
}

/// 磁盘原文 → 定义（路径末段是 id 权威；标题回落 id）。
pub fn config_of(id: &str, text: &str) -> Option<EngineConfig> {
    let mut value: serde_json::Value = if text.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(text).ok()?
    };
    let map = value.as_object_mut()?;
    map.insert("id".to_string(), serde_json::json!(id));
    let mut cfg = serde_json::from_value::<EngineConfig>(value).ok()?;
    if cfg.name.trim().is_empty() {
        cfg.name = id.to_string();
    }
    Some(cfg)
}

/// 规范化写盘形态：补 id/name，并拒绝自相矛盾的零端口与未知类型。
pub fn normalize(mut cfg: EngineConfig, id: &str) -> Result<serde_json::Value, String> {
    cfg.id = id.to_string();
    if cfg.name.trim().is_empty() {
        cfg.name = id.to_string();
    }
    if cfg.host.trim().is_empty() {
        cfg.host = default_host();
    }
    if cfg.port == 0 {
        return Err("监听端口不能为 0".to_string());
    }
    if !matches!(cfg.kind.as_str(), KIND_LLAMA_CPP | KIND_CUSTOM) {
        return Err(format!(
            "未识别的引擎类型「{}」：支持 {KIND_LLAMA_CPP} / {KIND_CUSTOM}",
            cfg.kind
        ));
    }
    serde_json::to_value(&cfg).map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "config.test.rs"]
mod tests;
