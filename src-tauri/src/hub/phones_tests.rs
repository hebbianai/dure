//! The pairing and revoking flows against the backend's hub, with a scripted
//! backend and scripted SSH invites (#1246, design v2 4.5).

use super::super::backend_hub::script::{status, ScriptedBackend};
use super::super::backend_hub::{BackendHub, BackendHubError};
use super::*;
use serde_json::{json, Value};
use std::sync::Mutex;

const DIRECT: &str = "hmux-pair:1?a=192.168.0.7&p=47821&t=dGVzdC10b2tlbi12YWx1ZS1oZXJlLTMyLWJ5dGVz&k=ssh-ed25519&f=abcdEFGH-_1234abcdEFGH-_1234abcdEFGH-_123&e=1800000000000";

fn relay(running: bool, registered: bool, endpoint: &str, detail: Option<&str>) -> Value {
    json!({
        "running": running,
        "registered": registered,
        "endpoint": endpoint,
        "server_id": registered.then_some("server-1"),
        "detail": detail,
    })
}

fn registered_here() -> Value {
    status(relay(true, true, DEFAULT_RELAY_ENDPOINT, None))
}

fn paired() -> Value {
    json!({
        "schemaVersion": 1,
        "deviceId": "phone-1",
        "token": "B".repeat(43),
        "serverId": "server-1",
        "fingerprint": format!("SHA256:{}", "C".repeat(43)),
        "relayEndpoint": DEFAULT_RELAY_ENDPOINT,
        "boxLabel": "Studio",
    })
}

fn request() -> PairingRequest {
    PairingRequest {
        device_label: "Phone".into(),
        advertised_address: " 192.168.0.11 ".into(),
        relay_endpoint: String::new(),
        invite_ssh: true,
        ssh_host_ids: vec!["build".into()],
    }
}

/// [`registered_here`], from a backend that draws one-time codes.
fn drawing_codes() -> Value {
    let mut status = registered_here();
    status["features"] = json!(["host.v1", "one_time_codes.v1"]);
    status
}

fn drawn() -> Value {
    let mut code = paired();
    code.as_object_mut().unwrap().remove("token");
    code["secret"] = json!("S".repeat(43));
    code["redeemableForMs"] = json!(240_000);
    code
}

fn listed(devices: Value) -> Value {
    json!({ "schemaVersion": 1, "devices": devices })
}

/// SSH invites that answer from a script. A device is written down as given up
/// before the hub is asked to remove it.
struct Invites<'a> {
    backend: &'a ScriptedBackend,
    open_code: Result<(), String>,
    start: Result<String, String>,
    asked: Mutex<Vec<String>>,
    expected_hosts: Vec<String>,
    invited: Mutex<Option<bool>>,
    relay_only: bool,
    recording: bool,
    can_reserve: bool,
}

impl<'a> Invites<'a> {
    fn note(&self, asked: String) {
        self.asked.lock().unwrap().push(asked);
    }

    fn new(backend: &'a ScriptedBackend) -> Self {
        Self {
            backend,
            open_code: Ok(()),
            start: Ok(DIRECT.to_string()),
            asked: Mutex::new(Vec::new()),
            expected_hosts: vec!["build".into()],
            invited: Mutex::new(None),
            relay_only: false,
            recording: false,
            can_reserve: false,
        }
    }
}

impl SshInvites for Invites<'_> {
    fn recording(&self) -> bool {
        self.recording
    }
    async fn reserve(&self, id: &str, ids: &[String], _: std::time::Instant) -> bool {
        assert_eq!(id, "phone-1");
        assert_eq!(ids, self.expected_hosts);
        self.can_reserve
    }
    fn relay_only(&self) -> bool {
        self.relay_only
    }

    async fn start(
        &self,
        address: &str,
        device_id: &str,
        ssh_host_ids: Vec<String>,
    ) -> Result<String, String> {
        assert_eq!(ssh_host_ids, self.expected_hosts);
        self.asked
            .lock()
            .unwrap()
            .push(format!("start {address} {device_id}"));
        self.start.clone()
    }

    async fn pairings(&self, _: &str, _: u64) -> Result<Vec<String>, String> {
        unimplemented!("only a removal asks")
    }

    async fn revoke(&self, _: &RemovedPhone, _: bool) -> Result<Taken, String> {
        unimplemented!("only a removal asks")
    }

    async fn take_back(&self, _: &str, _: bool) -> Result<Taken, String> {
        unimplemented!("only a removal asks")
    }

    fn open_code(&self, device_id: &str, invite_ssh: bool) -> Result<(), String> {
        *self.invited.lock().unwrap() = Some(invite_ssh);
        let kind = if invite_ssh { "open" } else { "hub only" };
        self.note(format!("{kind} {device_id}"));
        self.open_code.clone()
    }

    fn invite_started(&self, _: &str) -> Result<(), String> {
        assert_eq!(*self.invited.lock().unwrap(), Some(true));
        Ok(())
    }

    fn close_code(&self, device_id: &str) -> Result<(), String> {
        *self.invited.lock().unwrap() = None;
        self.note(format!("close {device_id}"));
        Ok(())
    }

    fn giving_up(&self, device_id: &str) {
        assert!(!self.backend.operations().contains(&"phone_hub.revoke"));
        self.note(format!("giving up {device_id}"));
    }

    fn gave_up(&self, device_id: &str, removed: Option<Cut>) {
        self.note(format!("gave up {device_id}: {removed:?}"));
    }
}

fn hub(script: &ScriptedBackend) -> BackendHub<&ScriptedBackend> {
    BackendHub::new(script, "stable".to_string())
}

#[tokio::test]
async fn only_a_supported_computer_offers_recording_and_the_invite_is_independent() {
    for (hmux, backend, full_host, relay_only, flag) in [
        (false, true, false, false, false),
        (true, false, false, false, false),
        (true, true, true, false, false),
        (true, true, false, false, true),
        (true, true, false, true, true),
    ] {
        let mut status = drawing_codes();
        if backend {
            status["features"] = json!(["one_time_codes.v1", "server_key.v1"]);
        }
        status["hostHub"] = json!(full_host);
        let script = ScriptedBackend::default()
            .then("phone_hub.status", Ok(registered_here()))
            .then("phone_hub.status", Ok(registered_here()))
            .then("phone_hub.devices", Ok(listed(json!([]))))
            .then("phone_hub.status", Ok(status))
            .then("phone_hub.draw_code", Ok(drawn()));
        let invites = Invites {
            relay_only,
            recording: true,
            can_reserve: hmux,
            ..Invites::new(&script)
        };
        let made = offer(&hub(&script), &invites, request()).await.unwrap();
        let qr = pairing::decode(&made.payload).unwrap();
        assert_eq!(qr.server_key_v1, flag);
        assert_eq!(
            qr.direct_pairing_payload.as_deref(),
            (!relay_only).then_some(DIRECT)
        );
        if !flag {
            let old = pairing::offer_for(
                Some(("192.168.0.11", DIRECT)),
                &qr.fingerprint,
                qr.grant,
                "Studio",
                (DEFAULT_RELAY_ENDPOINT, "server-1"),
            );
            assert_eq!(made.payload, pairing::encode(&old));
        }
    }
}

