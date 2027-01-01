#![cfg(unix)]

// The control plane's tests write their fixtures the same way.
#[path = "../../../../crates/dure-app/control-plane/src/fixture_executable.rs"]
mod fixture_executable;

use fixture_executable::write_fixture_executable;
use hmux_client::{
    ExactDiscoveryWorker, ExactSessionProbeResult, LocalSessionCatalog, ManagedCreateRequest,
    ManagedSessionCreator, ManagedSessionStopper, ManagedStopRequest, PermissionMode,
    ProviderConversationIdentitySeed, SessionHealth, SessionSelector,
    inspect_local_sessions_exact_isolated, inspect_local_sessions_exact_isolated_default,
};
use hmux_host::local_discovery::{
    ClaimLinkage, DiscoveryKey, DiscoveryRoot, HostLifetimeIdentity, LocalEndpoint,
    LocalEndpointKind, ManifestCommon, ReadyManifest, SessionClass, StartingManifest,
};
use hmux_host::local_protocol::{ProcessProof, ProtocolVersion, RuntimeContext, VersionRange};
use std::fs;
use std::io::Read;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Barrier, mpsc};
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn hmux_executable() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_hmux"))
}

fn recorded_processes(directory: &Path) -> usize {
    fs::read_dir(directory)
        .unwrap()
        .filter_map(Result::ok)
        .count()
}

fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

fn counting_hmux_worker(fixture: &TempDir) -> (ExactDiscoveryWorker, PathBuf) {
    let pid_directory = fixture.path().join("counting-worker-pids");
    fs::create_dir(&pid_directory).unwrap();
    let wrapper = fixture.path().join("counting-hmux");
    write_fixture_executable(
        &wrapper,
        format!(
            "#!/bin/sh\nset -eu\n: >{}/\"$$\"\nexec {} \"$@\"\n",
            shell_quote(&pid_directory),
            shell_quote(&hmux_executable()),
        ),
    );
    (ExactDiscoveryWorker::new(wrapper), pid_directory)
}

fn accept_within(listener: &UnixListener, timeout: Duration) -> Option<UnixStream> {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                return Some(stream);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("unexpected accept error: {error}"),
        }
    }
}

fn publish_ready_unix_session(
    discovery_path: &Path,
    workspace_id: &str,
    session_id: &str,
    socket_path: &Path,
) {
    let process_id = std::process::id();
    let root = DiscoveryRoot::create(discovery_path).unwrap();
    let session = root
        .session(DiscoveryKey::new(workspace_id, session_id, "runner-1", 1).unwrap())
        .unwrap();
    let common = ManifestCommon {
        launch_program: None,
        schema_version: 1,
        host_build_version: "test-build".into(),
        supported_protocol: VersionRange {
            minimum: ProtocolVersion { major: 1, minor: 0 },
            maximum: ProtocolVersion { major: 1, minor: 0 },
        },
        capabilities: vec!["screen_snapshot".into(), "live_output".into()].into(),
        lifetime: HostLifetimeIdentity {
            workspace_id: workspace_id.into(),
            session_id: session_id.into(),
            runner_principal: "runner".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: 1,
        },
        host_instance_id: format!("host-{session_id}"),
        provider_id: "fixture".into(),
        runtime_context: RuntimeContext::default(),
        claim_linkage: ClaimLinkage {
            claim_id: None,
            kickoff_action_id: None,
        },
        host_process: ProcessProof {
            process_id,
            start_marker: "live-test-process".into(),
        },
        created_unix_ms: 1,
        session_class: SessionClass::Standalone,
        session_name: Some(format!("fixture-{session_id}")),
        retirement_policy: None,
    };
    let lock = session.acquire_lifetime_lock().unwrap();
    session
        .publish_starting(
            &lock,
            StartingManifest {
                common: common.clone(),
                starting_unix_ms: 2,
            },
        )
        .unwrap();
    session
        .publish_ready(
            &lock,
            ReadyManifest {
                common,
                provider_process: ProcessProof {
                    process_id,
                    start_marker: "live-test-process".into(),
                },
                terminal_epoch: format!("terminal-{session_id}"),
                ready_output_seq: 1,
                endpoint: LocalEndpoint {
                    kind: LocalEndpointKind::UnixSocket,
                    address: socket_path.to_string_lossy().into_owned(),
                },
                capability_token: "fixture-token".into(),
                ready_unix_ms: 3,
            },
        )
        .unwrap();
}

