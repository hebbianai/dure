//! Exercise the oldest public reader and the last one before implied
//! capabilities. Build both the CLI and its sibling report/stop broker.
//! From the repository root, for v0.2.29, v0.2.128, v0.2.129 and v0.2.130:
//!
//! ```text
//! git archive <tag> hmux crates src-tauri/resources/managed-claude-hook.py | tar -x -C <dir>
//! cargo build --locked --manifest-path <dir>/hmux/Cargo.toml -p hmux-cli -p hmux-runtime
//! # Use an empty temporary directory as <home> for the test processes.
//! env CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" \
//! HOME=<home> DURE_HOME=<home>/.dure HMUX_RUNTIME_ROOT=<home>/run \
//! HMUX_OLDEST_PUBLIC_PEER=<v29-dir>/hmux/target/debug/hmux \
//! HMUX_LAST_64_PEER=<v128-dir>/hmux/target/debug/hmux \
//! HMUX_IMPLIED_PEER=<v130-dir>/hmux/target/debug/hmux \
//! HMUX_LAST_EXPLICIT_PEER=<v129-dir>/hmux/target/debug/hmux \
//! HMUX_OLDEST_PUBLIC_PEER_HOOK=<v29-dir>/src-tauri/resources/managed-claude-hook.py \
//! HMUX_LAST_EXPLICIT_PEER_HOOK=<v129-dir>/src-tauri/resources/managed-claude-hook.py \
//!     node scripts/run-hmux-tests.mjs -- cargo test --manifest-path hmux/Cargo.toml \
//!     -p hmux-runtime --test oldest_public_peer -- --ignored
//! ```
#![cfg(unix)]

use hmux_client::{
    ClientError, LocalSessionCatalog, LocalSessionObserver, ManagedCreateRequest,
    ManagedSessionCreator, ManagedSessionStopper, ManagedStopRequest, ObserverAttachOptions,
    PermissionMode, SessionDescriptor, SessionLifecycle, SessionSelector, StandaloneCreateRequest,
    StandaloneSessionCreator,
};
use hmux_host::local_protocol::RETIRED_CAPABILITIES_V1;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

const RUNTIME: &str = env!("CARGO_BIN_EXE_hmux-runtime");

#[test]
#[ignore = "needs HMUX_OLDEST_PUBLIC_PEER and its sibling runtime from v0.2.29"]
fn oldest_public_peer() {
    check_peer("HMUX_OLDEST_PUBLIC_PEER", "0.2.29");
}

#[test]
#[ignore = "needs HMUX_LAST_EXPLICIT_PEER and its sibling runtime from v0.2.129"]
fn last_peer_before_implied_capabilities() {
    check_peer("HMUX_LAST_EXPLICIT_PEER", "0.2.129");
}

/// The oldest reader, both sides of the 64-name cutoff and the first
/// release that understands implied capabilities.
#[test]
#[ignore = "needs all four tagged CLIs and their sibling runtimes"]
fn extended_manifests() {
    const EXTENDED: &str = "HMUX_RUNTIME_TEST_EXTENDED_MANIFEST";
    if std::env::var_os(EXTENDED).is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "extended_manifests", "--nocapture"])
            .env(EXTENDED, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    for (variable, version) in [
        ("HMUX_OLDEST_PUBLIC_PEER", "0.2.29"),
        ("HMUX_LAST_64_PEER", "0.2.128"),
        ("HMUX_LAST_EXPLICIT_PEER", "0.2.129"),
        ("HMUX_IMPLIED_PEER", "0.2.130"),
    ] {
        eprintln!("extended manifest with v{version}");
        let mut peer = peer(variable, version);
        peer.standalone();
        peer.managed("fixture");
    }
}

struct Peer {
    command: Command,
    state: tempfile::TempDir,
    discovery_root: PathBuf,
}

fn peer(variable: &str, version: &str) -> Peer {
    let path = |key: &str| {
        PathBuf::from(std::env::var_os(key).unwrap_or_else(|| panic!("set {key} for v{version}")))
            .canonicalize()
            .unwrap()
    };
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let mut command = Command::new("python3");
    command
        .args(["-I", "-B", "-c", include_str!("oldest_public_peer.py")])
        .arg(version)
        .arg(path(variable))
        .env("HMUX_DISCOVERY_ROOT", &discovery_root)
        .env_remove("PEER_FENCE")
        .current_dir(state.path());
    Peer {
        command,
        discovery_root,
        state,
    }
}

fn check_peer(variable: &str, version: &str) {
    let mut peer = peer(variable, version);
    let hook = PathBuf::from(std::env::var_os(format!("{variable}_HOOK")).unwrap());
    peer.command.arg(hook.canonicalize().unwrap());
    peer.standalone();
    for provider in ["claude", "codex"] {
        peer.managed(provider);
    }
}