#[tokio::test]
async fn pairing_leaves_a_registered_relay_alone_and_names_the_relay_in_the_qr() {
    let script = ScriptedBackend::default()
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.devices", Ok(listed(json!([]))))
        .then("phone_hub.status", Ok(drawing_codes()))
        .then("phone_hub.draw_code", Ok(drawn()));
    let invites = Invites::new(&script);

    let made = offer(&hub(&script), &invites, request())
        .await
        .expect("an offer");

    assert_eq!(
        script.operations(),
        [
            "phone_hub.status",
            "phone_hub.status",
            "phone_hub.devices",
            "phone_hub.status",
            "phone_hub.draw_code",
        ]
    );
    assert_eq!(made.device_id, "phone-1");
    assert_eq!(made.redeemable_for_ms, 240_000);
    assert_eq!(
        *invites.asked.lock().unwrap(),
        ["open phone-1", "start 192.168.0.11 phone-1"]
    );
    let qr = pairing::decode(&made.payload).expect("the QR decodes");
    // No listener: the computer is named by its LAN address with port 0.
    assert_eq!(qr.endpoint, "192.168.0.11:0");
    assert_eq!(qr.fingerprint, format!("SHA256:{}", "C".repeat(43)));
    assert_eq!(qr.grant, pairing::OfferGrant::Secret("S".repeat(43)));
    assert_eq!(qr.box_label, "Studio");
    assert_eq!(qr.relay_endpoint.as_deref(), Some(DEFAULT_RELAY_ENDPOINT));
    assert_eq!(qr.server_id.as_deref(), Some("server-1"));
    assert_eq!(qr.direct_pairing_payload.as_deref(), Some(DIRECT));
    assert_eq!(script.asked.lock().unwrap()[4].1["label"], "Phone");
}

/// The SSH invite is recorded under the id the code reserved, so that one
/// removal later reaches both.
#[tokio::test]
async fn a_one_time_code_puts_a_secret_and_the_same_invite_in_the_qr() {
    let script = ScriptedBackend::default()
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.devices", Ok(listed(json!([]))))
        .then("phone_hub.status", Ok(drawing_codes()))
        .then("phone_hub.draw_code", Ok(drawn()));
    let invites = Invites::new(&script);

    let made = offer(&hub(&script), &invites, request())
        .await
        .expect("an offer");

    assert_eq!(made.device_id, "phone-1");
    // What the backend says is left, not this app's own idea of it.
    assert_eq!(made.redeemable_for_ms, 240_000);
    assert_eq!(
        *invites.asked.lock().unwrap(),
        ["open phone-1", "start 192.168.0.11 phone-1"]
    );
    let qr = pairing::decode(&made.payload).expect("the QR decodes");
    assert_eq!(qr.grant, pairing::OfferGrant::Secret("S".repeat(43)));
    assert_eq!(qr.relay_endpoint.as_deref(), Some(DEFAULT_RELAY_ENDPOINT));
    assert_eq!(qr.direct_pairing_payload.as_deref(), Some(DIRECT));
    assert_eq!(script.asked.lock().unwrap()[4].1["label"], "Phone");
}

#[tokio::test]
async fn a_relay_only_code_needs_no_address_and_leaves_no_removal() {
    use super::super::removed_phones::{settle_code, RemovedPhones, Unwritten};
    for (address, outcome) in [
        ("", Withdrawal::Withdrawn),
        ("192.168.0.11", Withdrawal::Gone),
    ] {
        let script = ScriptedBackend::default()
            .then("phone_hub.status", Ok(registered_here()))
            .then("phone_hub.status", Ok(registered_here()))
            .then("phone_hub.devices", Ok(listed(json!([]))))
            .then("phone_hub.status", Ok(drawing_codes()))
            .then("phone_hub.draw_code", Ok(drawn()))
            .then(
                "phone_hub.withdraw_code",
                Ok(json!({ "schemaVersion": 1, "withdrawal": outcome })),
            );
        let invites = Invites::new(&script);
        let request = PairingRequest {
            advertised_address: address.into(),
            ssh_host_ids: vec![],
            invite_ssh: false,
            ..request()
        };
        let made = offer(&hub(&script), &invites, request)
            .await
            .expect("relay only");
        let read = dure_hub_protocol::offer::decode(&made.payload).expect("the phone reads it");
        assert!(matches!(read.grant, OfferGrant::Secret(_)));
        assert!(read.direct_pairing_payload.is_none());
        assert_eq!(read.endpoint, "computer.invalid:0");
        assert_eq!(*invites.asked.lock().unwrap(), ["hub only phone-1"]);

        let home = tempfile::tempdir().unwrap();
        let unwritten = Unwritten::default();
        let removed = RemovedPhones::new(Ok(home.path().to_owned()), &unwritten);
        let invited = *invites.invited.lock().unwrap();
        assert_eq!(invited, Some(false));
        let answer = hub(&script).withdraw_code(&made.device_id).await.unwrap();
        assert_eq!(answer, outcome);
        assert!(!settle_code(
            &invites,
            &removed,
            &made.device_id,
            answer,
            invited
        ));
        assert!(removed.ids().is_empty());
        assert_eq!(
            *invites.asked.lock().unwrap(),
            ["hub only phone-1", "close phone-1"]
        );
        let later = *invites.invited.lock().unwrap();
        assert_eq!(later, None);
        assert!(!settle_code(
            &invites,
            &removed,
            &made.device_id,
            Withdrawal::Gone,
            later
        ));
        assert!(removed.ids().is_empty());
    }
}

/// On Windows a phone comes through the relay alone (#1954). What the screen
/// asked for doesn't matter: an invite, an address.
#[tokio::test]
async fn a_computer_reached_through_the_relay_alone_draws_no_other_code() {
    for invite_ssh in [true, false] {
        let asked = PairingRequest {
            invite_ssh,
            ..request()
        };
        let script = ScriptedBackend::default()
            .then("phone_hub.status", Ok(registered_here()))
            .then("phone_hub.status", Ok(registered_here()))
            .then("phone_hub.devices", Ok(listed(json!([]))))
            .then("phone_hub.status", Ok(drawing_codes()))
            .then("phone_hub.draw_code", Ok(drawn()));
        let mut invites = Invites::new(&script);
        invites.relay_only = true;
        let made = offer(&hub(&script), &invites, asked).await.expect("a code");
        let read = dure_hub_protocol::offer::decode(&made.payload).expect("the phone reads it");
        assert!(matches!(read.grant, OfferGrant::Secret(_)));
        assert!(read.direct_pairing_payload.is_none());
        assert_eq!(read.endpoint, "computer.invalid:0");
        assert_eq!(*invites.asked.lock().unwrap(), ["hub only phone-1"]);
    }
}

