use super::*;
use crate::identity::Redeemed;
use crate::server::HubServices;
use crate::test_hub::TestHub;
use dure_hub_protocol::frame::{FrameError, MAX_HELLO_BYTES};
use dure_hub_protocol::hello::{self, HelloError, HubRequest};
use std::sync::Barrier;

fn hub() -> TestHub {
    TestHub::start(|services| services)
}

fn named(name: &str) -> RedemptionId {
    name.to_string().into()
}

/// What a phone that greets `hub` with `secret` is told: its device id and
/// its token.
fn redeem(
    hub: &TestHub,
    secret: &str,
    name: &str,
    label: &str,
) -> Result<(String, String), HelloError> {
    let request = HubRequest::RedeemOfferV1 {
        redemption_id: named(name),
        device_label: label.into(),
        known_as: None,
    };
    let mut tls = hub.send(&hello::encode_hello_for(secret, request).unwrap());
    let ack = hello::read_ack(&mut tls)?;
    Ok((ack.device_id, redemption::read(&mut tls)?))
}

/// What a phone that lists the sessions with `token` hears first.
fn greet(hub: &TestHub, token: &str) -> Result<String, HelloError> {
    let greeting = hello::encode_hello_for(token, HubRequest::Catalog).unwrap();
    hello::read_ack(&mut hub.send(&greeting)).map(|ack| ack.device_id)
}

/// The end a phone reads as "you need a new code".
fn is_clean_close<T>(answer: &Result<T, HelloError>) -> bool {
    matches!(answer, Err(HelloError::Frame(FrameError::Closed)))
}

/// The end a phone reads as "could not connect", which changes nothing on it.
fn is_lost_connection<T>(answer: &Result<T, HelloError>) -> bool {
    matches!(answer, Err(HelloError::Frame(FrameError::Truncated(_))))
}

#[test]
fn a_code_registers_the_phone_that_redeems_it_and_nobody_before() {
    let hub = hub();
    let code = hub.codes.draw("My phone".into()).unwrap();
    assert_eq!(hub.devices(), ["test phone"]);

    let (device_id, token) = redeem(&hub, &code.secret, "name-1", "Pixel 11").unwrap();

    assert_eq!(device_id, code.device_id);
    assert_eq!(hub.devices(), ["test phone", "Pixel 11"]);
    assert_ne!(token, code.secret);
    let listed = || {
        hub.registry()
            .list(None)
            .unwrap()
            .remove(1)
            .redeemed
            .unwrap()
    };
    let Redeemed { at_ms, connected } = listed();
    assert!(at_ms > 0);
    assert!(!connected, "redeeming is not connecting with the token");

    assert_eq!(greet(&hub, &token).unwrap(), device_id);
    assert_eq!(
        listed(),
        Redeemed {
            at_ms,
            connected: true
        }
    );
}

#[test]
fn another_phone_with_the_same_code_is_refused() {
    let hub = hub();
    let code = hub.codes.draw("My phone".into()).unwrap();
    redeem(&hub, &code.secret, "name-1", "First").unwrap();

    let second = redeem(&hub, &code.secret, "name-2", "Second");

    assert!(is_clean_close(&second), "{second:?}");
    assert_eq!(hub.devices(), ["test phone", "First"]);
}

/// The answer was lost on the way, and the phone asks again.
#[test]
fn the_phone_that_redeemed_a_code_gets_the_same_answer_again() {
    let hub = hub();
    let code = hub.codes.draw("My phone".into()).unwrap();

    let first = redeem(&hub, &code.secret, "name-1", "First").unwrap();
    let again = redeem(&hub, &code.secret, "name-1", "First").unwrap();

    assert_eq!(first, again);
    assert_eq!(hub.devices(), ["test phone", "First"]);
}

/// What a phone that redeems is told: its device id and token, or why not.
type Answer = Result<(String, String), HelloError>;

/// Answers of `count` connections that redeem one code at the same moment.
fn at_once(count: usize, name: impl Fn(usize) -> String + Sync) -> (TestHub, Vec<Answer>) {
    let hub = hub();
    let code = hub.codes.draw("My phone".into()).unwrap();
    let start = Barrier::new(count);
    let answers = std::thread::scope(|scope| {
        let phones: Vec<_> = (0..count)
            .map(|index| {
                let (hub, secret, start, name) = (&hub, &code.secret, &start, name(index));
                scope.spawn(move || {
                    start.wait();
                    redeem(hub, secret, &name, "Phone")
                })
            })
            .collect();
        phones
            .into_iter()
            .map(|phone| phone.join().unwrap())
            .collect()
    });
    (hub, answers)
}

