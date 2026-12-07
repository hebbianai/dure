//! Every row of the table in the S2b design (#1246, section 4.3), and the mixes
//! of app and backend versions in 4.7.

use super::*;
use serde_json::json;

/// The stable app of a computer whose hub is on in the app.
fn app() -> AppFacts {
    AppFacts {
        channel: "stable".into(),
        stable: true,
        handed_over: false,
        in_app_on: true,
        in_app_server_id: Some("server-app".into()),
    }
}

fn never_on() -> AppFacts {
    AppFacts {
        in_app_on: false,
        in_app_server_id: None,
        ..app()
    }
}

fn handed_over() -> AppFacts {
    AppFacts {
        handed_over: true,
        ..never_on()
    }
}

fn dev() -> AppFacts {
    AppFacts {
        channel: "dev-1".into(),
        stable: false,
        ..app()
    }
}

/// `phone_hub.status` of a backend with both features.
fn status(home: &str, owner: Option<&str>) -> BackendStatus {
    serde_json::from_value(json!({
        "schemaVersion": 1,
        "features": ["host.v1", "screen.v1", "later.v1"],
        "home": home,
        "detail": (home == "broken").then_some("a file is missing"),
        "fingerprint": null,
        "serverId": (home == "hosted").then_some("server-home"),
        "ownerChannel": owner,
        "screen": null,
        "devices": 0,
        "relay": { "running": false },
    }))
    .expect("the backend's status")
}

fn says(status: BackendStatus) -> BackendHub {
    BackendHub::Status(status)
}

/// Rows 1 and 2. A backend that cannot host, or cannot take a screen, leaves
/// everything as it was, until the phones have moved: then no second identity
/// may appear in the app.
#[test]
fn a_backend_that_cannot_do_both_changes_nothing_before_the_move() {
    let without = |missing: &str| {
        let mut status = status("absent", None);
        status.features.retain(|feature| feature != missing);
        says(status)
    };
    for backend in [
        BackendHub::Undeclared,
        without("host.v1"),
        without("screen.v1"),
    ] {
        for app in [app(), never_on(), dev()] {
            assert_eq!(decide(&app, &backend), Decision::InApp, "{backend:?}");
        }
        assert_eq!(
            decide(&handed_over(), &backend),
            Decision::Off(Some(Notice::BackendUnsupported)),
            "{backend:?}"
        );
    }
}

/// Row 3. A backend that is starting or handing over decides nothing. A state
/// this app does not know decides nothing either for the app whose home it is.
#[test]
fn a_backend_that_does_not_answer_yet_is_asked_again() {
    for app in [app(), never_on(), handed_over(), dev()] {
        assert_eq!(decide(&app, &BackendHub::NotYet), Decision::AskAgain);
    }
    for app in [app(), never_on(), handed_over()] {
        for owner in [None, Some("stable")] {
            let later = says(status("a-later-state", owner));
            assert_eq!(decide(&app, &later), Decision::AskAgain, "{owner:?}");
        }
    }
    let theirs = says(status("a-later-state", Some("dev-1")));
    assert_eq!(decide(&dev(), &theirs), Decision::AskAgain);
}

/// A backend that did not start says nothing about what it can do. The app's
/// phones are served as before, unless they live in that backend.
#[test]
fn a_backend_nobody_reaches_does_not_take_the_phones_away() {
    for app in [app(), never_on(), dev()] {
        assert_eq!(decide(&app, &BackendHub::NoAnswer), Decision::InApp);
    }
    assert_eq!(
        decide(&handed_over(), &BackendHub::NoAnswer),
        Decision::AskAgain
    );
}

/// A status without its home is not a home that is absent: that one would be
/// filled.
#[test]
fn a_status_that_leaves_out_the_home_is_not_read() {
    let read = serde_json::from_value::<BackendStatus>(json!({ "features": ["host.v1"] }));
    assert!(read.is_err());
}

/// Row 4. The owner attaches: the released app, also when the move was cut
/// short before its own copies were renamed, and a channel that QA made owner.
#[test]
fn the_homes_owner_attaches() {
    let ours = says(status("hosted", Some("stable")));
    for app in [app(), never_on(), handed_over()] {
        assert_eq!(decide(&app, &ours), Decision::Attach);
    }
    let theirs = says(status("hosted", Some("dev-1")));
    assert_eq!(decide(&dev(), &theirs), Decision::Attach);
}

/// Rows 5 and 6. Only a hub the person turned on moves, and only once. An app
/// whose home was removed by hand starts again with the next pairing.
#[test]
fn an_absent_home_is_filled_by_the_stable_app_that_has_a_hub() {
    let absent = says(status("absent", None));
    assert_eq!(decide(&app(), &absent), Decision::HandOver);
    assert_eq!(decide(&never_on(), &absent), Decision::WaitForPairing);
    assert_eq!(decide(&handed_over(), &absent), Decision::WaitForPairing);
    let moved_again = AppFacts {
        handed_over: true,
        ..app()
    };
    assert_eq!(decide(&moved_again, &absent), Decision::WaitForPairing);
}

