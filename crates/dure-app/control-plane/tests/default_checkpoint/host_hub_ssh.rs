//! #2247 over real SSH: a computer turns a full Host's own phone hub on
//! through its backend profile and draws a code there, and a phone redeems
//! it through a real relay, with no computer between them from then on.
//!
//! The Host is a backend of this build on a home of its own, started as the
//! CLI starts it, behind a private `sshd` on loopback whose `ForceCommand`
//! runs this build's `gateway` (`client_link_ssh::remote_machine`). This test
//! is the computer: it reaches the Host as the desktop's backend transport
//! does, with `dure-backend-client` and the system's `ssh` under the
//! profile's own known-hosts file and key, so the account's `~/.ssh` is never
//! used. Linux only.

use super::client_link_ssh::{
    StopOnFailure, add_profile, backend_home, backend_home_with, capabilities, remote_machine,
};
use super::*;

use dure_backend_client::{
    PersistentConnection, RuntimeConfig, parse_response, request_id, required_capabilities,
    selected_profile, serialize_request,
};
use dure_hub_protocol::catalog::HubCatalog;
use dure_hub_protocol::hello::{self, HubRequest};
use dure_hub_protocol::push::{
    ApnsEnvironment, PushLanguage, PushPreference, PushSubscription, PushSubscriptionResult,
};
use dure_hub_protocol::redemption::{self, KnownAs};
use dure_phone_hub::test_phone;

const PROFILE: &str = "host-box";

/// The computer: `operation` on the Host, through the profile, as the
/// desktop's backend transport sends it. The answer, or the refusal's code.
fn on_the_host(
    runtime: &tokio::runtime::Runtime,
    computer: &Path,
    operation: &str,
    body: Value,
) -> Result<Value, String> {
    let via = (PROFILE, "phone_hub.v1");
    over_ssh(runtime, computer, via, operation, body, None)
}

