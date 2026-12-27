use super::*;
use crate::claude_shared_state::TRUST_WAIT;
use serde_json::Value;

const RULE: &str = include_str!("../testdata/claude-file-lock.json");

/// Makes `lock` as a process that last touched it `age` ago.
fn found(lock: &Path, age: Duration) {
    std::fs::create_dir(lock).unwrap();
    let touched = SystemTime::now() - age;
    claude_lock_folder(lock)
        .unwrap()
        .set_modified(touched)
        .unwrap();
}

/// The CLI runs the same rows (scripts/claude-file-lock-contract.test.mjs).
#[test]
fn takes_claudes_lock_by_the_rule_the_cli_is_held_to() {
    let rule: Value = serde_json::from_str(RULE).unwrap();
    assert_eq!(
        u128::from(rule["waitMs"].as_u64().unwrap()),
        TRUST_WAIT.as_millis()
    );
    assert_eq!(
        u128::from(rule["leftBehindMs"].as_u64().unwrap()),
        LEFT_BEHIND.as_millis()
    );
    let millis = |value: &Value| value.as_u64().map(Duration::from_millis);
    for case in rule["cases"].as_array().unwrap() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join(".claude.json");
        let lock = root.path().join(rule["lock"].as_str().unwrap());
        if let Some(age) = millis(&case["found"]["ageMs"]) {
            found(&lock, age);
        }
        std::thread::scope(|scope| {
            if let Some(after) = millis(&case["found"]["goneAfterMs"]) {
                let lock = &lock;
                scope.spawn(move || {
                    std::thread::sleep(after);
                    std::fs::remove_dir(lock).unwrap();
                });
            }
            // The one still held is waited for to the end.
            let waits = case["found"]["goneAfterMs"].is_null() && case["waits"].is_null();
            let wait = Duration::from_millis(if waits { 50 } else { 10_000 });
            let start = Instant::now();
            let taken = ClaudeFileLock::take(&file, start + wait);
            assert!(waits || start.elapsed() < wait / 2, "{case}");
            assert_eq!(Value::Bool(taken.is_ok()), case["takes"], "{case}");
            assert!(lock.is_dir(), "{case}");
            drop(taken);
            assert_eq!(Value::Bool(!lock.exists()), case["takes"], "{case}");
        });
    }
}

#[test]
fn a_held_lock_is_kept_fresh_and_one_that_went_stale_is_lost() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join(".claude.json");
    let lock = ClaudeFileLock::take(&file, Instant::now()).unwrap();
    let path = root.path().join(".claude.json.lock");
    let touch = |ago: u64| {
        let touched = SystemTime::now() - Duration::from_secs(ago);
        lock.folder.as_ref().unwrap().set_modified(touched).unwrap();
    };
    touch(8);
    lock.refresh().unwrap();
    let touched = std::fs::metadata(&path).unwrap().modified().unwrap();
    assert!(age(touched) < Duration::from_secs(5));
    touch(11);
    assert!(lock.refresh().is_err());
}

#[test]
fn a_lock_another_process_made_since_stays() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join(".claude.json");
    let lock = ClaudeFileLock::take(&file, Instant::now()).unwrap();
    let path = root.path().join(".claude.json.lock");
    #[cfg(unix)]
    std::fs::remove_dir(&path).unwrap();
    // Windows can defer deletion until the open handle closes. Move the
    // held folder out of the way before the other writer takes its place.
    #[cfg(windows)]
    std::fs::rename(&path, root.path().join("previous")).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(lock.refresh().is_err());
    drop(lock);
    assert!(path.is_dir());
}

#[cfg(windows)]
#[test]
fn a_waiter_takes_the_lock_after_the_previous_holder_closes_it() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join(".claude.json");
    let first = ClaudeFileLock::take(&file, Instant::now()).unwrap();
    // An observer can keep deletion pending even after the holder releases.
    let observer = claude_lock_folder(&lock_path(&file)).unwrap();
    std::thread::scope(|scope| {
        let waiter =
            scope.spawn(|| ClaudeFileLock::take(&file, Instant::now() + Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!waiter.is_finished());
        drop(first);
        std::thread::sleep(Duration::from_millis(50));
        drop(observer);
        let next = waiter.join().unwrap().unwrap();
        next.refresh().unwrap();
    });
    assert!(!lock_path(&file).exists());
}