#[test]
fn a_double_tap_registers_one_device() {
    let (hub, answers) = at_once(6, |_| "name-1".into());

    let first = answers[0].as_ref().unwrap();
    for answer in &answers {
        assert_eq!(answer.as_ref().unwrap(), first);
    }
    assert_eq!(hub.devices(), ["test phone", "Phone"]);
}

#[test]
fn of_two_phones_at_once_one_gets_the_code() {
    let (hub, answers) = at_once(6, |index| format!("name-{index}"));

    let (won, lost): (Vec<_>, Vec<_>) = answers.iter().partition(|answer| answer.is_ok());
    assert_eq!(won.len(), 1);
    assert!(lost.into_iter().all(is_clean_close), "{answers:?}");
    assert_eq!(hub.devices(), ["test phone", "Phone"]);
}

/// The two credentials never stand in for each other.
#[test]
fn a_device_token_redeems_nothing_and_a_secret_greets_as_nobody() {
    let hub = hub();
    let code = hub.codes.draw("My phone".into()).unwrap();

    let redeemed = redeem(&hub, hub.token(), "name-1", "Another phone");
    assert!(is_clean_close(&redeemed), "{redeemed:?}");

    let greeted = greet(&hub, &code.secret);
    assert!(is_lost_connection(&greeted), "{greeted:?}");
    assert_eq!(hub.devices(), ["test phone"]);
    redeem(&hub, &code.secret, "name-1", "Phone").expect("the code is still good");
}

#[test]
fn a_secret_this_hub_never_drew_is_refused() {
    let hub = hub();
    hub.codes.draw("My phone".into()).unwrap();
    for secret in ["", "guess"] {
        let answer = redeem(&hub, secret, "name-1", "Phone");
        assert!(is_clean_close(&answer), "{secret:?}: {answer:?}");
        assert_eq!(hub.devices(), ["test phone"]);
    }
}

/// A host that draws no codes still says so, rather than leaving the phone to
/// try again.
#[test]
fn a_hub_without_codes_refuses_every_secret() {
    let hub = TestHub::start(|services| HubServices {
        codes: None,
        ..services
    });
    let answer = redeem(&hub, "guess", "name-1", "Phone");
    assert!(is_clean_close(&answer), "{answer:?}");
}

/// Phones delete a saved pairing on a clean close. Besides a refused
/// redemption, only a phone this hub removed, and that asked to be told, gets
/// one (#1413): an unknown token or a greeting the hub cannot read never does.
#[test]
fn a_greeting_the_hub_cannot_take_ends_without_a_clean_close() {
    let hub = hub();
    let unknown_token = greet(&hub, &"A".repeat(43));
    assert!(is_lost_connection(&unknown_token), "{unknown_token:?}");

    let mut unreadable = 2u32.to_be_bytes().to_vec();
    unreadable.extend_from_slice(b"[]");
    let another_version = dure_hub_protocol::frame::encode(
        &serde_json::json!({ "hub_hello_version": 999, "token": "t" }),
        MAX_HELLO_BYTES,
    )
    .unwrap();
    for greeting in [unreadable, another_version] {
        let answer = hello::read_ack(&mut hub.send(&greeting));
        assert!(is_lost_connection(&answer), "{answer:?}");
    }
}

/// The phone reads a lost connection and may try the same code again, so a
/// list that could not be written must not have used it up.
#[test]
fn a_device_that_could_not_be_saved_leaves_the_code_good() {
    let hub = hub();
    let code = hub.codes.draw("My phone".into()).unwrap();
    let list = hub.registry().root().join("hub-devices.json");
    let saved = std::fs::read(&list).unwrap();
    std::fs::write(&list, b"not a list").unwrap();

    let failed = redeem(&hub, &code.secret, "name-1", "Phone");
    assert!(is_lost_connection(&failed), "{failed:?}");

    std::fs::write(&list, saved).unwrap();
    redeem(&hub, &code.secret, "name-1", "Phone").unwrap();
    assert_eq!(hub.devices(), ["test phone", "Phone"]);
}

