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
        one_time: false,
    }
}

fn one_time() -> PairingRequest {
    PairingRequest {
        one_time: true,
        ..request()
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

/// SSH invites that answer from a script and check, when asked to remove a
/// device's keys, that the hub still holds its token.
struct Invites<'a> {
    backend: &'a ScriptedBackend,
    open_code: Result<(), String>,
    start: Result<String, String>,
    unreachable: Vec<PairingRevokeFailure>,
    asked: Mutex<Vec<String>>,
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
            unreachable: Vec::new(),
            asked: Mutex::new(Vec::new()),
        }
    }
}

impl SshInvites for Invites<'_> {
    async fn start(&self, address: &str, device_id: &str) -> Result<String, String> {
        self.asked
            .lock()
            .unwrap()
            .push(format!("start {address} {device_id}"));
        self.start.clone()
    }

    async fn revoke(
        &self,
        device_id: &str,
        forget_unreachable: bool,
    ) -> Result<Vec<PairingRevokeFailure>, String> {
        assert!(
            !self.backend.operations().contains(&"phone_hub.revoke"),
            "the server keys go before the hub token"
        );
        self.asked
            .lock()
            .unwrap()
            .push(format!("revoke {device_id} forget={forget_unreachable}"));
        Ok(self.unreachable.clone())
    }

    async fn take_back(
        &self,
        device_id: &str,
        forget_unreachable: bool,
    ) -> Result<Vec<PairingRevokeFailure>, String> {
        assert!(!forget_unreachable, "only the person forgets a server");
        self.note(format!("take_back {device_id}"));
        Ok(self.unreachable.clone())
    }

    fn open_code(&self, device_id: &str) -> Result<(), String> {
        self.note(format!("open {device_id}"));
        self.open_code.clone()
    }

    fn close_code(&self, device_id: &str) -> Result<(), String> {
        self.note(format!("close {device_id}"));
        Ok(())
    }
}

fn hub(script: &ScriptedBackend) -> BackendHub<&ScriptedBackend> {
    BackendHub::new(script, "stable".to_string())
}

