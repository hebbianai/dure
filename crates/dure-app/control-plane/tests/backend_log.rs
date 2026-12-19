//! The backend's log of a whole process: what a crash leaves in it, and that
//! nothing waits for it. Its own test process, as a process has one log.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use dure_control_plane::backend_log::{self, event};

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
    backend_log::flush();

    let log = fs::read_to_string(root.path().join("logs").join(backend_log::LOG_FILE)).unwrap();
    assert!(
        !log.contains("sk-a-token") && !log.contains("could not use"),
        "{log}"
    );
    let lines: Vec<serde_json::Value> = log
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
