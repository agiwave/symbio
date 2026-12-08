use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use symbio_plugin_api::collectors::ApprovalGrants;
use symbio_plugin_api::CapabilityRiskLevel;

use crate::grants::GrantStore;

static SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        Self(std::env::temp_dir().join(format!(
            "sandbox-grants-{label}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        )))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn grants_persist_raise_only_and_revoke_per_profile() {
    let root = TempDir::new("roundtrip");
    let sandbox = root.0.join("sandbox");
    let store = GrantStore::load(&sandbox);
    store
        .grant("default", "shell", CapabilityRiskLevel::High)
        .unwrap();
    store
        .grant("default", "shell", CapabilityRiskLevel::Low)
        .unwrap();
    store
        .grant("strict", "vdfs_read", CapabilityRiskLevel::Low)
        .unwrap();

    let reloaded = GrantStore::load(&sandbox);
    assert_eq!(
        reloaded.list("default").ceiling("shell"),
        Some(CapabilityRiskLevel::High)
    );
    assert!(reloaded.list("default").ceiling("vdfs_read").is_none());
    assert_eq!(
        reloaded.list("strict").ceiling("vdfs_read"),
        Some(CapabilityRiskLevel::Low)
    );
    assert!(reloaded.revoke("default", "shell").unwrap().is_empty());
    assert!(GrantStore::load(&sandbox).list("default").is_empty());
}

#[test]
fn corrupt_or_unsupported_grant_storage_fails_closed() {
    for content in ["{broken", r#"{"version":2,"profiles":{}}"#] {
        let root = TempDir::new("corrupt");
        let sandbox = root.0.join("sandbox");
        std::fs::create_dir_all(&sandbox).unwrap();
        std::fs::write(sandbox.join("approval-grants.json"), content).unwrap();
        let store = GrantStore::load(&sandbox);
        assert!(store.ensure_ready().is_err());
        assert!(store.list("default").is_empty());
        assert!(store
            .grant("default", "shell", CapabilityRiskLevel::High)
            .is_err());
    }
}

#[test]
fn wire_file_contains_only_profile_scoped_plain_maps() {
    let root = TempDir::new("wire");
    let sandbox = root.0.join("sandbox");
    let store = GrantStore::load(&sandbox);
    store
        .grant("default", "shell", CapabilityRiskLevel::Medium)
        .unwrap();
    let value: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(sandbox.join("approval-grants.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "version": 1,
            "profiles": {"default": {"shell": "medium"}}
        })
    );
    assert_eq!(
        ApprovalGrants::parse(r#"{"shell":"medium"}"#).ceiling("shell"),
        Some(CapabilityRiskLevel::Medium)
    );
}