#[tokio::test]
async fn it_registers_no_phone_when_the_backend_draws_no_code() {
    let script = ScriptedBackend::default()
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.devices", Ok(listed(json!([]))))
        .then("phone_hub.status", Ok(registered_here()));
    let mut invites = Invites::new(&script);
    invites.relay_only = true;
    let refused = offer(&hub(&script), &invites, request()).await.err();
    assert_eq!(
        refused.as_deref(),
        Some("phone_hub_one_time_codes_unsupported")
    );
    assert!(!script.operations().contains(&"phone_hub.pair"));
    assert!(invites.asked.lock().unwrap().is_empty());
}

#[test]
fn old_device_ids_take_back_only_unused_registrations_and_their_invites() {
    use super::super::removed_phones::{settle_code, RemovedPhones, Unwritten};
    use dure_phone_hub::devices::DeviceRegistry;
    use dure_phone_hub::pairing_codes::PairingCodes;

    let home = tempfile::tempdir().unwrap();
    let registry = DeviceRegistry::new(home.path());
    let unused = registry.register("Unused".into()).unwrap().device_id;
    let kept = registry.register("Kept".into()).unwrap().device_id;
    assert!(registry.record_connection(&kept).unwrap());
    std::fs::write(
        home.path().join("hub-open-codes.json"),
        json!({ "deviceIds": [unused, kept] }).to_string(),
    )
    .unwrap();
    let open = OpenCodes::new(home.path());
    let unwritten = Unwritten::default();
    let removed = RemovedPhones::new(Ok(home.path().to_owned()), &unwritten);
    let script = ScriptedBackend::default();
    let invites = Invites::new(&script);
    let codes = PairingCodes::default();
    let left = open.left_open(super::super::open_codes::now_ms()).unwrap();
    assert_eq!(left.len(), 2);
    for (id, wait) in left {
        assert_eq!(wait, super::super::open_codes::INVITED_FOR);
        let invited = open.has_invite(&id).unwrap();
        assert_eq!(invited, Some(true));
        let outcome = codes.withdraw(&registry, &id).unwrap();
        assert_eq!(
            settle_code(&invites, &removed, &id, outcome, invited),
            id == unused
        );
    }
    assert_eq!(removed.ids(), [unused]);
    let devices = registry.load().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].device_id, kept);
}

#[tokio::test]
async fn a_one_time_code_with_servers_still_needs_an_address_even_when_none_are_selected() {
    let script = ScriptedBackend::default();
    let request = PairingRequest {
        advertised_address: String::new(),
        ssh_host_ids: vec![],
        ..request()
    };
    let error = offer(&hub(&script), &Invites::new(&script), request)
        .await
        .err();
    assert_eq!(error.as_deref(), Some(NO_ADDRESS));
    assert!(script.operations().is_empty());
}

/// A backend may predate one-time codes or answer with a token despite
/// announcing support. Neither can supply an offer for this screen.
#[tokio::test]
async fn no_legacy_registration_or_invite_when_the_hub_cannot_draw_a_one_time_code() {
    for announces in [false, true] {
        for invite_ssh in [false, true] {
            let script = ScriptedBackend::default()
                .then("phone_hub.status", Ok(registered_here()))
                .then("phone_hub.status", Ok(registered_here()))
                .then("phone_hub.devices", Ok(listed(json!([]))));
            let script = if announces {
                script
                    .then("phone_hub.status", Ok(drawing_codes()))
                    .then("phone_hub.draw_code", Ok(paired()))
            } else {
                script.then("phone_hub.status", Ok(registered_here()))
            };
            let invites = Invites::new(&script);
            let mut request = request();
            if !invite_ssh {
                request.invite_ssh = false;
                request.advertised_address.clear();
                request.ssh_host_ids.clear();
            }
            let error = offer(&hub(&script), &invites, request).await.err();
            assert_eq!(
                error.as_deref(),
                Some("phone_hub_one_time_codes_unsupported")
            );
            assert!(invites.asked.lock().unwrap().is_empty());
            assert_eq!(script.operations().len(), if announces { 5 } else { 4 });
        }
    }
}

#[tokio::test]
async fn a_failed_ssh_invite_takes_the_code_back() {
    let script = ScriptedBackend::default()
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.devices", Ok(listed(json!([]))))
        .then("phone_hub.status", Ok(drawing_codes()))
        .then("phone_hub.draw_code", Ok(drawn()))
        .then(
            "phone_hub.revoke",
            Ok(json!({ "schemaVersion": 1, "revoked": true })),
        );
    let mut invites = Invites::new(&script);
    invites.start = Err("Could not start the SSH invite".to_string());

    let error = offer(&hub(&script), &invites, request()).await.err();

    assert_eq!(error.as_deref(), Some("Could not start the SSH invite"));
    assert_eq!(script.operations().last(), Some(&"phone_hub.revoke"));
    assert_eq!(script.asked.lock().unwrap()[5].1["deviceId"], "phone-1");
    assert_eq!(
        *invites.asked.lock().unwrap(),
        [
            "open phone-1",
            "start 192.168.0.11 phone-1",
            "close phone-1"
        ]
    );
}

/// A key the invite gave could outlive this app's memory of it.
#[tokio::test]
async fn no_invite_starts_for_a_code_that_is_not_written_down() {
    let script = ScriptedBackend::default()
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.devices", Ok(listed(json!([]))))
        .then("phone_hub.status", Ok(drawing_codes()))
        .then("phone_hub.draw_code", Ok(drawn()))
        .then(
            "phone_hub.revoke",
            Ok(json!({ "schemaVersion": 1, "revoked": true })),
        );
    let mut invites = Invites::new(&script);
    invites.open_code = Err("The disk is full".to_string());

    let error = offer(&hub(&script), &invites, request()).await.err();

    assert_eq!(error.as_deref(), Some("The disk is full"));
    assert_eq!(
        *invites.asked.lock().unwrap(),
        ["open phone-1", "close phone-1"]
    );
}

