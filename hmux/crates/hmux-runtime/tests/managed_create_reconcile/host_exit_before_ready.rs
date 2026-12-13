//! A Host that exits before it is Ready can never finish its target, so the
//! launch answers then. It does not wait for a Ready nobody can publish.

use super::*;

/// How long a launch waits for a Host that still runs. A launch that waited
/// for an exited one takes at least this long.
const HOST_READY_TIMEOUT: Duration = Duration::from_secs(20);

#[test]
fn a_launch_whose_host_exited_answers_at_once_and_can_be_tried_again() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let request = ManagedCreateRequest::new(
        "host-exit-create",
        "host-exit-session",
        "host-exit-workspace",
        "fixture",
        PermissionMode::Default,
        &cwd,
        vec!["/nonexistent/provider".into()],
        24,
        80,
    )
    .unwrap();
    let creator = ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(&discovery_root);

    // The second try finds what the first one left behind.
    for attempt in ["first", "second"] {
        let started = Instant::now();
        let failure = creator
            .create_with_disposition(request.clone())
            .expect_err("a provider that does not exist cannot start");
        let elapsed = started.elapsed();
        assert_eq!(
            failure.disposition(),
            ManagedCreateFailureDisposition::Retryable,
            "{failure}"
        );
        assert!(
            failure
                .to_string()
                .contains("managed session did not become ready in time"),
            "{failure}"
        );
        assert!(
            elapsed < HOST_READY_TIMEOUT,
            "the {attempt} launch waited {elapsed:?} for a Host that had exited: {failure}"
        );
    }
}
