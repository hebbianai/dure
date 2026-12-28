use crate::source::provider_extension::LeftOutProviders;
use crate::source::provider_extension::backend_integration::{HOOKS_DIRECTORY, publish_hooks};
use std::collections::BTreeMap;
use std::path::Path;

#[test]
fn publish_hooks_records_provider_left_out_when_hooks_dir_is_blocked() {
    let _ = crate::backend_log::take_recorded();
    let temp = tempfile::tempdir().unwrap();
    let control_dir = temp.path();
    // A regular file where the hooks directory belongs stops creation
    // without needing root or chmod tricks.
    std::fs::write(control_dir.join(HOOKS_DIRECTORY), b"not-a-directory").unwrap();
    let mut integrations = BTreeMap::new();
    publish_hooks(
        control_dir,
        Path::new("/nonexistent/hmux"),
        &mut integrations,
        &mut LeftOutProviders::new(),
    );
    assert!(integrations.is_empty());
    let events = crate::backend_log::take_recorded();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].name(), "provider_left_out");
    assert_eq!(
        events[0].field("provider"),
        Some(&serde_json::json!("scripts"))
    );
}