/// A phone whose answer was lost left a device nobody holds the token of. It
/// goes, and its keys follow by themselves. No other device does. One the hub
/// did not remove stays; a hub whose answer was lost removed it.
#[tokio::test]
async fn drawing_a_code_removes_the_devices_nobody_came_back_for() {
    let now_ms = u64::try_from(crate::dure_backend_transport::now_ms().unwrap()).unwrap();
    let long_ago = now_ms - 8 * 24 * 60 * 60 * 1000;
    let device = |id: &str, at_ms: u64, connected: bool| {
        json!({
            "device_id": id,
            "label": "Phone",
            "redeemed": { "at_ms": at_ms, "connected": connected },
        })
    };
    let others = vec![
        json!({ "device_id": "older-app", "label": "Phone" }),
        device("in-use", long_ago, true),
        device("just-paired", now_ms, false),
    ];
    let without = listed(json!(others));
    let mut all = others.clone();
    all.push(device("abandoned", long_ago, false));
    let with = listed(json!(all));
    let no_answer = || {
        Err(BackendHubError::failed(
            "backend_transport_timeout",
            "No answer",
        ))
    };
    for (answer, after, removed) in [
        (REVOKED(), None, Some(Cut::Saved)),
        (no_answer(), Some(without), Some(Cut::Unsaved)),
        (no_answer(), Some(with.clone()), None),
    ] {
        let mut script = ScriptedBackend::default()
            .then("phone_hub.status", Ok(registered_here()))
            .then("phone_hub.status", Ok(registered_here()))
            .then("phone_hub.devices", Ok(with.clone()))
            .then("phone_hub.devices", Ok(with.clone()))
            .then("phone_hub.revoke", answer);
        if let Some(after) = after {
            script = script.then("phone_hub.devices", Ok(after));
        }
        let script = script
            .then("phone_hub.status", Ok(drawing_codes()))
            .then("phone_hub.draw_code", Ok(drawn()));
        let invites = Invites::new(&script);

        offer(&hub(&script), &invites, request())
            .await
            .expect("an offer");

        let gave_up = format!("gave up abandoned: {removed:?}");
        let expected = [
            "giving up abandoned",
            &gave_up,
            "open phone-1",
            "start 192.168.0.11 phone-1",
        ];
        assert_eq!(*invites.asked.lock().unwrap(), expected);
        assert_eq!(script.asked.lock().unwrap()[4].1["deviceId"], "abandoned");
    }
}

/// The phone came back between the two reads: it is kept.
#[tokio::test]
async fn a_phone_that_connects_meanwhile_is_not_removed() {
    let now_ms = u64::try_from(crate::dure_backend_transport::now_ms().unwrap()).unwrap();
    let long_ago = now_ms - 8 * 24 * 60 * 60 * 1000;
    let device = |connected: bool| {
        listed(json!([{
            "device_id": "away",
            "label": "Phone",
            "redeemed": { "at_ms": long_ago, "connected": connected },
        }]))
    };
    let script = ScriptedBackend::default()
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.devices", Ok(device(false)))
        .then("phone_hub.devices", Ok(device(true)))
        .then("phone_hub.status", Ok(drawing_codes()))
        .then("phone_hub.draw_code", Ok(drawn()));
    let invites = Invites::new(&script);

    offer(&hub(&script), &invites, request())
        .await
        .expect("an offer");

    assert!(!script.operations().contains(&"phone_hub.revoke"));
    assert_eq!(
        *invites.asked.lock().unwrap(),
        ["open phone-1", "start 192.168.0.11 phone-1"]
    );
}

#[tokio::test]
async fn a_withdrawn_code_says_what_became_of_it() {
    for (answer, outcome) in [
        ("withdrawn", Withdrawal::Withdrawn),
        ("gone", Withdrawal::Gone),
        ("redeemed", Withdrawal::Redeemed),
    ] {
        let hubs = Recorded::default();
        *hubs.withdrawal.lock().unwrap() = answer;
        let said = withdraw_code(&hubs, Route::Backend, "phone-1").await;
        assert_eq!(said, Ok(outcome));
        assert_eq!(hubs.log(), ["backend withdraw_code phone-1"]);
    }

    let script = ScriptedBackend::default().then(
        "phone_hub.withdraw_code",
        Ok(json!({ "schemaVersion": 1, "withdrawal": "redeemed" })),
    );
    assert_eq!(
        hub(&script).withdraw_code("phone-1").await,
        Ok(Withdrawal::Redeemed)
    );
    assert_eq!(script.asked.lock().unwrap()[0].1["deviceId"], "phone-1");
}

#[tokio::test]
async fn a_list_that_cannot_be_read_does_not_hold_up_a_code() {
    let script = ScriptedBackend::default()
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.devices", Err(BackendHubError::NotHosted))
        .then("phone_hub.status", Ok(drawing_codes()))
        .then("phone_hub.draw_code", Ok(drawn()));
    let made = offer(&hub(&script), &Invites::new(&script), request()).await;
    assert!(made.is_ok());
}

#[tokio::test]
async fn pairing_turns_the_hub_on_only_under_todays_condition() {
    for before in [
        relay(false, false, DEFAULT_RELAY_ENDPOINT, None),
        relay(true, true, "relay.other:8787", None),
        relay(true, false, DEFAULT_RELAY_ENDPOINT, Some("refused")),
    ] {
        let script = ScriptedBackend::default()
            .then("phone_hub.status", Ok(status(before.clone())))
            .then(
                "phone_hub.enable",
                Ok(status(relay(true, false, DEFAULT_RELAY_ENDPOINT, None))),
            )
            .then(
                "phone_hub.status",
                Ok(status(relay(true, false, DEFAULT_RELAY_ENDPOINT, None))),
            )
            .then("phone_hub.status", Ok(registered_here()))
            .then("phone_hub.devices", Ok(listed(json!([]))))
            .then("phone_hub.status", Ok(drawing_codes()))
            .then("phone_hub.draw_code", Ok(drawn()));

        offer(&hub(&script), &Invites::new(&script), request())
            .await
            .unwrap_or_else(|error| panic!("{before}: {error}"));

        assert_eq!(
            script.operations(),
            [
                "phone_hub.status",
                "phone_hub.enable",
                "phone_hub.status",
                "phone_hub.status",
                "phone_hub.devices",
                "phone_hub.status",
                "phone_hub.draw_code",
            ],
            "{before}"
        );
        let enable = &script.asked.lock().unwrap()[1].1;
        assert_eq!(enable["relayEndpoint"], DEFAULT_RELAY_ENDPOINT);
        assert_eq!(enable["ownerChannel"], "stable");
        assert!(
            enable.get("appData").is_none(),
            "an identity moves only in the handover"
        );
    }
}

#[tokio::test]
async fn pairing_says_why_the_relay_did_not_register() {
    let script = ScriptedBackend::default()
        .then("phone_hub.status", Ok(registered_here()))
        .then(
            "phone_hub.status",
            Ok(status(relay(
                true,
                false,
                DEFAULT_RELAY_ENDPOINT,
                Some("relay refused the server id"),
            ))),
        );
    let error = offer(&hub(&script), &Invites::new(&script), request())
        .await
        .err();
    assert_eq!(
        error.as_deref(),
        Some("Could not register with the relay: relay refused the server id")
    );
    assert_eq!(
        script.operations(),
        ["phone_hub.status", "phone_hub.status"]
    );
}

