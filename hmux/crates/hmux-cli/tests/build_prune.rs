#![cfg(unix)]
//! `hmux builds prune` against a real discovery root: which installed builds
//! the sessions Hmux lists keep, and what one unreadable record does.

use hmux_client::exact_local_process_generation;
use hmux_host::local_discovery::{
    ClaimLinkage, DiscoveryKey, DiscoveryRoot, ExitedManifest, HostLifetimeIdentity, LocalEndpoint,
    LocalEndpointKind, ManifestCommon, ReadyManifest, SessionClass, StartingManifest,
};
use hmux_host::local_protocol::{
    Exit, ProcessProof, ProtocolVersion, RuntimeContext, SessionFence, VersionRange,
};
use hmux_host::provider_epoch::{ExitTombstone, ProviderExitKind};
use serde_json::Value;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

enum Lifecycle {
    Starting,
    Ready,
    Exited,
}

struct Fixture {
    _temp: TempDir,
    discovery: DiscoveryRoot,
    store: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let discovery = DiscoveryRoot::create(temp.path().join("discovery")).unwrap();
        let store = temp.path().join("store");
        fs::create_dir_all(store.join("versions")).unwrap();
        Self {
            _temp: temp,
            discovery,
            store,
        }
    }

    /// A build folder shaped like the installer's, installed two hours ago so
    /// that only sessions, links and retention keep it.
    fn install(&self, build_id: &str) -> PathBuf {
        let folder = self.store.join("versions").join(build_id);
        fs::create_dir_all(folder.join("bin")).unwrap();
        fs::write(
            folder.join("install.json"),
            format!("{{\n  \"schemaVersion\": 1,\n  \"buildId\": \"{build_id}\"\n}}\n"),
        )
        .unwrap();
        fs::write(folder.join("bin/hmux"), b"cli").unwrap();
        fs::write(folder.join("bin/hmux-runtime"), b"runtime").unwrap();
        File::open(&folder)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(2 * 60 * 60))
            .unwrap();
        folder
    }

    fn link_current(&self, build_id: &str) {
        std::os::unix::fs::symlink(format!("versions/{build_id}"), self.store.join("current"))
            .unwrap();
    }

    fn publish(&self, session_id: &str, build_id: &str, host: ProcessProof, lifecycle: Lifecycle) {
        let key = DiscoveryKey::new("workspace", session_id, "runner-1", 4).unwrap();
        let session = self.discovery.session(key).unwrap();
        let common = ManifestCommon {
            launch_program: None,
            schema_version: 1,
            host_build_version: build_id.into(),
            supported_protocol: VersionRange {
                minimum: ProtocolVersion { major: 1, minor: 0 },
                maximum: ProtocolVersion { major: 1, minor: 1 },
            },
            capabilities: vec!["screen_snapshot".into()].into(),
            lifetime: HostLifetimeIdentity {
                workspace_id: "workspace".into(),
                session_id: session_id.into(),
                runner_principal: "runner".into(),
                runner_instance: "runner-1".into(),
                channel_epoch: 4,
            },
            host_instance_id: format!("host-{session_id}"),
            provider_id: "fixture".into(),
            runtime_context: RuntimeContext::default(),
            claim_linkage: ClaimLinkage {
                claim_id: None,
                kickoff_action_id: None,
            },
            host_process: host,
            created_unix_ms: 1,
            session_class: SessionClass::Managed,
            session_name: None,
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
        if matches!(lifecycle, Lifecycle::Starting) {
            return;
        }
        let ready = ReadyManifest {
            common: common.clone(),
            provider_process: ProcessProof {
                process_id: 101,
                start_marker: "provider-start".into(),
            },
            terminal_epoch: format!("terminal-{session_id}"),
            ready_output_seq: 8,
            endpoint: LocalEndpoint {
                kind: LocalEndpointKind::UnixSocket,
                address: "host.sock".into(),
            },
            capability_token: format!("token-{session_id}"),
            ready_unix_ms: 3,
        };
        session.publish_ready(&lock, ready.clone()).unwrap();
        if matches!(lifecycle, Lifecycle::Ready) {
            return;
        }
        session
            .publish_exited(
                &lock,
                ExitedManifest {
                    common,
                    tombstone: Box::new(ExitTombstone {
                        provider_conversation_identity: None,
                        fence: SessionFence {
                            workspace_id: "workspace".into(),
                            session_id: session_id.into(),
                            runner_principal: "runner".into(),
                            runner_instance: "runner-1".into(),
                            channel_epoch: 4,
                            host_instance_id: format!("host-{session_id}"),
                            terminal_epoch: ready.terminal_epoch.clone(),
                        },
                        provider_process: ready.provider_process.clone(),
                        exit: Exit {
                            final_output_seq: 8,
                            exit_code: Some(0),
                            platform_status: None,
                            reason: "provider_exit".into(),
                        },
                        exit_kind: ProviderExitKind::Normal,
                        created_unix_ms: 4,
                        failure: None,
                    }),
                    endpoint: ready.endpoint,
                    capability_token: ready.capability_token,
                    exited_unix_ms: 4,
                },
            )
            .unwrap();
    }

    fn damage_a_record(&self) {
        let key = DiscoveryKey::new("workspace", "session_damaged", "runner-1", 4).unwrap();
        let session = self.discovery.session(key).unwrap();
        let mut manifest = File::create(session.manifest_path()).unwrap();
        manifest.write_all(b"{not-json").unwrap();
    }

    fn prune(&self, arguments: &[&str]) -> Output {
        self.prune_reading(self.discovery.path(), arguments)
    }

    fn prune_reading(&self, discovery_root: &Path, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_hmux"))
            .arg("--discovery-root")
            .arg(discovery_root)
            .args(["builds", "prune", "--install-root"])
            .arg(&self.store)
            .args(arguments)
            .output()
            .unwrap()
    }
}

