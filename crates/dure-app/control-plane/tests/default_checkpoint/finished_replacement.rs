//! The new backend finishes a replacement by itself (#1995). The CLI only
//! switches to it, and may be gone right after: closed with its terminal,
//! ended by the app after its limit, or never run again on a server.

use super::previous_backend::{Home, PausedBackend};
use super::remounted_installation::record_other_device_numbers;
use super::*;

/// A source that was replaced, but hung before it stopped: an activation whose
/// CLI was ended right after the switch, with the successor waiting.
struct CutShort {
    home: Home,
    source: Descriptor,
    successor: Descriptor,
    paused: PausedBackend,
}

fn cut_short(prefix: &str) -> CutShort {
    for _ in 0..10 {
        let home = Home::new(prefix);
        let root = home.root();
        let source = home.boot();
        let mut cli = home.activation(&home.other).spawn().unwrap();
        let successor = loop {
            let current = read_descriptor(root);
            if current.generation != source.generation {
                break current;
            }
            if cli.try_wait().unwrap().is_some() {
                panic!("no switch: {:?}", cli.wait_with_output().unwrap());
            }
            thread::sleep(Duration::from_millis(2));
        };
        let paused = PausedBackend::try_pause(source.process_id);
        cli.kill().unwrap();
        cli.wait().unwrap();
        // One that was already ending lets go of its lock all the same.
        thread::sleep(Duration::from_millis(200));
        if let Some(mut paused) = paused {
            if locked_service_generations(root).contains(&source.generation) {
                return CutShort {
                    home,
                    source,
                    successor,
                    paused,
                };
            }
            paused.ended = true;
        }
        // The successor had asked it to stop before the pause: once more.
        until(Duration::from_secs(60), "the takeover", || {
            (!refuses_changes(root, &successor)).then_some(())
        });
        stop_owned_service(root, &successor);
    }
    panic!("the source always stopped before it could be paused");
}

/// Whether the backend refuses changes because it still switches.
fn refuses_changes(root: &Path, backend: &Descriptor) -> bool {
    let body = json!({ "schemaVersion": 1 });
    backend_request(root, backend, "agent_checkpoint.binding.ensure", &[], body)["error"]["code"]
        == "recovering"
}

fn waits_for_previous(root: &Path, backend: &Descriptor) -> Value {
    let body = json!({ "schemaVersion": 1, "waitsForPrevious": true });
    backend_request(root, backend, "backend.release", &[], body)["result"]["waitsForPrevious"]
        .clone()
}

/// The backend that took over removes what the switch kept soon after.
fn until_nothing_is_left(home: &Home) {
    let intents = home.root().join("backend/replacement-intents");
    until(Duration::from_secs(5), "what the switch kept", || {
        let left =
            home.backend_files(".replaced.json").len() + fs::read_dir(&intents).unwrap().count();
        (left == 0).then_some(())
    });
}

#[test]
fn a_backend_finishes_its_replacement_when_no_cli_runs_any_more() {
    let _fixture = process_fixture_lock();
    // An older CLI takes silence for the end, and drops the intent. A switch by
    // an older release kept nothing of the source but that intent.
    for left in ["descriptor", "intent"] {
        finishes_alone(left);
    }
}

fn finishes_alone(left: &str) {
    let CutShort {
        home,
        source,
        successor,
        mut paused,
    } = cut_short("dure-finished-alone-");
    let root = home.root();
    fs::remove_file(if left == "descriptor" {
        home.intent(&source.generation)
    } else {
        let kept = format!("backend/control-plane.{}.replaced.json", source.generation);
        root.join(kept)
    })
    .unwrap();
    assert!(refuses_changes(root, &successor));
    let wait = waits_for_previous(root, &successor);
    assert!(wait["waitedMs"].is_u64(), "{wait}");

    // The source answers again: the successor still asks it to stop, and its
    // end is all that the successor waits for.
    paused.resume();
    until(Duration::from_secs(60), "the source's end", || {
        (!refuses_changes(root, &successor)).then_some(())
    });
    paused.ended = true;
    wait_owned_service_exit(&source);
    assert_eq!(waits_for_previous(root, &successor), Value::Null);
    until_nothing_is_left(&home);
    assert_eq!(read_descriptor(root).generation, successor.generation);

    // The CLI finds it finished.
    assert!(home.activate().status.success());
    assert_eq!(read_descriptor(root).process_id, successor.process_id);
    stop_owned_service(root, &successor);
    assert_service_locks_stably_released(root);
}