#[test]
fn removing_a_device_also_takes_its_code_away() {
    let hub = hub();
    let registry = hub.registry();

    // Before anyone redeemed it.
    let unused = hub.codes.draw("My phone".into()).unwrap();
    let one = |device_id| hub.codes.revoke(registry, Whom::One(device_id)).unwrap();
    let taken = one(&unused.device_id);
    assert!(taken.code && taken.phones.is_empty());
    assert!(!one(&unused.device_id).any());
    let late = redeem(&hub, &unused.secret, "name-1", "Phone");
    assert!(is_clean_close(&late), "{late:?}");

    // And after: the phone that redeemed it cannot come back with it.
    let used = hub.codes.draw("My phone".into()).unwrap();
    let (device_id, token) = redeem(&hub, &used.secret, "name-1", "Phone").unwrap();
    let removed = one(&device_id).phones;
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].device_id, device_id);
    let again = redeem(&hub, &used.secret, "name-1", "Phone");
    assert!(is_clean_close(&again), "{again:?}");
    assert!(greet(&hub, &token).is_err());
    assert_eq!(hub.devices(), ["test phone"]);
}

/// Removed on the list alone, by another writer of it.
#[test]
fn a_device_removed_elsewhere_is_not_handed_out_again() {
    let root = tempfile::tempdir().unwrap();
    let registry = DeviceRegistry::new(root.path());
    let codes = PairingCodes::default();
    let code = codes.draw("My phone".into()).unwrap();
    let redeem = || {
        codes.redeem(
            &registry,
            &code.secret,
            &named("name-1"),
            &Phone::named(""),
            Moment::now(),
        )
    };
    redeem().unwrap();

    registry.revoke(&code.device_id).unwrap();

    assert!(matches!(redeem(), Err(Unredeemed::Refused)));
    assert!(registry.load().unwrap().is_empty());
}

/// A server's hub keeps who the phone said it is at the computer that drew
/// the code, so that computer can remove it there too, and lists it. A name
/// of another shape is a stranger's text, and is not kept.
#[test]
fn a_redemption_keeps_who_the_phone_is_at_the_computer_that_drew_the_code() {
    let root = tempfile::tempdir().unwrap();
    let registry = DeviceRegistry::new(root.path());
    let codes = PairingCodes::default();
    let laptop = KnownAs {
        computer: dure_hub_protocol::fingerprint::of_der(b"the laptop's certificate"),
        device_id: "device_0123456789abcdef".into(),
    };
    let stranger = KnownAs {
        device_id: "../device".into(),
        ..laptop.clone()
    };
    for (said, kept) in [(&laptop, Some(&laptop)), (&stranger, None)] {
        let code = codes.draw("My phone".into()).unwrap();
        let phone = Phone {
            label: "Pixel",
            known_as: Some(said),
        };
        let device = codes
            .redeem(
                &registry,
                &code.secret,
                &named("name-1"),
                &phone,
                Moment::now(),
            )
            .unwrap();
        assert_eq!(device.known_as.as_ref(), kept);
        let listed = registry.list(None).unwrap();
        let listed = listed
            .iter()
            .find(|listed| listed.device_id == code.device_id)
            .unwrap();
        assert_eq!(listed.known_as.as_ref(), kept);
    }
}

/// The Host keeps which computer drew the code, by that computer's request. A
/// phone that says it is somebody at another one gets nothing, and the code is
/// as good as before for the right phone. One that says nothing of itself is
/// let in, and says nothing.
#[test]
fn a_phone_that_names_another_computer_than_the_one_that_drew_the_code_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let registry = DeviceRegistry::new(root.path());
    let codes = PairingCodes::default();
    let computer = |of: &[u8]| dure_hub_protocol::fingerprint::of_der(of);
    let drawn = Drawn {
        by: computer(b"laptop"),
        over_ms: 1_800_000_000_000,
    };
    let at = |of: &[u8]| KnownAs {
        computer: computer(of),
        device_id: "device_1".into(),
    };
    let redeem = |code: &DrawnCode, known_as: Option<&KnownAs>| {
        let phone = Phone {
            label: "Pixel",
            known_as,
        };
        codes.redeem(
            &registry,
            &code.secret,
            &named("name-1"),
            &phone,
            Moment::now(),
        )
    };
    let code = codes.draw_for("My phone".into(), drawn.clone()).unwrap();
    let refused = redeem(&code, Some(&at(b"desktop")));
    assert!(matches!(refused, Err(Unredeemed::Refused)));
    assert!(registry.load().unwrap().is_empty());
    redeem(&code, Some(&at(b"laptop"))).unwrap();

    let code = codes.draw_for("My phone".into(), drawn.clone()).unwrap();
    redeem(&code, None).unwrap();
    // Read again from the disk.
    let listed = DeviceRegistry::new(root.path()).list(None).unwrap();
    let said: Vec<_> = listed
        .iter()
        .map(|phone| (phone.drawn.clone(), phone.known_as.clone()))
        .collect();
    assert_eq!(
        said,
        [
            (Some(drawn.clone()), Some(at(b"laptop"))),
            (Some(drawn), None)
        ]
    );
}

