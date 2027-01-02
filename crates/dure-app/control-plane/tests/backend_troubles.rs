//! What a served hub says is wrong with it, when `dure backend status` asks.

include!("support/workflow.rs");

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Child;
use std::sync::{Mutex, PoisonError};
#[cfg(debug_assertions)]
use std::thread;
#[cfg(debug_assertions)]
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// Served hubs hash the control-plane executable on startup; serialize them so
/// concurrent tests in this binary do not starve each other past the 20s start
/// deadline on shared CI runners.
static HUB_SERIAL: Mutex<()> = Mutex::new(());

fn hub_turn() -> std::sync::MutexGuard<'static, ()> {
    HUB_SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ensures the served hub stops even when an assertion fails mid-test.
struct ServedHubGuard<'a> {
    root: &'a Path,
    child: Option<Child>,
}

impl<'a> ServedHubGuard<'a> {
    fn start(root: &'a Path, command: &mut std::process::Command) -> Self {
        Self {
            root,
            child: Some(served_hub::start(root, command)),
        }
    }

    fn stop(mut self) {
        if let Some(mut child) = self.child.take() {
            served_hub::stop(self.root, &mut child);
        }
    }
}

impl Drop for ServedHubGuard<'_> {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn answer(root: &Path) -> Value {
    let body = json!({ "schemaVersion": 1, "waitsForPrevious": true });
    served_hub::request(root, "backend.release", body)["result"].clone()
}

#[cfg(debug_assertions)]
fn until<T>(timeout: Duration, what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(unix)]
#[test]
fn a_hub_says_that_its_log_is_off_and_its_open_file_limit_too_low() {
    let _turn = hub_turn();
    let home = served_hub::home("dure-troubles-");
    let root = home.path();
    let private = |path: &Path| fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    private(&root.join("backend"));
    let logs = root.join("backend/logs");
    fs::write(&logs, "in the way").unwrap();
    let mut command = served_hub::serve_command(root);
    // SAFETY: setrlimit is safe between fork and exec, and only reads its limit.
    unsafe {
        command.pre_exec(|| {
            let limit = libc::rlimit {
                rlim_cur: 256,
                rlim_max: 512,
            };
            match libc::setrlimit(libc::RLIMIT_NOFILE, &limit) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        });
    }

    let hub = ServedHubGuard::start(root, &mut command);
    let said = answer(root);
    assert_eq!(said["openFilesLow"]["limit"], 512, "{said}");
    assert!(said["openFilesLow"]["needed"].as_u64().unwrap() > 512);
    assert_eq!(said["logOff"], true, "{said}");
    assert_eq!(said["failingLoops"], json!([]), "{said}");

    // A file that others may read is refused too.
    fs::remove_file(&logs).unwrap();
    private(&logs);
    let log = logs.join("backend.log");
    fs::write(&log, "").unwrap();
    fs::set_permissions(&log, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(answer(root)["logOff"], true);

    // Once nothing is in the way, the log goes on without a restart.
    fs::set_permissions(&log, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(answer(root)["logOff"], false);
    let written = fs::read_to_string(&log).unwrap();
    assert!(written.contains("events_not_written"), "{written}");
    hub.stop();
}

#[cfg(debug_assertions)]
#[test]
fn a_hub_reports_nothing_when_a_background_loop_panics_once() {
    let _turn = hub_turn();
    let home = served_hub::home("dure-loop-once-");
    let root = home.path();
    let mut command = served_hub::serve_command(root);
    command
        .env("DURE_TEST_BACKGROUND_LOOP_MAX_MS", "500")
        .env("DURE_TEST_BACKGROUND_LOOP_PANIC", "pull_requests:once");

    let hub = ServedHubGuard::start(root, &mut command);
    let log = root.join("backend/logs/backend.log");
    until(
        Duration::from_secs(15),
        "background_loop_panicked log",
        || {
            let written = fs::read_to_string(&log).ok()?;
            written.contains("background_loop_panicked").then_some(())
        },
    );
    // Wait past the first retry; a single panic must not surface as failing.
    thread::sleep(Duration::from_millis(300));
    let said = answer(root);
    assert_eq!(said["failingLoops"], json!([]), "{said}");
    hub.stop();
}

#[cfg(debug_assertions)]
#[test]
fn a_hub_reports_a_persistently_panicking_background_loop_until_it_recovers() {
    let _turn = hub_turn();
    let home = served_hub::home("dure-loop-failing-");
    let root = home.path();
    let flag = root.join("keep-panicking");
    fs::write(&flag, "1").unwrap();
    let mut command = served_hub::serve_command(root);
    command.env("DURE_TEST_BACKGROUND_LOOP_MAX_MS", "500").env(
        "DURE_TEST_BACKGROUND_LOOP_PANIC",
        format!("pull_requests:while_exists:{}", flag.display()),
    );

    let hub = ServedHubGuard::start(root, &mut command);
    let first = until(Duration::from_secs(15), "failing loop notice", || {
        let loops = answer(root)["failingLoops"].as_array()?.clone();
        (!loops.is_empty()).then_some(loops)
    });
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0]["loop"], "pull_requests", "{first:?}");
    let place = first[0]["place"]
        .as_str()
        .expect("panic hook should record a relative CodePlace");
    assert!(
        place.starts_with("control-plane/src/service_lifecycle/background_loops.rs:"),
        "expected sanitized crate-relative place, got {place}"
    );
    let since_ms = first[0]["sinceMs"].as_i64().expect("episode timestamp");
    assert!(since_ms > 0);

    // Subsequent panics in the same episode keep one entry with the same sinceMs.
    thread::sleep(Duration::from_millis(700));
    let again = answer(root)["failingLoops"].as_array().unwrap().clone();
    assert_eq!(again.len(), 1, "{again:?}");
    assert_eq!(again[0]["sinceMs"].as_i64(), Some(since_ms));

    // Once the cause is gone and the loop runs normally past the healthy window,
    // the failing loop clears automatically without restarting the backend.
    fs::remove_file(&flag).unwrap();
    until(Duration::from_secs(15), "loop recovery", || {
        let loops = answer(root)["failingLoops"].as_array()?.clone();
        loops.is_empty().then_some(())
    });

    hub.stop();
}