/// A code names where the phone reaches the hub, so a registration that names
/// no server draws none, and registers no phone.
#[tokio::test]
async fn pairing_draws_no_code_from_a_registration_that_names_no_server() {
    let mut nameless = relay(true, true, DEFAULT_RELAY_ENDPOINT, None);
    nameless["server_id"] = Value::Null;
    let script = ScriptedBackend::default()
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.status", Ok(status(nameless)));
    let error = offer(&hub(&script), &Invites::new(&script), request())
        .await
        .err();
    assert_eq!(error.as_deref(), Some(WAITING));
    assert_eq!(
        script.operations(),
        ["phone_hub.status", "phone_hub.status"]
    );
}

#[tokio::test]
async fn pairing_needs_an_address_and_a_hosting_backend() {
    let script = ScriptedBackend::default();
    let mut blank = request();
    blank.advertised_address = " ".into();
    assert_eq!(
        offer(&hub(&script), &Invites::new(&script), blank)
            .await
            .err()
            .as_deref(),
        Some(NO_ADDRESS)
    );

    let script =
        ScriptedBackend::default().then("phone_hub.status", Err(BackendHubError::NotHosted));
    let error = offer(&hub(&script), &Invites::new(&script), request())
        .await
        .err();
    assert_eq!(error, Some(BackendHubError::NotHosted.to_string()));
}

#[tokio::test]
async fn an_alert_goes_to_the_backends_hub_as_raised() {
    let script = ScriptedBackend::default()
        .then("phone_hub.alert", Ok(json!({ "schemaVersion": 1 })))
        .then("phone_hub.alert", Err(BackendHubError::NotHosted));
    let event = done_event();

    PhoneHost::alert(&hub(&script), event.clone(), Some("claude"), &[])
        .await
        .expect("sent");
    let asked = script.asked.lock().unwrap()[0].1.clone();
    assert_eq!(asked["provider"], "claude");
    assert_eq!(asked["event"], serde_json::to_value(&event).unwrap());
    // An older backend refuses the field, so it goes only with a phone in it.
    assert_eq!(asked.get("toldByHost"), None);
    assert!(PhoneHost::alert(&hub(&script), event, None, &[])
        .await
        .is_err());
}

fn on_build_box() -> OnHost {
    serde_json::from_value(json!({ "boxId": "ssh:build-box", "profileId": "build" })).unwrap()
}

/// This computer's phones: two that hold the Host themselves, one that holds
/// another, and one that holds none.
fn phones_holding() -> Value {
    let phone = |id: &str, held: Value| json!({ "device_id": id, "label": id, "held_hosts": held });
    let held = |box_id: &str, id: &str| json!([{ "box_id": box_id, "device_id": id }]);
    listed(json!([
        phone("phone-1", held("ssh:build-box", "there-1")),
        phone("phone-2", held("ssh:build-box", "there-2")),
        phone("phone-3", held("ssh:other", "there-1")),
        { "device_id": "phone-4", "label": "phone-4" },
    ]))
}

/// The backend's hub with a scripted Host, or one that never answers.
struct WithHost<'a> {
    here: &'a ScriptedBackend,
    there: Option<&'a ScriptedBackend>,
}

impl PhoneHubRequests for Option<&ScriptedBackend> {
    async fn request(
        &self,
        operation: &'static str,
        body: Value,
    ) -> Result<Value, BackendHubError> {
        match self {
            Some(host) => PhoneHubRequests::request(host, operation, body).await,
            None => std::future::pending().await,
        }
    }
}

impl Hubs for WithHost<'_> {
    fn backend(&self) -> Result<impl PhoneHost + '_, String> {
        Ok(hub(self.here))
    }

    fn host(&self, profile_id: &str) -> HostHub<impl PhoneHubRequests + '_> {
        assert_eq!(profile_id, "build");
        HostHub::through(self.there)
    }

    fn knows_host(&self, _: &str) -> bool {
        true
    }

    fn invites(&self) -> impl SshInvites + '_ {
        Invites::new(self.here)
    }
}

/// The Host's own list, with `phones` by their id there and who each is at
/// which computer.
fn host_listing(phones: &[(&str, Option<(&str, &str)>)]) -> ScriptedBackend {
    let mut on = status(json!({ "running": true, "registered": true }));
    on["features"] = json!(["host.v1", "host_hub.v1"]);
    on["hostHub"] = json!(true);
    let devices: Vec<_> = phones
        .iter()
        .map(|(id, known_as)| {
            let mut device = json!({ "device_id": id, "label": id });
            if let Some((computer, there)) = known_as {
                device["known_as"] = json!({ "computer": computer, "device_id": there });
            }
            device
        })
        .collect();
    ScriptedBackend::default()
        .then("phone_hub.status", Ok(on))
        .then("phone_hub.devices", Ok(listed(json!(devices))))
}

const REVOKED: fn() -> Result<Value, BackendHubError> =
    || Ok(json!({ "schemaVersion": 1, "revoked": true }));

fn this_computer() -> String {
    format!("SHA256:{}", "A".repeat(43))
}

/// The server "Build box", asked because `holds`, and the phone's id there as
/// the phone says.
fn build_box(holds: bool, held_as: Option<&str>) -> AskedServer {
    let mut asked = json!({ "profileId": "build", "name": "Build box", "holds": holds });
    if let Some(held_as) = held_as {
        asked["heldAs"] = json!(held_as);
    }
    serde_json::from_value(asked).unwrap()
}

/// What is left of `phone-1` at `there`, asked as `server`.
async fn left_at(there: &ScriptedBackend, server: AskedServer) -> Vec<(AskedServer, String)> {
    left_within(Some(there), server, SERVERS_LEFT_WITHIN).await
}

/// The same at a server that never answers where `there` is none.
async fn left_within(
    there: Option<&ScriptedBackend>,
    server: AskedServer,
    within: Duration,
) -> Vec<(AskedServer, String)> {
    let here = ScriptedBackend::default();
    let hubs = WithHost { here: &here, there };
    leave_servers(&hubs, &this_computer(), "phone-1", &[server], within).await
}

fn removed_at(there: &ScriptedBackend) -> Vec<Value> {
    let asked = there.asked.lock().unwrap();
    let revokes = asked
        .iter()
        .filter(|(operation, _)| *operation == "phone_hub.revoke");
    revokes.map(|(_, body)| body["deviceId"].clone()).collect()
}

