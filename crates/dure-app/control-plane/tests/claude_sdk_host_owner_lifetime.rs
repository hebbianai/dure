#[path = "../../provider-runtime/src/fixture_files.rs"]
pub mod fixture_files;

#[path = "support/fixture_process.rs"]
pub mod fixture_process;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use dure_control_plane::claude_sdk_host_client::ClaudeDch1Client;
use dure_control_plane::claude_sdk_host_supervisor::{
    ClaudeSdkHostSupervisor, ClaudeSdkHostSupervisorConfiguration,
};
use serde::Deserialize;
use serde_json::json;

const OWNER_FIXTURE_MARKER: &str = "DURE_CLAUDE_OWNER_FIXTURE_MARKER";
const OWNER_FIXTURE_NODE: &str = "DURE_CLAUDE_OWNER_FIXTURE_NODE";
const OWNER_FIXTURE_ROOT: &str = "DURE_CLAUDE_OWNER_FIXTURE_ROOT";
const OWNER_FIXTURE_TEST: &str = "shared_host_owner_process_fixture";
const WAIT_TIMEOUT: Duration = Duration::from_secs(5);

#[tokio::test]
async fn replacement_controller_reuses_the_live_host_and_query() {
    let root = crate::fixture_files::private_root();
    let configuration = |generation: &str| {
        ClaudeSdkHostSupervisorConfiguration::new(
            test_node_executable(),
            dunce::canonicalize(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/claude-query-retirement-fixture.mjs"),
            )
            .unwrap(),
            root.path(),
            root.path(),
            generation,
            // Windows starts no program without its own variables.
            if cfg!(windows) {
                host_environment()
            } else {
                vec![]
            },
        )
        .unwrap()
    };
    let identity = json!({
        "runtimeGeneration": "surviving-runtime",
        "queryEpoch": "surviving-query",
        "relayId": "surviving-relay",
    });
    let mut original = ClaudeSdkHostSupervisor::new(configuration("controller-one"));
    let lease = original.ensure_started().unwrap();
    let attached = ClaudeDch1Client::connect(&lease, "controller-one", BTreeMap::new())
        .await
        .unwrap();
    attached
        .client
        .request(
            "bind",
            json!({ "binding": {
                "identity": identity,
                "cwd": root.path(),
                "env": {},
            }}),
        )
        .await
        .unwrap();
    drop(attached);
    drop(original);
    // This is a replacement controller, not another launch in the old owner.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut replacement = ClaudeSdkHostSupervisor::new(configuration("controller-two"));
    let adopted = replacement.ensure_started().unwrap();
    if adopted.process_id() != lease.process_id() {
        replacement
            .abort_generation(adopted.host_generation())
            .unwrap();
    }
    assert_eq!(
        adopted.process_id(),
        lease.process_id(),
        "controller exit killed the Host"
    );
    assert_eq!(adopted.capability(), lease.capability());
    assert_eq!(adopted.host_generation(), lease.host_generation());
    assert_eq!(replacement.launch_count(), 0);
    let attached = ClaudeDch1Client::connect(&adopted, "controller-two", BTreeMap::new())
        .await
        .unwrap();
    assert_eq!(attached.snapshot["queries"][0]["identity"], identity);
    attached
        .client
        .request("begin_drain", json!({}))
        .await
        .unwrap();
    attached
        .client
        .request("close_query", json!({ "identity": identity }))
        .await
        .unwrap();
    let replay = attached
        .client
        .request(
            "replay",
            json!({
                "identity": identity, "afterSequence": 0,
            }),
        )
        .await
        .unwrap();
    attached
        .client
        .request(
            "ack",
            json!({
                "identity": identity, "sequence": replay["latestSequence"],
            }),
        )
        .await
        .unwrap();
    attached
        .client
        .request("shutdown", json!({}))
        .await
        .unwrap();
    drop(attached);
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while !replacement.observe_exit().unwrap() {
        assert!(Instant::now() < deadline, "drained Host did not exit");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OwnerProcessMarker {
    host_process_id: u32,
    runtime_directory: PathBuf,
}

struct OwnerProcessFixture {
    child: Child,
    host: Option<hmux_client::ProcessDescriptor>,
    runtime_directory: PathBuf,
}

impl OwnerProcessFixture {
    fn crash(&mut self) {
        if self.child.try_wait().unwrap().is_none() {
            #[cfg(windows)]
            self.child.kill().unwrap();
            #[cfg(unix)]
            assert_eq!(
                // SAFETY: This child has not been reaped, so its PID is still its own.
                unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGKILL) },
                0
            );
        }
        self.child.wait().unwrap();
    }

    fn host_process_id(&self) -> u32 {
        self.host.as_ref().unwrap().process_id
    }

    fn confirm_host_exit(&mut self) {
        wait_for_process_exit(self.host.as_ref().unwrap());
        self.host = None;
    }
}

