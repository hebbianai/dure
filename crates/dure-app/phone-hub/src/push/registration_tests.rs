use super::*;
use crate::push::AlertState;
use crate::push::address::Address;
use crate::push::test_grant::TestPhoneKey;
use crate::push::test_service::Scripted;
use dure_hub_protocol::push::{ApnsEnvironment, PushLanguage, PushPreference};

fn subscription(preference: PushPreference) -> PushSubscription {
    PushSubscription {
        token: "ab".repeat(32).try_into().unwrap(),
        environment: ApnsEnvironment::Sandbox,
        preference,
        language: PushLanguage::En,
    }
}

/// A hub with one paired phone, whose push service is `official` or a custom
/// one, reached through `service`.
struct Hub {
    _home: tempfile::TempDir,
    registry: DeviceRegistry,
    phone: DeviceToken,
    fingerprint: String,
    key: TestPhoneKey,
}

impl Hub {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("phone-hub");
        std::fs::create_dir(&root).unwrap();
        let certificate = identity::load_or_create_certificate(&root).unwrap();
        let registry = DeviceRegistry::new(&root);
        let phone = registry.register("Phone".into()).unwrap();
        Self {
            fingerprint: certificate.fingerprint(),
            registry,
            phone,
            key: TestPhoneKey::default(),
            _home: home,
        }
    }

    /// The official service, as a hub reads it from its Dure home.
    fn official(&self, service: &Arc<Scripted>) -> PushService {
        PushService::at(
            Address::Home(self._home.path().to_path_buf()),
            service.clone(),
        )
    }

    fn custom(service: &Arc<Scripted>) -> PushService {
        PushService::reached_through(Some("https://push.example.org/".into()), service.clone())
    }

    fn grant(&self, wish: &PushSubscription) -> PushGrant {
        self.key.grant(&self.fingerprint, wish, 1, 1, u64::MAX / 2)
    }

    fn v2(
        &self,
        push: &PushService,
        wish: &PushSubscription,
        grant: PushGrant,
    ) -> PushRegistrationResult {
        answer_registration(
            &self.registry,
            Some(push),
            &self.phone,
            Some(PushRegistration {
                subscription: wish.clone(),
                grant,
            }),
        )
    }

    fn stored(&self) -> DeviceToken {
        self.registry.load().unwrap().remove(0)
    }
}

/// A grant naming this computer and the subscription registers over v2,
/// naming the service it is for; taken, alerts go to the phone over v2.
#[test]
fn a_v2_request_registers_its_grant_over_v2_and_is_saved_until_it_ends() {
    let hub = Hub::new();
    let service = Arc::new(Scripted::default());
    let push = hub.official(&service);
    let wish = subscription(PushPreference::All);
    let grant = hub.grant(&wish);
    assert_eq!(
        hub.v2(&push, &wish, grant.clone()),
        PushRegistrationResult::Saved {
            expires_at: record::expires_at(&grant)
        }
    );
    let sent = service.take();
    assert_eq!(sent.len(), 1);
    let (path, message) = &sent[0];
    assert_eq!(path, "/v2/register");
    assert_eq!(message["audience"], "https://push.dureai.dev/");
    assert_eq!(message["event"], serde_json::Value::Null);
    let stored = hub.stored();
    assert_eq!(stored.push.as_ref(), Some(&wish));
    assert_eq!(
        stored.push_api,
        Some(PushApi::V2 {
            grant: Some(grant.clone()),
            registered: true
        })
    );
    // #1605's flag is v1's: a host from before V2 sends this phone nothing.
    assert!(!stored.registered);
    assert_eq!(
        stored.alert_route(),
        Some((&wish, record::AlertRoute::V2(&grant)))
    );
}

/// A phone the service took over v1 that then speaks V2 is a v1 one no
/// more: its v1 `registered` goes, so no host sends it anything over v1.
#[test]
fn a_v1_phone_that_speaks_v2_is_registered_over_v1_no_more() {
    let hub = Hub::new();
    let service = Arc::new(Scripted::default());
    let push = hub.official(&service);
    let wish = subscription(PushPreference::All);
    answer_subscription(&hub.registry, Some(&push), &hub.phone, Some(wish.clone()));
    assert!(hub.stored().registered);
    service.answer("/v2/register", Err(Unreachable));
    hub.v2(&push, &wish, hub.grant(&wish));
    let stored = hub.stored();
    assert!(!stored.registered);
    assert_eq!(stored.alerted(), None);
}