// Another release arrives while the one before it still waits. The one that
// waits never served, so it ends itself, and only the newest takes over.
#[test]
fn of_two_new_backends_the_newest_takes_over_and_the_other_ends_itself() {
    let _fixture = process_fixture_lock();
    let CutShort {
        home,
        source,
        successor: second,
        mut paused,
    } = cut_short("dure-finished-newest-");
    let root = home.root();
    let third_release = root.join("third-release/bin/dure-control-plane");
    fs::create_dir_all(third_release.parent().unwrap()).unwrap();
    copy_fixture_executable(env!("CARGO_BIN_EXE_dure-control-plane"), &third_release);

    shorten_takeover_wait(root);
    let waits = output_past_slow_start(&mut home.activation(&third_release), || false);
    assert!(waits_for_an_older_backend(&waits), "{waits:?}");
    let third = read_descriptor(root);
    assert_ne!(third.generation, second.generation);
    // What only reads asks the one that waits from now on.
    let profiles: Value =
        serde_json::from_slice(&fs::read(root.join("backend-profiles.json")).unwrap()).unwrap();
    assert_eq!(
        profiles["profiles"][0]["expected"]["generation"],
        third.generation
    );
    wait_owned_service_exit(&second);
    let (_, ended) = home.run_record(second.process_id);
    let why = format!("{} overtook it", third.generation);
    assert_eq!(ended["endedUnused"], why, "{ended}");
    assert_eq!(ended["exit"]["cause"], "shutdown", "{ended}");
    // It waits for the one that the other waited for.
    assert!(refuses_changes(root, &third));
    let shown = home.previous();
    assert_eq!(shown["state"], "hung", "{shown}");
    assert_eq!(shown["generation"], source.generation);

    let (status, outcome) = home.end_previous(shown["process"].as_str().unwrap());
    assert_eq!(status, Some(0), "{outcome}");
    paused.ended = true;
    until(Duration::from_secs(10), "the newest backend", || {
        (!refuses_changes(root, &third)).then_some(())
    });
    assert_eq!(
        locked_service_generations(root),
        vec![third.generation.clone()]
    );
    until_nothing_is_left(&home);
    stop_owned_service(root, &third);
    assert_service_locks_stably_released(root);
}

// The advice for a backend that can't be ended is to restart the computer.
// After that nothing runs, the replacement is still open on disk, and a file
// system may have another device number.
#[test]
fn a_computer_that_restarts_during_a_replacement_has_its_backend_again() {
    let _fixture = process_fixture_lock();
    let CutShort {
        home,
        source,
        successor,
        mut paused,
    } = cut_short("dure-finished-restart-");
    let root = home.root();
    paused.kill();
    let mut newer = PausedBackend::pause(successor.process_id);
    newer.kill();
    wait_owned_service_exit(&source);
    wait_owned_service_exit(&successor);
    record_other_device_numbers(root);
    assert!(home.intent(&source.generation).exists());

    let restarted = output_with_recovery(&mut cli_command(
        root,
        &home.hmux,
        &["backend", "reconcile", "--json"],
    ));
    assert!(restarted.status.success(), "{restarted:?}");
    let current = read_descriptor(root);
    assert_eq!(current.generation, successor.generation);
    until(Duration::from_secs(10), "authority", || {
        (!refuses_changes(root, &current)).then_some(())
    });
    until_nothing_is_left(&home);
    stop_owned_service(root, &current);
    assert_service_locks_stably_released(root);
}
