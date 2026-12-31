//! The runtime sidecar serves the same reclaimable discovery contracts as the CLI.

use hmux_client::{
    CatalogCensusError, CatalogCensusWorker, ExactDiscoveryWorker, ExactSessionProbeResult,
    LocalSessionCatalog, SessionSelector, inspect_local_sessions_exact_isolated,
    list_local_sessions_isolated, resolve_local_session_id_isolated,
    resolve_local_session_isolated,
};
use hmux_host::local_discovery::{
    ClaimLinkage, DiscoveryKey, DiscoveryRoot, HostLifetimeIdentity, LocalEndpoint,
    LocalEndpointKind, ManifestCommon, ManifestLimits, ReadyManifest, SessionClass,
    StartingManifest,
};
use hmux_host::local_protocol::{ProcessProof, ProtocolVersion, RuntimeContext, VersionRange};
use std::path::PathBuf;
use std::time::Duration;

fn publish_ready(root: &DiscoveryRoot, workspace_id: &str, session_id: &str) -> DiscoveryKey {
    let key = DiscoveryKey::new(workspace_id, session_id, "runner-1", 4).unwrap();
    let session = root.session(key.clone()).unwrap();
    let common = ManifestCommon {
        launch_program: None,
        schema_version: 1,
        host_build_version: "build-v1".into(),
        supported_protocol: VersionRange {
            minimum: ProtocolVersion { major: 1, minor: 0 },
            maximum: ProtocolVersion { major: 1, minor: 1 },
        },
        capabilities: Default::default(),
        lifetime: HostLifetimeIdentity {
            workspace_id: workspace_id.into(),
            session_id: session_id.into(),
            runner_principal: "runner".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: 4,
        },
        host_instance_id: format!("host-{workspace_id}"),
        provider_id: "fixture".into(),
        runtime_context: RuntimeContext::default(),
        claim_linkage: ClaimLinkage {
            claim_id: None,
            kickoff_action_id: None,
        },
        host_process: ProcessProof {
            process_id: 2_000_000_000,
            start_marker: format!("host-{workspace_id}"),
        },
        created_unix_ms: 1,
        session_class: SessionClass::Standalone,
        session_name: Some(format!("name-{workspace_id}")),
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
                    process_id: 2_000_000_001,
                    start_marker: format!("provider-{workspace_id}"),
                },
                terminal_epoch: format!("terminal-{workspace_id}"),
                ready_output_seq: 8,
                endpoint: LocalEndpoint {
                    kind: LocalEndpointKind::UnixSocket,
                    address: "host.sock".into(),
                },
                capability_token: format!("token-{workspace_id}"),
                ready_unix_ms: 3,
            },
        )
        .unwrap();
    key
}

#[test]
fn runtime_sidecar_serves_a_complete_private_census() {
    let fixture = tempfile::tempdir().unwrap();
    let discovery_root = fixture.path().join("discovery");
    DiscoveryRoot::create(&discovery_root).unwrap();
    let catalog = LocalSessionCatalog::new(discovery_root);
    let worker = CatalogCensusWorker::new(PathBuf::from(env!("CARGO_BIN_EXE_hmux-runtime")));

    let sessions = list_local_sessions_isolated(&catalog, &worker, Duration::from_secs(1))
        .expect("the staged runtime contract must return a complete empty census");

    assert!(sessions.is_empty());
}

#[test]
fn runtime_sidecar_serves_an_exact_private_lookup() {
    let fixture = tempfile::tempdir().unwrap();
    let discovery_root = fixture.path().join("discovery");
    DiscoveryRoot::create(&discovery_root).unwrap();
    let catalog = LocalSessionCatalog::new(discovery_root);
    let worker = ExactDiscoveryWorker::new(PathBuf::from(env!("CARGO_BIN_EXE_hmux-runtime")));
    let selector = SessionSelector::new("known-pane", Some("known-workspace".into()));

    let results = inspect_local_sessions_exact_isolated(
        &catalog,
        &worker,
        vec![selector.clone()],
        1,
        Duration::from_secs(1),
    )
    .expect("the staged runtime contract must accept exact lookup requests");

    assert_eq!(results, vec![ExactSessionProbeResult::NotFound(selector)]);
}

