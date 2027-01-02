use super::*;
use crate::identity;
use crate::push::test_grant::TestPhoneKey;
use dure_hub_protocol::push::{ApnsEnvironment, PushKind, PushLanguage, PushPreference};

fn subscription() -> PushSubscription {
    PushSubscription {
        token: "ab".repeat(32).try_into().unwrap(),
        environment: ApnsEnvironment::Sandbox,
        preference: PushPreference::All,
        language: PushLanguage::En,
    }
}

fn event(event_id: &str) -> PushEvent {
    PushEvent::new(
        PushKind::Done,
        event_id.to_owned(),
        Some("managed_1".to_string().try_into().unwrap()),
        None,
        None,
        None,
    )
}

fn message(request: &SignedRequest) -> serde_json::Value {
    serde_json::from_slice(&STANDARD.decode(&request.message).unwrap()).unwrap()
}

fn keys(value: &serde_json::Value) -> Vec<String> {
    let mut keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys
}

/// The service reads exactly these: a v2 request names the service it is
/// for and carries the phone's grant, and v1 stays as it was.
#[test]
fn a_v2_request_names_its_service_and_carries_the_grant() {
    let root = tempfile::tempdir().unwrap();
    let certificate = identity::load_or_create_certificate(root.path()).unwrap();
    let grant = TestPhoneKey::default().grant(&certificate.fingerprint(), &subscription(), 1, 1, 2);
    let v2 = V2 {
        audience: "https://push.dureai.dev/",
        grant: &grant,
    };
    for (event, operation) in [(None, "register"), (Some(event("e")), "send")] {
        let signed = sign_request(&certificate, &subscription(), event.as_ref(), 7, Some(v2));
        let message = message(&signed.unwrap());
        assert_eq!(
            keys(&message),
            [
                "audience",
                "event",
                "grant",
                "issuedAt",
                "operation",
                "subscription",
                "version"
            ]
        );
        assert_eq!(message["version"], 2);
        assert_eq!(message["operation"], operation);
        assert_eq!(message["audience"], "https://push.dureai.dev/");
        assert_eq!(message["grant"], serde_json::to_value(&grant).unwrap());
        let v1 = message_of(sign_request(
            &certificate,
            &subscription(),
            event.as_ref(),
            7,
            None,
        ));
        assert_eq!(
            keys(&v1),
            ["event", "issuedAt", "operation", "subscription", "version"]
        );
    }
}

fn message_of(signed: Result<SignedRequest, String>) -> serde_json::Value {
    message(&signed.unwrap())
}

/// Each version is signed under its own context, so a v1 signature never
/// passes for v2 or the other way round.
#[test]
fn each_version_is_signed_under_its_own_context() {
    use ring::signature::{ECDSA_P256_SHA256_ASN1, UnparsedPublicKey};
    let root = tempfile::tempdir().unwrap();
    let certificate = identity::load_or_create_certificate(root.path()).unwrap();
    let grant = TestPhoneKey::default().grant(&certificate.fingerprint(), &subscription(), 1, 1, 2);
    let rng = ring::rand::SystemRandom::new();
    let pair = ring::signature::EcdsaKeyPair::from_pkcs8(
        &ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
        &certificate.private_key_der,
        &rng,
    )
    .unwrap();
    use ring::signature::KeyPair as _;
    let public = UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, pair.public_key().as_ref());
    let verifies = |signed: &SignedRequest, context: &[u8]| {
        let message = STANDARD.decode(&signed.message).unwrap();
        let signature = STANDARD.decode(&signed.signature).unwrap();
        public
            .verify(&[context, message.as_slice()].concat(), &signature)
            .is_ok()
    };
    let v1 = sign_request(&certificate, &subscription(), None, 7, None).unwrap();
    let v2 = sign_request(
        &certificate,
        &subscription(),
        None,
        7,
        Some(V2 {
            audience: "https://push.dureai.dev/",
            grant: &grant,
        }),
    )
    .unwrap();
    assert!(verifies(&v1, V1_CONTEXT) && !verifies(&v1, V2_CONTEXT));
    assert!(verifies(&v2, V2_CONTEXT) && !verifies(&v2, V1_CONTEXT));
}

/// On v2 an event id outside the identifier alphabet goes as its digest:
/// the same id always the same digest, so the service still drops a repeat.
#[test]
fn a_v2_event_id_that_is_no_identifier_goes_as_its_digest() {
    let root = tempfile::tempdir().unwrap();
    let certificate = identity::load_or_create_certificate(root.path()).unwrap();
    let grant = TestPhoneKey::default().grant(&certificate.fingerprint(), &subscription(), 1, 1, 2);
    let sent = |event_id: &str, v2: bool| {
        let v2 = v2.then_some(V2 {
            audience: "https://push.dureai.dev/",
            grant: &grant,
        });
        let signed = sign_request(&certificate, &subscription(), Some(&event(event_id)), 7, v2);
        message_of(signed)["event"]["eventId"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let identifier = "hmux:pane-1:7:attention:3";
    assert_eq!(sent(identifier, true), identifier);
    for other in ["host session", "/Users/me/project", "é", &"a".repeat(513)] {
        let digest = sent(other, true);
        assert!(digest.starts_with("h.") && digest.len() == 34, "{digest}");
        assert!(digest[2..].bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(sent(other, true), digest, "the same id, the same digest");
        // v1 sends it as it is, as before.
        assert_eq!(sent(other, false), other);
    }
    assert_ne!(sent("host session", true), sent("host  session", true));
}

#[test]
fn a_reconcile_wake_is_signed_as_v2_with_kind_and_event_id_only() {
    use ring::signature::{ECDSA_P256_SHA256_ASN1, KeyPair as _, UnparsedPublicKey};
    let root = tempfile::tempdir().unwrap();
    let certificate = identity::load_or_create_certificate(root.path()).unwrap();
    let sub = subscription();
    let grant = TestPhoneKey::default().grant(&certificate.fingerprint(), &sub, 1, 1, 2);
    let v2 = V2 {
        audience: "https://push.dureai.dev/",
        grant: &grant,
    };
    let signed = sign_reconcile(&certificate, &sub, "reconcile.abcdef0123456789", 7, v2).unwrap();
    let decoded = message(&signed);
    assert_eq!(
        keys(&decoded),
        [
            "audience",
            "event",
            "grant",
            "issuedAt",
            "operation",
            "subscription",
            "version"
        ]
    );
    assert_eq!(decoded["version"], 2);
    assert_eq!(decoded["operation"], "send");
    assert_eq!(
        decoded["event"],
        serde_json::json!({ "kind": "reconcile", "eventId": "reconcile.abcdef0123456789" })
    );
    let rng = ring::rand::SystemRandom::new();
    let pair = ring::signature::EcdsaKeyPair::from_pkcs8(
        &ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
        &certificate.private_key_der,
        &rng,
    )
    .unwrap();
    let public = UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, pair.public_key().as_ref());
    let raw_message = STANDARD.decode(&signed.message).unwrap();
    let raw_sig = STANDARD.decode(&signed.signature).unwrap();
    assert!(
        public
            .verify(&[V2_CONTEXT, raw_message.as_slice()].concat(), &raw_sig)
            .is_ok()
    );
    assert!(
        public
            .verify(&[V1_CONTEXT, raw_message.as_slice()].concat(), &raw_sig)
            .is_err()
    );
}
