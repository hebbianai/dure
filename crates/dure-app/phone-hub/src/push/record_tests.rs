use super::*;
use crate::push::test_grant::TestPhoneKey;
use dure_hub_protocol::push::{ApnsEnvironment, PushLanguage, PushPreference};

const HUB: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

fn subscription(token: &str, preference: PushPreference) -> PushSubscription {
    PushSubscription {
        token: token.repeat(32).try_into().unwrap(),
        environment: ApnsEnvironment::Sandbox,
        preference,
        language: PushLanguage::En,
    }
}

/// A V2 phone the custom service at `CUSTOM` registered over v1.
fn fallback() -> PushApi {
    PushApi::V1Fallback {
        origin: CUSTOM.into(),
    }
}

const CUSTOM: &str = "https://push.example.org";

/// The phone signs a new grant at each sync. One of the same key and no
/// older epoch keeps alerts going while the service is asked; another key,
/// or an older epoch, waits for the service's answer.
#[test]
fn a_renewed_grant_keeps_the_registration_and_another_key_waits_for_it() {
    let key = TestPhoneKey::default();
    let wish = subscription("aa", PushPreference::All);
    let grant = key.grant(HUB, &wish, 2, 100, 200);
    let registered = PushApi::V2 {
        grant: Some(grant.clone()),
        registered: true,
    };
    assert_eq!(registered.handed(Some(grant.clone())), registered);
    for (renewal, kept) in [
        (key.grant(HUB, &wish, 2, 150, 250), true),
        (key.grant(HUB, &wish, 3, 150, 250), true),
        (key.grant(HUB, &wish, 1, 150, 250), false),
        (
            TestPhoneKey::default().grant(HUB, &wish, 2, 150, 250),
            false,
        ),
    ] {
        assert_eq!(
            registered.handed(Some(renewal.clone())),
            PushApi::V2 {
                grant: Some(renewal),
                registered: kept
            }
        );
    }
    // Nothing registered stays nothing registered.
    let waiting = PushApi::V2 {
        grant: Some(grant.clone()),
        registered: false,
    };
    let renewed = key.grant(HUB, &wish, 2, 150, 250);
    assert_eq!(
        waiting.handed(Some(renewed.clone())),
        PushApi::V2 {
            grant: Some(renewed),
            registered: false
        }
    );
    assert_eq!(
        registered.handed(None),
        PushApi::V2 {
            grant: None,
            registered: false
        }
    );
    // A V1 phone that hands one over is a V2 phone from then on.
    assert_eq!(
        fallback().handed(Some(grant.clone())),
        PushApi::V2 {
            grant: Some(grant),
            registered: false
        }
    );
}

#[test]
fn a_v1_request_keeps_a_grant_only_while_it_names_the_subscription() {
    let key = TestPhoneKey::default();
    let all = subscription("aa", PushPreference::All);
    let grant = key.grant(HUB, &all, 1, 100, 200);
    let record = PushApi::V2 {
        grant: Some(grant.clone()),
        registered: true,
    };
    // The language is no part of a grant.
    let other_language = PushSubscription {
        language: PushLanguage::Ko,
        ..all.clone()
    };
    assert_eq!(record.kept_for(Some(&other_language)), record);
    for changed in [
        subscription("aa", PushPreference::Approvals),
        subscription("bb", PushPreference::All),
        PushSubscription {
            environment: ApnsEnvironment::Production,
            ..all.clone()
        },
    ] {
        assert_eq!(
            record.kept_for(Some(&changed)),
            PushApi::V2 {
                grant: None,
                registered: false
            },
            "{changed:?}"
        );
    }
    // Off: the phone stays a V2 one, with no grant.
    assert_eq!(
        record.kept_for(None),
        PushApi::V2 {
            grant: None,
            registered: false
        }
    );
    assert_eq!(fallback().kept_for(None), fallback());
}

#[test]
fn a_grant_fits_only_this_computer_and_the_subscription_it_names() {
    let key = TestPhoneKey::default();
    let wish = subscription("aa", PushPreference::All);
    let grant = key.grant(HUB, &wish, 1, 100, 200);
    assert!(fits(&grant, &wish, HUB));
    let other_hub = "SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
    assert!(!fits(&grant, &wish, other_hub));
    assert!(!fits(
        &grant,
        &subscription("aa", PushPreference::Approvals),
        HUB
    ));
    assert_eq!(expires_at(&grant), Some(200));
    // A later claims version is the phone's and the service's to agree on.
    let later = PushGrant::new(
        key.public_point(),
        br#"{"version":2}"#.to_vec(),
        vec![1; 70],
    )
    .unwrap();
    assert!(fits(&later, &wish, other_hub));
    assert_eq!(expires_at(&later), None);
    let malformed = PushGrant::new(key.public_point(), b"{}".to_vec(), vec![1; 70]).unwrap();
    assert!(!fits(&malformed, &wish, HUB));
}

