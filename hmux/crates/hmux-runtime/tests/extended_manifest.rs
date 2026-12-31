//! The same on-disk contract on both native Hosts, without historical binaries.
#![cfg(all(debug_assertions, any(unix, windows)))]

#[path = "support/manifest_peer.rs"]
mod manifest_peer;
use hmux_client::{
    ConnectionOptions, LocalAttachRole, LocalSessionCatalog, StandaloneCreateRequest,
    StandaloneSessionCreator,
};
use hmux_host::local_discovery::DiscoveryRoot;
use manifest_peer::{StopOnDrop, with_extended_manifest};
use std::time::Duration;

#[test]
fn extended_standalone_manifest() {
    with_extended_manifest("extended_standalone_manifest", check_standalone);
}

fn check_standalone() {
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
    let catalog = LocalSessionCatalog::new(&root);
    let stop = || {
        created
            .session()
            .terminate_standalone(&catalog, Duration::from_secs(5))
    };
    let mut cleanup = StopOnDrop(Some(|| {
        let _ = stop();
    }));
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
    stop().unwrap();
    cleanup.0 = None;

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
