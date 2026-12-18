use super::*;
use std::path::Path;
use std::sync::mpsc;

const TOKEN: &str = "macos-proc-unique-v3:42:1765670400:12";

fn hung() -> OlderBackend {
    older_backend(
        format!(
            r#"{{"schemaVersion":1,"apiVersion":"dure.backend-previous/v1","kind":"dure.backend.previous","state":"hung","generation":"local-v1-old","release":"0.2.140","processId":4242,"startedAtMs":1765670400000,"executable":"/opt/dure/bin/dure-control-plane","checks":[{{"check":"process","ok":true}},{{"check":"lock","ok":true}}],"process":"{TOKEN}"}}"#
        )
        .as_bytes(),
    )
    .unwrap()
    .unwrap()
}

fn shown(backend: Option<OlderBackend>, end: Option<End>) -> ShownPreviousBackend {
    ShownPreviousBackend {
        backend,
        end,
        ..ShownPreviousBackend::default()
    }
}

/// A stand-in for the channel CLI, as `backend_actions_tests` runs one.
fn fake_cli(dir: &Path, stderr: &str, stdout: &str, code: i32) -> CommandSpec {
    let script = dir.join("dure.sh");
    std::fs::write(
        &script,
        format!("cat >&2 <<'ERR'\n{stderr}ERR\ncat <<'OUT'\n{stdout}\nOUT\nexit {code}\n"),
    )
    .unwrap();
    let mut command = CommandSpec::new("/bin/sh");
    command.arg(&script).capture_stderr(true);
    command
}

#[test]
fn an_older_backend_is_read_as_the_cli_reports_it() {
    let found = hung();
    assert_eq!(found.state, OlderBackendState::Hung);
    assert_eq!(found.process.as_deref(), Some(TOKEN));
    assert_eq!(found.checks.len(), 2);

    let none = r#"{"schemaVersion":1,"apiVersion":"dure.backend-previous/v1","kind":"dure.backend.previous","state":"none","checks":[]}"#;
    assert_eq!(older_backend(none.as_bytes()), Ok(None));
    // A failed check names what was recorded and what is there, and no process.
    let unverified = older_backend(
        br#"{"schemaVersion":1,"apiVersion":"dure.backend-previous/v1","kind":"dure.backend.previous","state":"unverified","checks":[{"check":"start","ok":false,"recorded":"1000","found":"5000"}]}"#,
    )
    .unwrap()
    .unwrap();
    assert_eq!(unverified.checks[0].check, CheckName::Start);
    assert!(unverified.process.is_none() && unverified.release.is_none());

    for unreadable in [
        &b"not json"[..],
        br#"{"schemaVersion":1,"apiVersion":"dure.backend-previous/v1","kind":"dure.backend.previous.error","error":{"code":"x","message":"y"}}"#,
        br#"{"schemaVersion":1,"apiVersion":"dure.backend-previous/v1","kind":"dure.backend.previous","state":"new"}"#,
    ] {
        assert!(older_backend(unreadable).is_err());
    }
}