#[test]
fn multi_target_isolated_lookup_spawns_one_helper_process() {
    let fixture = TempDir::new().unwrap();
    let (worker, pid_directory) = counting_hmux_worker(&fixture);
    let catalog = LocalSessionCatalog::new(fixture.path().join("missing-discovery"));
    let selectors = (0..16)
        .map(|index| SessionSelector::new(format!("session-{index}"), Some("workspace-1".into())))
        .collect::<Vec<_>>();

    let results =
        inspect_local_sessions_exact_isolated_default(&catalog, &worker, selectors.clone())
            .unwrap();

    assert_eq!(
        recorded_processes(&pid_directory),
        1,
        "a multi-target exact lookup should spawn one helper process instead of one per slice"
    );
    assert_eq!(
        results,
        selectors
            .into_iter()
            .map(ExactSessionProbeResult::NotFound)
            .collect::<Vec<_>>()
    );
}

#[test]
fn streaming_helper_probes_targets_in_parallel_inside_one_process() {
    let fixture = TempDir::new().unwrap();
    let discovery_path = fixture.path().join("discovery");
    let (worker, pid_directory) = counting_hmux_worker(&fixture);

    // Every listener blocks on a 4-way barrier after accepting its connection:
    // sequential probing inside the helper would stall at the first target
    // and time out, whereas 4 parallel threads release the barrier together.
    let barrier = Arc::new(Barrier::new(4));
    let mut servers = Vec::new();
    let mut selectors = Vec::new();
    for index in 0..4 {
        let session_id = format!("parallel-{index}");
        let socket_path = fixture.path().join(format!("p-{index}.sock"));
        let listener = UnixListener::bind(&socket_path).unwrap();
        publish_ready_unix_session(&discovery_path, "workspace-1", &session_id, &socket_path);
        selectors.push(SessionSelector::new(session_id, Some("workspace-1".into())));
        let barrier = Arc::clone(&barrier);
        servers.push(std::thread::spawn(move || {
            let stream = accept_within(&listener, Duration::from_secs(3))
                .expect("helper did not connect in parallel before timeout");
            barrier.wait();
            drop(stream);
        }));
    }

    let catalog = LocalSessionCatalog::new(discovery_path);
    let results = inspect_local_sessions_exact_isolated(
        &catalog,
        &worker,
        selectors,
        4,
        Duration::from_secs(3),
    )
    .unwrap();

    for server in servers {
        server.join().unwrap();
    }
    assert_eq!(recorded_processes(&pid_directory), 1);
    for (index, result) in results.iter().enumerate() {
        match result {
            ExactSessionProbeResult::Inspection(inspection) => {
                assert_eq!(
                    inspection.health,
                    SessionHealth::StaleTransport,
                    "target {index} should complete its parallel probe instead of timing out"
                );
            }
            other => panic!("unexpected result for target {index}: {other:?}"),
        }
    }
}

#[test]
fn streaming_helper_preserves_fast_siblings_when_one_target_stalls() {
    let fixture = TempDir::new().unwrap();
    let discovery_path = fixture.path().join("discovery");
    let (worker, pid_directory) = counting_hmux_worker(&fixture);

    let stalled_socket = fixture.path().join("stalled.sock");
    let listener = UnixListener::bind(&stalled_socket).unwrap();
    publish_ready_unix_session(&discovery_path, "workspace-1", "stalled-0", &stalled_socket);
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let stalled_server = std::thread::spawn(move || {
        if let Some(mut stream) = accept_within(&listener, Duration::from_secs(3)) {
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
            let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
            let mut buf = [0_u8; 1];
            let _ = stream.read(&mut buf);
        }
    });

    let mut selectors = vec![SessionSelector::new(
        "stalled-0",
        Some("workspace-1".into()),
    )];
    for index in 1..=4 {
        let session_id = format!("stale-{index}");
        let missing_socket = fixture.path().join(format!("unbound-{index}.sock"));
        publish_ready_unix_session(&discovery_path, "workspace-1", &session_id, &missing_socket);
        selectors.push(SessionSelector::new(session_id, Some("workspace-1".into())));
    }
    for index in 5..=7 {
        selectors.push(SessionSelector::new(
            format!("missing-{index}"),
            Some("workspace-1".into()),
        ));
    }

    let catalog = LocalSessionCatalog::new(discovery_path);
    // Keep the total budget below SESSION_PROBE_QUANTUM (500 ms) so the
    // stalled socket overruns the helper deadline while every fast sibling
    // finishes and streams its answer back before the deadline.
    let results = inspect_local_sessions_exact_isolated(
        &catalog,
        &worker,
        selectors,
        8,
        Duration::from_millis(350),
    )
    .unwrap();
    let _ = release_tx.send(());
    stalled_server.join().unwrap();

    assert_eq!(recorded_processes(&pid_directory), 1);
    let stalled_is_unprobed = match &results[0] {
        ExactSessionProbeResult::Unprobed(_) => true,
        ExactSessionProbeResult::Inspection(inspection) => {
            inspection.health == SessionHealth::Unprobed
        }
        _ => false,
    };
    assert!(
        stalled_is_unprobed,
        "stalled target should remain unprobed, got {:?}",
        results[0]
    );
    for (index, result) in results[1..=4].iter().enumerate() {
        match result {
            ExactSessionProbeResult::Inspection(inspection) => {
                assert_eq!(
                    inspection.health,
                    SessionHealth::StaleTransport,
                    "fast stale sibling {} should not be discarded by the stalled target",
                    index + 1
                );
            }
            other => panic!("unexpected result for fast stale sibling: {other:?}"),
        }
    }
    for result in &results[5..=7] {
        assert!(
            matches!(result, ExactSessionProbeResult::NotFound(_)),
            "fast missing sibling should not be discarded by the stalled target, got {result:?}"
        );
    }
}