/// A server removes only what it has on record as this phone of this computer,
/// and everything it has as that, whatever the phone says.
#[tokio::test]
async fn a_server_removes_only_its_own_record_of_the_phone() {
    let other = format!("SHA256:{}", "B".repeat(43));
    let there = host_listing(&[
        ("there-1", Some((&this_computer(), "phone-1"))),
        ("there-2", Some((&this_computer(), "phone-2"))),
        ("there-3", Some((&other, "phone-1"))),
        ("phone-1", None),
        ("there-4", Some((&this_computer(), "phone-1"))),
    ])
    .then("phone_hub.revoke", REVOKED())
    .then("phone_hub.revoke", REVOKED());
    assert_eq!(left_at(&there, build_box(true, Some("there-1"))).await, []);
    assert_eq!(removed_at(&there), ["there-1", "there-4"]);
}

/// Where the phone says it is a device the server has another record of, as
/// after it was paired here again, the server is named and the device stays: the
/// phone may be wrong, or lie. Once the person removed it there, all is well.
#[tokio::test]
async fn a_phone_known_there_by_its_own_word_alone_is_left_to_the_person() {
    let there = host_listing(&[("there-1", Some((&this_computer(), "phone-0")))]);
    let left = left_at(&there, build_box(true, Some("there-1"))).await;
    assert_eq!(left[0].0, build_box(true, Some("there-1")));
    assert!(left[0].1.contains("there-1"), "{left:?}");
    assert!(removed_at(&there).is_empty());
    let after = host_listing(&[("there-2", None)]);
    assert_eq!(left_at(&after, build_box(true, Some("there-1"))).await, []);
}

/// A server that can't be asked is answered for, with why, and so is one that is
/// reached and never answers.
#[tokio::test]
async fn a_server_that_can_t_be_asked_is_left() {
    let server = build_box(false, None);
    let failed = BackendHubError::failed("backend_transport_ssh_failed", "No route");
    let away = ScriptedBackend::default().then("phone_hub.status", Err(failed));
    let left = left_at(&away, server.clone()).await;
    assert_eq!(left, [(server.clone(), "No route".to_string())]);
    let left = left_within(None, server.clone(), Duration::from_millis(1)).await;
    assert_eq!(left[0].0, server);
    assert!(left[0].1.starts_with("No answer within"), "{left:?}");
    assert_eq!(SERVERS_LEFT_WITHIN, Duration::from_secs(20));
}

/// A copied home lets its phones in once it is turned on, so the phone goes from
/// there too. A server without a hub of its own holds nobody.
#[tokio::test]
async fn a_copied_home_is_asked_and_one_that_is_no_hosts_is_not() {
    let hub_at = |home: &str, host_hub: bool| {
        let mut hub = status(json!({ "running": false, "registered": false }));
        hub["home"] = json!(home);
        hub["hostHub"] = json!(host_hub);
        ScriptedBackend::default().then("phone_hub.status", Ok(hub))
    };
    let this = json!({ "computer": this_computer(), "device_id": "phone-1" });
    let device = json!({ "device_id": "there-1", "label": "Pixel", "known_as": this });
    let copied = hub_at("copied", true)
        .then("phone_hub.devices", Ok(listed(json!([device]))))
        .then("phone_hub.revoke", REVOKED());
    assert_eq!(left_at(&copied, build_box(true, None)).await, []);
    assert_eq!(removed_at(&copied), ["there-1"]);
    let unsupported =
        ScriptedBackend::default().then("phone_hub.status", Err(BackendHubError::Unsupported));
    for none in [
        hub_at("absent", false),
        hub_at("hosted", false),
        unsupported,
    ] {
        assert_eq!(left_at(&none, build_box(true, None)).await, []);
        assert_eq!(none.operations(), ["phone_hub.status"]);
    }
}

/// All servers are asked at once, so one that never answers holds up no other.
#[tokio::test]
async fn servers_are_asked_together() {
    let (first, second) = (
        std::sync::Arc::new(tokio::sync::Notify::new()),
        tokio::sync::Notify::new(),
    );
    let asks = [true, false].map(|is_first| {
        let (first, second) = (&first, &second);
        async move {
            if is_first {
                first.notify_one();
                second.notified().await;
            } else {
                first.notified().await;
                second.notify_one();
            }
            is_first
        }
    });
    assert_eq!(together(asks.into_iter()).await, [true, false]);
    assert!(together(std::iter::empty::<std::future::Ready<()>>())
        .await
        .is_empty());
}

/// The Host answers for its own phones by their ids there, and this computer
/// leaves out only the copy of a phone the Host told. Who the Host names
/// without being asked changes nothing.
#[tokio::test]
async fn a_phone_the_agents_own_host_told_is_left_out() {
    let here = ScriptedBackend::default()
        .then("phone_hub.devices", Ok(phones_holding()))
        .then("phone_hub.alert", Ok(json!({ "schemaVersion": 1 })));
    let there = ScriptedBackend::default().then(
        "phone_hub.alert_told",
        Ok(json!({ "schemaVersion": 1, "devices": ["there-2", "phone-4"] })),
    );
    let hubs = WithHost {
        here: &here,
        there: Some(&there),
    };
    let event: PushEvent = serde_json::from_value(
        json!({ "kind": "done", "eventId": "turn-7", "sessionId": "managed_1" }),
    )
    .unwrap();
    alert(&hubs, Route::Backend, event, None, Some(&on_build_box())).await;
    assert_eq!(
        there.asked.lock().unwrap()[0].1,
        json!({
            "schemaVersion": 1,
            "eventId": "turn-7",
            "sessionId": "managed_1",
            "devices": ["there-1", "there-2"],
        })
    );
    let sent = here.asked.lock().unwrap()[1].1.clone();
    assert_eq!(sent["toldByHost"], json!(["phone-2"]));
}

/// A phone's list of the Hosts it holds may be out of date, and names those it
/// takes no alerts from too. Being on it leaves nobody out, only the Host saying
/// that it told that phone: not a Host that told it nothing, nor one that does
/// not answer in time, or cannot.
#[tokio::test]
async fn a_stale_list_costs_a_duplicate_never_a_missed_alert() {
    let left = ScriptedBackend::default().then(
        "phone_hub.alert_told",
        Ok(json!({ "schemaVersion": 1, "devices": [] })),
    );
    let older = ScriptedBackend::default().then(
        "phone_hub.alert_told",
        Err(BackendHubError::Failed {
            code: "backend_operation_unsupported".into(),
            message: "unsupported".into(),
        }),
    );
    for there in [Some(&left), None, Some(&older)] {
        let here = ScriptedBackend::default()
            .then("phone_hub.devices", Ok(phones_holding()))
            .then("phone_hub.alert", Ok(json!({ "schemaVersion": 1 })));
        let hubs = WithHost { here: &here, there };
        let on_host = on_build_box();
        let sent = alert(&hubs, Route::Backend, done_event(), None, Some(&on_host));
        tokio::time::timeout(Duration::from_secs(30), sent)
            .await
            .expect("it does not wait for a Host that never answers");
        assert_eq!(here.asked.lock().unwrap()[1].1.get("toldByHost"), None);
    }
}