impl Peer {
    fn standalone(&mut self) {
        let created = StandaloneSessionCreator::new(RUNTIME)
            .with_discovery_root(&self.discovery_root)
            .create(
                StandaloneCreateRequest::new(
                    self.state.path().canonicalize().unwrap(),
                    Some("oldest-peer".into()),
                    vec!["/bin/sh".into()],
                    24,
                    80,
                )
                .unwrap(),
            )
            .unwrap();
        let mut cleanup = StopOnDrop(Some(|| {
            let _ = created.session().terminate_standalone(
                &LocalSessionCatalog::new(&self.discovery_root),
                Duration::from_secs(3),
            );
        }));
        let descriptor = created.session().descriptor();
        assert_lists_no_retired_capability(&descriptor.capabilities);
        // The desktop's direct reader must still find and open this Host.
        let catalog = LocalSessionCatalog::new(&self.discovery_root);
        let listed = catalog.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].capabilities, descriptor.capabilities);
        let selector = SessionSelector::new(
            &descriptor.session_id,
            Some(descriptor.workspace_id.clone()),
        );
        let opened = catalog.open(&selector).unwrap();
        let observer =
            LocalSessionObserver::connect(&catalog, &selector, ObserverAttachOptions::default())
                .unwrap();
        let snapshot = &observer.attachment().initial_snapshot;
        assert_eq!(snapshot.terminal_epoch, opened.descriptor().terminal_epoch);
        assert_eq!((snapshot.rows, snapshot.columns), (24, 80));
        observer.detach().unwrap();
        assert!(self.command.status().unwrap().success());
        cleanup.0 = None;
    }

    fn managed(&mut self, provider: &str) {
        let cwd = self.state.path().canonicalize().unwrap();
        let session = &format!("peer-{provider}");
        let workspace = "oldest-peer-workspace";
        let created = ManagedSessionCreator::new(RUNTIME)
            .with_discovery_root(&self.discovery_root)
            .create(
                ManagedCreateRequest::new(
                    format!("create-{provider}"),
                    session,
                    workspace,
                    provider,
                    PermissionMode::Default,
                    &cwd,
                    vec!["/bin/sh".into()],
                    24,
                    80,
                )
                .unwrap(),
            )
            .unwrap();
        let descriptor = created.session().descriptor();
        let fence = descriptor.fence().unwrap();
        let mut cleanup = StopOnDrop(Some(|| {
            let request = ManagedStopRequest::new(format!("stop-{provider}"), session, workspace)
                .unwrap()
                .with_expected_fence(
                    &fence.runner_principal,
                    &fence.runner_instance,
                    fence.channel_epoch,
                    &fence.host_instance_id,
                    &fence.terminal_epoch,
                )
                .unwrap();
            let _ = ManagedSessionStopper::new(RUNTIME, &cwd)
                .with_discovery_root(&self.discovery_root)
                .stop(request);
        }));
        assert_lists_no_retired_capability(&descriptor.capabilities);
        let expected = serde_json::to_string(&fence).unwrap();
        let status = self
            .command
            .env("PEER_PROVIDER", provider)
            .env("PEER_FENCE", expected)
            .status()
            .unwrap();
        assert!(status.success(), "{provider} failed: {status}");
        let stopped = LocalSessionCatalog::new(&self.discovery_root)
            .find(&SessionSelector::new(session, Some(workspace.to_string())))
            .unwrap();
        assert_eq!(stopped.lifecycle, SessionLifecycle::Exited);
        cleanup.0 = None;
        if provider == "fixture" {
            let forwarded = std::fs::read(self.state.path().join("listing.json")).unwrap();
            let rows: Vec<SessionDescriptor> = serde_json::from_slice(&forwarded).unwrap();
            let [remote] = rows.as_slice() else {
                panic!("expected one session")
            };
            assert_eq!(remote.fence().unwrap(), fence);
            assert_eq!(descriptor.capabilities.len(), 66);
            assert_eq!(remote.capabilities, descriptor.capabilities[..64]);
            for name in ["fixture_input_v2", "fixture_observation_v2"] {
                descriptor.require_capability(name).unwrap();
                stopped.require_capability(name).unwrap();
                assert!(matches!(
                    remote.require_capability(name),
                    Err(ClientError::MissingCapability { capability }) if capability == name
                ));
            }
        }
    }
}

/// Stop the session with the current client if the peer check failed.
struct StopOnDrop<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Drop for StopOnDrop<F> {
    fn drop(&mut self) {
        if let Some(stop) = self.0.take() {
            stop();
        }
    }
}

fn assert_lists_no_retired_capability(capabilities: &[String]) {
    for retired in RETIRED_CAPABILITIES_V1 {
        assert!(
            !capabilities.iter().any(|capability| capability == retired),
            "this build's Host still lists the retired capability {retired}"
        );
    }
}
