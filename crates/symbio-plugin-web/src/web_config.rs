use serde::{Deserialize, Serialize};

/// Web 工具配置。字段与配置文档（`PLUGIN.yml` 的表单定义）一一对应。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebConfig {
    /// 单次网络请求超时（秒）——`web_search` 读这一个值，每次调用现读
    /// （保存后立即生效，无需重载插件）。
    #[serde(default = "default_web_timeout")]
    pub web_timeout: u64,
    /// Tavily API Key
    #[serde(default)]
    pub tavily_api_key: Option<String>,
    /// Serper API Key (Google Search)
    #[serde(default)]
    pub serper_api_key: Option<String>,
    /// 搜索上游基址覆盖（⑤：三个上游地址此前全部写死，无法指向本地靶子）。
    /// **空 = 各供应商官方端点**；填了就替换三家的 scheme+host、保留各自路径
    /// （Tavily/Serper → `{base}/search`，DuckDuckGo → `{base}/html/`）——
    /// e2e 与自建代理用，改路径形状等于换供应商契约。
    #[serde(default)]
    pub search_api_base: String,
}

fn default_web_timeout() -> u64 {
    30
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            web_timeout: default_web_timeout(),
            tavily_api_key: None,
            serper_api_key: None,
            search_api_base: String::new(),
        }
    }
}
