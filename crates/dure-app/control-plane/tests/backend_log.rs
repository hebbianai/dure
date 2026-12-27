//! The backend's log of a whole process: what a crash leaves in it, and that
//! nothing waits for it. Its own test process, as a process has one log. And
//! what a hub that never came to serve leaves in its own (#4458).

// Shared with the library's tests; this binary only writes scripts.
#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;
// This binary only starts hubs that never serve.
#[allow(dead_code)]
#[path = "support/served_hub.rs"]
mod served_hub;

use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::time::{Duration, Instant};

use dure_control_plane::backend_log::{self, event};
use serde_json::Value;

const GENERATION: &str = "local-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn a_panic_leaves_its_place_and_only_a_message_of_our_own() {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    // Before there is a log, an event goes nowhere and nothing fails.
    backend_log::record(event::events_not_written(event::Count(1)));
    backend_log::flush();

    backend_log::install(root.path()).unwrap();
    assert!(backend_log::install(root.path()).is_err());
    backend_log::runs_as(GENERATION);

    let secret = String::from("sk-a-token-in-a-message");
    let place = line!() + 1;
    let crashed = std::thread::spawn(move || panic!("could not use {secret}")).join();
    assert!(crashed.is_err());
    let crashed = std::thread::spawn(|| panic!("a text of our own")).join();
    assert!(crashed.is_err());
    backend_log::flush();

    let started = Instant::now();
    for _ in 0..100_000 {
        backend_log::record(event::earlier_backend_lost(Duration::from_secs(1)));
    }
    assert!(started.elapsed() < Duration::from_secs(5));
    // One flush gives up on a disk that stalls; the count is exact once the
    // writer has answered.
    let deadline = Instant::now() + Duration::from_secs(60);
    while !backend_log::flush() {
        assert!(Instant::now() < deadline, "the writer never answered");
    }

    let log = fs::read_to_string(root.path().join("logs").join(backend_log::LOG_FILE)).unwrap();
    assert!(
        !log.contains("sk-a-token") && !log.contains("could not use"),
        "{log}"
    );
    let lines: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines[0]["event"], "backend_panicked");
    assert_eq!(lines[0]["generation"], GENERATION);
    let file = lines[0]["place"].as_str().unwrap();
    assert_eq!(file, format!("control-plane/tests/backend_log.rs:{place}"));
    assert!(lines[0]["message"].is_null());
    assert_eq!(lines[1]["event"], "backend_panicked");
    assert_eq!(lines[1]["message"], "a text of our own");
    // Every event is there, written or counted, in a few lines.
    let counted: u64 = lines[2..]
        .iter()
        .map(|line| match line["event"].as_str().unwrap() {
            "events_not_written" => line["count"].as_u64().unwrap(),
            _ => line["repeated"].as_u64().unwrap_or(1),
        })
        .sum();
    assert_eq!(counted, 100_000, "{log}");
    assert!(lines.len() < 1_000, "{} lines", lines.len());
}

/// A home whose backend folder is there, so its log opens before the start
/// does anything, with `scope` as the record of its data's identity.
fn home_with_scope(scope: &str) -> tempfile::TempDir {
    let home = served_hub::home("dure-start-steps-");
    let backend = home.path().join("backend");
    fs::create_dir(&backend).unwrap();
    fs::set_permissions(&backend, fs::Permissions::from_mode(0o700)).unwrap();
    let record = backend.join("scope.json");
    fs::write(&record, scope).unwrap();
    fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
    home
}

/// The one line a start that never came to serve leaves about its steps.
fn unfinished_start(home: &Path) -> Value {
    let log = home.join("backend/logs").join(backend_log::LOG_FILE);
    let log = fs::read_to_string(log).unwrap_or_default();
    let starts: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|line| line["event"].as_str().unwrap().starts_with("backend_start"))
        .collect();
    assert_eq!(starts.len(), 1, "{log}");
    assert_eq!(starts[0]["event"], "backend_start_unfinished", "{log}");
    assert!(!log.contains(home.to_str().unwrap()), "{log}");
    starts[0].clone()
}

#[test]
fn a_start_that_fails_after_the_store_is_open_says_how_far_it_came() {
    let home = home_with_scope("{}");
    let ended = served_hub::serve_command(home.path()).status().unwrap();
    assert!(!ended.success());

    let start = unfinished_start(home.path());
    assert_eq!(start["step"], "assemble_services", "{start}");
    for step in ["hash_programs", "inspect_store", "rebuild_agent_starts"] {
        assert!(start["steps"][step].is_u64(), "{step}: {start}");
    }
    assert!(start["steps"]["publish_descriptor"].is_null(), "{start}");
    assert!(start["schema_from"].is_null(), "{start}");
    assert!(start["schema_to"].is_u64(), "{start}");
    let named: u64 = start["steps"]
        .as_object()
        .unwrap()
        .values()
        .map(|took| took.as_u64().unwrap())
        .sum();
    let unnamed = start["unnamed"].as_u64().unwrap();
    // Each is cut to whole milliseconds, so together they may fall short.
    let total = start["total"].as_u64().unwrap();
    assert!((total.saturating_sub(20)..=total).contains(&(named + unnamed)));
}

#[test]
fn a_start_that_a_signal_ends_says_how_far_it_came() {
    let home = home_with_scope(&format!(
        r#"{{"schemaVersion":1,"scopeId":"backend-scope-{}"}}"#,
        "0".repeat(48)
    ));
    // The start waits for this lock before it publishes itself.
    let transition = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(home.path().join("backend/descriptor.transition.lock"))
        .unwrap();
    // SAFETY: the file is open.
    assert_eq!(
        unsafe { libc::flock(transition.as_raw_fd(), libc::LOCK_EX) },
        0
    );
    let mut hub = served_hub::serve_command(home.path()).spawn().unwrap();
    let runs = home.path().join("backend/hub-runs");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !fs::read_dir(&runs).is_ok_and(|mut runs| runs.next().is_some()) {
        assert!(hub.try_wait().unwrap().is_none(), "the hub ended early");
        assert!(Instant::now() < deadline, "the hub wrote no run record");
        std::thread::sleep(Duration::from_millis(10));
    }
    // SAFETY: the hub is this test's own child, not yet waited for.
    assert_eq!(
        unsafe { libc::kill(hub.id() as libc::pid_t, libc::SIGTERM) },
        0
    );
    assert_eq!(hub.wait().unwrap().signal(), Some(libc::SIGTERM));

    let start = unfinished_start(home.path());
    let step = start["step"].as_str().unwrap();
    assert!(
        ["record_run", "publish_descriptor"].contains(&step),
        "{start}"
    );
    assert!(start["steps"]["assemble_services"].is_u64(), "{start}");
}
