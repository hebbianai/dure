use crate::bounded_log::BoundedLog;
use crate::control_plane_build_identity;
use crate::support::backend_log::event::{
    self, Count, Event, Generation, HelperEnd, HelperStage, SystemCode, chat_helper_gone,
    earlier_backend_lost,
};
use crate::support::backend_log::{LOG_FILE, Lines, MAX_WINDOWS, REPEAT_WINDOW};
use serde_json::Value;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant, SystemTime};

const GENERATION: &str = "local-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn lines() -> (tempfile::TempDir, Lines) {
    let root = crate::fixture_files::private_root();
    let log = BoundedLog::open(root.path(), LOG_FILE).unwrap();
    let mut lines = Lines::new(log);
    lines.generation = Generation::of(GENERATION);
    (root, lines)
}

fn written(lines: &Lines) -> Vec<Value> {
    fs::read_to_string(lines.log.path())
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn gone(code: i32) -> Event {
    chat_helper_gone(
        HelperStage::Running,
        HelperEnd::Exited,
        Some(SystemCode(code)),
    )
}

#[test]
fn an_event_is_one_line_with_its_time_release_generation_name_and_fields() {
    let (_root, mut lines) = lines();
    let at = SystemTime::UNIX_EPOCH + Duration::from_millis(1_797_621_946_190);
    lines.take(gone(7), at, Instant::now());
    assert_eq!(
        written(&lines),
        [serde_json::json!({
            "at": "2026-12-18T19:25:46.190Z",
            "version": control_plane_build_identity::release_version(),
            "generation": GENERATION,
            "event": "chat_helper_gone",
            "stage": "running",
            "end": "exited",
            "code": 7,
        })]
    );
}

#[test]
fn an_event_that_comes_again_is_counted_and_its_count_written_once() {
    let (_root, mut lines) = lines();
    let (at, start) = (SystemTime::now(), Instant::now());
    for _ in 0..1_000 {
        lines.take(gone(1), at, start);
    }
    // Another event is not held back by it.
    lines.take(gone(2), at, start);
    let codes = |lines: &Lines| -> Vec<(Value, Value)> {
        written(lines)
            .iter()
            .map(|line| (line["code"].clone(), line["repeated"].clone()))
            .collect()
    };
    assert_eq!(
        codes(&lines),
        [(1.into(), Value::Null), (2.into(), Value::Null)]
    );

    lines.settle(Some(start + REPEAT_WINDOW));
    assert_eq!(codes(&lines)[2..], [(1.into(), 999.into())]);
    // The window is over: the next one is news again.
    lines.take(gone(1), at, start + REPEAT_WINDOW);
    assert_eq!(codes(&lines)[3..], [(1.into(), Value::Null)]);
}

#[test]
fn a_repeated_measure_keeps_its_latest_value() {
    let (_root, mut lines) = lines();
    let start = Instant::now();
    for seconds in [1, 2, 3] {
        let lost = earlier_backend_lost(Duration::from_secs(seconds));
        lines.take(lost, SystemTime::now(), start);
    }
    lines.settle(None);
    let written = written(&lines);
    assert_eq!(written.len(), 2);
    assert_eq!(
        (&written[1]["ran_for"], &written[1]["repeated"]),
        (&3_000.into(), &2.into())
    );
}

/// Many different events in a loop, such as one for each code.
#[test]
fn more_kinds_at_once_than_the_log_follows_are_only_counted() {
    let (_root, mut lines) = lines();
    let start = Instant::now();
    for code in 0..1_000 {
        lines.take(gone(code), SystemTime::now(), start);
    }
    assert_eq!(written(&lines).len(), MAX_WINDOWS);
    lines.settle(None);
    lines.write_lost(SystemTime::now());
    let written = written(&lines);
    assert_eq!(written.len(), MAX_WINDOWS + 1);
    let last = written.last().unwrap();
    assert_eq!(last["event"], "events_not_written");
    assert_eq!(last["count"], 1_000 - MAX_WINDOWS as u64);
}

/// The directory refuses, as a full disk does. What was lost is counted.
#[cfg(unix)]
#[test]
fn a_write_that_fails_loses_the_line_and_says_how_many_later() {
    let (_root, mut lines) = lines();
    let directory = lines.log.path().parent().unwrap().to_path_buf();
    let mode = |mode| fs::set_permissions(&directory, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o500);
    for code in 0..3 {
        lines.take(gone(code), SystemTime::now(), Instant::now());
    }
    for _ in 0..4 {
        lines.take(gone(2), SystemTime::now(), Instant::now());
    }
    lines.settle(None);
    assert!(!lines.land(SystemTime::now()));
    mode(0o700);
    assert!(written(&lines).is_empty());
    lines.take(gone(9), SystemTime::now(), Instant::now());
    let written = written(&lines);
    assert_eq!(written.len(), 2);
    assert_eq!(
        (&written[0]["event"], &written[0]["count"]),
        (&"events_not_written".into(), &7.into())
    );
    assert_eq!(written[1]["code"], 9);
    assert!(lines.land(SystemTime::now()));
}

#[test]
fn structured_events_serialize_codes_ids_and_errnos_without_free_text() {
    let (_root, mut lines) = lines();
    let at = SystemTime::UNIX_EPOCH + Duration::from_millis(1_797_621_946_190);
    let now = Instant::now();
    lines.take(
        event::own_file_failed(
            event::OwnFile::RunRecord,
            event::FileStep::Write,
            Some(SystemCode(libc::ENOSPC)),
        ),
        at,
        now,
    );
    lines.take(
        event::shares_its_callers_scope(Some(SystemCode(libc::EPERM))),
        at,
        now,
    );
    let written = written(&lines);
    assert_eq!(written.len(), 2);
    assert_eq!(written[0]["event"], "own_file_failed");
    assert_eq!(written[0]["file"], "run_record");
    assert_eq!(written[0]["step"], "write");
    assert_eq!(written[0]["errno"], libc::ENOSPC);
    assert_eq!(written[1]["event"], "shares_its_callers_scope");
    assert_eq!(written[1]["errno"], libc::EPERM);
}

#[test]
fn a_start_is_one_line_of_fixed_names_and_numbers() {
    let (_root, mut lines) = lines();
    let at = SystemTime::UNIX_EPOCH + Duration::from_millis(1_797_621_946_190);
    let ms = Duration::from_millis;
    let steps = || {
        event::StepTimes(vec![
            (event::StartStep::HashPrograms, ms(124)),
            (
                event::StartStep::MigrateStore,
                Duration::from_micros(2_100_900),
            ),
        ])
    };
    let slowest = Some(event::StartStep::MigrateStore);
    let (from, to) = (Some(Count(97)), Some(Count(103)));
    let rest = ms(6);
    lines.take(
        event::backend_start_slow(ms(2_231), slowest, steps(), rest, from, to),
        at,
        Instant::now(),
    );
    lines.take(
        event::backend_start_unfinished(slowest, ms(2_231), slowest, steps(), rest, None, to),
        at,
        Instant::now(),
    );
    let mut slow = serde_json::json!({
        "at": "2026-12-18T19:25:46.190Z",
        "version": control_plane_build_identity::release_version(),
        "generation": GENERATION,
        "event": "backend_start_slow",
        "total": 2_231,
        "slowest": "migrate_store",
        "steps": { "hash_programs": 124, "migrate_store": 2_100 },
        "unnamed": 6,
        "schema_from": 97,
        "schema_to": 103,
    });
    let written = written(&lines);
    assert_eq!(written[0], slow);
    slow["event"] = "backend_start_unfinished".into();
    slow["step"] = "migrate_store".into();
    slow["schema_from"] = Value::Null;
    assert_eq!(written[1..], [slow]);
}