#[tokio::test]
async fn pairing_leaves_a_registered_relay_alone_and_names_the_relay_in_the_qr() {
    let script = ScriptedBackend::default()
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.pair", Ok(paired()));
    let invites = Invites::new(&script);

    let made = offer(&hub(&script), &invites, request())
        .await
        .expect("an offer");

    assert_eq!(
        script.operations(),
        ["phone_hub.status", "phone_hub.status", "phone_hub.pair"]
    );
    assert_eq!(made.device_id, "phone-1");
    assert_eq!(made.redeemable_for_ms, None);
    assert_eq!(
        *invites.asked.lock().unwrap(),
        ["start 192.168.0.11 phone-1"]
    );
    let qr = pairing::decode(&made.payload).expect("the QR decodes");
    // No listener: the computer is named by its LAN address with port 0.
    assert_eq!(qr.endpoint, "192.168.0.11:0");
    assert_eq!(qr.fingerprint, format!("SHA256:{}", "C".repeat(43)));
    assert_eq!(qr.grant, pairing::OfferGrant::Token("B".repeat(43)));
    assert_eq!(qr.box_label, "Studio");
    assert_eq!(qr.relay_endpoint.as_deref(), Some(DEFAULT_RELAY_ENDPOINT));
    assert_eq!(qr.server_id.as_deref(), Some("server-1"));
    assert_eq!(qr.direct_pairing_payload.as_deref(), Some(DIRECT));
    assert_eq!(script.asked.lock().unwrap()[2].1["label"], "Phone");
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

    let made = offer(&hub(&script), &invites, one_time())
        .await
        .expect("an offer");

    assert_eq!(made.device_id, "phone-1");
    // What the backend says is left, not this app's own idea of it.
    assert_eq!(made.redeemable_for_ms, Some(240_000));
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

/// The app and its backend update apart. The QR says which kind it became.
#[tokio::test]
async fn a_backend_from_before_one_time_codes_draws_the_other_kind() {
    let script = ScriptedBackend::default()
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.devices", Ok(listed(json!([]))))
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.pair", Ok(paired()));

    let made = offer(&hub(&script), &Invites::new(&script), one_time())
        .await
        .expect("an offer");

    assert_eq!(made.redeemable_for_ms, None);
    let qr = pairing::decode(&made.payload).expect("the QR decodes");
    assert_eq!(qr.grant, pairing::OfferGrant::Token("B".repeat(43)));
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

    let error = offer(&hub(&script), &invites, one_time()).await.err();

    assert_eq!(error.as_deref(), Some("Could not start the SSH invite"));
    assert_eq!(script.asked.lock().unwrap()[5].1["deviceId"], "phone-1");
    assert_eq!(
        *invites.asked.lock().unwrap(),
        ["open phone-1", "start 192.168.0.11 phone-1", "close phone-1"]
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

    let error = offer(&hub(&script), &invites, one_time()).await.err();

    assert_eq!(error.as_deref(), Some("The disk is full"));
    assert_eq!(
        *invites.asked.lock().unwrap(),
        ["open phone-1", "close phone-1"]
    );
}

/// A phone whose answer was lost left a device nobody holds the token of. It
/// goes, its own server keys first. No other device does, nor the keys of one
/// the same phone paired as since.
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
    let devices = listed(json!([
        { "device_id": "older-app", "label": "Phone" },
        device("in-use", long_ago, true),
        device("abandoned", long_ago, false),
        device("just-paired", now_ms, false),
    ]));
    let script = ScriptedBackend::default()
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.devices", Ok(devices.clone()))
        .then("phone_hub.devices", Ok(devices))
        .then(
            "phone_hub.revoke",
            Ok(json!({ "schemaVersion": 1, "revoked": true })),
        )
        .then("phone_hub.status", Ok(drawing_codes()))
        .then("phone_hub.draw_code", Ok(drawn()));
    let invites = Invites::new(&script);

    offer(&hub(&script), &invites, one_time())
        .await
        .expect("an offer");

    assert_eq!(
        *invites.asked.lock().unwrap(),
        [
            "take_back abandoned",
            "open phone-1",
            "start 192.168.0.11 phone-1"
        ]
    );
    assert_eq!(script.asked.lock().unwrap()[4].1["deviceId"], "abandoned");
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

    offer(&hub(&script), &invites, one_time())
        .await
        .expect("an offer");

    assert!(!script.operations().contains(&"phone_hub.revoke"));
    assert_eq!(
        *invites.asked.lock().unwrap(),
        ["open phone-1", "start 192.168.0.11 phone-1"]
    );
}

/// Take back the code of `phone-1`, as the command does.
async fn taken_back(hubs: &Recorded, forget: bool) -> Result<CodeWithdrawal, String> {
    let outcome = withdraw_code(hubs, Route::Backend, "phone-1").await?;
    settle_code(&hubs, "phone-1", outcome, forget).await
}

/// A code is taken back only if no phone redeemed it. One the hub has dropped
/// since is the same: whoever used only its SSH invite has keys on the servers
/// and is on no list, so nothing else would ever take them back.
#[tokio::test]
async fn a_code_no_phone_redeemed_takes_its_ssh_keys_back() {
    for (answer, ssh) in [("withdrawn", true), ("gone", true), ("redeemed", false)] {
        let hubs = Recorded::default();
        *hubs.withdrawal.lock().unwrap() = answer;
        let taken = taken_back(&hubs, false).await.unwrap();
        assert_eq!(
            serde_json::to_value(taken).unwrap(),
            json!({ "outcome": answer, "failures": [] })
        );
        let mut expected = vec!["backend withdraw_code phone-1"];
        if ssh {
            expected.push("ssh take_back phone-1");
        }
        expected.push("ssh close phone-1");
        assert_eq!(hubs.log(), expected, "{answer}");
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

/// The person is told which servers may still let in whoever used the invite,
/// and the code stays written down until they are done or the person gives up.
#[tokio::test]
async fn a_code_stays_open_while_a_server_may_hold_its_key() {
    let hubs = Recorded {
        unreachable: vec![PairingRevokeFailure {
            name: "build box".into(),
            failure: "Offline".into(),
        }],
        ..Recorded::default()
    };
    let closed = |hubs: &Recorded| hubs.log().contains(&"ssh close phone-1".to_string());
    let taken = taken_back(&hubs, false).await.unwrap();
    assert_eq!(
        serde_json::to_value(taken).unwrap(),
        json!({
            "outcome": "withdrawn",
            "failures": [{ "name": "build box", "failure": "Offline" }],
        })
    );
    assert!(!closed(&hubs));

    taken_back(&hubs, true).await.unwrap();
    assert_eq!(
        hubs.log()[3..],
        ["ssh take_back phone-1 forget", "ssh close phone-1"]
    );
}

/// A hub that does not answer, then a server that is off, then neither.
#[tokio::test]
async fn a_code_is_taken_back_again_until_nothing_of_it_is_left() {
    let taken = |servers: usize| {
        Ok(CodeWithdrawal {
            outcome: Withdrawal::Gone,
            failures: vec![
                PairingRevokeFailure {
                    name: "build box".into(),
                    failure: "Offline".into(),
                };
                servers
            ],
        })
    };
    let answers = Mutex::new(vec![taken(0), taken(0), taken(1), Err("No answer".into())]);
    take_back_until_done(Duration::ZERO, Duration::ZERO, || {
        let answer = answers.lock().unwrap().pop().unwrap();
        async { answer }
    })
    .await;
    assert_eq!(answers.lock().unwrap().len(), 1, "done after the third");
}

#[tokio::test]
async fn a_list_that_cannot_be_read_does_not_hold_up_a_code() {
    let script = ScriptedBackend::default()
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.devices", Err(BackendHubError::NotHosted))
        .then("phone_hub.status", Ok(drawing_codes()))
        .then("phone_hub.draw_code", Ok(drawn()));
    let made = offer(&hub(&script), &Invites::new(&script), one_time()).await;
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
            .then("phone_hub.pair", Ok(paired()));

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
                "phone_hub.pair"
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
async fn a_failed_ssh_invite_removes_the_device_from_the_backend_again() {
    let script = ScriptedBackend::default()
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.status", Ok(registered_here()))
        .then("phone_hub.pair", Ok(paired()))
        .then(
            "phone_hub.revoke",
            Ok(json!({ "schemaVersion": 1, "revoked": true })),
        );
    let mut invites = Invites::new(&script);
    invites.start = Err("Could not start the SSH invite".to_string());

    let error = offer(&hub(&script), &invites, request()).await.err();

    assert_eq!(error.as_deref(), Some("Could not start the SSH invite"));
    assert_eq!(script.operations().last(), Some(&"phone_hub.revoke"));
    assert_eq!(script.asked.lock().unwrap()[3].1["deviceId"], "phone-1");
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
    assert!(!script.operations().contains(&"phone_hub.pair"));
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
async fn revoking_removes_the_server_keys_before_the_hub_token() {
    let script = ScriptedBackend::default().then(
        "phone_hub.revoke",
        Ok(json!({ "schemaVersion": 1, "revoked": true })),
    );
    let invites = Invites::new(&script);

    let outcome = revoke(&hub(&script), &invites, "phone-1", Vec::new(), false)
        .await
        .unwrap();

    assert_eq!(
        outcome,
        HubDeviceRevokeOutcome {
            revoked: true,
            failures: Vec::new()
        }
    );
    // And its invite, which may still wait, once nothing names its device.
    assert_eq!(
        *invites.asked.lock().unwrap(),
        ["revoke phone-1 forget=false", "take_back phone-1"]
    );
    assert_eq!(script.operations(), ["phone_hub.revoke"]);
}

#[tokio::test]
async fn an_unreachable_server_keeps_the_hub_token_until_the_person_forgets_it() {
    let unreachable = vec![PairingRevokeFailure {
        name: "build box".into(),
        failure: "Offline".into(),
    }];

    let script = ScriptedBackend::default();
    let mut invites = Invites::new(&script);
    invites.unreachable = unreachable.clone();
    let kept = revoke(&hub(&script), &invites, "phone-1", Vec::new(), false)
        .await
        .unwrap();
    assert_eq!(
        kept,
        HubDeviceRevokeOutcome {
            revoked: false,
            failures: unreachable.clone()
        }
    );
    assert!(script.operations().is_empty());

    let script = ScriptedBackend::default().then(
        "phone_hub.revoke",
        Ok(json!({ "schemaVersion": 1, "revoked": true })),
    );
    let mut invites = Invites::new(&script);
    invites.unreachable = unreachable.clone();
    let forgotten = revoke(&hub(&script), &invites, "phone-1", Vec::new(), true)
        .await
        .unwrap();
    assert_eq!(
        forgotten,
        HubDeviceRevokeOutcome {
            revoked: true,
            failures: unreachable
        }
    );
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
    fn in_app(&self) -> impl PhoneHost + '_ {
        hub(self.here)
    }

    fn backend(&self) -> Result<impl PhoneHost + '_, String> {
        Ok(hub(self.here))
    }

    fn host(&self, profile_id: &str) -> HostHub<impl PhoneHubRequests + '_> {
        assert_eq!(profile_id, "build");
        HostHub::through(self.there)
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
async fn left_at(there: &ScriptedBackend, server: AskedServer) -> Vec<PairingRevokeFailure> {
    left_within(Some(there), server, SERVERS_LEFT_WITHIN).await
}

/// The same at a server that never answers where `there` is none.
async fn left_within(
    there: Option<&ScriptedBackend>,
    server: AskedServer,
    within: Duration,
) -> Vec<PairingRevokeFailure> {
    let here = ScriptedBackend::default();
    let hubs = WithHost { here: &here, there };
    leave_servers(&hubs, Some(&this_computer()), "phone-1", &[server], within).await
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
    assert_eq!(left[0].name, "Build box");
    assert!(left[0].failure.contains("there-1"), "{left:?}");
    assert!(removed_at(&there).is_empty());
    let after = host_listing(&[("there-2", None)]);
    assert_eq!(left_at(&after, build_box(true, Some("there-1"))).await, []);
}

/// A server that can't be asked is named only where something says that it holds
/// the phone. Another may be off for weeks, and must not keep every phone.
#[tokio::test]
async fn a_server_that_can_t_be_asked_counts_where_it_holds_the_phone() {
    for (holds, named) in [(true, 1), (false, 0)] {
        let failed = BackendHubError::failed("backend_transport_ssh_failed", "No route");
        let away = ScriptedBackend::default().then("phone_hub.status", Err(failed));
        let left = left_at(&away, build_box(holds, None)).await;
        assert_eq!(left.len(), named, "{left:?}");
        // So does one that is reached and never answers.
        let left = left_within(None, build_box(holds, None), Duration::from_millis(1)).await;
        assert_eq!(left.len(), named, "{left:?}");
    }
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

/// All servers are asked at once, so one that never answers holds up no other,
/// and a computer that never drew a code asks nobody.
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

    let here = ScriptedBackend::default();
    let hubs = WithHost {
        here: &here,
        there: None,
    };
    let servers = [build_box(true, None)];
    let left = leave_servers(&hubs, None, "phone-1", &servers, SERVERS_LEFT_WITHIN).await;
    assert_eq!(left, []);
}

/// A server that may still let the phone in keeps it listed here, named beside
/// those that keep a key, which are still asked for it. Giving both up removes it
/// here all the same.
#[tokio::test]
async fn a_server_that_holds_the_phone_keeps_it_listed_until_it_is_given_up() {
    let failure = |name: &str| PairingRevokeFailure {
        name: name.into(),
        failure: "No route".into(),
    };
    for (forget, operations) in [(false, &[][..]), (true, &["phone_hub.revoke"][..])] {
        let script = ScriptedBackend::default().then("phone_hub.revoke", REVOKED());
        let mut invites = Invites::new(&script);
        invites.unreachable = vec![failure("Key box")];
        let left = vec![failure("Build box")];
        let outcome = revoke(&hub(&script), &invites, "phone-1", left, forget)
            .await
            .unwrap();
        assert_eq!(outcome.revoked, forget);
        assert_eq!(outcome.failures, [failure("Build box"), failure("Key box")]);
        assert_eq!(script.operations(), operations);
        let asked = invites.asked.lock().unwrap();
        assert_eq!(asked[0], format!("revoke phone-1 forget={forget}"));
    }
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

/// A phone's list of the Hosts it holds may be out of date. Being on it leaves
/// nobody out, only the Host saying that it told that phone: not a Host the
/// phone has left, nor one that does not answer in time, or cannot.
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
    alert(&hubs, Route::Backend, done_event(), None, Some(&on_build_box())).await;
    alert(&hubs, Route::Backend, done_event(), None, None).await;
    assert_eq!(
        here.operations(),
        ["phone_hub.devices", "phone_hub.alert", "phone_hub.alert"]
    );
    assert!(there.operations().is_empty());
}

/// Two hubs and the SSH side, each writing what it was asked into one log.
struct Recorded {
    log: Mutex<Vec<String>>,
    failing: bool,
    /// What `withdraw_code` answers.
    withdrawal: Mutex<&'static str>,
    /// The servers `take_back` does not reach.
    unreachable: Vec<PairingRevokeFailure>,
}

impl Default for Recorded {
    fn default() -> Self {
        Self {
            log: Mutex::default(),
            failing: false,
            withdrawal: Mutex::new("withdrawn"),
            unreachable: Vec::new(),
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
    async fn endpoint(&self, advertised: &str) -> Result<(String, u16), String> {
        self.log.note(format!("{} endpoint", self.name))?;
        Ok((advertised.trim().to_string(), 0))
    }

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

    async fn register(&self, _label: String) -> Result<Granted, String> {
        self.log.note(format!("{} register", self.name))?;
        Ok(Granted {
            device_id: "phone-1".into(),
            grant: OfferGrant::Token("B".repeat(43)),
            redeemable_for: None,
            fingerprint: format!("SHA256:{}", "C".repeat(43)),
            box_label: "Studio".into(),
        })
    }

    async fn draw_code(&self, _label: String) -> Result<Option<Granted>, String> {
        self.log.note(format!("{} draw_code", self.name))?;
        Ok(None)
    }

    async fn withdraw_code(&self, device_id: &str) -> Result<Withdrawal, String> {
        self.log
            .note(format!("{} withdraw_code {device_id}", self.name))?;
        let answer = *self.log.withdrawal.lock().unwrap();
        Ok(serde_json::from_value(json!(answer)).unwrap())
    }

    async fn revoke(&self, device_id: &str) -> Result<bool, String> {
        self.log.note(format!("{} revoke {device_id}", self.name))?;
        Ok(true)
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
    async fn start(&self, _address: &str, device_id: &str) -> Result<String, String> {
        self.note(format!("ssh start {device_id}"))?;
        Ok(DIRECT.to_string())
    }

    async fn revoke(
        &self,
        device_id: &str,
        _forget_unreachable: bool,
    ) -> Result<Vec<PairingRevokeFailure>, String> {
        self.note(format!("ssh revoke {device_id}"))?;
        Ok(Vec::new())
    }

    async fn take_back(
        &self,
        device_id: &str,
        forget_unreachable: bool,
    ) -> Result<Vec<PairingRevokeFailure>, String> {
        let forget = if forget_unreachable { " forget" } else { "" };
        self.note(format!("ssh take_back {device_id}{forget}"))?;
        Ok(self.unreachable.clone())
    }

    fn open_code(&self, device_id: &str) -> Result<(), String> {
        self.note(format!("ssh open {device_id}"))
    }

    fn close_code(&self, device_id: &str) -> Result<(), String> {
        self.note(format!("ssh close {device_id}"))
    }
}

impl Hubs for Recorded {
    fn in_app(&self) -> impl PhoneHost + '_ {
        Named {
            name: "in_app",
            log: self,
        }
    }

    fn backend(&self) -> Result<impl PhoneHost + '_, String> {
        Ok(Named {
            name: "backend",
            log: self,
        })
    }

    fn host(&self, _profile_id: &str) -> HostHub<impl PhoneHubRequests + '_> {
        HostHub::through(None::<&ScriptedBackend>)
    }

    fn invites(&self) -> impl SshInvites + '_ {
        self
    }
}

#[test]
fn each_route_picks_its_hub_and_the_move_picks_none() {
    assert_eq!(serving(Route::InApp), Ok(Serving::InApp));
    assert_eq!(serving(Route::Backend), Ok(Serving::Backend));
    assert_eq!(serving(Route::Moving), Err(MOVING));
}

#[tokio::test]
async fn the_push_service_named_is_the_routes_hubs_and_none_while_it_moves() {
    for (route, asked) in [
        (Route::InApp, "in_app push_service"),
        (Route::Backend, "backend push_service"),
    ] {
        let hubs = Recorded::default();
        let named = push_service_in_use(&hubs, route).await;
        assert_eq!(named, Ok(Some(ServiceInUse::Official)), "{route:?}");
        assert_eq!(hubs.log(), [asked], "{route:?}");
    }
    let hubs = Recorded::default();
    assert_eq!(
        push_service_in_use(&hubs, Route::Moving).await,
        Err(MOVING.to_string())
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
/// (#2247), so it is never left out because the connection is moving.
#[tokio::test]
async fn this_computer_s_certificate_is_the_routes_hubs_and_an_error_while_it_moves() {
    for (route, asked) in [
        (Route::InApp, "in_app certificate"),
        (Route::Backend, "backend certificate"),
    ] {
        let hubs = Recorded::default();
        let named = certificate(&hubs, route).await.unwrap();
        assert!(named.is_some(), "{route:?}");
        assert_eq!(hubs.log(), [asked], "{route:?}");
    }
    let hubs = Recorded::default();
    assert_eq!(
        certificate(&hubs, Route::Moving).await,
        Err(MOVING.to_string())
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
async fn the_device_list_comes_from_the_routes_hub() {
    for (route, asked) in [
        (Route::InApp, "in_app devices"),
        (Route::Backend, "backend devices"),
    ] {
        let hubs = Recorded::default();
        devices(&hubs, route).await.expect("a list");
        assert_eq!(hubs.log(), [asked], "{route:?}");
    }
}

#[tokio::test]
async fn nothing_reaches_either_hub_or_the_servers_while_the_identity_moves() {
    let hubs = Recorded::default();
    assert_eq!(
        devices(&hubs, Route::Moving).await.err().as_deref(),
        Some(MOVING)
    );
    assert_eq!(
        revoke_device(&hubs, Route::Moving, "phone-1", Vec::new(), false)
            .await
            .err()
            .as_deref(),
        Some(MOVING)
    );
    assert_eq!(
        pairing_offer(&hubs, Route::Moving, request())
            .await
            .err()
            .as_deref(),
        Some(MOVING)
    );
    alert(&hubs, Route::Moving, done_event(), None, None).await;
    assert!(hubs.log().is_empty(), "{:?}", hubs.log());
}

#[tokio::test]
async fn pairing_and_revoking_reach_the_routes_hub_and_the_servers() {
    let hubs = Recorded::default();
    pairing_offer(&hubs, Route::Backend, request())
        .await
        .expect("an offer");
    revoke_device(&hubs, Route::InApp, "phone-1", Vec::new(), false)
        .await
        .expect("removed");
    assert_eq!(
        hubs.log(),
        [
            "backend endpoint",
            "backend relay",
            "backend relay",
            "backend register",
            "ssh start phone-1",
            "ssh revoke phone-1",
            "in_app revoke phone-1",
            "ssh take_back phone-1",
        ]
    );
}

#[tokio::test]
async fn a_failed_alert_is_dropped_on_either_hub() {
    for (route, asked) in [
        (Route::InApp, "in_app alert"),
        (Route::Backend, "backend alert"),
    ] {
        let hubs = Recorded {
            failing: true,
            ..Recorded::default()
        };
        // It returns nothing to fail with: the error is logged and dropped.
        let () = alert(&hubs, route, done_event(), Some("claude"), None).await;
        assert_eq!(hubs.log(), [asked], "{route:?}");
    }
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