/// With no phone that holds the Host and takes such an alert from here it is
/// not asked, and an agent here or on a server without a backend asks nobody.
#[tokio::test]
async fn a_host_no_phone_holds_is_not_asked() {
    let held = json!([{ "box_id": "ssh:build-box", "device_id": "there-1" }]);
    let here = ScriptedBackend::default()
        .then(
            "phone_hub.devices",
            Ok(listed(json!([
                { "device_id": "phone-4", "label": "Phone" },
                {
                    "device_id": "phone-5", "label": "Approvals alone", "held_hosts": held,
                    "alerts": { "state": "on", "preference": "approvals" },
                },
                {
                    "device_id": "phone-6", "label": "Alerts off", "held_hosts": held,
                    "alerts": { "state": "off" },
                },
            ]))),
        )
        .then("phone_hub.alert", Ok(json!({ "schemaVersion": 1 })))
        .then("phone_hub.alert", Ok(json!({ "schemaVersion": 1 })));
    let there = ScriptedBackend::default();
    let hubs = WithHost {
        here: &here,
        there: Some(&there),
    };
    alert(
        &hubs,
        Route::Backend,
        done_event(),
        None,
        Some(&on_build_box()),
    )
    .await;
    alert(&hubs, Route::Backend, done_event(), None, None).await;
    assert_eq!(
        here.operations(),
        ["phone_hub.devices", "phone_hub.alert", "phone_hub.alert"]
    );
    assert!(there.operations().is_empty());
}

/// The backend's hub and the SSH side, each writing what it was asked into one
/// log.
struct Recorded {
    log: Mutex<Vec<String>>,
    failing: bool,
    /// What `withdraw_code` answers.
    withdrawal: Mutex<&'static str>,
}

impl Default for Recorded {
    fn default() -> Self {
        Self {
            log: Mutex::default(),
            failing: false,
            withdrawal: Mutex::new("withdrawn"),
        }
    }
}

impl Recorded {
    fn note(&self, entry: String) -> Result<(), String> {
        self.log.lock().unwrap().push(entry);
        if self.failing {
            Err("the push service did not answer".to_string())
        } else {
            Ok(())
        }
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

struct Named<'a> {
    name: &'static str,
    log: &'a Recorded,
}

impl PhoneHost for Named<'_> {
    async fn relay(&self) -> Result<RelayStatus, String> {
        self.log.note(format!("{} relay", self.name))?;
        Ok(RelayStatus {
            running: true,
            registered: true,
            endpoint: Some(DEFAULT_RELAY_ENDPOINT.to_string()),
            server_id: Some("server-1".to_string()),
            detail: None,
        })
    }

    async fn dial_relay(&self, _endpoint: &str) -> Result<(), String> {
        self.log.note(format!("{} dial_relay", self.name))
    }

    async fn draw_code(&self, _label: String) -> Result<Option<BackendPairing>, String> {
        self.log.note(format!("{} draw_code", self.name))?;
        Ok(Some(serde_json::from_value(drawn()).unwrap()))
    }

    async fn withdraw_code(&self, device_id: &str) -> Result<Withdrawal, String> {
        self.log
            .note(format!("{} withdraw_code {device_id}", self.name))?;
        let answer = *self.log.withdrawal.lock().unwrap();
        Ok(serde_json::from_value(json!(answer)).unwrap())
    }

    async fn revoke(&self, device_id: &str) -> Result<Cut, String> {
        self.log.note(format!("{} revoke {device_id}", self.name))?;
        Ok(Cut::Saved)
    }

    async fn devices(&self) -> Result<Vec<PairedDevice>, String> {
        self.log.note(format!("{} devices", self.name))?;
        Ok(Vec::new())
    }

    async fn certificate(&self) -> Result<Option<String>, String> {
        self.log.note(format!("{} certificate", self.name))?;
        Ok(Some(format!("SHA256:{}", "C".repeat(43))))
    }

    async fn alert(
        &self,
        _event: PushEvent,
        _provider: Option<&str>,
        _told_by_host: &[String],
    ) -> Result<(), String> {
        self.log.note(format!("{} alert", self.name))
    }

    async fn push_service_in_use(&self) -> Result<Option<ServiceInUse>, String> {
        self.log.note(format!("{} push_service", self.name))?;
        Ok(Some(ServiceInUse::Official))
    }

    async fn is_on(&self) -> Result<bool, String> {
        self.log.note(format!("{} is_on", self.name))?;
        Ok(true)
    }
}

impl SshInvites for &Recorded {
    fn relay_only(&self) -> bool {
        false
    }

    async fn start(
        &self,
        _address: &str,
        device_id: &str,
        _ssh_host_ids: Vec<String>,
    ) -> Result<String, String> {
        self.note(format!("ssh start {device_id}"))?;
        Ok(DIRECT.to_string())
    }

    async fn pairings(&self, _: &str, _: u64) -> Result<Vec<String>, String> {
        unimplemented!("only a removal asks")
    }

    async fn revoke(&self, _: &RemovedPhone, _: bool) -> Result<Taken, String> {
        unimplemented!("only a removal asks")
    }

    async fn take_back(&self, _: &str, _: bool) -> Result<Taken, String> {
        unimplemented!("only a removal asks")
    }

    fn open_code(&self, device_id: &str, _: bool) -> Result<(), String> {
        self.note(format!("ssh open {device_id}"))
    }

    fn invite_started(&self, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn close_code(&self, device_id: &str) -> Result<(), String> {
        self.note(format!("ssh close {device_id}"))
    }

    fn giving_up(&self, _: &str) {
        unimplemented!("no device is too old here")
    }

    fn gave_up(&self, _: &str, _: Option<Cut>) {
        unimplemented!("no device is too old here")
    }
}

impl Hubs for Recorded {
    fn backend(&self) -> Result<impl PhoneHost + '_, String> {
        Ok(Named {
            name: "backend",
            log: self,
        })
    }

    fn host(&self, _profile_id: &str) -> HostHub<impl PhoneHubRequests + '_> {
        HostHub::through(None::<&ScriptedBackend>)
    }

    fn knows_host(&self, _: &str) -> bool {
        true
    }

    fn invites(&self) -> impl SshInvites + '_ {
        self
    }
}

#[test]
fn the_backends_hub_serves_once_the_task_said_so_and_none_before() {
    assert_eq!(serving(Route::Backend), Ok(()));
    assert_eq!(serving(Route::Waiting), Err(WAITING));
}

