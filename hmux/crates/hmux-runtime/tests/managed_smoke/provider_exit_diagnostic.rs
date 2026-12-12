//! A managed provider that runs another program can say how that program
//! ended: its status or signal and its last stderr lines. Hmux keeps what
//! the provider left in the file it named with the session's failure
//! (hebbianai/dure#1564).

use super::*;

/// The provider leaves a diagnostic and exits with a failure. Hmux keeps it,
/// held to its bounds, with the recorded failure. An exact read of the
/// session carries it and a catalog row leaves it out.
#[test]
fn a_failed_providers_exit_diagnostic_stays_with_its_failure() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let release = state.path().join("release");
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let diagnostic = serde_json::json!({
        "exit_code": 0,
        "signal": null,
        "stderr_tail": "\u{1b}[31mfatal\u{1b}[0m: stream closed\n",
        "stderr_truncated": false,
    })
    .to_string();
    let request = ManagedCreateRequest::new(
        "spawn_contract_exit_diagnostic",
        "agent_exit_diagnostic",
        "workspace_exit_diagnostic",
        "claude",
        PermissionMode::Default,
        &cwd,
        vec![
            "/bin/sh".into(),
            "-c".into(),
            "while [ ! -e \"$2\" ]; do sleep 0.05; done; printf '%s' \"$1\" > \"$HMUX_PROVIDER_EXIT_DIAGNOSTIC_FILE\"; exit 69".into(),
            "--".into(),
            diagnostic,
            release.to_string_lossy().into_owned(),
        ],
        24,
        80,
    )
    .unwrap();
    let created = ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(&discovery_root)
        .create(request)
        .unwrap();
    fs::write(&release, "").unwrap();
    wait_for_exited(
        &discovery_root,
        created.receipt().session_id(),
        created.receipt().workspace_id(),
    );

    let catalog = LocalSessionCatalog::new(&discovery_root);
    let selector = SessionSelector::new(
        "agent_exit_diagnostic",
        Some("workspace_exit_diagnostic".to_string()),
    );
    let failure = catalog
        .open(&selector)
        .unwrap()
        .exact_descriptor()
        .failure
        .expect("Hmux recorded the provider's failure");
    assert_eq!(failure.exit_code, Some(69));
    let kept = failure
        .provider_diagnostic
        .expect("the failure kept the provider's diagnostic");
    assert_eq!(kept.exit_code, Some(0));
    assert_eq!(kept.signal, None);
    assert_eq!(kept.stderr_tail, "fatal: stream closed");
    assert!(!kept.stderr_truncated);

    let row = catalog
        .find(&selector)
        .unwrap()
        .failure
        .expect("the catalog row names the failure");
    assert_eq!(row.correlation_id, failure.correlation_id);
    assert_eq!(row.provider_diagnostic, None);
}