/// The generation of this test process: a Host that is running.
fn running_host() -> ProcessProof {
    let generation = exact_local_process_generation(std::process::id()).unwrap();
    ProcessProof {
        process_id: generation.process_id,
        start_marker: generation.start_marker,
    }
}

/// The generation of a process that ran and was reaped: a Host that is gone.
fn exited_host() -> ProcessProof {
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    let generation = exact_local_process_generation(child.id()).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    ProcessProof {
        process_id: generation.process_id,
        start_marker: generation.start_marker,
    }
}

fn report(output: Output) -> Value {
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn build_ids(values: &Value) -> Vec<&str> {
    values
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value["buildId"].as_str().unwrap())
        .collect()
}

fn reasons<'a>(report: &'a Value, build_id: &str) -> Vec<&'a str> {
    report["kept"]
        .as_array()
        .unwrap()
        .iter()
        .find(|kept| kept["buildId"] == build_id)
        .unwrap_or_else(|| panic!("{build_id} is not kept: {report}"))["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|reason| reason.as_str().unwrap())
        .collect()
}

fn leftovers(store: &Path) -> Vec<String> {
    fs::read_dir(store)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with('.'))
        .collect()
}

#[test]
fn the_sessions_hmux_lists_keep_their_builds_and_the_rest_are_removed() {
    let fixture = Fixture::new();
    let current = fixture.install("current-build");
    let starting = fixture.install("starting-build");
    let ready = fixture.install("ready-build");
    let exited = fixture.install("exited-build");
    let stale = fixture.install("stale-build");
    fixture.link_current("current-build");
    fixture.publish(
        "session_starting",
        "starting-build",
        running_host(),
        Lifecycle::Starting,
    );
    fixture.publish(
        "session_ready",
        "ready-build",
        exited_host(),
        Lifecycle::Ready,
    );
    fixture.publish(
        "session_exited",
        "exited-build",
        exited_host(),
        Lifecycle::Exited,
    );

    let preview = report(fixture.prune(&["--retain", "0", "--json"]));

    assert_eq!(preview["mode"], "dry_run");
    assert_eq!(
        build_ids(&preview["removals"]),
        ["exited-build", "stale-build"]
    );
    assert_eq!(reasons(&preview, "current-build"), ["current"]);
    assert_eq!(reasons(&preview, "starting-build"), ["live_host"]);
    assert_eq!(reasons(&preview, "ready-build"), ["durable_ready_receipt"]);
    assert!(
        exited.is_dir() && stale.is_dir(),
        "a preview removes nothing"
    );

    let applied = report(fixture.prune(&["--retain", "0", "--apply", "--json"]));

    assert_eq!(applied["mode"], "applied");
    assert_eq!(
        applied["removed"],
        serde_json::json!(["exited-build", "stale-build"])
    );
    assert!(current.is_dir() && starting.is_dir() && ready.is_dir());
    assert!(!exited.exists() && !stale.exists());
    assert_eq!(
        leftovers(&fixture.store),
        Vec::<String>::new(),
        "lock and removals are gone"
    );
}

