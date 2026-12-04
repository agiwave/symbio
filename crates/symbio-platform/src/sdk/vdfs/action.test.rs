//! `action.rs` 的单元测试：插件错误与 VDFS 域错误的双向转换。

use super::*;

#[test]
fn error_translation_roundtrip() {
    let e = VdfsError::NotFound("x".into());
    assert!(matches!(PluginError::from(e), PluginError::NotFound(_)));
    assert!(matches!(
        PluginError::from(VdfsError::NotImplemented),
        PluginError::NotImplemented
    ));
    assert!(matches!(
        plugin_error_as_vdfs(PluginError::Forbidden("f".into())),
        VdfsError::Forbidden(_)
    ));

    // Conflict 归入 ValidationError（宿主无 Conflict 变体）
    assert!(matches!(
        PluginError::from(VdfsError::Conflict("dup".into())),
        PluginError::ValidationError(_)
    ));

    // 字段级校验载荷 → 错误文案位 JSON → 可解析还原
    let payload = VdfsValidationError::new("坏").with_field("port", "越界");
    let text = match PluginError::from(VdfsError::Invalid(payload.clone())) {
        PluginError::ValidationError(t) => t,
        other => panic!("应为校验错误，实为 {other:?}"),
    };
    assert_eq!(
        plugin_error_as_vdfs(PluginError::ValidationError(text)),
        VdfsError::Invalid(payload)
    );
}