/// A computer hears from a phone's greeting whether its app says which servers
/// it holds, and from nothing else.
#[test]
fn a_greeting_says_whether_the_app_tells_its_hosts() {
    let hub = hub();
    let code = hub.codes.draw("My phone".into()).unwrap();
    let (device_id, token) = redeem(&hub, &code.secret, "name-1", "Pixel").unwrap();
    let tells = || {
        let mut phones = hub.registry().list(None).unwrap().into_iter();
        let phone = phones.find(|phone| phone.device_id == device_id);
        phone.unwrap().tells_held_hosts
    };
    assert_eq!(tells(), None);
    greet(&hub, &token).unwrap();
    assert_eq!(tells(), Some(false));
    let greeting = hello::encode_phone_hello_for(&token, HubRequest::Catalog).unwrap();
    hello::read_ack(&mut hub.send(&greeting)).unwrap();
    assert_eq!(tells(), Some(true));
}

/// `moment`, with only one of its clocks moved on by `span`.
fn one_clock_after(moment: Moment, span: Duration) -> [Moment; 2] {
    let later = moment.after(span);
    [
        Moment {
            wall: moment.wall,
            ..later
        },
        Moment {
            monotonic: moment.monotonic,
            ..later
        },
    ]
}

#[test]
fn a_code_ends_with_its_time_on_either_clock() {
    let second = Duration::from_secs(1);
    let root = tempfile::tempdir().unwrap();
    let registry = DeviceRegistry::new(root.path());
    let drawn_at = Moment::now();
    let redeem = |codes: &PairingCodes, code: &DrawnCode, now| {
        codes.redeem(
            &registry,
            &code.secret,
            &named("name-1"),
            &Phone::named(""),
            now,
        )
    };
    for late in one_clock_after(drawn_at, CODE_LIFETIME) {
        let codes = PairingCodes::default();
        let code = codes.draw_at("My phone".into(), None, drawn_at).unwrap();
        assert!(matches!(
            redeem(&codes, &code, late),
            Err(Unredeemed::Refused)
        ));
    }

    // In its last second it is good, and the time to repeat starts there.
    let codes = PairingCodes::default();
    let code = codes.draw_at("My phone".into(), None, drawn_at).unwrap();
    let redeemed_at = drawn_at.after(CODE_LIFETIME - second);
    let device = redeem(&codes, &code, redeemed_at).unwrap();
    let repeated = redeem(&codes, &code, redeemed_at.after(REPEAT_WINDOW - second)).unwrap();
    assert_eq!(repeated, device);
    // A repeat outlives the code in memory only on the list, which keeps the
    // wall clock alone: only the phone holding both secret and name gains from
    // a clock set back.
    let [monotonic_late, wall_late] = one_clock_after(redeemed_at, REPEAT_WINDOW);
    assert!(matches!(
        redeem(&codes, &code, wall_late),
        Err(Unredeemed::Refused)
    ));
    assert_eq!(redeem(&codes, &code, monotonic_late).unwrap(), device);
    assert!(matches!(
        codes.redeem(
            &registry,
            &code.secret,
            &named("name-2"),
            &Phone::named(""),
            monotonic_late
        ),
        Err(Unredeemed::Refused)
    ));
    assert_eq!(registry.load().unwrap(), [device]);
}

#[test]
fn a_redemption_without_a_name_is_refused() {
    let hub = hub();
    let code = hub.codes.draw("My phone".into()).unwrap();
    let answer = redeem(&hub, &code.secret, "", "Phone");
    assert!(is_clean_close(&answer), "{answer:?}");
    redeem(&hub, &code.secret, "name-1", "Phone").expect("the code is still good");
}

#[test]
fn only_the_latest_codes_are_kept() {
    let root = tempfile::tempdir().unwrap();
    let registry = DeviceRegistry::new(root.path());
    let codes = PairingCodes::default();
    let drawn: Vec<_> = (0..=MOST_CODES)
        .map(|_| codes.draw("My phone".into()).unwrap())
        .collect();
    let redeem = |code: &DrawnCode| {
        codes.redeem(
            &registry,
            &code.secret,
            &named("name-1"),
            &Phone::named(""),
            Moment::now(),
        )
    };
    assert!(matches!(redeem(&drawn[0]), Err(Unredeemed::Refused)));
    let redeemed = redeem(&drawn[1]).unwrap();
    assert!(redeem(&drawn[MOST_CODES]).is_ok());

    // Pushed out after it was redeemed, it is still the same phone's.
    for _ in 0..MOST_CODES {
        codes.draw("My phone".into()).unwrap();
    }
    assert_eq!(redeem(&drawn[1]).unwrap(), redeemed);
}