#[test]
fn nothing_is_removed_while_a_session_record_cannot_be_read() {
    let fixture = Fixture::new();
    fixture.install("current-build");
    let stale = fixture.install("stale-build");
    fixture.link_current("current-build");
    fixture.damage_a_record();

    for arguments in [&["--retain", "0"][..], &["--retain", "0", "--apply"][..]] {
        let output = fixture.prune(arguments);
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("cannot be read"), "{stderr}");
    }
    assert!(stale.is_dir());
}

#[test]
fn a_discovery_root_behind_a_link_that_does_not_resolve_stops_the_prune() {
    let fixture = Fixture::new();
    fixture.install("current-build");
    let stale = fixture.install("stale-build");
    fixture.link_current("current-build");
    let unmounted = fixture.store.parent().unwrap().join("unmounted-home");
    std::os::unix::fs::symlink(
        fixture.store.parent().unwrap().join("no-volume"),
        &unmounted,
    )
    .unwrap();

    for root in [unmounted.clone(), unmounted.join("state/hmux-hosts")] {
        let output = fixture.prune_reading(&root, &["--retain", "0", "--apply"]);
        assert!(!output.status.success(), "{}", root.display());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("cannot be read"), "{stderr}");
    }
    assert!(stale.is_dir());

    let report = report(fixture.prune(&["--json"]));
    assert_eq!(
        report["discoveryRoots"],
        serde_json::json!([fixture.discovery.path()])
    );
}

#[test]
fn a_computer_without_a_store_has_nothing_to_prune() {
    let fixture = Fixture::new();
    fs::remove_dir_all(&fixture.store).unwrap();

    for arguments in [&["--json"][..], &["--apply", "--json"][..]] {
        let report = report(fixture.prune(arguments));
        assert_eq!(report["installedVersions"], 0);
        assert_eq!(report["removals"], serde_json::json!([]));
    }
    assert!(!fixture.store.exists(), "pruning never creates a store");
}

#[test]
fn an_apply_takes_the_mutation_lock_unless_its_caller_holds_it() {
    let fixture = Fixture::new();
    fixture.install("current-build");
    let stale = fixture.install("stale-build");
    fixture.link_current("current-build");
    let lock = fixture.store.join(".mutation-lock");

    let output = fixture.prune(&["--retain", "0", "--apply", "--lock-held"]);
    assert!(!output.status.success(), "a lock the caller does not hold");
    fs::create_dir(&lock).unwrap();
    let output = fixture.prune(&["--retain", "0", "--apply"]);
    assert!(!output.status.success(), "another install holds the lock");
    assert!(stale.is_dir());

    let output = fixture.prune(&["--retain", "0", "--apply", "--lock-held"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!stale.exists());
    assert!(lock.is_dir(), "the caller's lock stays the caller's");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Removed 1 unused Hmux build(s)"),
        "{stdout}"
    );
}
