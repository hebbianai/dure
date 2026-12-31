//! The same on-disk contract on both native Hosts, without historical binaries.
#![cfg(all(debug_assertions, any(unix, windows)))]

use hmux_client::{
    ConnectionOptions, LocalAttachRole, LocalSessionCatalog, StandaloneCreateRequest,
    StandaloneSessionCreator,
};
use hmux_host::local_discovery::DiscoveryRoot;
use std::process::Command;
use std::time::Duration;

#[test]
fn extended_standalone_manifest() {
    const EXTENDED: &str = "HMUX_RUNTIME_TEST_EXTENDED_MANIFEST";
    if std::env::var_os(EXTENDED).is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "extended_standalone_manifest", "--nocapture"])
            .env(EXTENDED, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let state = tempfile::tempdir().unwrap();
    let root = state.path().join("discovery");
    let created = StandaloneSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(&root)
        .create(
            StandaloneCreateRequest::new(
                state.path().canonicalize().unwrap(),
                Some("extended".into()),
                Vec::new(),
                24,
                80,
            )
            .unwrap(),
        )
        .unwrap();
    let sessions = DiscoveryRoot::open(&root).unwrap().list_sessions().unwrap();
    let session = &sessions[0];
    let bytes = std::fs::read(session.discovery_path.join("manifest.json")).unwrap();
    let added = ["fixture_input_v2", "fixture_observation_v2"];
    let mut observer = created
        .session()
        .connect_with_options(
            ConnectionOptions::new(LocalAttachRole::Observer, None)
                .with_optional_capabilities(&added),
        )
        .unwrap();
    let selected = observer.hello_ack().selected_capabilities.clone();
    observer.detach("checked_extended_manifest").unwrap();
    created
        .session()
        .terminate_standalone(&LocalSessionCatalog::new(&root), Duration::from_secs(5))
        .unwrap();

    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let common = &value["manifest"]["common"];
    assert_eq!(common["capabilities"].as_array().unwrap().len(), 64);
    assert_eq!(common["additional_capabilities"], serde_json::json!(added));
    let descriptor = created.session().descriptor();
    assert_eq!(descriptor.capabilities.len(), 66);
    for name in added {
        assert!(session.manifest.common().lists_capability(name));
        descriptor.require_capability(name).unwrap();
        assert!(selected.iter().any(|capability| capability == name));
    }
}