/// The answer was lost and the app quit, or the backend was replaced, before
/// the phone asked again: it is still the same phone, and nobody else's.
#[test]
fn a_phone_repeats_its_redemption_after_the_hub_started_again() {
    let root = tempfile::tempdir().unwrap();
    let registry = DeviceRegistry::new(root.path());
    let before = PairingCodes::default();
    let code = before.draw("My phone".into()).unwrap();
    let now = Moment::now();
    let device = before
        .redeem(
            &registry,
            &code.secret,
            &named("name-1"),
            &Phone::named("Pixel"),
            now,
        )
        .unwrap();
    let kept = std::fs::read_to_string(root.path().join("hub-devices.json")).unwrap();
    assert!(!kept.contains(&code.secret), "the secret is not on disk");
    assert!(!kept.contains("name-1"), "the name is not on disk");

    let after = PairingCodes::default();
    let redeem =
        |name: &str, at| after.redeem(&registry, &code.secret, &named(name), &Phone::named(""), at);
    assert_eq!(redeem("name-1", now).unwrap(), device);
    assert!(matches!(redeem("name-2", now), Err(Unredeemed::Refused)));
    assert!(matches!(
        redeem("name-1", now.after(REPEAT_WINDOW)),
        Err(Unredeemed::Refused)
    ));
    assert_eq!(registry.load().unwrap(), [device]);
}

/// A screen that draws a new code takes the old one back, and must never
/// remove the phone that has just used it.
#[test]
fn only_a_code_nobody_redeemed_is_taken_back() {
    let hub = hub();
    let registry = hub.registry();

    let unused = hub.codes.draw("My phone".into()).unwrap();
    assert_eq!(
        hub.codes.withdraw(registry, &unused.device_id).unwrap(),
        Withdrawal::Withdrawn
    );
    let late = redeem(&hub, &unused.secret, "name-1", "Phone");
    assert!(is_clean_close(&late), "{late:?}");

    let used = hub.codes.draw("My phone".into()).unwrap();
    let (_, token) = redeem(&hub, &used.secret, "name-1", "Phone").unwrap();
    assert_eq!(
        hub.codes.withdraw(registry, &used.device_id).unwrap(),
        Withdrawal::Redeemed
    );
    assert_eq!(greet(&hub, &token).unwrap(), used.device_id);
    assert_eq!(
        redeem(&hub, &used.secret, "name-1", "Phone").unwrap().1,
        token,
        "the phone may still repeat it"
    );

    assert_eq!(
        hub.codes.withdraw(registry, "device_unknown").unwrap(),
        Withdrawal::Gone
    );
    // Forgotten by a hub that started again, but on the list.
    let restarted = PairingCodes::default();
    assert_eq!(
        restarted.withdraw(registry, &used.device_id).unwrap(),
        Withdrawal::Redeemed
    );
    assert_eq!(hub.devices(), ["test phone", "Phone"]);
}

/// The name is a stranger's text, and the person decides by it whether to keep
/// the device.
#[test]
fn a_phone_names_itself_in_one_short_visible_line() {
    for (sent, listed) in [
        ("Pixel 11", "Pixel 11"),
        ("  내\t폰 \r\n 2 ", "내 폰 2"),
        ("My\u{0}phone\u{1b}[31m", "My phone [31m"),
        ("phone\u{202e}enohp\u{200b}", "phoneenohp"),
        ("a\u{2028}b\u{2029}c", "a b c"),
    ] {
        assert_eq!(phone_label(sent).as_deref(), Some(listed), "{sent:?}");
    }
    let long = phone_label(&"폰".repeat(LONGEST_LABEL + 1)).unwrap();
    assert_eq!(long, "폰".repeat(LONGEST_LABEL));
    for nothing in ["", " \n", "\u{200b}\u{202e}", "\u{3164}"] {
        assert_eq!(phone_label(nothing), None, "{nothing:?}");
    }

    let hub = hub();
    let code = hub.codes.draw("My phone".into()).unwrap();
    redeem(&hub, &code.secret, "name-1", "\u{202e}\n").unwrap();
    assert_eq!(hub.devices(), ["test phone", "My phone"]);
}