impl Drop for OwnerProcessFixture {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(host) = &self.host {
            #[cfg(windows)]
            crate::fixture_process::end(host);
            #[cfg(unix)]
            if hmux_client::probe_local_process_generation(host).ok()
                == Some(hmux_client::LocalProcessGenerationStatus::Live)
            {
                // SAFETY: This is the generation recorded for our own SDK host.
                let _ = unsafe { libc::kill(host.process_id as libc::pid_t, libc::SIGKILL) };
            }
        }
    }
}

#[test]
fn shared_host_exits_after_owner_crash_before_one_replacement_starts() {
    let root = crate::fixture_files::private_root();
    let node = test_node_executable();

    let mut first = spawn_owner_process(root.path(), &node, "owner-host-generation-1");
    let first_host_process_id = first.host_process_id();
    #[cfg(unix)]
    assert!(process_is_live(first_host_process_id));
    assert!(crate::fixture_process::live(first.host.as_ref().unwrap()));
    first.crash();
    first.confirm_host_exit();
    wait_for_path_absence(&first.runtime_directory);

    let mut replacement = spawn_owner_process(root.path(), &node, "owner-host-generation-2");
    assert_ne!(replacement.host_process_id(), first_host_process_id);
    assert_eq!(host_runtime_directory_count(root.path()), 1);
    replacement.crash();
    replacement.confirm_host_exit();
    wait_for_path_absence(&replacement.runtime_directory);
    assert_eq!(host_runtime_directory_count(root.path()), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn supervisor_reaps_crashed_host_before_starting_one_successor() {
    let root = crate::fixture_files::private_root();
    let node = test_node_executable();
    let entrypoint = dunce::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/claude-query-retirement-fixture.mjs"),
    )
    .unwrap();
    let generation = "same-owner-host-generation";
    let configuration = ClaudeSdkHostSupervisorConfiguration::new(
        node,
        entrypoint,
        root.path(),
        root.path(),
        generation,
        host_environment(),
    )
    .unwrap();
    let mut supervisor = ClaudeSdkHostSupervisor::new(configuration);

    let first = supervisor.ensure_started().unwrap();
    let first_runtime_directory = first.endpoint().parent().unwrap().to_path_buf();
    let first_attached = ClaudeDch1Client::connect(&first, "crash-client-1", BTreeMap::new())
        .await
        .unwrap();
    let first_host_instance = first_attached.snapshot["hostInstanceId"]
        .as_str()
        .unwrap()
        .to_owned();
    drop(first_attached);
    assert_eq!(
        // SAFETY: The supervisor owns this child and has not reaped it.
        unsafe { libc::kill(first.process_id() as libc::pid_t, libc::SIGKILL) },
        0,
        "failed to crash the exact shared SDK Host generation"
    );
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while !supervisor.observe_exit().unwrap() {
        assert!(Instant::now() < deadline, "crashed SDK Host was not reaped");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!process_is_live(first.process_id()));
    assert!(!first_runtime_directory.exists());

    let replacement = supervisor.ensure_started().unwrap();
    assert_eq!(supervisor.launch_count(), 2);
    assert_ne!(replacement.process_id(), first.process_id());
    assert_ne!(replacement.capability(), first.capability());
    assert_ne!(replacement.endpoint(), first.endpoint());
    assert_eq!(replacement.host_generation(), first.host_generation());
    let replacement_attached =
        ClaudeDch1Client::connect(&replacement, "crash-client-2", BTreeMap::new())
            .await
            .unwrap();
    assert_ne!(
        replacement_attached.snapshot["hostInstanceId"],
        first_host_instance
    );
    assert_eq!(host_runtime_directory_count(root.path()), 1);
    supervisor.abort_generation(generation).unwrap();
    assert_eq!(host_runtime_directory_count(root.path()), 0);
}

#[test]
fn unexpected_host_state_survives_owner_loss_cleanup() {
    let root = crate::fixture_files::private_root();
    let node = test_node_executable();
    let mut owner = spawn_owner_process(root.path(), &node, "owner-host-sentinel");
    let sentinel = owner.runtime_directory.join("unrelated-owner-state");
    fs::write(&sentinel, b"preserve me").unwrap();

    owner.crash();
    owner.confirm_host_exit();

    assert_eq!(fs::read(&sentinel).unwrap(), b"preserve me");
    fs::remove_file(sentinel).unwrap();
    fs::remove_dir(&owner.runtime_directory).unwrap();
}

#[test]
#[ignore = "spawned as an exact supervisor owner fixture"]
fn shared_host_owner_process_fixture() {
    let root = PathBuf::from(std::env::var_os(OWNER_FIXTURE_ROOT).unwrap());
    let marker = PathBuf::from(std::env::var_os(OWNER_FIXTURE_MARKER).unwrap());
    let node = PathBuf::from(std::env::var_os(OWNER_FIXTURE_NODE).unwrap());
    let generation = marker.file_stem().unwrap().to_string_lossy().into_owned();
    let entrypoint = dunce::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/claude-query-retirement-fixture.mjs"),
    )
    .unwrap();
    let configuration = ClaudeSdkHostSupervisorConfiguration::new(
        node,
        entrypoint,
        &root,
        &root,
        generation,
        host_environment(),
    )
    .unwrap();
    let mut supervisor = ClaudeSdkHostSupervisor::new(configuration);
    let lease = supervisor.ensure_started().unwrap();
    // A named pipe has no parent on disk. This owner started exactly one host.
    let directories = host_runtime_directories(&dunce::canonicalize(&root).unwrap());
    assert_eq!(directories.len(), 1);
    let runtime_directory = &directories[0];
    #[cfg(unix)]
    assert_eq!(lease.endpoint().parent(), Some(runtime_directory.as_path()));
    write_marker(
        &marker,
        &json!({
            "hostProcessId": lease.process_id(),
            "runtimeDirectory": runtime_directory,
        }),
    );
    loop {
        thread::park();
    }
}