#[test]
fn the_record_reads_back_and_one_a_later_build_keeps_sends_nothing() {
    let key = TestPhoneKey::default();
    let grant = key.grant(HUB, &subscription("aa", PushPreference::All), 1, 100, 200);
    for record in [
        PushApi::V2 {
            grant: Some(grant),
            registered: true,
        },
        PushApi::V2 {
            grant: None,
            registered: false,
        },
        fallback(),
    ] {
        let wire = serde_json::to_value(&record).unwrap();
        assert_eq!(serde_json::from_value::<PushApi>(wire).unwrap(), record);
    }
    assert_eq!(
        serde_json::to_value(fallback()).unwrap(),
        serde_json::json!({ "api": "v1_fallback", "origin": "https://push.example.org" })
    );
    // A record this build cannot read, as a later build may keep, is kept as
    // it was: neither the device list nor the record is lost.
    for raw in [
        serde_json::json!({ "api": "v3", "token": "x" }),
        serde_json::json!({ "api": "v2", "grant": { "key": "not a key" } }),
        serde_json::json!("v2"),
    ] {
        let read: PushApi = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(read, PushApi::Unknown(raw.clone()));
        assert_eq!(serde_json::to_value(&read).unwrap(), raw);
    }
}

/// A device list written with the record reads in a build from before it,
/// which sees a phone the service has not taken over v1 and sends it
/// nothing. One from before it reads here as a phone that never spoke V2.
#[test]
fn a_list_with_the_record_reads_in_a_build_from_before_it() {
    #[derive(serde::Deserialize)]
    struct Before {
        push: Option<PushSubscription>,
        #[serde(default)]
        registered: bool,
    }
    let wish = subscription("aa", PushPreference::All);
    let device = crate::identity::DeviceToken {
        push: Some(wish.clone()),
        push_api: Some(PushApi::V2 {
            grant: Some(TestPhoneKey::default().grant(HUB, &wish, 1, 1, 2)),
            registered: true,
        }),
        ..crate::identity::mint_token("phone-1".into(), "Phone".into()).unwrap()
    };
    let written = serde_json::to_value(&device).unwrap();
    let before: Before = serde_json::from_value(written.clone()).unwrap();
    assert_eq!((before.push, before.registered), (Some(wish), false));
    let mut older = written;
    older.as_object_mut().unwrap().remove("push_api");
    let read: crate::identity::DeviceToken = serde_json::from_value(older).unwrap();
    assert_eq!(read.push_api, None);
    assert!(read.asked_by_computer());
}

/// A device in a log shows neither its pairing token nor the grant's
/// claims: the grant by its key id alone.
#[test]
fn a_device_in_a_log_shows_no_token() {
    let wish = subscription("aa", PushPreference::All);
    let grant = TestPhoneKey::default().grant(HUB, &wish, 1, 1, 2);
    let device = crate::identity::DeviceToken {
        push_api: Some(PushApi::V2 {
            grant: Some(grant.clone()),
            registered: true,
        }),
        ..crate::identity::mint_token("phone-1".into(), "Phone".into()).unwrap()
    };
    let shown = format!("{device:?}");
    assert!(!shown.contains(&device.token), "{shown}");
    assert!(shown.contains(grant.key_id().as_str()), "{shown}");
    let wire = serde_json::to_value(&grant).unwrap();
    assert!(!shown.contains(wire["claims"].as_str().unwrap()), "{shown}");

    // A record this build cannot read may hold a grant and a token: none of
    // it reaches a log.
    let unread = PushApi::Unknown(serde_json::json!({
        "api": "v3",
        "grant": wire,
        "token": "ab".repeat(32),
    }));
    let device = crate::identity::DeviceToken {
        push_api: Some(unread),
        ..device
    };
    let shown = format!("{device:?}");
    assert!(shown.contains("Unknown(<unread record>)"), "{shown}");
    for secret in [
        wire["claims"].as_str().unwrap(),
        wire["signature"].as_str().unwrap(),
        wire["key"].as_str().unwrap(),
        &"ab".repeat(32),
    ] {
        assert!(!shown.contains(secret), "{shown}");
    }
}