/// The computer: `operation` on the backend behind one of its profiles, asked
/// for a capability, on a connection of its own. With `cut_once` the
/// connection ends once that holds, and the answer is never read.
pub(super) fn over_ssh(
    runtime: &tokio::runtime::Runtime,
    computer: &Path,
    (profile, capability): (&str, &'static str),
    operation: &str,
    mut body: Value,
    cut_once: Option<&dyn Fn() -> bool>,
) -> Result<Value, String> {
    body["schemaVersion"] = json!(1);
    runtime.block_on(async {
        let config = RuntimeConfig::default();
        let selected = selected_profile(computer, &config, Some(profile))
            .map_err(|error| error.code().to_owned())?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let mut connection = PersistentConnection::connect(&selected, &config, deadline)
            .await
            .map_err(|error| error.code().to_owned())?;
        let id = request_id().map_err(|error| error.code().to_owned())?;
        // As the desktop's transport asks: with the persistent connection
        // and, for a socket over SSH, the gateway.
        let required = required_capabilities(&selected, capability)
            .map_err(|error| error.code().to_owned())?;
        let request = serialize_request(&selected, &id, operation, &body, &required, None)
            .map_err(|error| error.code().to_owned())?;
        if let Some(cut_now) = cut_once {
            connection
                .write_request(&request)
                .await
                .map_err(|error| error.code().to_owned())?;
            // Checking delivery makes a synchronous request on the local transport.
            while !tokio::task::block_in_place(cut_now) {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "{operation} never arrived"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            connection.close().await;
            return Err("the connection was cut".to_owned());
        }
        let answer = connection.exchange(&request, deadline).await;
        connection.close().await;
        parse_response(
            &answer.map_err(|error| error.code().to_owned())?,
            &id,
            &selected,
            &required,
        )
        .map(|answered| answered.result)
        .map_err(|error| error.code().to_owned())
    })
}

/// The phone that redeems `code` through the relay, as `known_as` at the
/// computer that drew it: its token.
fn redeem(code: &Value, known_as: KnownAs) -> String {
    let field = |name: &str| code[name].as_str().unwrap().to_string();
    let mut tls = test_phone::pinned(
        test_phone::through_relay(&field("relayEndpoint"), &field("serverId")).unwrap(),
        &field("fingerprint"),
    );
    let request = HubRequest::RedeemOfferV1 {
        redemption_id: "pixel-redemption".to_string().into(),
        device_label: "Pixel".into(),
        known_as: Some(known_as),
        public_key: None,
    };
    let greeting = hello::encode_hello_for(&field("secret"), request).unwrap();
    tls.write_all(&greeting).and_then(|()| tls.flush()).unwrap();
    assert_eq!(
        hello::read_ack(&mut tls).unwrap().device_id,
        field("deviceId")
    );
    redemption::read(&mut tls).unwrap()
}

/// The phone with `token` turns its alerts on through the relay.
fn take_alerts(code: &Value, token: &str) {
    let field = |name: &str| code[name].as_str().unwrap().to_string();
    let request = HubRequest::UpdatePushSubscriptionV1 {
        subscription: Some(PushSubscription {
            token: "aa".repeat(32).try_into().unwrap(),
            environment: ApnsEnvironment::Sandbox,
            preference: PushPreference::All,
            language: PushLanguage::En,
        }),
    };
    let (_, mut stream) = test_phone::ask(
        &field("relayEndpoint"),
        &field("serverId"),
        &field("fingerprint"),
        token,
        request,
    )
    .unwrap();
    let saved: PushSubscriptionResult = test_phone::answer(&mut stream).unwrap();
    assert_eq!(saved, PushSubscriptionResult::Saved);
}

/// What the phone with `token` lists through the relay, or why it could not.
fn list(code: &Value, token: &str) -> Result<HubCatalog, String> {
    let field = |name: &str| code[name].as_str().unwrap().to_string();
    let (_, mut stream) = test_phone::ask(
        &field("relayEndpoint"),
        &field("serverId"),
        &field("fingerprint"),
        token,
        HubRequest::Catalog,
    )?;
    dure_hub_protocol::catalog::read(&mut stream).map_err(|error| error.to_string())
}

/// A real relay on loopback, which the Host dials as it would the deployed
/// one.
fn relay() -> String {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    let relay = Arc::new(dure_relay::Relay::new());
    thread::spawn(move || dure_relay::serve(&listener, &relay));
    endpoint
}

#[test]
fn a_computer_turns_a_hosts_own_hub_on_over_ssh_and_a_phone_pairs_with_it() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-host-hub-")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let lab = temporary.path().to_owned();
    let _stop_on_failure = StopOnFailure(vec![lab.join("host"), lab.join("computer")]);
    // The Host's alerts are recorded, taken as the push service would.
    let pushes = lab.join("host-pushes.jsonl");
    let (host, _) = backend_home_with(
        &lab,
        "host",
        |root| {
            let hmux = root.join("hmux");
            write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
            hmux
        },
        &[(dure_phone_hub::push::RECORD_ENV, &pushes)],
    );
    let (computer, _) = backend_home(&lab, "computer", |root| {
        let hmux = root.join("hmux");
        write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
        hmux
    });
    let machine = remote_machine(&lab);
    add_profile(
        &computer,
        &lab,
        &machine,
        &read_descriptor(&host),
        PROFILE,
        &capabilities(&["phone_hub.v1"]),
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let ask = |operation: &str, body: Value| on_the_host(&runtime, &computer, operation, body);
    let status = || ask("phone_hub.status", json!({}));

    // The Host's backend hosts as soon as it is the authority, with no app,
    // and has no hub until a computer turns one on.
    let mut refusal = String::new();
    let before = until(Duration::from_secs(30), "the Host's hub", || {
        status()
            .inspect_err(|code| {
                if *code != refusal {
                    eprintln!("the Host's hub answered {code}");
                    refusal.clone_from(code);
                }
            })
            .ok()
    });
    assert!(
        before["features"]
            .as_array()
            .unwrap()
            .contains(&json!("host_hub.v1")),
        "{before}"
    );
    assert_eq!(before["home"], "absent");

    let relay = relay();
    let on = ask(
        "phone_hub.enable",
        json!({ "relayEndpoint": relay, "host": true }),
    )
    .unwrap();
    assert_eq!(
        (on["hostHub"].clone(), on["ownerChannel"].clone()),
        (json!(true), Value::Null)
    );
    until(Duration::from_secs(30), "the Host's registration", || {
        status()
            .ok()
            .filter(|status| status["relay"]["registered"] == true)
    });
    let code = ask("phone_hub.draw_code", json!({ "label": "My phone" })).unwrap();
    assert_eq!(code["relayEndpoint"], relay);

    // The phone pairs with the Host itself, through the relay.
    let laptop = KnownAs {
        computer: dure_hub_protocol::fingerprint::of_der(b"the laptop's certificate"),
        device_id: "device_0123456789abcdef".into(),
    };
    let token = redeem(&code, laptop.clone());
    let listed = list(&code, &token).unwrap();
    assert_eq!(listed.layout, None);
    let devices = ask("phone_hub.devices", json!({})).unwrap();
    assert_eq!(devices["devices"][0]["device_id"], code["deviceId"]);
    assert_eq!(
        devices["devices"][0]["known_as"],
        serde_json::to_value(&laptop).unwrap()
    );

    // The computer tells the Host the person's alert choices, and before it
    // alerts the phone itself it asks whether the Host did.
    let choices = json!({ "managedAgentDone": false, "agentMessages": true });
    ask("phone_hub.alert_rules", choices).unwrap();
    take_alerts(&code, &token);
    let event =
        json!({ "kind": "done", "eventId": "hmux:session-1:7:turn:1", "sessionId": "session-1" });
    let told = || {
        let question = json!({
            "eventId": event["eventId"],
            "sessionId": event["sessionId"],
            "devices": [code["deviceId"], "device_of_another_phone"],
        });
        ask("phone_hub.alert_told", question).unwrap()["devices"].clone()
    };
    assert_eq!(told(), json!([]));
    ask("phone_hub.alert", json!({ "event": event })).unwrap();
    assert_eq!(told(), json!([code["deviceId"]]));
    let recorded = fs::read_to_string(&pushes).unwrap();
    assert!(recorded.contains("\"path\":\"/v1/send\""), "{recorded}");

    // Removed by a computer, the phone is out. The Host stays at the relay only
    // for it to hear so (`last_phone_tests.rs`).
    ask("phone_hub.revoke", json!({ "deviceId": code["deviceId"] })).unwrap();
    assert!(list(&code, &token).is_err());
    let after = status().unwrap();
    assert_eq!(
        (after["relay"]["running"].clone(), after["devices"].clone()),
        (json!(true), json!(0)),
        "{after}"
    );
}
