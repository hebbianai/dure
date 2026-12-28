use crate::backend_log;
use crate::backend_log::event::{HelperEnd, HelperStage, SystemCode, chat_helper_gone};
use crate::source::claude_sdk_host_supervisor::*;
use hmux_client::{ProcessDescriptor, exact_local_process_generation};
use serde_json::{Value, json};
#[cfg(target_os = "linux")]
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::ops::{Deref, DerefMut};
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

/// The POSIX shell as the exact regular file the supervisor accepts as its
/// interpreter. Debian and Ubuntu ship `/bin/sh` as a symlink to `dash`,
/// and the supervisor rejects a symlinked interpreter by contract.
fn exact_shell() -> PathBuf {
    dunce::canonicalize("/bin/sh").unwrap()
}

struct SupervisorGuard {
    generation: String,
    supervisor: ClaudeSdkHostSupervisor,
}

impl Deref for SupervisorGuard {
    type Target = ClaudeSdkHostSupervisor;

    fn deref(&self) -> &Self::Target {
        &self.supervisor
    }
}

impl DerefMut for SupervisorGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.supervisor
    }
}

impl Drop for SupervisorGuard {
    fn drop(&mut self) {
        let _ = self.supervisor.abort_generation(&self.generation);
    }
}

#[test]
fn names_the_claude_code_version_of_the_sdk_beside_its_entrypoint() {
    let state_root = tempfile::tempdir().unwrap();
    fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let runtime_root = tempfile::tempdir().unwrap();
    fs::set_permissions(runtime_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let entrypoint = runtime_root.path().join("shared-sdk-host-entrypoint.mjs");
    fs::write(&entrypoint, "").unwrap();
    fs::set_permissions(&entrypoint, fs::Permissions::from_mode(0o600)).unwrap();
    let configuration = ClaudeSdkHostSupervisorConfiguration::new(
        exact_shell(),
        &entrypoint,
        state_root.path(),
        runtime_root.path(),
        "host-version-1",
        Vec::new(),
    )
    .unwrap();
    assert_eq!(configuration.pinned_claude_code_version(), None);

    let manifest = runtime_root.path().join(SDK_MANIFEST);
    fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    fs::write(
        &manifest,
        json!({"version": "0.3.337", "claudeCodeVersion": "2.1.337"}).to_string(),
    )
    .unwrap();
    assert_eq!(
        configuration.pinned_claude_code_version().as_deref(),
        Some("2.1.337")
    );

    fs::write(&manifest, json!({"version": "0.3.337"}).to_string()).unwrap();
    assert_eq!(configuration.pinned_claude_code_version(), None);
}

#[test]
fn rejects_unsafe_state_root_before_start() {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o750)).unwrap();
    let current_executable = std::env::current_exe().unwrap();
    let error = ClaudeSdkHostSupervisorConfiguration::new(
        &current_executable,
        &current_executable,
        root.path(),
        root.path(),
        "host-test-1",
        Vec::new(),
    )
    .unwrap_err();
    assert_eq!(error.reason(), "state_root_unsafe");
}

#[test]
fn rejects_unsafe_runtime_root_before_start() {
    let state_root = tempfile::tempdir().unwrap();
    fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let runtime_root = tempfile::tempdir().unwrap();
    fs::set_permissions(runtime_root.path(), fs::Permissions::from_mode(0o750)).unwrap();
    let current_executable = std::env::current_exe().unwrap();
    let error = ClaudeSdkHostSupervisorConfiguration::new(
        &current_executable,
        &current_executable,
        state_root.path(),
        runtime_root.path(),
        "host-test-1",
        Vec::new(),
    )
    .unwrap_err();
    assert_eq!(error.reason(), "runtime_root_unsafe");
}

#[cfg(target_os = "linux")]
#[test]
fn rejects_non_utf8_runtime_root_before_allocating_host_state() {
    let state_root = tempfile::tempdir().unwrap();
    fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let runtime_parent = tempfile::tempdir().unwrap();
    let runtime_root = runtime_parent.path().join(OsString::from_vec(vec![0xff]));
    fs::create_dir(&runtime_root).unwrap();
    fs::set_permissions(&runtime_root, fs::Permissions::from_mode(0o700)).unwrap();
    let current_executable = std::env::current_exe().unwrap();
    let error = ClaudeSdkHostSupervisorConfiguration::new(
        &current_executable,
        &current_executable,
        state_root.path(),
        &runtime_root,
        "host-test-1",
        Vec::new(),
    )
    .unwrap_err();
    assert_eq!(error.reason(), "runtime_root_unsafe");
    assert!(fs::read_dir(state_root.path()).unwrap().next().is_none());
}