/// What Settings says of each phone: on, of every kind or approvals only and
/// until when; paused for a V2 phone the service does not take or whose
/// grant ended; a phone from before V2 to update; off while it takes no
/// alerts; nothing for a record this build cannot read.
#[test]
fn each_phone_s_alerts_read_as_one_state() {
    use crate::identity::DeviceToken;
    let key = TestPhoneKey::default();
    let all = subscription("aa", PushPreference::All);
    let approvals = subscription("aa", PushPreference::Approvals);
    let grant = key.grant(HUB, &all, 1, 100, 200);
    let phone = |push: Option<&PushSubscription>, registered, push_api| DeviceToken {
        push: push.cloned(),
        registered,
        push_api,
        ..crate::identity::mint_token("phone-1".into(), "Phone".into()).unwrap()
    };
    let refused = DeviceToken {
        refused: true,
        ..phone(Some(&all), false, None)
    };
    let v2 = |grant: Option<&PushGrant>, registered| {
        Some(PushApi::V2 {
            grant: grant.cloned(),
            registered,
        })
    };
    let on = |preference, renews_by| {
        Some(AlertState::On {
            preference,
            renews_by,
        })
    };
    for (device, now, state) in [
        (phone(None, false, None), 150, Some(AlertState::Off)),
        (
            phone(None, false, v2(None, false)),
            150,
            Some(AlertState::Off),
        ),
        (
            phone(Some(&all), true, None),
            150,
            on(PushPreference::All, None),
        ),
        (
            phone(Some(&approvals), true, None),
            150,
            on(PushPreference::Approvals, None),
        ),
        // Not answered yet, or a field an older build dropped.
        (
            phone(Some(&all), false, None),
            150,
            Some(AlertState::Paused),
        ),
        (refused, 150, Some(AlertState::UpdatePhone)),
        (
            phone(Some(&all), false, v2(Some(&grant), true)),
            150,
            on(PushPreference::All, Some(200)),
        ),
        (
            phone(Some(&all), false, v2(Some(&grant), true)),
            200,
            Some(AlertState::Paused),
        ),
        (
            phone(Some(&all), false, v2(Some(&grant), false)),
            150,
            Some(AlertState::Paused),
        ),
        (
            phone(Some(&all), false, v2(None, false)),
            150,
            Some(AlertState::Paused),
        ),
        (
            phone(Some(&all), true, Some(fallback())),
            150,
            on(PushPreference::All, None),
        ),
        (
            phone(Some(&all), false, Some(fallback())),
            150,
            Some(AlertState::Paused),
        ),
        (
            phone(
                Some(&all),
                false,
                Some(PushApi::Unknown(serde_json::json!({ "api": "v3" }))),
            ),
            150,
            None,
        ),
    ] {
        assert_eq!(
            device.alert_state(now, Some(CUSTOM)),
            state,
            "{device:?} at {now}"
        );
    }
    // A phone registered over v1 with one custom service is on only while
    // that service is the one in use.
    let taken = phone(Some(&all), true, Some(fallback()));
    assert_eq!(
        taken.alert_state(150, Some("https://push.dureai.dev")),
        Some(AlertState::Paused)
    );
    assert_eq!(taken.alert_state(150, None), Some(AlertState::Paused));
    // A later computer's state reads as unknown here.
    let later: AlertState =
        serde_json::from_value(serde_json::json!({ "state": "later" })).unwrap();
    assert_eq!(later, AlertState::Unknown);
}

/// A phone registered over v1 instead of v2 is reached over v1 only through
/// the custom service that took it; a phone that never spoke V2, anywhere.
#[test]
fn a_v1_fallback_reaches_only_the_service_that_took_it() {
    let device = |push_api| crate::identity::DeviceToken {
        push_api,
        ..crate::identity::mint_token("phone-1".into(), "Phone".into()).unwrap()
    };
    assert!(device(Some(fallback())).v1_reaches("https://push.example.org"));
    assert!(!device(Some(fallback())).v1_reaches("https://push.dureai.dev"));
    assert!(device(None).v1_reaches("https://push.dureai.dev"));
    let v2 = PushApi::V2 {
        grant: None,
        registered: false,
    };
    assert!(!device(Some(v2)).v1_reaches("https://push.example.org"));
}

/// A device's `alerts` from a newer computer that this app cannot read is
/// unknown: the device list is read all the same.
#[test]
fn a_device_s_alerts_this_app_cannot_read_never_fail_the_list() {
    let devices: Vec<crate::devices::PairedDevice> = serde_json::from_value(serde_json::json!([
        { "device_id": "a", "label": "A", "alerts": { "state": "on", "preference": "later" } },
        { "device_id": "b", "label": "B", "alerts": { "state": "on", "preference": "all", "renews_by": "soon" } },
        { "device_id": "c", "label": "C", "alerts": { "state": "later" } },
        { "device_id": "d", "label": "D", "alerts": { "state": "paused" } },
        { "device_id": "e", "label": "E" },
    ]))
    .unwrap();
    let read: Vec<_> = devices.into_iter().map(|device| device.alerts).collect();
    assert_eq!(
        read,
        [
            Some(AlertState::Unknown),
            Some(AlertState::Unknown),
            Some(AlertState::Unknown),
            Some(AlertState::Paused),
            None,
        ]
    );
}
