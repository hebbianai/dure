//! Why a session ended, on the gateway's listing: a real managed Host whose
//! provider exits on its own, listed by the real gateway binary.

use super::*;
use hmux_client::{ManagedCreateRequest, ManagedSessionCreator, PermissionMode};

/// The listing a current client asks for carries the Host's record of the
/// exit, cut to what a client reads; the listing an older client asks for
/// keeps the exact shape it parses.
#[test]
fn the_failure_listing_says_why_a_managed_provider_exited() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let created = ManagedSessionCreator::new(runtime_executable())
        .with_discovery_root(&discovery_root)
        .create(
            ManagedCreateRequest::new(
                "failure-create",
                "failure-session",
                "failure-workspace",
                "claude",
                PermissionMode::Default,
                &cwd,
                vec!["/bin/sh".into(), "-c".into(), "sleep 1; exit 7".into()],
                24,
                80,
            )
            .unwrap(),
        )
        .unwrap();
    let created = created.session().descriptor().clone();
    let catalog = LocalSessionCatalog::new(&discovery_root);
    let selector = SessionSelector::new(&created.session_id, Some(created.workspace_id.clone()));
    let deadline = Instant::now() + FRAME_TIMEOUT;
    let exited = loop {
        let descriptor = catalog.find(&selector).unwrap();
        if descriptor.lifecycle == SessionLifecycle::Exited {
            break descriptor;
        }
        assert!(Instant::now() < deadline, "the provider did not exit");
        thread::sleep(Duration::from_millis(20));
    };
    let recorded = exited
        .failure
        .expect("the Host recorded the provider's own exit");

    let current = gateway_request(
        &discovery_root,
        serde_json::json!({
            "gateway_request_version": hmux_ssh_transport::FAILURE_LISTING_REQUEST_VERSION,
            "request": "list_sessions",
        }),
    );
    assert_eq!(current["gateway_catalog_version"], 5);
    assert_eq!(current["session"]["session_id"], "failure-session");
    assert_eq!(current["session"]["lifecycle"], "exited");
    assert_eq!(
        current["session"]["failure"],
        serde_json::json!({
            "code": "provider_exited_before_conversation_identity",
            "terminal_epoch": created.terminal_epoch,
            "occurred_unix_ms": recorded.occurred_unix_ms,
        })
    );
    // The client's own reader takes the session as the gateway wrote it.
    let session = serde_json::from_value::<hmux_ssh_transport::RemoteCatalogSession>(
        current["session"].clone(),
    )
    .unwrap();
    assert_eq!(
        session.failure.map(|failure| failure.code).as_deref(),
        Some("provider_exited_before_conversation_identity")
    );

    let older = gateway_request(
        &discovery_root,
        serde_json::json!({ "gateway_request_version": 6, "request": "list_sessions" }),
    );
    assert_eq!(older["gateway_catalog_version"], 4);
    assert_eq!(older["session"]["lifecycle"], "exited");
    assert!(
        older["session"].get("failure").is_none(),
        "catalog v4 readers deny unknown fields: {older}"
    );
}
