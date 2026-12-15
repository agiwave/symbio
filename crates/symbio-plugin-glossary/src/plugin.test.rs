//! 插件身份与工具元数据的判据（已迁为资源面）。

use super::GlossaryPlugin;
use crate::PLUGIN_ID_GLOSSARY;
use symbio_plugin_api::VdfsAccess;

#[test]
fn the_plugin_identity_comes_from_the_manifest() {
    let meta = GlossaryPlugin::metadata();
    assert_eq!(meta.id, PLUGIN_ID_GLOSSARY);
    assert_eq!(meta.name, "术语表");
    assert_eq!(meta.root_access, VdfsAccess::LIST_TRAVERSE);
}