#[test]
fn exact_session_id_bypasses_an_unrelated_census_scan_overflow() {
    let fixture = tempfile::tempdir().unwrap();
    let discovery_root = fixture.path().join("discovery");
    let root = DiscoveryRoot::create(&discovery_root).unwrap();
    let target = publish_ready(&root, "workspace-a", "session-target");
    let workspace_path = root.path().join(target.relative_path().parent().unwrap());
    for index in 0..ManifestLimits::default().max_session_census_scan_entries {
        std::fs::write(workspace_path.join(format!("s_unrelated-{index}")), []).unwrap();
    }
    let catalog = LocalSessionCatalog::new(discovery_root);
    let worker = CatalogCensusWorker::new(PathBuf::from(env!("CARGO_BIN_EXE_hmux-runtime")));

    assert!(matches!(
        list_local_sessions_isolated(&catalog, &worker, Duration::from_secs(5)),
        Err(CatalogCensusError::LookupFailed { error_code })
            if error_code == "hmux_discovery_scan_limit"
    ));

    let session =
        resolve_local_session_isolated(&catalog, &worker, "session-target", Duration::from_secs(5))
            .unwrap();
    assert_eq!(session.descriptor().workspace_id, "workspace-a");
    assert_eq!(session.descriptor().session_id, "session-target");
}

#[test]
fn exact_session_id_worker_refuses_cross_workspace_ambiguity() {
    let fixture = tempfile::tempdir().unwrap();
    let discovery_root = fixture.path().join("discovery");
    let root = DiscoveryRoot::create(&discovery_root).unwrap();
    publish_ready(&root, "workspace-a", "session-duplicate");
    publish_ready(&root, "workspace-b", "session-duplicate");
    let catalog = LocalSessionCatalog::new(discovery_root);
    let worker = CatalogCensusWorker::new(PathBuf::from(env!("CARGO_BIN_EXE_hmux-runtime")));

    let error = resolve_local_session_id_isolated(
        &catalog,
        &worker,
        "session-duplicate",
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert_eq!(error.code(), "hmux_session_ambiguous");
}

/// An internal discovery worker must exit on its own if its parent dies even
/// when stdin stays open, preventing orphaned workers under PID 1 (#4912).
#[cfg(unix)]
#[test]
fn discovery_census_worker_exits_when_parent_dies() {
    use std::fs;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    fn unix_process_alive(pid: u32) -> bool {
        let Ok(raw) = i32::try_from(pid) else {
            return false;
        };
        if raw <= 0 {
            return false;
        }
        // SAFETY: signal 0 only checks process existence.
        if unsafe { libc::kill(raw, 0) } != 0 {
            return false;
        }
        #[cfg(target_os = "linux")]
        if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat"))
            && let Some(end) = stat.rfind(')')
            && stat.as_bytes().get(end + 2) == Some(&b'Z')
        {
            return false;
        }
        true
    }

    struct KillOnDrop(u32);

    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            if let Ok(raw) = i32::try_from(self.0)
                && raw > 0
            {
                // SAFETY: best-effort cleanup of fixture worker.
                unsafe {
                    libc::kill(raw, libc::SIGKILL);
                }
            }
        }
    }

    let fixture = tempfile::tempdir().unwrap();
    let pid_file = fixture.path().join("worker.pid");
    let pid_tmp = fixture.path().join("worker.pid.tmp");
    let runtime_bin = env!("CARGO_BIN_EXE_hmux-runtime");
    // Hold the write end of stdin open in the test process while the direct
    // parent (python3) spawns the worker, lets it register parent_process::exit_with,
    // and then exits without closing stdin.
    let mut parent = Command::new("python3")
        .arg("-c")
        .arg(format!(
            r#"
import os, subprocess, sys, time
child = subprocess.Popen(
    [{bin}, {subcmd}],
    stdin=0,
    stdout=subprocess.DEVNULL,
    stderr=subprocess.DEVNULL,
)
with open({tmp}, "w") as f:
    f.write(str(child.pid))
os.replace({tmp}, {pid})
# Wait until the worker has actually started its parent-process watcher thread
# before exiting, so Linux subreaper runners cannot reparent it before exit_with().
if sys.platform.startswith("linux"):
    task_dir = f"/proc/{{child.pid}}/task"
    deadline = time.monotonic() + 3.0
    while time.monotonic() < deadline:
        try:
            if len(os.listdir(task_dir)) >= 2:
                break
        except OSError:
            break
        time.sleep(0.02)
else:
    time.sleep(0.5)
os._exit(0)
"#,
            bin = serde_json::to_string(runtime_bin).unwrap(),
            subcmd = serde_json::to_string(hmux_client::CATALOG_CENSUS_WORKER_SUBCOMMAND).unwrap(),
            tmp = serde_json::to_string(&pid_tmp).unwrap(),
            pid = serde_json::to_string(&pid_file).unwrap(),
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _keep_stdin_open = parent.stdin.take().unwrap();
    let status = parent.wait().unwrap();
    assert!(status.success());

    let worker_pid: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let _guard = KillOnDrop(worker_pid);

    let deadline = Instant::now() + Duration::from_secs(5);
    while unix_process_alive(worker_pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        !unix_process_alive(worker_pid),
        "discovery worker pid {worker_pid} outlived its dead parent"
    );
}
