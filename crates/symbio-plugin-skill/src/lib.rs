mod contributor;
mod decl;
mod detail;
mod loader;
mod plugin;
mod skill_response;
mod skill_tool;
mod types;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_SKILL: &str = "skill";