/// The service's challenge for this grant's key is the phone's to answer:
/// it waits. A challenge for another key is no answer to this grant.
#[test]
fn a_challenge_for_the_grant_s_key_waits_for_the_phone() {
    let hub = Hub::new();
    let wish = subscription(PushPreference::All);
    let grant = hub.grant(&wish);
    let challenged = |key: &str| {
        let service = Arc::new(Scripted::default());
        service.answer(
            "/v2/register",
            Ok(Answer {
                key: Some(key.to_owned()),
                ..Answer::saying(202, "challenge_sent")
            }),
        );
        hub.v2(&hub.official(&service), &wish, grant.clone())
    };
    assert_eq!(
        challenged(grant.key_id().as_str()),
        PushRegistrationResult::Pending {
            key_id: grant.key_id()
        }
    );
    assert!(matches!(
        challenged("k.0000000000000000"),
        PushRegistrationResult::Refused {
            reason: PushRefusal::Refused,
            ..
        }
    ));
    assert_eq!(hub.stored().alerted(), None);
}

/// Each answer to a v2 registration, and what is kept of it.
#[test]
fn each_answer_to_a_v2_registration_reads_as_one_outcome() {
    use PushRefusal::*;
    for (answer, reason, registered) in [
        (
            Ok(Answer::saying(403, "grant_expired")),
            GrantExpired,
            false,
        ),
        (
            Ok(Answer::saying(403, "grant_superseded")),
            GrantSuperseded,
            false,
        ),
        (Ok(Answer::saying(403, "refused")), Refused, false),
        (Ok(Answer::from(307)), Refused, false),
        (Ok(Answer::saying(429, "rate_limited")), RateLimited, true),
        (Ok(Answer::saying(503, "capacity")), Capacity, true),
        (
            Ok(Answer::saying(502, "unavailable")),
            ServiceUnreachable,
            true,
        ),
        (Err(Unreachable), ServiceUnreachable, true),
    ] {
        let hub = Hub::new();
        let wish = subscription(PushPreference::All);
        let grant = hub.grant(&wish);
        let taken = Arc::new(Scripted::default());
        hub.v2(&hub.official(&taken), &wish, grant.clone());
        let service = Arc::new(Scripted::default());
        service.answer("/v2/register", answer.clone());
        assert!(
            matches!(
                hub.v2(&hub.official(&service), &wish, grant.clone()),
                PushRegistrationResult::Refused { reason: got, .. } if got == reason
            ),
            "{answer:?}"
        );
        // What it said before stands only when it did not answer now.
        assert_eq!(hub.stored().alerted().is_some(), registered, "{answer:?}");
    }
}

/// The subscription is the phone's consent and is kept whatever becomes of
/// the grant. A grant naming another computer is not, and nothing is asked.
#[test]
fn a_grant_that_does_not_name_this_computer_is_refused_and_the_preference_kept() {
    let hub = Hub::new();
    let service = Arc::new(Scripted::default());
    let push = hub.official(&service);
    let approvals = subscription(PushPreference::Approvals);
    let elsewhere = hub.key.grant(
        "SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
        &approvals,
        1,
        1,
        u64::MAX / 2,
    );
    assert!(matches!(
        hub.v2(&push, &approvals, elsewhere),
        PushRegistrationResult::Refused {
            reason: PushRefusal::GrantRefused,
            ..
        }
    ));
    let wrong_preference = hub.grant(&subscription(PushPreference::All));
    assert!(matches!(
        hub.v2(&push, &approvals, wrong_preference),
        PushRegistrationResult::Refused {
            reason: PushRefusal::GrantRefused,
            ..
        }
    ));
    assert!(service.take().is_empty());
    let stored = hub.stored();
    assert_eq!(stored.push, Some(approvals));
    assert_eq!(
        stored.push_api,
        Some(PushApi::V2 {
            grant: None,
            registered: false
        })
    );
}