/// Red-first contract for the respawn cooldown: a failed spawn latches
/// Failed only for the cooldown window - afterwards the next caller
/// attempts a fresh spawn instead of returning host_exited forever
/// (a permanent latch once turned one bad spawn into a day-long global
/// chat outage, 2026-08-31).
#[test]
fn failed_spawn_cools_down_then_respawns_instead_of_wedging_forever() {
    let state_root = tempfile::tempdir().unwrap();
    fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let runtime_root = tempfile::tempdir().unwrap();
    fs::set_permissions(runtime_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let configuration = ClaudeSdkHostSupervisorConfiguration::new(
        Path::new("/usr/bin/true"),
        std::env::current_exe().unwrap(),
        state_root.path(),
        runtime_root.path(),
        "host-cooldown-1",
        Vec::new(),
    )
    .unwrap();
    let mut supervisor = ClaudeSdkHostSupervisor::new(configuration);
    // A window no scheduler delay can outlast, so the latch is observed
    // deterministically. A 50 ms window let a loaded CI runner reach the
    // second call after it had already closed (#257).
    supervisor.respawn_cooldown = Duration::from_secs(3600);

    let first = supervisor.ensure_started().unwrap_err();
    assert_ne!(first.reason(), "host_exited");

    // Inside the cooldown the latch answers instantly - and still says
    // why. Only the first caller in each window used to learn the cause;
    // every other one got a bare host_exited, which is how a
    // capability-boundary crash looked causeless for a day (2026-08-31).
    let latched = supervisor.ensure_started().unwrap_err();
    assert_eq!(latched.reason(), "host_exited");
    assert!(
        latched
            .detail()
            .is_some_and(|detail| detail.contains(first.reason())),
        "latched error must replay the failure it absorbed, got {:?}",
        latched.detail()
    );

    // After the cooldown the next caller really respawns - the error is
    // the spawn failure again, never the latch. Shortening the window
    // stands in for waiting it out: the failure is already older than it.
    supervisor.respawn_cooldown = Duration::from_millis(1);
    thread::sleep(Duration::from_millis(2));
    let respawned = supervisor.ensure_started().unwrap_err();
    assert_ne!(respawned.reason(), "host_exited");
    assert_eq!(respawned.reason(), first.reason());
}

/// Red-first contract for the host's lexical capability boundary: the
/// argv must name `--capability-file` and `--endpoint` under one string
/// dirname even when the address root is a symlink alias of the state
/// root. The host compares `path.dirname` without resolving symlinks, so
/// a durable-path capability beside an aliased endpoint dies instantly
/// with capability_boundary_mismatch — the root cause of the 2026-08-31
/// all-day Claude spawn outage (introduced by the socket-path bounding).
#[test]
fn host_argv_names_capability_and_endpoint_under_one_lexical_parent() {
    let state_root = tempfile::tempdir().unwrap();
    fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let runtime_root = tempfile::tempdir().unwrap();
    fs::set_permissions(runtime_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let alias_parent = tempfile::tempdir().unwrap();
    let address_root = alias_parent.path().join("alias");
    std::os::unix::fs::symlink(state_root.path(), &address_root).unwrap();
    let entrypoint = runtime_root.path().join("argv-entrypoint.sh");
    fs::write(&entrypoint, "printf '%s ' \"$@\" 1>&2\nexit 7\n").unwrap();
    fs::set_permissions(&entrypoint, fs::Permissions::from_mode(0o600)).unwrap();
    let configuration = ClaudeSdkHostSupervisorConfiguration::new_with_address_root(
        exact_shell(),
        &entrypoint,
        state_root.path(),
        &address_root,
        runtime_root.path(),
        "host-lexical-1",
        Vec::new(),
    )
    .unwrap();
    let mut supervisor = ClaudeSdkHostSupervisor::new(configuration);

    let error = supervisor.ensure_started().unwrap_err();
    assert_eq!(error.reason(), "host_exited_before_ready");
    let detail = error.detail().expect("argv detail");
    let tokens: Vec<&str> = detail.split_whitespace().collect();
    let value_after = |flag: &str| {
        let index = tokens.iter().position(|token| *token == flag).unwrap();
        Path::new(tokens[index + 1]).parent().unwrap().to_path_buf()
    };
    assert_eq!(
        value_after("--capability-file"),
        value_after("--endpoint"),
        "host argv must keep the capability file and endpoint in one lexical directory",
    );
}

/// Red-first contract for spawn-failure evidence: a host that dies before
/// ready must leave its stderr in `state_root/host-stderr.log` and on the
/// returned error's detail. `Stdio::null()` here made two same-day spawn
/// failures (2026-08-31) undiagnosable — `supervisor_host_exited` carried
/// no cause.
#[test]
fn failed_spawn_surfaces_the_hosts_stderr_tail() {
    let state_root = tempfile::tempdir().unwrap();
    fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let runtime_root = tempfile::tempdir().unwrap();
    fs::set_permissions(runtime_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let entrypoint = state_root.path().join("failing-entrypoint.sh");
    fs::write(&entrypoint, "echo 'boom from host' 1>&2\nexit 7\n").unwrap();
    fs::set_permissions(&entrypoint, fs::Permissions::from_mode(0o600)).unwrap();
    let configuration = ClaudeSdkHostSupervisorConfiguration::new(
        exact_shell(),
        &entrypoint,
        state_root.path(),
        runtime_root.path(),
        "host-stderr-1",
        Vec::new(),
    )
    .unwrap();
    let mut supervisor = ClaudeSdkHostSupervisor::new(configuration);

    let error = supervisor.ensure_started().unwrap_err();
    assert_eq!(error.reason(), "host_exited_before_ready");
    assert_eq!(error.detail(), Some("boom from host"));
    let log = fs::read_to_string(state_root.path().join("host-stderr.log")).unwrap();
    assert!(log.contains("boom from host"));
}

/// The next spawn truncates the host's stderr log, so the last host's
/// stderr is kept beside it, bounded: a host that crashed stays readable
/// once the next backend starts its own (#2467).
#[test]
fn a_respawn_keeps_the_last_hosts_stderr_beside_its_own() {
    let state_root = tempfile::tempdir().unwrap();
    fs::set_permissions(state_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let runtime_root = tempfile::tempdir().unwrap();
    fs::set_permissions(runtime_root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let entrypoint = state_root.path().join("failing-entrypoint.sh");
    let spawn_failing = |words: &str| {
        fs::write(
            &entrypoint,
            format!(
                "i=0\nwhile [ $i -lt 700 ]; do printf '%0100d' 0; i=$((i + 1)); done 1>&2\necho '{words}' 1>&2\nexit 7\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&entrypoint, fs::Permissions::from_mode(0o600)).unwrap();
        let configuration = ClaudeSdkHostSupervisorConfiguration::new(
            exact_shell(),
            &entrypoint,
            state_root.path(),
            runtime_root.path(),
            "host-stderr-kept",
            Vec::new(),
        )
        .unwrap();
        ClaudeSdkHostSupervisor::new(configuration)
            .ensure_started()
            .unwrap_err()
    };

    spawn_failing("boom from the first host");
    spawn_failing("boom from the second host");

    let log = fs::read_to_string(state_root.path().join("host-stderr.log")).unwrap();
    assert!(log.contains("boom from the second host"));
    assert!(!log.contains("boom from the first host"));
    let kept = fs::read_to_string(state_root.path().join(PREVIOUS_STDERR_LOG)).unwrap();
    let (header, tail) = kept.split_once('\n').unwrap();
    assert!(header.starts_with("# kept at unix time "), "{header}");
    assert_eq!(tail.len() as u64, PREVIOUS_STDERR_BYTES);
    assert!(tail.ends_with("boom from the first host\n"));
    assert_eq!(
        fs::metadata(state_root.path().join(PREVIOUS_STDERR_LOG))
            .unwrap()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn launch_identity_names_the_build_and_its_sdk_pin() {
    let root = tempfile::tempdir().unwrap();
    let node = exact_shell();
    let build = |name: &str, pin: &str| {
        let directory = root.path().join(name);
        fs::create_dir_all(&directory).unwrap();
        let entrypoint = directory.join("shared-sdk-host-entrypoint.mjs");
        fs::write(&entrypoint, "").unwrap();
        fs::write(
            directory.join("package.json"),
            format!(r#"{{"dependencies":{{"@anthropic-ai/claude-agent-sdk":"{pin}"}}}}"#),
        )
        .unwrap();
        entrypoint
    };
    let first = build("first", "0.3.234");
    let identity = launch_identity(&node, &first, root.path());
    assert_eq!(identity, launch_identity(&node, &first, root.path()));
    assert_eq!(identity.len(), 16);

    let second = build("second", "0.3.234");
    assert_ne!(identity, launch_identity(&node, &second, root.path()));
    build("first", "0.3.337");
    assert_ne!(identity, launch_identity(&node, &first, root.path()));
}

fn failing_configuration(
    state_root: &tempfile::TempDir,
    runtime_root: &tempfile::TempDir,
) -> ClaudeSdkHostSupervisorConfiguration {
    for root in [state_root, runtime_root] {
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let entrypoint = runtime_root.path().join("failing-entrypoint.sh");
    fs::write(&entrypoint, "exit 7\n").unwrap();
    fs::set_permissions(&entrypoint, fs::Permissions::from_mode(0o600)).unwrap();
    ClaudeSdkHostSupervisorConfiguration::new(
        exact_shell(),
        &entrypoint,
        state_root.path(),
        runtime_root.path(),
        "host-this-build",
        Vec::new(),
    )
    .unwrap()
}

/// Publishes a host lease as another controller left it, for the exact
/// process given.
fn publish_host(
    configuration: &ClaudeSdkHostSupervisorConfiguration,
    record: &str,
    token: &str,
    process: ProcessDescriptor,
) -> ClaudeSdkHostLease {
    let name = format!("ch.{token}");
    let runtime_directory = configuration.state_root.join(&name);
    dure_private_files::create_private_directory(&runtime_directory).unwrap();
    let lease = ClaudeSdkHostLease {
        capability: "a".repeat(64),
        endpoint: configuration.address_root.join(&name).join("host.sock"),
        host_generation: "host-earlier-controller".into(),
        process_id: process.process_id,
    };
    HostLaunchLock::acquire(&configuration.state_root)
        .unwrap()
        .publish(
            record,
            &PublishedHost::new(lease.clone(), process, runtime_directory),
        )
        .unwrap();
    lease
}

fn live_process() -> ProcessDescriptor {
    exact_local_process_generation(std::process::id()).unwrap()
}

/// hebbianai/dure#1252: after `dure backend activate`, the new control
/// plane adopted the live host the previous build had published, so every
/// new Chat Run kept the previous build's Claude Agent SDK.
#[test]
fn a_host_another_build_published_is_never_adopted() {
    let state_root = tempfile::tempdir().unwrap();
    let runtime_root = tempfile::tempdir().unwrap();
    let configuration = failing_configuration(&state_root, &runtime_root);
    let another_build = publish_host(
        &configuration,
        "host-0000000000000000.json",
        "0000000000000001",
        live_process(),
    );
    let before_keyed_leases = publish_host(
        &configuration,
        "current-host.json",
        "0000000000000002",
        live_process(),
    );
    let mut supervisor = ClaudeSdkHostSupervisor::new(configuration);

    // This build launches its own host instead of borrowing either.
    let error = supervisor.ensure_started().unwrap_err();
    assert_eq!(error.reason(), "host_exited_before_ready");

    // Both stay reachable for the Queries they already run.
    let mut predecessors = supervisor
        .predecessors()
        .unwrap()
        .live
        .iter()
        .map(|predecessor| predecessor.lease().endpoint().to_path_buf())
        .collect::<Vec<_>>();
    predecessors.sort();
    assert_eq!(
        predecessors,
        vec![
            another_build.endpoint().to_path_buf(),
            before_keyed_leases.endpoint().to_path_buf(),
        ]
    );
}

/// hebbianai/dure#777 still holds: a restarted control plane of the same
/// build adopts the host its predecessor launched.
#[test]
fn a_host_this_build_published_is_adopted_after_a_restart() {
    let state_root = tempfile::tempdir().unwrap();
    let runtime_root = tempfile::tempdir().unwrap();
    let configuration = failing_configuration(&state_root, &runtime_root);
    let record = lease::record_name(&configuration.launch_identity);
    let published = publish_host(&configuration, &record, "0000000000000003", live_process());
    let mut supervisor = ClaudeSdkHostSupervisor::new(configuration);

    let adopted = supervisor.ensure_started().unwrap();
    assert_eq!(adopted.endpoint(), published.endpoint());
    assert_eq!(adopted.process_id(), published.process_id());
    assert_eq!(supervisor.launch_count(), 0);
    assert!(supervisor.predecessors().unwrap().live.is_empty());
}

#[test]
fn the_log_tells_an_exit_from_a_signal() {
    let ended = |script: &str| {
        helper_end(
            Command::new("/bin/sh")
                .args(["-c", script])
                .status()
                .unwrap(),
        )
    };
    assert_eq!(ended("exit 7"), (HelperEnd::Exited, Some(SystemCode(7))));
    assert_eq!(
        ended("kill -9 $$"),
        (HelperEnd::Signaled, Some(SystemCode(9)))
    );
}

#[test]
fn a_lease_whose_host_is_gone_is_removed() {
    let state_root = tempfile::tempdir().unwrap();
    let runtime_root = tempfile::tempdir().unwrap();
    let configuration = failing_configuration(&state_root, &runtime_root);
    let mut exited = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let process = exact_local_process_generation(exited.id()).unwrap();
    exited.kill().unwrap();
    exited.wait().unwrap();
    let record = "host-0000000000000000.json";
    publish_host(&configuration, record, "0000000000000004", process);
    let runtime_directory = configuration.state_root.join("ch.0000000000000004");
    let supervisor = ClaudeSdkHostSupervisor::new(configuration);

    let predecessors = supervisor.predecessors().unwrap();
    assert!(predecessors.live.is_empty());
    assert_eq!(predecessors.unreadable, 0);
    assert!(!state_root.path().join(record).exists());
    assert!(!runtime_directory.exists());
}

/// The crash of #2550: the helper went down with its backend, so only the
/// next backend can say it. One that ended as it should removed its folder.
#[test]
fn a_helper_nobody_saw_end_leaves_one_line_and_one_that_ended_well_none() {
    let gone_process = || {
        let mut exited = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let process = exact_local_process_generation(exited.id()).unwrap();
        exited.kill().unwrap();
        exited.wait().unwrap();
        process
    };
    let unseen = || {
        let lines = backend_log::take_recorded();
        let found_gone = chat_helper_gone(HelperStage::Running, HelperEnd::Unseen, None);
        lines
            .iter()
            .filter(|line| line.repeats(&found_gone))
            .count()
    };
    for same_build in [true, false] {
        for lost in [true, false] {
            for through_a_start in [true, false] {
                let state_root = tempfile::tempdir().unwrap();
                let runtime_root = tempfile::tempdir().unwrap();
                let configuration = failing_configuration(&state_root, &runtime_root);
                let record = if same_build {
                    lease::record_name(&configuration.launch_identity)
                } else {
                    "host-0000000000000000.json".into()
                };
                publish_host(&configuration, &record, "0000000000000005", gone_process());
                let left = configuration.state_root.join("ch.0000000000000005");
                if !lost {
                    fs::remove_dir_all(&left).unwrap();
                }
                let mut supervisor = ClaudeSdkHostSupervisor::new(configuration);
                if through_a_start {
                    let _ = supervisor.ensure_started();
                }
                for _ in 0..2 {
                    assert!(supervisor.predecessors().unwrap().live.is_empty());
                }
                let case = format!("{same_build} {lost} {through_a_start}");
                assert_eq!(unseen(), usize::from(lost), "{case}");
                assert!(
                    !left.exists() && !state_root.path().join(&record).exists(),
                    "{case}"
                );
            }
        }
    }
}

/// A lease this build cannot read may still name a live host, so it is
/// reported rather than taken as proof that no host is there.
#[test]
fn an_unreadable_lease_is_reported_not_skipped() {
    let state_root = tempfile::tempdir().unwrap();
    let runtime_root = tempfile::tempdir().unwrap();
    let configuration = failing_configuration(&state_root, &runtime_root);
    let record = state_root.path().join("host-00000000000000ff.json");
    fs::write(&record, b"{\"schemaVersion\":2}\n").unwrap();
    fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
    let supervisor = ClaudeSdkHostSupervisor::new(configuration);

    let predecessors = supervisor.predecessors().unwrap();
    assert!(predecessors.live.is_empty());
    assert_eq!(predecessors.unreadable, 1);
    assert!(record.exists());
}

#[test]
#[ignore = "requires the channel-pinned Node executable"]
fn lazy_supervisor_reuses_one_live_host_and_restarts_after_exit() {
    let node = PathBuf::from(std::env::var_os("DURE_NODE_BIN").expect("DURE_NODE_BIN"))
        .canonicalize()
        .unwrap();
    let entrypoint = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/claude-shared-sdk-host-fixture.mjs")
        .canonicalize()
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let generation = "host-supervisor-test-1";
    let mut environment = std::env::var("PATH")
        .ok()
        .map(|value| vec![("PATH".into(), value)])
        .unwrap_or_default();
    environment.push((
        "DURE_SUPERVISOR_SECRET_TEST".into(),
        "supervisor-secret-value".into(),
    ));
    let configuration = ClaudeSdkHostSupervisorConfiguration::new(
        node,
        entrypoint,
        root.path(),
        root.path(),
        generation,
        environment,
    )
    .unwrap();
    assert!(!format!("{configuration:?}").contains("supervisor-secret-value"));
    let mut supervisor = SupervisorGuard {
        generation: generation.into(),
        supervisor: ClaudeSdkHostSupervisor::new(configuration),
    };
    assert!(!supervisor.is_started());
    assert_eq!(supervisor.launch_count(), 0);

    let first = supervisor.ensure_started().unwrap();
    let runtime_directory = first.endpoint().parent().unwrap().to_path_buf();
    assert!(supervisor.is_started());
    assert_eq!(supervisor.launch_count(), 1);
    let second = supervisor.ensure_started().unwrap();
    assert_eq!(supervisor.launch_count(), 1);
    assert_eq!(first.process_id(), second.process_id());
    assert_eq!(first.capability(), second.capability());
    assert!(!format!("{first:?}").contains(first.capability()));

    let mut first_client = attach(&first, "client-supervisor-test-1");
    let first_snapshot = read_host_frame(&mut first_client);
    assert_eq!(first_snapshot["result"]["queries"], json!([]));
    drop(first_client);
    thread::sleep(Duration::from_millis(50));
    assert!(!supervisor.observe_exit().unwrap());

    let mut second_client = attach(&first, "client-supervisor-test-2");
    let second_snapshot = read_host_frame(&mut second_client);
    assert_eq!(second_snapshot["result"]["hostGeneration"], generation);
    write_host_frame(
        &mut second_client,
        &json!({
            "action": "begin_drain",
            "hostGeneration": generation,
            "kind": "request",
            "payload": {},
            "requestSequence": 2,
        }),
    );
    let drained = read_host_frame(&mut second_client);
    assert_eq!(drained["result"]["affected"], json!([]));
    assert_eq!(
        supervisor
            .abort_generation("stale-host-generation")
            .unwrap_err()
            .reason(),
        "stale_host_generation"
    );
    write_host_frame(
        &mut second_client,
        &json!({
            "action": "shutdown",
            "hostGeneration": generation,
            "kind": "request",
            "payload": {},
            "requestSequence": 3,
        }),
    );
    let shutdown = read_host_frame(&mut second_client);
    assert_eq!(shutdown["result"]["state"], "drained");
    drop(second_client);

    let deadline = Instant::now() + HOST_READY_TIMEOUT;
    while !supervisor.observe_exit().unwrap() {
        assert!(Instant::now() < deadline, "drained SDK Host did not exit");
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!runtime_directory.exists());
    let replacement = supervisor.ensure_started().unwrap();
    assert_ne!(replacement.process_id(), first.process_id());
    assert_ne!(replacement.capability(), first.capability());
    assert_eq!(supervisor.launch_count(), 2);
}

fn attach(lease: &ClaudeSdkHostLease, client_generation: &str) -> UnixStream {
    let mut stream = UnixStream::connect(lease.endpoint()).unwrap();
    stream.set_read_timeout(Some(HOST_READY_TIMEOUT)).unwrap();
    write_host_frame(
        &mut stream,
        &json!({
            "capability": lease.capability(),
            "clientGeneration": client_generation,
            "cursors": {},
            "hostGeneration": lease.host_generation(),
            "kind": "attach",
            "requestSequence": 1,
        }),
    );
    stream
}

fn write_host_frame(stream: &mut UnixStream, value: &Value) {
    let body = serde_json::to_vec(value).unwrap();
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend_from_slice(b"DCH1");
    frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
    frame.extend_from_slice(&body);
    stream.write_all(&frame).unwrap();
}

fn read_host_frame(stream: &mut UnixStream) -> Value {
    let mut header = [0_u8; 8];
    stream.read_exact(&mut header).unwrap();
    assert_eq!(&header[..4], b"DCH1");
    let length = u32::from_be_bytes(header[4..].try_into().unwrap()) as usize;
    assert!((1..=256 * 1024).contains(&length));
    let mut body = vec![0_u8; length];
    stream.read_exact(&mut body).unwrap();
    serde_json::from_slice(&body).unwrap()
}
