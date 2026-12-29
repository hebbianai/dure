//! The served hub leaves a durable run record that explains how it ended.

// The run record distinguishes SIGTERM, SIGKILL and SIGHUP.
#![cfg(unix)]

// Shared with the library's tests; this binary only writes scripts.
#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;
#[path = "../src/fixture_files.rs"]
pub mod fixture_files;
#[path = "support/served_hub.rs"]
mod served_hub;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread;
use std::time::Duration;

use serde_json::Value;
use served_hub::descriptor;

fn serve_command(root: &Path, generation: Option<&str>, reason: &str) -> Command {
    let mut command = served_hub::serve_command(root);
    command.env("DURE_HUB_LAUNCH_REASON", reason);
    if let Some(generation) = generation {
        command.args(["--expected-generation", generation]);
    }
    command
}

fn start_hub(root: &Path, generation: Option<&str>, reason: &str) -> Child {
    served_hub::start(root, &mut serve_command(root, generation, reason))
}

fn start_hub_ignoring_hangup(root: &Path, generation: Option<&str>, reason: &str) -> Child {
    let mut command = serve_command(root, generation, reason);
    // SAFETY: The child only changes a signal disposition and reads errno before exec.
    unsafe {
        command.pre_exec(|| {
            if libc::signal(libc::SIGHUP, libc::SIG_IGN) == libc::SIG_ERR {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    served_hub::start(root, &mut command)
}

fn run_records(root: &Path) -> Vec<(PathBuf, Value)> {
    let mut paths = fs::read_dir(root.join("backend/hub-runs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect::<Vec<_>>();
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{} is owner-only", path.display());
            let record = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            (path, record)
        })
        .collect()
}

fn record_for(root: &Path, process_id: u32) -> Value {
    run_records(root)
        .into_iter()
        .map(|(_, record)| record)
        .find(|record| record["processId"] == process_id)
        .unwrap_or_else(|| panic!("no run record for pid {process_id}"))
}

fn kill(child: &Child, signal: libc::c_int) {
    // SAFETY: The child belongs to the test and has not been reaped.
    assert_eq!(unsafe { libc::kill(child.id() as libc::pid_t, signal) }, 0);
}

#[test]
fn hub_runs_record_signal_unrecorded_and_shutdown_endings() {
    let home = served_hub::home("dure-hub-runs-");
    let root = home.path();

    // A first start records why it was launched and by whom.
    let mut first = start_hub(root, None, "first_start");
    let generation = descriptor(root).unwrap()["generation"]
        .as_str()
        .unwrap()
        .to_owned();
    let started = record_for(root, first.id());
    assert_eq!(started["schemaVersion"], 1);
    assert_eq!(started["generation"], generation.as_str());
    assert_eq!(started["launch"]["reason"], "first_start");
    assert_eq!(started["launch"]["launcherProcessId"], std::process::id());
    assert!(started.get("exit").is_none());

    // SIGTERM still ends the hub by that signal, and the hub says so first.
    kill(&first, libc::SIGTERM);
    let status = first.wait().unwrap();
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status}");
    let signalled = record_for(root, first.id());
    assert_eq!(signalled["exit"]["cause"], "signal");
    assert_eq!(signalled["exit"]["signal"], "SIGTERM");
    assert!(signalled["exit"]["uptimeMs"].as_i64().unwrap() >= 0);

    // SIGKILL leaves no chance to write; the next hub records that.
    let mut killed = start_hub(root, Some(&generation), "restart_unreachable");
    assert_eq!(
        record_for(root, killed.id())["launch"]["reason"],
        "restart_unreachable"
    );
    kill(&killed, libc::SIGKILL);
    killed.wait().unwrap();
    assert!(record_for(root, killed.id()).get("exit").is_none());

    // A signal the hub inherited as ignored stays ignored.
    let mut successor = start_hub_ignoring_hangup(root, Some(&generation), "restart_unreachable");
    kill(&successor, libc::SIGHUP);
    thread::sleep(Duration::from_millis(300));
    assert!(
        successor.try_wait().unwrap().is_none(),
        "SIGHUP stayed ignored"
    );

    let unrecorded = record_for(root, killed.id());
    assert_eq!(unrecorded["exit"]["cause"], "unrecorded");
    assert_eq!(unrecorded["exit"]["recordedByProcessId"], successor.id());
    assert_eq!(
        unrecorded["exit"]["uptimeMs"].as_i64().unwrap(),
        unrecorded["lastAliveAtMs"].as_i64().unwrap() - unrecorded["startedAtMs"].as_i64().unwrap()
    );
    assert_eq!(record_for(root, first.id())["exit"]["cause"], "signal");

    // A requested shutdown is a clean ending.
    served_hub::stop(root, &mut successor);
    let stopped = record_for(root, successor.id());
    assert_eq!(stopped["exit"]["cause"], "shutdown", "{stopped}");
    assert!(stopped.get("lastPanic").is_none());
    assert_eq!(run_records(root).len(), 3);
}