/// Off removes the subscription and the grant without asking the service,
/// and the phone stays a V2 one.
#[test]
fn a_v2_off_asks_the_service_nothing_and_keeps_the_phone_a_v2_one() {
    let hub = Hub::new();
    let service = Arc::new(Scripted::default());
    let push = hub.official(&service);
    let wish = subscription(PushPreference::All);
    hub.v2(&push, &wish, hub.grant(&wish));
    service.take();
    assert_eq!(
        answer_registration(&hub.registry, Some(&push), &hub.phone, None),
        PushRegistrationResult::Saved { expires_at: None }
    );
    assert!(service.take().is_empty());
    let stored = hub.stored();
    assert_eq!((stored.push, stored.registered), (None, false));
    assert_eq!(
        stored.push_api,
        Some(PushApi::V2 {
            grant: None,
            registered: false
        })
    );
}

/// The official service serves v2: its 404 is an outdated service and is
/// never retried over v1. A custom one from before v2 is, and then takes
/// the phone over v1.
#[test]
fn only_a_custom_service_without_v2_is_asked_over_v1() {
    let hub = Hub::new();
    let wish = subscription(PushPreference::All);
    let grant = hub.grant(&wish);
    let service = Arc::new(Scripted::default());
    service.answer("/v2/register", Ok(Answer::from(404)));
    assert!(matches!(
        hub.v2(&hub.official(&service), &wish, grant.clone()),
        PushRegistrationResult::Refused {
            reason: PushRefusal::ServiceOutdated,
            ..
        }
    ));
    assert_eq!(service.paths(), ["/v2/register"]);

    service.answer("/v1/register", Ok(Answer::saying(403, "refused")));
    assert!(matches!(
        hub.v2(&Hub::custom(&service), &wish, grant.clone()),
        PushRegistrationResult::Refused {
            reason: PushRefusal::ServiceOutdated,
            ..
        }
    ));
    assert_eq!(service.paths(), ["/v2/register", "/v1/register"]);
    assert_eq!(hub.stored().alerted(), None);

    let older = Arc::new(Scripted::default());
    older.answer("/v2/register", Ok(Answer::from(404)));
    assert_eq!(
        hub.v2(&Hub::custom(&older), &wish, grant.clone()),
        PushRegistrationResult::Saved { expires_at: None }
    );
    let stored = hub.stored();
    assert_eq!(
        stored.push_api,
        Some(PushApi::V1Fallback {
            origin: "https://push.example.org".into()
        })
    );
    assert_eq!(stored.alert_route(), Some((&wish, record::AlertRoute::V1)));
}

/// A phone that spoke V2 is never registered over v1 again: a V1 request
/// registers the grant it handed over, while that still names the
/// subscription, and nothing at all otherwise.
#[test]
fn a_v1_request_from_a_v2_phone_registers_its_grant_or_nothing() {
    let hub = Hub::new();
    let service = Arc::new(Scripted::default());
    let push = hub.official(&service);
    let wish = subscription(PushPreference::All);
    hub.v2(&push, &wish, hub.grant(&wish));
    service.take();
    let v1 = |wish: &PushSubscription| {
        answer_subscription(&hub.registry, Some(&push), &hub.phone, Some(wish.clone()))
    };
    assert_eq!(v1(&wish), PushSubscriptionResult::Saved);
    assert_eq!(service.paths(), ["/v2/register"]);
    assert!(matches!(
        v1(&subscription(PushPreference::Approvals)),
        PushSubscriptionResult::Refused { .. }
    ));
    assert!(service.take().is_empty());
    assert_eq!(hub.stored().alerted(), None);
}

/// A phone from before V2 that the service refuses over v1 is told what
/// would help: a newer Dure on the phone.
#[test]
fn a_v1_phone_the_service_refuses_is_told_to_update_the_phone() {
    let hub = Hub::new();
    let service = Arc::new(Scripted::default());
    service.answer("/v1/register", Ok(Answer::saying(403, "refused")));
    let result = answer_subscription(
        &hub.registry,
        Some(&hub.official(&service)),
        &hub.phone,
        Some(subscription(PushPreference::All)),
    );
    assert_eq!(
        result,
        PushSubscriptionResult::Refused {
            detail: "Phone alerts from this computer need a newer Dure for iPhone.".into()
        }
    );
    assert_eq!(service.paths(), ["/v1/register"]);
    // Settings says so too; a service that did not answer would not.
    let stored = hub.stored();
    assert!(stored.refused);
    assert_eq!(stored.alert_state(0, None), Some(AlertState::UpdatePhone));
    service.answer("/v1/register", Err(Unreachable));
    let other = PushSubscription {
        language: PushLanguage::Ko,
        ..subscription(PushPreference::All)
    };
    answer_subscription(
        &hub.registry,
        Some(&hub.official(&service)),
        &hub.phone,
        Some(other),
    );
    assert_eq!(hub.stored().alert_state(0, None), Some(AlertState::Paused));
}

