mod declarations;
mod plugin;
mod port;
mod round;
mod schemas;
mod types;
mod typing;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_TELEGRAM: &str = "telegram";
