//! Every row of the table in the S2b design (#1246, section 4.3), and the mixes
//! of app and backend versions in 4.7, as J1 left them: the app hosts no hub of
//! its own, so what was "in the app" is off or asked again.

use super::*;
use serde_json::json;

/// The stable app of a computer whose hub an earlier version turned on in the
/// app.
fn app() -> AppFacts {
    AppFacts {
        channel: "stable".into(),
        stable: true,
        handed_over: false,
        in_app_on: true,
    }
}

fn never_on() -> AppFacts {
    AppFacts {
        in_app_on: false,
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

/// `phone_hub.status` of a backend with every needed feature.
fn status(home: &str, owner: Option<&str>) -> BackendStatus {
    serde_json::from_value(json!({
        "schemaVersion": 1,
        "features": ([NEEDED, &["later.v1"]].concat()),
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

/// Rows 1 and 2. A backend that cannot host, or cannot take a screen, turns the
/// phones off with its notice, also before the move: nothing else hosts them.
#[test]
fn a_backend_that_lacks_one_turns_the_phones_off_with_its_notice() {
    let without = |missing: &str| {
        let mut status = status("absent", None);
        status.features.retain(|feature| feature != missing);
        says(status)
    };
    assert_eq!(NEEDED.contains(&ON_WINDOWS), cfg!(windows));
    let lacking = NEEDED.iter().map(|feature| without(feature));
    for backend in lacking.chain([BackendHub::Undeclared]) {
        for app in [app(), never_on(), dev(), handed_over()] {
            assert_eq!(
                decide(&app, &backend),
                Decision::Off(Some(Notice::BackendUnsupported)),
                "{app:?} {backend:?}"
            );
        }
    }
}

/// A backend that tries to host and can't is asked again, and the person is
/// told what keeps it: nothing they press here would help.
#[test]
fn a_backend_that_cannot_host_says_why_and_is_asked_again() {
    let lock = json!({ "step": "lock", "file": "/home/phone-hub.lock", "reason": "denied" });
    let mutes = json!({ "step": "read_mutes", "reason": "no such table" });
    let heard = |why: serde_json::Value| CannotHost::from_details(&json!({ "cannotHost": why }));
    let locked = Notice::LockFailed {
        file: "/home/phone-hub.lock".into(),
        reason: "denied".into(),
    };
    let unread = Notice::MutesUnreadable {
        reason: "no such table".into(),
    };
    for (said, notice) in [(lock, locked), (mutes, unread)] {
        let why = heard(said.clone()).unwrap();
        assert_eq!(serde_json::to_value(&why).unwrap(), said);
        assert_eq!(notice.action(), None);
        for app in [app(), never_on(), handed_over(), dev()] {
            assert_eq!(
                decide(&app, &BackendHub::CannotHost(why.clone())),
                Decision::Blocked(notice.clone())
            );
        }
    }
    assert_eq!(
        serde_json::to_value(Notice::MutesUnreadable { reason: "r".into() }).unwrap(),
        json!({ "cause": "mutes_unreadable", "reason": "r" })
    );
    // A later backend's step, and an earlier backend's refusal.
    assert_eq!(heard(json!({ "step": "later", "reason": "r" })), None);
    assert_eq!(
        CannotHost::from_details(&json!({ "disposition": "x" })),
        None
    );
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

/// A backend that did not start says nothing about what it can do. It is asked
/// again, and the phones are off meanwhile, as when the computer sleeps.
#[test]
fn a_backend_nobody_reaches_is_asked_again() {
    for app in [app(), never_on(), dev(), handed_over()] {
        assert_eq!(
            decide(&app, &BackendHub::NoAnswer),
            Decision::AskAgain,
            "{app:?}"
        );
    }
}

/// Before the backend says whose its home is, its hub serves only the released
/// app with nothing to move: another's pairing would make the home its own, or
/// give the backend a second identity.
#[test]
fn only_the_released_app_with_nothing_to_move_may_pair_first() {
    for app in [never_on(), handed_over()] {
        assert!(app.may_pair_first(), "{app:?}");
    }
    let dev_never_on = AppFacts {
        in_app_on: false,
        ..dev()
    };
    for app in [app(), dev(), dev_never_on] {
        assert!(!app.may_pair_first(), "{app:?}");
    }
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

/// Row 9. A channel that does not own the home serves no phones, and never
/// creates, moves, repairs or takes over the home, whatever state that is in.
/// Nor does one that once owned a home that is gone: the backend's route would
/// let its next pairing create the home under its channel.
#[test]
fn another_channel_serves_no_phones() {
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
                Decision::Off(None),
                "{app:?} {backend:?}"
            );
        }
    }
    for home in ["hosted", "a-later-state"] {
        let theirs = says(status(home, Some("dev-1")));
        assert_eq!(decide(&app(), &theirs), Decision::Off(None), "{home}");
    }
}

/// No answer of any backend moves an identity again after the move, for the
/// stable app or another channel whose home it still is: the backend would get
/// a second one.
#[test]
fn nothing_moves_an_identity_again_after_the_move() {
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
                !matches!(decision, Decision::HandOver),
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
        json!({ "route": "waiting", "notice": null })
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
        assert_eq!(Some(pressed), notice.action());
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
        serde_json::to_value(Route::Waiting).unwrap(),
        json!("waiting")
    );
}