#[tokio::test]
async fn the_push_service_named_is_the_backends_hubs_and_none_while_waiting() {
    let hubs = Recorded::default();
    let named = push_service_in_use(&hubs, Route::Backend).await;
    assert_eq!(named, Ok(Some(ServiceInUse::Official)));
    assert_eq!(hubs.log(), ["backend push_service"]);
    let hubs = Recorded::default();
    assert_eq!(
        push_service_in_use(&hubs, Route::Waiting).await,
        Err(WAITING.to_string())
    );
    assert!(hubs.log().is_empty());
}

/// A link that ran already may still say why it failed before. That ends no
/// wait until its time is up, and then it is the reason.
#[tokio::test]
async fn an_old_relay_failure_counts_only_once_the_time_is_up() {
    let failed = || RelayStatus {
        running: true,
        detail: Some("the relay is full".into()),
        ..RelayStatus::default()
    };
    let asked = std::sync::atomic::AtomicUsize::new(0);
    let wait = |limit, last_failure, registers: bool| {
        let asked = &asked;
        registered_within::<_, String>(limit, Duration::ZERO, last_failure, move || async move {
            let first = asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0;
            Ok(RelayStatus {
                registered: registers && !first,
                ..failed()
            })
        })
    };
    let long = Duration::from_secs(30);
    let registered = wait(long, LastFailure::MayBeOld, true).await;
    assert!(registered.unwrap().registered);
    for (limit, last_failure) in [
        (Duration::ZERO, LastFailure::MayBeOld),
        (long, LastFailure::IsNew),
    ] {
        let refused = wait(limit, last_failure, false).await.unwrap_err();
        assert!(refused.contains("the relay is full"), "{refused}");
    }
}

/// A phone says by this certificate who it is here when it pairs with a Host
/// (#2247), so it is never left out because the connection is not ready.
#[tokio::test]
async fn this_computer_s_certificate_is_the_backends_hubs_and_an_error_while_waiting() {
    let hubs = Recorded::default();
    let named = certificate(&hubs, Route::Backend).await.unwrap();
    assert!(named.is_some());
    assert_eq!(hubs.log(), ["backend certificate"]);
    let hubs = Recorded::default();
    assert_eq!(
        certificate(&hubs, Route::Waiting).await,
        Err(WAITING.to_string())
    );
}

/// The backend names its push service in `phone_hub.status`. One from
/// before #660 said only "configured" or "none", which names none.
#[tokio::test]
async fn the_backend_names_its_push_service_in_its_status() {
    for (said, named) in [
        (
            json!({ "kind": "custom", "origin": "https://push.example.org" }),
            Some(ServiceInUse::Custom {
                origin: "https://push.example.org".into(),
            }),
        ),
        (
            json!({
                "kind": "unusable",
                "file": "/home/me/.dure/phone-hub/hub-push-service.json",
            }),
            Some(ServiceInUse::Unusable {
                file: "/home/me/.dure/phone-hub/hub-push-service.json".into(),
            }),
        ),
        (json!("configured"), None),
        (json!("none"), None),
        (Value::Null, None),
    ] {
        let mut answer = registered_here();
        answer["pushService"] = said.clone();
        let script = ScriptedBackend::default().then("phone_hub.status", Ok(answer));
        let read = PhoneHost::push_service_in_use(&hub(&script)).await;
        assert_eq!(read, Ok(named), "{said}");
    }
}

#[tokio::test]
async fn the_device_list_comes_from_the_backends_hub() {
    let hubs = Recorded::default();
    devices(&hubs, Route::Backend).await.expect("a list");
    assert_eq!(hubs.log(), ["backend devices"]);
}

/// Before the task has said where the phones live, or while an identity moves.
#[tokio::test]
async fn nothing_reaches_the_hub_or_the_servers_while_waiting() {
    let hubs = Recorded::default();
    assert_eq!(
        devices(&hubs, Route::Waiting).await.err().as_deref(),
        Some(WAITING)
    );
    assert_eq!(
        revoke_device(&hubs, Route::Waiting, "phone-1").await,
        Err(WAITING.to_string())
    );
    assert_eq!(
        pairing_offer(&hubs, Route::Waiting, request())
            .await
            .err()
            .as_deref(),
        Some(WAITING)
    );
    alert(&hubs, Route::Waiting, done_event(), None, None).await;
    assert!(hubs.log().is_empty(), "{:?}", hubs.log());
}

#[tokio::test]
async fn pairing_reaches_the_routes_hub_and_the_servers() {
    let hubs = Recorded::default();
    pairing_offer(&hubs, Route::Backend, request())
        .await
        .expect("an offer");
    assert_eq!(
        hubs.log(),
        [
            "backend relay",
            "backend relay",
            "backend devices",
            "backend draw_code",
            "ssh open phone-1",
            "ssh start phone-1",
        ]
    );
}

/// The backend's hub cuts a phone off also when it can't save that, and says so
/// with an error of its own. Any other is one.
#[tokio::test]
async fn a_hub_that_could_not_save_a_removal_has_made_it() {
    let error = |code: &str| Err(BackendHubError::failed(code, "an error"));
    for (answer, cut) in [
        (REVOKED(), Ok(Cut::Saved)),
        (error(REMOVAL_UNSAVED), Ok(Cut::Unsaved)),
        (
            error("phone_hub_storage_failed"),
            Err("an error".to_string()),
        ),
    ] {
        let script = ScriptedBackend::default().then("phone_hub.revoke", answer);
        assert_eq!(PhoneHost::revoke(&hub(&script), "phone-1").await, cut);
    }
}

/// A removal ends at the hub that serves the phone, and asks no server on the
/// way.
#[tokio::test]
async fn a_phone_is_removed_at_the_backends_hub_alone() {
    let hubs = Recorded::default();
    assert_eq!(
        revoke_device(&hubs, Route::Backend, "phone-1").await,
        Ok(Cut::Saved)
    );
    assert_eq!(hubs.log(), ["backend revoke phone-1"]);
}

#[tokio::test]
async fn a_failed_alert_is_dropped() {
    let hubs = Recorded {
        failing: true,
        ..Recorded::default()
    };
    // It returns nothing to fail with: the error is logged and dropped.
    let () = alert(&hubs, Route::Backend, done_event(), Some("claude"), None).await;
    assert_eq!(hubs.log(), ["backend alert"]);
}

fn done_event() -> PushEvent {
    serde_json::from_value(json!({ "kind": "done", "eventId": "turn-7" })).expect("an alert")
}

/// Settings reads whether the connection is on from the hub that serves the
/// phones: the backend's is on while its relay link runs.
#[tokio::test]
async fn the_connection_is_on_while_the_backends_link_runs() {
    for running in [true, false] {
        let relay = json!({
            "running": running, "registered": false, "endpoint": null,
            "server_id": null, "detail": null,
        });
        let script = ScriptedBackend::default().then("phone_hub.status", Ok(status(relay)));
        assert_eq!(hub(&script).is_on().await, Ok(running));
    }
}