/// A live managed Host whose launch named its provider conversation.
struct ManagedConversation {
    state: TempDir,
    runtime: PathBuf,
}

impl ManagedConversation {
    const SESSION: &'static str = "probed-conversation";
    const WORKSPACE: &'static str = "workspace-1";
    const CONVERSATION: &'static str = "conversation-1";

    fn start() -> Self {
        let runtime = hmux_executable()
            .with_file_name(format!("hmux-runtime{}", std::env::consts::EXE_SUFFIX));
        assert!(runtime.is_file(), "missing {}", runtime.display());
        let fixture = Self {
            state: TempDir::new().unwrap(),
            runtime,
        };
        ManagedSessionCreator::new(&fixture.runtime)
            .with_discovery_root(fixture.discovery_root())
            .create(
                ManagedCreateRequest::new(
                    "probe-create",
                    Self::SESSION,
                    Self::WORKSPACE,
                    "claude",
                    PermissionMode::Default,
                    fixture.state.path().canonicalize().unwrap(),
                    vec!["/bin/sh".into(), "-c".into(), "sleep 60".into()],
                    24,
                    80,
                )
                .unwrap()
                .with_conversation_identity(
                    ProviderConversationIdentitySeed::new("claude", Self::CONVERSATION).unwrap(),
                )
                .unwrap(),
            )
            .unwrap();
        fixture
    }

    fn discovery_root(&self) -> PathBuf {
        self.state.path().join("discovery")
    }

    /// What `hmux session probe-batch` prints for these sessions.
    fn probe_batch(&self, sessions: &[&str], arguments: &[&str]) -> serde_json::Value {
        let targets = sessions
            .iter()
            .map(|session| serde_json::json!({ "sessionId": session, "workspaceId": Self::WORKSPACE }))
            .collect::<Vec<_>>();
        let output = Command::new(hmux_executable())
            .arg("--discovery-root")
            .arg(self.discovery_root())
            .args([
                "--json",
                "session",
                "probe-batch",
                "--probe-budget-ms",
                "5000",
            ])
            .arg("--targets-json")
            .arg(serde_json::Value::Array(targets).to_string())
            .args(arguments)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "probe-batch failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

impl Drop for ManagedConversation {
    fn drop(&mut self) {
        let _ = ManagedSessionStopper::new(&self.runtime, self.state.path())
            .with_discovery_root(self.discovery_root())
            .stop(ManagedStopRequest::new("probe-stop", Self::SESSION, Self::WORKSPACE).unwrap());
    }
}

/// One target goes to the helper as a single lookup and several as a
/// streaming batch, so both have to carry the conversation.
#[test]
fn probe_batch_names_the_provider_conversation_its_host_reports_when_asked() {
    let fixture = ManagedConversation::start();
    for sessions in [
        &[ManagedConversation::SESSION][..],
        &[ManagedConversation::SESSION, "missing-session"][..],
    ] {
        let asked = fixture.probe_batch(sessions, &["--include-provider-conversation-identity"]);
        let probed = &asked["results"][0];
        assert_eq!(probed["status"], "healthy", "{asked}");
        let identity = &probed["providerConversationIdentity"];
        assert_eq!(
            identity["conversation_id"],
            ManagedConversation::CONVERSATION,
            "{asked}"
        );
        assert_eq!(identity["terminal_epoch"], probed["terminalEpoch"]);

        let unasked = fixture.probe_batch(sessions, &["--include-runtime-state"]);
        assert_eq!(unasked["results"][0]["status"], "healthy", "{unasked}");
        assert!(
            unasked["results"][0]
                .get("providerConversationIdentity")
                .is_none(),
            "{unasked}"
        );
    }
}