/// A slow answer about an older grant says nothing about the one the phone
/// handed over since: neither a refusal of a lower epoch nor a late taking.
#[test]
fn an_answer_about_an_older_grant_leaves_the_newer_one_as_it_is() {
    let hub = Hub::new();
    let service = Arc::new(Scripted::default());
    let push = hub.official(&service);
    let wish = subscription(PushPreference::All);
    let older = hub.key.grant(&hub.fingerprint, &wish, 1, 1, u64::MAX / 2);
    let newer = hub.key.grant(&hub.fingerprint, &wish, 2, 2, u64::MAX / 2);
    hub.v2(&push, &wish, newer.clone());
    hub.registry
        .note_v2_registration(&hub.phone.device_id, &wish, &older, false)
        .unwrap();
    assert_eq!(
        hub.stored().alert_route(),
        Some((&wish, record::AlertRoute::V2(&newer)))
    );
    hub.registry
        .note_v2_registration(&hub.phone.device_id, &wish, &newer, false)
        .unwrap();
    hub.registry
        .note_v2_registration(&hub.phone.device_id, &wish, &older, true)
        .unwrap();
    assert_eq!(hub.stored().alerted(), None);
}

/// The computer never registers a V2 phone on its own, whatever the last
/// answer was: the service would send it a challenge, a banner when Dure is
/// not in front.
#[tokio::test]
async fn the_computer_never_registers_a_v2_phone_on_its_own() {
    let hub = Hub::new();
    let service = Arc::new(Scripted::default());
    service.answer("/v2/register", Err(Unreachable));
    let push = Arc::new(hub.official(&service));
    let wish = subscription(PushPreference::All);
    hub.v2(&push, &wish, hub.grant(&wish));
    service.take();
    let phone = hub.stored();
    assert!(!phone.asked_by_computer());
    let registry = Arc::new(DeviceRegistry::new(hub.registry.root()));
    let said = register_again(registry, push, phone).await;
    assert!(matches!(said, Registration::Refused(_)));
    assert!(service.take().is_empty());
}

/// APNs will never deliver to the token: the subscription goes, and the
/// phone stays a V2 one.
#[test]
fn a_token_apns_refuses_is_retired_and_the_phone_stays_a_v2_one() {
    let hub = Hub::new();
    let service = Arc::new(Scripted::default());
    service.answer("/v2/register", Ok(Answer::saying(410, "unregistered")));
    let wish = subscription(PushPreference::All);
    assert!(matches!(
        hub.v2(&hub.official(&service), &wish, hub.grant(&wish)),
        PushRegistrationResult::Refused {
            reason: PushRefusal::TokenInvalid,
            ..
        }
    ));
    let stored = hub.stored();
    assert_eq!(stored.push, None);
    assert_eq!(
        stored.push_api,
        Some(PushApi::V2 {
            grant: None,
            registered: false
        })
    );
}

/// A phone registered over v1 instead of v2 with one custom service is not
/// asked about at another: the computer asks nothing, and the phone's own V2
/// sync registers it there.
#[tokio::test]
async fn a_v1_fallback_is_not_asked_about_at_another_service() {
    let hub = Hub::new();
    let wish = subscription(PushPreference::All);
    let older = Arc::new(Scripted::default());
    older.answer("/v2/register", Ok(Answer::from(404)));
    hub.v2(&Hub::custom(&older), &wish, hub.grant(&wish));
    older.take();
    let phone = hub.stored();
    assert!(phone.asked_by_computer());
    let official = Arc::new(Scripted::default());
    let registry = Arc::new(DeviceRegistry::new(hub.registry.root()));
    let said = register_again(registry, Arc::new(hub.official(&official)), phone).await;
    assert!(matches!(said, Registration::Refused(_)));
    assert!(official.take().is_empty());
}
