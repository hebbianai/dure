//! The oldest public `hmux` CLI (v0.2.29) still lists, observes and types into
//! the sessions this build hosts. Hosts stop listing a capability only when no
//! public peer still needs it (CONTRIBUTING.md, "Hmux capabilities"), and this
//! is the end-to-end check against the oldest one.
//!
//! It needs that build, so it is ignored by default:
//!
//! ```text
//! git archive v0.2.29 hmux crates/hebbian-process-sampler \
//!     crates/hebbian-bounded-process | tar -x -C <dir>
//! cargo build --manifest-path <dir>/hmux/Cargo.toml -p hmux-cli --bin hmux
//! HMUX_OLDEST_PUBLIC_PEER=<dir>/hmux/target/debug/hmux \
//!     cargo test -p hmux-runtime --test oldest_public_peer -- --ignored
//! ```
#![cfg(unix)]

use hmux_client::{
    LocalSessionCatalog, ManagedCreateRequest, ManagedSessionCreator, ManagedSessionStopper,
    ManagedStopRequest, PermissionMode, SessionSelector, StandaloneCreateRequest,
    StandaloneSessionCreator,
};
use hmux_host::local_protocol::RETIRED_CAPABILITIES_V1;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const OLDEST_PUBLIC_PEER_ENV: &str = "HMUX_OLDEST_PUBLIC_PEER";

fn oldest_public_hmux(discovery_root: &Path, args: &[&str]) -> String {
    let executable = std::env::var_os(OLDEST_PUBLIC_PEER_ENV).unwrap_or_else(|| {
        panic!("set {OLDEST_PUBLIC_PEER_ENV} to an hmux CLI built from v0.2.29")
    });
    let output = Command::new(PathBuf::from(executable))
        .arg("--discovery-root")
        .arg(discovery_root)
        .args(args)
        .env_remove("HMUX_DISCOVERY_ROOT")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "the oldest public hmux failed `{}`: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The check proves nothing if the variable names a newer build.
fn assert_is_the_oldest_public_hmux(discovery_root: &Path) {
    let version = oldest_public_hmux(discovery_root, &["--version"]);
    assert_eq!(
        version.trim(),
        "hmux 0.2.29",
        "{OLDEST_PUBLIC_PEER_ENV} must name v0.2.29"
    );
}

fn wait_for_output(discovery_root: &Path, args: &[&str], expected: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let output = oldest_public_hmux(discovery_root, args);
        if output.contains(expected) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "`hmux {}` never showed {expected:?}; last output:\n{output}",
            args.join(" ")
        );
        std::thread::sleep(Duration::from_millis(50));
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

#[test]
#[ignore = "needs HMUX_OLDEST_PUBLIC_PEER: an hmux CLI built from v0.2.29"]
fn the_oldest_public_hmux_lists_observes_and_types_into_a_standalone_session() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let created = StandaloneSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(&discovery_root)
        .create(
            StandaloneCreateRequest::new(
                state.path().canonicalize().unwrap(),
                Some("oldest-peer".into()),
                vec!["/bin/sh".into()],
                24,
                80,
            )
            .unwrap(),
        )
        .unwrap();
    assert_lists_no_retired_capability(&created.session().descriptor().capabilities);
    assert_is_the_oldest_public_hmux(&discovery_root);

    assert!(oldest_public_hmux(&discovery_root, &["--json", "ls"]).contains("oldest-peer"));
    // Typing needs a controller attach; the screen is read by an observer.
    // The shell prints 42peer only if the keys arrived and ran.
    oldest_public_hmux(
        &discovery_root,
        &[
            "send-keys",
            "-t",
            "oldest-peer",
            "echo $((6*7))peer",
            "Enter",
        ],
    );
    wait_for_output(&discovery_root, &["screen", "oldest-peer"], "42peer");

    created
        .session()
        .terminate_standalone(
            &LocalSessionCatalog::new(&discovery_root),
            Duration::from_secs(3),
        )
        .unwrap();
}

#[test]
#[ignore = "needs HMUX_OLDEST_PUBLIC_PEER: an hmux CLI built from v0.2.29"]
fn the_oldest_public_hmux_lists_and_observes_a_managed_session() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let cwd = state.path().canonicalize().unwrap();
    let session_id = "oldest-peer-managed";
    let workspace_id = "oldest-peer-workspace";
    let created = ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(&discovery_root)
        .create(
            ManagedCreateRequest::new(
                "oldest-peer-create",
                session_id,
                workspace_id,
                "fixture-provider",
                PermissionMode::Default,
                &cwd,
                vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    "echo managed-$((6*7)); exec cat".into(),
                ],
                24,
                80,
            )
            .unwrap(),
        )
        .unwrap();
    assert_lists_no_retired_capability(&created.session().descriptor().capabilities);
    assert_is_the_oldest_public_hmux(&discovery_root);

    assert!(oldest_public_hmux(&discovery_root, &["--json", "ls"]).contains(session_id));
    wait_for_output(
        &discovery_root,
        &["read", session_id, "--workspace", workspace_id],
        "managed-42",
    );

    let descriptor = LocalSessionCatalog::new(&discovery_root)
        .find(&SessionSelector::new(
            session_id,
            Some(workspace_id.to_string()),
        ))
        .unwrap();
    let request = ManagedStopRequest::new("oldest-peer-stop", session_id, workspace_id)
        .unwrap()
        .with_expected_fence(
            descriptor.runner_principal,
            descriptor.runner_instance,
            descriptor.channel_epoch.parse::<u64>().unwrap(),
            descriptor.host_instance_id,
            descriptor.terminal_epoch,
        )
        .unwrap();
    ManagedSessionStopper::new(env!("CARGO_BIN_EXE_hmux-runtime"), &cwd)
        .with_discovery_root(&discovery_root)
        .stop(request)
        .unwrap();
}