/// Rows 7 and 8.
#[test]
fn a_home_that_is_a_copy_or_broken_is_told_to_the_stable_app() {
    for app in [app(), never_on(), handed_over()] {
        assert_eq!(
            decide(&app, &says(status("copied", None))),
            Decision::Off(Some(Notice::Copied))
        );
        assert_eq!(
            decide(&app, &says(status("broken", None))),
            Decision::Off(Some(Notice::Broken {
                reason: "a file is missing".into()
            }))
        );
    }
}

/// Row 9. A channel that does not own the home hosts in the app as today and
/// never creates, moves, repairs or takes over the home, whatever state that is
/// in. So does one that once owned a home that is gone: the backend's route
/// would let its next pairing create the home under its channel.
#[test]
fn another_channel_keeps_its_own_hub() {
    let once_moved = AppFacts {
        channel: "dev-1".into(),
        stable: false,
        ..handed_over()
    };
    for backend in [
        status("absent", None),
        status("hosted", Some("stable")),
        status("copied", None),
        status("copied", Some("stable")),
        status("broken", None),
        status("a-later-state", None),
        status("a-later-state", Some("stable")),
    ] {
        for app in [dev(), once_moved.clone()] {
            assert_eq!(
                decide(&app, &says(backend.clone())),
                Decision::InApp,
                "{app:?} {backend:?}"
            );
        }
    }
    for home in ["hosted", "a-later-state"] {
        let theirs = says(status(home, Some("dev-1")));
        assert_eq!(decide(&app(), &theirs), Decision::InApp, "{home}");
    }
}

/// Two dialers of one identity take the phones from each other, so the app
/// never hosts an identity the backend already does, whoever owns it.
#[test]
fn an_identity_the_backend_hosts_is_never_hosted_in_the_app() {
    let same = AppFacts {
        in_app_server_id: Some("server-home".into()),
        ..dev()
    };
    for moved in [false, true] {
        let same = AppFacts {
            handed_over: moved,
            ..same.clone()
        };
        let backend = says(status("hosted", Some("stable")));
        assert_eq!(decide(&same, &backend), Decision::Off(None));
    }
}

/// No answer of any backend makes the stable app host again after it handed
/// over, nor another channel whose home it still is.
#[test]
fn nothing_brings_the_in_app_hub_back_after_the_move() {
    let homes = |owners: &[Option<&str>]| {
        let mut backends = vec![
            BackendHub::Undeclared,
            BackendHub::NotYet,
            BackendHub::NoAnswer,
        ];
        for home in ["absent", "hosted", "copied", "broken", "later"] {
            for owner in owners {
                backends.push(says(status(home, *owner)));
            }
        }
        backends
    };
    for (channel, backends) in [
        ("stable", homes(&[None, Some("stable"), Some("dev-1")])),
        ("dev-1", homes(&[Some("dev-1")])),
    ] {
        let app = AppFacts {
            channel: channel.into(),
            stable: channel == "stable",
            handed_over: true,
            ..app()
        };
        for backend in &backends {
            let decision = decide(&app, backend);
            assert!(
                !matches!(decision, Decision::InApp | Decision::HandOver),
                "{channel} {backend:?}: {decision:?}"
            );
        }
    }
}

/// The Settings page reads these shapes (`src/lib/hub/hostState.ts`).
#[test]
fn the_page_reads_the_state_as_its_typescript_does() {
    assert_eq!(
        serde_json::to_value(HostState::default()).unwrap(),
        json!({ "route": "in_app", "notice": null })
    );
    let reason = || "unreadable".to_string();
    for (notice, shape, action) in [
        (Notice::Copied, json!({ "cause": "copied" }), "turn_on_here"),
        (
            Notice::Broken { reason: reason() },
            json!({ "cause": "broken", "reason": "unreadable" }),
            "start_over",
        ),
        (
            Notice::BackendUnsupported,
            json!({ "cause": "backend_unsupported" }),
            "use_this_apps_backend",
        ),
        (
            Notice::HandoverFailed { reason: reason() },
            json!({ "cause": "handover_failed", "reason": "unreadable" }),
            "try_again",
        ),
    ] {
        let pressed: Action = serde_json::from_value(json!(action)).unwrap();
        assert_eq!(pressed, notice.action());
        let state = HostState {
            route: Route::Backend,
            notice: Some(notice),
        };
        assert_eq!(
            serde_json::to_value(state).unwrap(),
            json!({ "route": "backend", "notice": shape })
        );
    }
    assert_eq!(
        serde_json::to_value(Route::Moving).unwrap(),
        json!("moving")
    );
}