fn test_node_executable() -> PathBuf {
    if let Some(node) = std::env::var_os("DURE_NODE_BIN") {
        return dunce::canonicalize(PathBuf::from(node)).unwrap();
    }
    dunce::canonicalize(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|directory| directory.join(format!("node{}", std::env::consts::EXE_SUFFIX)))
            .find(|candidate| candidate.is_file())
            .unwrap_or_else(|| panic!("Node executable is required")),
    )
    .unwrap()
}

fn spawn_owner_process(root: &Path, node: &Path, generation: &str) -> OwnerProcessFixture {
    let marker_path = root.join(format!("{generation}.json"));
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", OWNER_FIXTURE_TEST, "--nocapture"])
        .env(OWNER_FIXTURE_ROOT, root)
        .env(OWNER_FIXTURE_MARKER, &marker_path)
        .env(OWNER_FIXTURE_NODE, node)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        if let Ok(source) = fs::read(&marker_path)
            && let Ok(marker) = serde_json::from_slice::<OwnerProcessMarker>(&source)
        {
            return OwnerProcessFixture {
                child,
                host: Some(
                    hmux_client::exact_local_process_generation(marker.host_process_id).unwrap(),
                ),
                runtime_directory: marker.runtime_directory,
            };
        }
        assert!(
            child.try_wait().unwrap().is_none(),
            "supervisor owner fixture exited before readiness"
        );
        assert!(
            Instant::now() < deadline,
            "supervisor owner fixture timed out"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn write_marker(path: &Path, value: &serde_json::Value) {
    crate::fixture_files::write_private(path, serde_json::to_vec(value).unwrap());
}

#[cfg(unix)]
fn process_is_live(process_id: u32) -> bool {
    // SAFETY: Signal zero only queries the recorded process.
    (unsafe { libc::kill(process_id as libc::pid_t, 0) }) == 0
}

fn wait_for_process_exit(process: &hmux_client::ProcessDescriptor) {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    #[cfg(unix)]
    let live = || process_is_live(process.process_id);
    #[cfg(windows)]
    let live = || crate::fixture_process::live(process);
    while live() {
        assert!(
            Instant::now() < deadline,
            "shared SDK Host remained orphaned"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for_path_absence(path: &Path) {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while path.exists() {
        assert!(
            Instant::now() < deadline,
            "shared SDK Host state remained orphaned"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn host_runtime_directory_count(root: &Path) -> usize {
    host_runtime_directories(root).len()
}

fn host_runtime_directories(root: &Path) -> Vec<PathBuf> {
    fs::read_dir(root)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("ch."))
        .map(|entry| entry.path())
        .collect()
}

/// What the host's Node gets. Without `SystemRoot` it ends on Windows before
/// it runs anything, since it finds no random numbers.
fn host_environment() -> Vec<(String, String)> {
    ["PATH", "SystemRoot"]
        .into_iter()
        .filter_map(|name| Some((name.into(), std::env::var(name).ok()?)))
        .collect()
}
