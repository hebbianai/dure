//! Exercise the oldest public reader and the last one before implied
//! capabilities. Build both the CLI and its sibling report/stop broker.
//! From the repository root, for each tag in v0.2.29 and v0.2.129:
//!
//! ```text
//! git archive <tag> hmux crates src-tauri/resources/managed-claude-hook.py | tar -x -C <dir>
//! cargo build --locked --manifest-path <dir>/hmux/Cargo.toml -p hmux-cli -p hmux-runtime
//! # Use an empty temporary directory as <home> for the test processes.
//! env CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" \
//! HOME=<home> DURE_HOME=<home>/.dure HMUX_RUNTIME_ROOT=<home>/run \
//! HMUX_OLDEST_PUBLIC_PEER=<v29-dir>/hmux/target/debug/hmux \
//! HMUX_LAST_EXPLICIT_PEER=<v129-dir>/hmux/target/debug/hmux \
//! HMUX_OLDEST_PUBLIC_PEER_HOOK=<v29-dir>/src-tauri/resources/managed-claude-hook.py \
//! HMUX_LAST_EXPLICIT_PEER_HOOK=<v129-dir>/src-tauri/resources/managed-claude-hook.py \
//!     node scripts/run-hmux-tests.mjs -- cargo test --manifest-path hmux/Cargo.toml \
//!     -p hmux-runtime --test oldest_public_peer -- --ignored
//! ```
#![cfg(unix)]

use hmux_client::{
    LocalSessionCatalog, ManagedCreateRequest, ManagedSessionCreator, ManagedSessionStopper,
    ManagedStopRequest, PermissionMode, SessionLifecycle, SessionSelector, StandaloneCreateRequest,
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

struct Peer {
    command: Command,
    state: tempfile::TempDir,
    discovery_root: PathBuf,
}

fn check_peer(variable: &str, version: &str) {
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
        .arg(path(&format!("{variable}_HOOK")))
        .env("HMUX_DISCOVERY_ROOT", &discovery_root)
        .env_remove("PEER_FENCE")
        .current_dir(state.path());
    let mut peer = Peer {
        command,
        discovery_root,
        state,
    };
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
        assert_lists_no_retired_capability(&created.session().descriptor().capabilities);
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