#[test]
fn an_end_says_each_stage_and_how_it_went() {
    let dir = tempfile::tempdir().unwrap();
    let progress = |stage: &str| {
        format!(
            "{{\"schemaVersion\":1,\"kind\":\"dure.backend.end_previous.progress\",\"stage\":\"{stage}\"}}\n"
        )
    };
    let stderr = format!(
        "{}(node:42) a warning\n{}{}",
        progress("asking"),
        progress("later"),
        progress("ending")
    );
    let ran = |stdout: &str, code| {
        let stages = Mutex::new(Vec::new());
        let report = run_end(&fake_cli(dir.path(), &stderr, stdout, code), &|stage| {
            stages.lock().unwrap().push(stage)
        });
        (
            stages.into_inner().unwrap(),
            report.map(|report| report.next()),
        )
    };
    let said = |rest: &str| {
        format!(
            r#"{{"schemaVersion":1,"apiVersion":"dure.backend-previous/v1","kind":"dure.backend.end_previous",{rest}}}"#
        )
    };
    assert_eq!(
        ran(
            &said(r#""outcome":"ended","signal":"SIGTERM","release":"0.2.140""#),
            0
        ),
        (vec![End::Asking, End::Ending], Ok(Some(End::Starting)))
    );
    for (rest, next) in [
        (r#""outcome":"stillRunning""#, Some(End::StillRunning)),
        (
            r#""outcome":"refused","reason":"none""#,
            Some(End::Starting),
        ),
        (
            r#""outcome":"refused","reason":"answers""#,
            Some(End::Answered),
        ),
        (
            r#""outcome":"refused","reason":"changed""#,
            Some(End::Changed),
        ),
        (
            r#""outcome":"refused","reason":"starting""#,
            Some(End::BackendStarting),
        ),
        // It was told to stop before it was refused.
        (
            r#""outcome":"refused","reason":"unverified","signal":"SIGTERM""#,
            Some(End::StillRunning),
        ),
        (
            r#""outcome":"refused","reason":"changed","signal":"SIGTERM""#,
            None,
        ),
        // What is found of it says these.
        (r#""outcome":"refused","reason":"unverified""#, None),
        (r#""outcome":"refused","reason":"unreachable""#, None),
    ] {
        assert_eq!(ran(&said(rest), 1).1, Ok(next), "{rest}");
    }
    assert!(ran("", 2).1.is_err());
}

fn reported(outcome: EndOutcome, reason: Option<&str>) -> Result<EndReport, String> {
    Ok(EndReport {
        outcome,
        reason: reason.map(Into::into),
        signal: None,
    })
}

/// What was read of it before the backend became ready is over by then.
#[tokio::test]
async fn a_look_that_ends_after_the_backend_is_ready_shows_nothing() {
    let previous = PreviousBackend::default();
    let ready = previous.clone();
    previous
        .look(None, move || {
            ready.backend_ready();
            Ok(Some(hung()))
        })
        .await;
    assert_eq!(previous.tracked().shown, ShownPreviousBackend::default());
    previous.look(None, || Ok(Some(hung()))).await;
    assert_eq!(previous.tracked().shown, shown(Some(hung()), None));
}

/// The CLI can be missing or fail; the new backend did not start all the same.
#[tokio::test]
async fn a_failed_activation_is_said_even_when_nothing_can_be_read() {
    let previous = PreviousBackend::default();
    previous.update(|tracked| {
        tracked.shown = shown(Some(hung()), Some(End::Starting));
        tracked.last_attempt = 3;
    });
    let end_after = |attempt| {
        let previous = previous.clone();
        async move {
            previous
                .look(Some(attempt), || Err("the CLI is gone".into()))
                .await;
            let end = previous.tracked().shown.end;
            end
        }
    };
    assert_eq!(end_after(3).await, Some(End::Starting));
    assert_eq!(end_after(4).await, Some(End::NotStarted));
    previous.update(|tracked| tracked.shown.end = Some(End::Answered));
    assert_eq!(end_after(5).await, None);
}

#[tokio::test]
async fn every_window_hears_that_the_current_backend_is_being_started() {
    let previous = PreviousBackend::default();
    let seen = previous.clone();
    let started = previous
        .while_starting_current(async {
            assert!(seen.tracked().shown.starting_current);
            let again = seen.while_starting_current(async { Ok(()) }).await;
            assert!(again.is_err(), "it was started twice");
            assert!(seen.tracked().shown.starting_current);
            Err("it could not take over".to_string())
        })
        .await;
    assert_eq!(started, Err("it could not take over".into()));
    assert!(!previous.tracked().shown.starting_current);
}

/// How an end went is said together with what is there now.
#[tokio::test]
async fn an_end_that_found_another_process_says_so_and_shows_that_one() {
    let other = OlderBackend {
        process_id: Some(7),
        process: Some("macos-proc-unique-v3:7:1765670400:1".into()),
        ..hung()
    };
    let (tell, told) = mpsc::channel();
    let previous = PreviousBackend::default();
    previous.update(|tracked| tracked.found(Some(hung()), Some(1)));
    assert!(previous
        .0
        .tell
        .set(Box::new(move |shown: &ShownPreviousBackend| {
            tell.send(shown.clone()).unwrap()
        }))
        .is_ok());
    let there = other.clone();
    previous
        .end(
            ManagedBackendCoordinatorHandle::starting_for_test(),
            move |_: &dyn Fn(End)| {
                after_end(reported(EndOutcome::Refused, Some("changed")), || {
                    Ok(Some(there))
                })
            },
        )
        .await;
    assert_eq!(
        told.try_iter().collect::<Vec<_>>(),
        [
            shown(Some(hung()), Some(End::Asking)),
            shown(Some(other), Some(End::Changed)),
        ]
    );
}

#[test]
fn one_that_ended_after_all_leaves_the_new_one_to_start() {
    for report in [
        reported(EndOutcome::StillRunning, None),
        reported(EndOutcome::Refused, Some("unverified")),
        Err("the CLI gave no report".into()),
    ] {
        assert_eq!(after_end(report, || Ok(None)), (Some(End::Starting), None));
    }
    // What can't be read again changes nothing about how it went.
    assert_eq!(
        after_end(reported(EndOutcome::StillRunning, None), || Err(
            "it broke".into()
        )),
        (Some(End::StillRunning), None)
    );
}

#[test]
fn a_window_gets_one_flat_record() {
    let told = |end| serde_json::to_value(ToldPreviousBackend::from(&shown(None, end))).unwrap();
    assert_eq!(
        told(Some(End::StillRunning)),
        serde_json::json!({
            "appVersion": env!("CARGO_PKG_VERSION"),
            "backend": null,
            "end": "stillRunning",
            "startingCurrent": false,
            "underWay": false,
        })
    );
    for end in [End::Asking, End::Ending, End::Starting, End::Answered] {
        assert_eq!(told(Some(end))["underWay"], true, "{end:?}");
    }
}

#[test]
fn only_a_process_token_reaches_the_cli() {
    assert!(valid_process(TOKEN));
    assert!(valid_process("linux-proc-start-v2:0:1"));
    for refused in ["", "4242", "--force", "-a:b", "a:b c", "a:b/../c", "A:b"] {
        assert!(!valid_process(refused), "{refused}");
    }
    assert!(!valid_process(&format!(
        "a:{}",
        "1".repeat(MAX_PROCESS_CHARS)
    )));
}

#[test]
fn an_end_stays_shown_until_a_later_activation_says_how_the_new_backend_does() {
    let mut tracked = Tracked::default();
    // Nothing to end.
    assert!(!tracked.asked_to_end());
    tracked.found(Some(hung()), Some(1));
    assert_eq!(tracked.shown, shown(Some(hung()), None));
    assert!(tracked.asked_to_end());
    // One at a time, and nothing found meanwhile ends it.
    assert!(!tracked.asked_to_end());
    tracked.found(None, Some(2));
    assert_eq!(tracked.shown, shown(Some(hung()), Some(End::Asking)));

    // The activation under way when it was gone couldn't know that.
    tracked.shown.end = Some(End::Starting);
    tracked.last_attempt = 3;
    tracked.found(None, Some(3));
    tracked.found(None, None);
    assert_eq!(tracked.shown.end, Some(End::Starting));
    // A later one that failed says that the new one isn't there yet, until
    // the backend is ready.
    tracked.found(None, Some(4));
    tracked.found(None, Some(5));
    assert_eq!(tracked.shown, shown(Some(hung()), Some(End::NotStarted)));
    // And something in the way again is shown as that.
    tracked.found(Some(hung()), Some(6));
    assert_eq!(tracked.shown, shown(Some(hung()), None));
}

#[test]
fn how_an_end_went_is_said_while_the_same_process_is_in_the_way() {
    for end in [End::StillRunning, End::Changed, End::Failed] {
        let mut tracked = Tracked {
            shown: shown(Some(hung()), Some(end)),
            ..Tracked::default()
        };
        tracked.found(Some(hung()), Some(1));
        assert_eq!(tracked.shown.end, Some(end));
        let other = OlderBackend {
            process_id: Some(7),
            ..hung()
        };
        tracked.found(Some(other.clone()), Some(2));
        assert_eq!(tracked.shown, shown(Some(other), None));
        tracked.found(None, Some(3));
        assert_eq!(tracked.shown, ShownPreviousBackend::default());
    }
}

#[tokio::test]
async fn every_window_hears_each_stage_and_the_activation_starts_at_once() {
    let (tell, told) = mpsc::channel();
    let previous = PreviousBackend::default();
    assert!(previous
        .0
        .tell
        .set(Box::new(move |shown: &ShownPreviousBackend| {
            tell.send(shown.end).unwrap()
        }))
        .is_ok());
    previous.update(|tracked| tracked.found(Some(hung()), Some(1)));

    let backend = ManagedBackendCoordinatorHandle::starting_for_test();
    let retried = backend.clone();
    let woken = tokio::spawn(async move { retried.retried_for_test().await });
    let ended = |on_stage: &dyn Fn(End)| {
        on_stage(End::Asking);
        on_stage(End::Ending);
        after_end(reported(EndOutcome::Ended, None), || panic!("it is gone"))
    };
    previous.end(backend.clone(), ended).await;
    assert_eq!(
        told.try_iter().collect::<Vec<_>>(),
        [
            None,
            Some(End::Asking),
            Some(End::Ending),
            Some(End::Starting)
        ]
    );
    tokio::time::timeout(Duration::from_secs(3), woken)
        .await
        .expect("the activation waited out its pause")
        .unwrap();

    // Another end is refused while this one is under way.
    previous
        .end(backend, |_: &dyn Fn(End)| panic!("a second end ran"))
        .await;
    // It goes with the backend being ready.
    previous.backend_ready();
    assert_eq!(previous.tracked().shown, ShownPreviousBackend::default());
}

/// An activation already under way can succeed before the end is reported.
#[tokio::test]
async fn a_backend_that_became_ready_meanwhile_leaves_nothing_shown() {
    let previous = PreviousBackend::default();
    previous.update(|tracked| tracked.found(Some(hung()), Some(1)));
    previous
        .end(
            ManagedBackendCoordinatorHandle::disabled(),
            |_: &dyn Fn(End)| after_end(reported(EndOutcome::Refused, Some("none")), || Ok(None)),
        )
        .await;
    assert_eq!(previous.tracked().shown, ShownPreviousBackend::default());
}
