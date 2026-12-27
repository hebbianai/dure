use dure_app::CURRENT_STORE_SCHEMA_VERSION;
use dure_app_sqlite::SqliteDomainStore;
use serde_json::json;

use super::*;
use crate::backend_log::take_recorded;

/// A start on a clock that only the test moves, and what moves it.
fn start() -> (StartSteps, impl Fn(Duration) + Send + Sync) {
    let clock = Arc::new(Mutex::new(Instant::now()));
    let read = Arc::clone(&clock);
    let start = StartSteps::on_clock(move || *read.lock().unwrap());
    (start, move |time| *clock.lock().unwrap() += time)
}

const fn ms(count: u64) -> Duration {
    Duration::from_millis(count)
}

#[tokio::test]
async fn a_slow_start_names_its_slowest_step_and_what_no_step_took() {
    let home = tempfile::tempdir().unwrap();
    let (start, wait) = start();
    wait(ms(3));
    start.enter(StartStep::HashPrograms);
    wait(ms(124));
    let store = SqliteDomainStore::open_observed(home.path().join("store.sqlite3"), &|step| {
        start.store_opens(step);
        wait(match step {
            OpenStep::RebuildAgentStarts => ms(25_000),
            _ => ms(10),
        });
    })
    .await
    .unwrap();
    store.close().await;
    start.enter(StartStep::PublishDescriptor);
    wait(ms(5));
    start.leave();
    wait(ms(4));
    start.ready();
    // Whatever ends later was no start any more.
    start.give_up();

    let recorded = take_recorded();
    assert_eq!(recorded.len(), 1);
    let slow = &recorded[0];
    assert_eq!(slow.name(), "backend_start_slow");
    let field = |name| slow.field(name).unwrap().clone();
    assert_eq!(field("slowest"), "rebuild_agent_starts");
    assert_eq!(
        field("steps"),
        json!({
            "hash_programs": 124,
            "inspect_store": 10,
            "migrate_store": 10,
            "connect_store": 10,
            "rebuild_operations": 10,
            "rebuild_agent_starts": 25_000,
            "rebuild_plugin_changes": 10,
            "rebuild_plugin_targets": 10,
            "rebuild_plugin_ownership": 10,
            "publish_descriptor": 5,
        })
    );
    assert_eq!(field("unnamed"), 7);
    assert_eq!(field("total"), 25_206);
    // The store was new.
    assert_eq!(field("schema_from"), serde_json::Value::Null);
    assert_eq!(field("schema_to"), CURRENT_STORE_SCHEMA_VERSION);
}

#[test]
fn a_start_is_logged_from_the_limit_on_and_a_quick_one_not_at_all() {
    for (took, lines) in [(SLOW_START - ms(1), 0), (SLOW_START, 1)] {
        let (start, wait) = start();
        start.enter(StartStep::HashPrograms);
        wait(took);
        start.ready();
        start.give_up();
        assert_eq!(take_recorded().len(), lines, "{took:?}");
    }
}

#[test]
fn a_step_that_comes_again_adds_to_its_time() {
    let (start, wait) = start();
    for step in [
        StartStep::OpenLogs,
        StartStep::HashPrograms,
        StartStep::OpenLogs,
    ] {
        start.enter(step);
        wait(ms(1_000));
    }
    start.ready();
    let recorded = take_recorded();
    assert_eq!(
        recorded[0].field("steps").unwrap(),
        &json!({ "open_logs": 2_000, "hash_programs": 1_000 })
    );
    assert_eq!(recorded[0].field("slowest").unwrap(), "open_logs");
}

/// However quick it was, and with the step it was in counted up to its end.
#[test]
fn a_start_that_ends_before_it_serves_says_in_which_step_and_after_what_time() {
    let (start, wait) = start();
    {
        let _give_up_at_end = GiveUpAtEnd(start.clone());
        start.enter(StartStep::HashPrograms);
        wait(ms(20));
        start.store_opens(OpenStep::Migrate {
            from: Some(97),
            to: 103,
        });
        wait(ms(30));
    }
    // As when a signal comes while it already ends.
    start.give_up();
    let recorded = take_recorded();
    assert_eq!(recorded.len(), 1);
    let ended = &recorded[0];
    assert_eq!(ended.name(), "backend_start_unfinished");
    for (name, value) in [
        ("step", json!("migrate_store")),
        ("total", json!(50)),
        ("steps", json!({ "hash_programs": 20, "migrate_store": 30 })),
        ("unnamed", json!(0)),
        ("schema_from", json!(97)),
        ("schema_to", json!(103)),
    ] {
        assert_eq!(ended.field(name), Some(&value), "{name}");
    }
}
