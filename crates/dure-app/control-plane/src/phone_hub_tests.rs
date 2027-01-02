use super::test_support::{Phone, operation, relay, turn_on, wait_registered};
use super::test_support::{Socket, attach_as};
use super::*;
use dure_hub_protocol::frame::FrameError;
use dure_hub_protocol::held_hosts::{HeldHost, HubHeldHostsResult};
use dure_hub_protocol::hello::{HelloError, HubRequest};
use dure_hub_protocol::push::{
    ApnsEnvironment, PushLanguage, PushPreference, PushSubscription, PushSubscriptionResult,
};
use dure_phone_hub::agent_chat::{BackendFailure, ChatBackend, ChatChanges};
use dure_phone_hub::devices::DeviceRegistry;
use dure_phone_hub::host::ListedBox;
use dure_phone_hub::identity;
use dure_phone_hub::layout::SidebarLayout;
use dure_phone_hub::push::{Answer, PushHttp, SignedRequest, Unreachable};
use dure_phone_hub::screen_link::{
    self,
    screen::{AttachError, Attachment},
    wire::{CHAT_REQUEST, Refusal},
};
use dure_phone_hub::terminal_width::Snapshot;
use std::sync::mpsc;
use std::time::Duration;

#[path = "phone_hub/who_hosts_tests.rs"]
mod who_hosts;

#[path = "phone_hub/host_hub_tests.rs"]
mod host_hub;

#[path = "phone_hub/box_access_tests.rs"]
mod box_access;

#[path = "phone_hub/last_phone_tests.rs"]
mod last_phone;

/// A toolchain nobody runs: these tests never reach a Host.
fn toolchain(root: &Path) -> HmuxToolchainIdentity {
    HmuxToolchainIdentity {
        executable_path: root.join("hmux"),
        executable_device: "1".into(),
        executable_inode: "1".into(),
        executable_size: "1".into(),
        executable_modified: "1".into(),
        executable_sha256: "0".repeat(64),
        runtime_executable_path: root.join("hmux-runtime"),
        runtime_executable_device: "1".into(),
        runtime_executable_inode: "2".into(),
        runtime_executable_size: "1".into(),
        runtime_executable_modified: "1".into(),
        runtime_executable_sha256: "0".repeat(64),
        discovery_root: root.join("discovery"),
        discovery_device: "1".into(),
        discovery_inode: "3".into(),
    }
}

/// Transcript roots no test writes to.
fn nowhere() -> TranscriptLocations {
    TranscriptLocations {
        roots: dure_provider_profile::transcript::TranscriptRoots::resolve(
            Path::new("/nonexistent-home"),
            |_| None,
        ),
        home: None,
    }
}

/// This service, hosting as `host_while` does once it holds the host lock.
async fn hosting(dure_home: &Path) -> PhoneHubService {
    hosting_with(dure_home, PushService::new(None)).await
}

async fn hosting_with(dure_home: &Path, push: PushService) -> PhoneHubService {
    let service = unhosted(dure_home, push);
    // These tests ask for no agent of a service.
    service.host(Weak::new()).await.unwrap();
    service
}

/// The backend generation these services are.
const GENERATION: &str = "generation-1";

/// A service that does not host yet.
fn unhosted(dure_home: &Path, push: PushService) -> PhoneHubService {
    PhoneHubService::new(
        dure_home,
        toolchain(dure_home),
        nowhere(),
        push,
        crate::ensure_backend_root(dure_home).unwrap(),
        GENERATION,
    )
}

#[tokio::test]
async fn a_backend_that_does_not_host_answers_nothing() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = unhosted(dure_home.path(), PushService::new(None));

    for (operation, body) in [(STATUS, json!({ "schemaVersion": 1 })), (ALERT, done("1"))] {
        let refused = service.dispatch(operation, &body).await.unwrap_err();
        assert_eq!(refused.code, "phone_hub_not_hosted");
    }
}

/// Windows draws only one-time codes.
#[cfg(windows)]
#[tokio::test]
async fn windows_registers_no_phone_ahead() {
    let dure_home = crate::fixture_files::private_root();
    let service = hosting(dure_home.path()).await;
    let body = json!({ "schemaVersion": 1, "label": "phone" });
    let refused = service.dispatch(PAIR, &body).await.unwrap_err();
    assert_eq!(refused.code, CODES_ONLY);
}

/// No computer turns Windows' own hub on over SSH yet, and no list of phones from
/// an app's folder is taken over there: one that lies in it holds tokens.
#[cfg(windows)]
#[tokio::test]
async fn windows_takes_no_hub_of_its_own_and_no_list_from_an_app() {
    let dure_home = crate::fixture_files::private_root();
    let service = hosting(dure_home.path()).await;
    let relay = relay();
    for (operation, body) in [
        (ENABLE, json!({ "relayEndpoint": relay, "host": true })),
        (START_OVER, json!({ "host": true })),
    ] {
        let mut body = body;
        body["schemaVersion"] = json!(1);
        let refused = service.dispatch(operation, &body).await.unwrap_err();
        assert_eq!(refused.code, UNSUPPORTED_ON_WINDOWS, "{operation}");
    }
    assert!(!dure_home.path().join("phone-hub").exists());

    let app_data = crate::fixture_files::private_root();
    let app = identity::load_or_create_certificate(app_data.path()).unwrap();
    identity::load_or_create_server_id(app_data.path()).unwrap();
    let listed = DeviceRegistry::new(app_data.path());
    listed.register("somebody's".into()).unwrap();
    let on = json!({
        "schemaVersion": 1,
        "relayEndpoint": relay,
        "ownerChannel": "stable",
        "appData": app_data.path(),
    });
    let status = operation(&service, ENABLE, on).await;
    assert_eq!(status["home"], "hosted");
    assert_eq!(status["devices"], 0);
    assert_ne!(status["fingerprint"], app.fingerprint());
    service.shutdown().await;
}

/// An app finds where to attach as soon as the backend hosts, and each time it
/// asks.
#[tokio::test]
async fn an_app_has_somewhere_to_attach() {
    let dure_home = crate::fixture_files::private_root();
    let service = hosting(dure_home.path()).await;
    let opened = {
        let hosting = service.hosting.lock().await;
        hosting.as_ref().unwrap().screen.status() != Value::Null
    };
    assert!(opened);
    for _ in 0..2 {
        let status = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
        assert_ne!(status["screen"], Value::Null, "{status}");
    }
}

/// The status names where this hub's alerts go, as the Dure home says at
/// the time: the official service, also for a backend the CLI started, the
/// one the home names, or that file when it cannot be used (#660). The file
/// is no part of the hub's own folder: one written before the hub has an
/// identity leaves the home absent, and turning the hub on keeps it.
#[tokio::test]
async fn the_status_names_the_push_service_the_dure_home_says() {
    let dure_home = crate::fixture_files::private_root();
    let service = hosting_with(
        dure_home.path(),
        PushService::of_dure_home(dure_home.path()),
    )
    .await;
    let status = || async { operation(&service, STATUS, json!({ "schemaVersion": 1 })).await };
    assert_eq!(status().await["pushService"], json!({ "kind": "official" }));

    let file = dure_home.path().join(dure_phone_hub::push::OVERRIDE_FILE);
    let name = |body: &str| {
        crate::private_record::write_bytes(&file, body.as_bytes()).unwrap();
    };
    name(r#"{"hub_push_service_version": 1, "endpoint": "https://push.example.invalid/dure"}"#);
    let custom = json!({ "kind": "custom", "origin": "https://push.example.invalid" });
    let before = status().await;
    assert_eq!(
        (&before["home"], &before["pushService"]),
        (&json!("absent"), &custom)
    );
    assert_eq!(turn_on(&service, &relay()).await["home"], "hosted");
    assert_eq!(status().await["pushService"], custom);

    name("{");
    assert_eq!(
        status().await["pushService"],
        json!({ "kind": "unusable", "file": file.to_str().unwrap() })
    );
}

/// Turning the hub on with no identity anywhere mints one, registers with
/// the relay, and pairs, lists and revokes phones as their one writer.
#[tokio::test]
async fn turning_the_hub_on_registers_and_pairs_phones() {
    let dure_home = tempfile::tempdir().unwrap();
    let relay = relay();
    let service = hosting(dure_home.path()).await;
    let status = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    assert_eq!(
        FEATURES,
        [
            "host.v1",
            "screen.v1",
            "alerts.v1",
            "one_time_codes.v1",
            "host_hub.v1",
            "host_off.v1",
            "held_mutes.v1",
            "live_states.v1",
            "server_key.v1"
        ]
    );
    assert_eq!(status["features"], with_features(&[]));
    assert_eq!(status["home"], "absent");
    assert_eq!(status["ownerChannel"], Value::Null);

    let status = turn_on(&service, &relay).await;
    assert_eq!(status["home"], "hosted");
    assert_eq!(status["devices"], 0);

    let paired = Phone::pair(&service).await;
    assert_eq!(status["serverId"], paired.field("serverId"));
    assert_eq!(status["fingerprint"], paired.field("fingerprint"));
    assert_eq!(relay, paired.field("relayEndpoint"));
    let devices = operation(&service, DEVICES, json!({ "schemaVersion": 1 })).await;
    assert_eq!(devices["devices"][0]["device_id"], paired.field("deviceId"));

    let revoked = operation(
        &service,
        REVOKE,
        json!({ "schemaVersion": 1, "deviceId": paired.field("deviceId") }),
    )
    .await;
    assert_eq!(revoked["revoked"], true);

    let off = operation(&service, DISABLE, json!({ "schemaVersion": 1 })).await;
    assert_eq!(off["relay"]["running"], false);
    service.shutdown().await;
}

/// Drawing a code registers nothing. The phone that redeems it through the
/// relay is registered under the id the code reserved, also after the relay
/// link was started again, and no second phone is.
#[tokio::test(flavor = "multi_thread")]
async fn a_drawn_code_registers_the_one_phone_that_redeems_it() {
    let dure_home = tempfile::tempdir().unwrap();
    let relay = relay();
    let service = hosting(dure_home.path()).await;
    let status = turn_on(&service, &relay).await;
    let devices = async || {
        let listed = operation(&service, DEVICES, json!({ "schemaVersion": 1 })).await;
        listed["devices"].as_array().unwrap().clone()
    };
    let draw = || {
        operation(
            &service,
            DRAW_CODE,
            json!({ "schemaVersion": 1, "label": "My phone" }),
        )
    };

    let code = draw().await;
    assert_eq!(code["serverId"], status["serverId"]);
    assert_eq!(code["fingerprint"], status["fingerprint"]);
    assert_eq!(code["relayEndpoint"], relay);
    assert_eq!(code["token"], Value::Null);
    assert!(devices().await.is_empty());

    assert!(code["redeemableForMs"].as_u64().unwrap() > 0);
    turn_on(&service, &relay).await;
    let phone = Phone::redeeming(&code, "First phone").await.unwrap();
    // A refusal reaches the phone through the relay as the hub's clean close.
    assert!(matches!(
        Phone::redeeming(&code, "Second phone").await.err(),
        Some(HelloError::Frame(FrameError::Closed))
    ));
    let listed = devices().await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["device_id"], code["deviceId"]);
    assert_eq!(listed[0]["label"], "First phone");
    assert_eq!(listed[0]["redeemed"]["connected"], false);

    phone.catalog().await;
    assert_eq!(devices().await[0]["redeemed"]["connected"], true);

    let withdraw = |code: &Value| {
        operation(
            &service,
            WITHDRAW_CODE,
            json!({ "schemaVersion": 1, "deviceId": code["deviceId"] }),
        )
    };
    assert_eq!(withdraw(&code).await["withdrawal"], "redeemed");
    let withdrawn = draw().await;
    assert_eq!(withdraw(&withdrawn).await["withdrawal"], "withdrawn");
    assert!(matches!(
        Phone::redeeming(&withdrawn, "Late phone").await.err(),
        Some(HelloError::Frame(FrameError::Closed))
    ));
    let revoked = draw().await;
    let answer = operation(
        &service,
        REVOKE,
        json!({ "schemaVersion": 1, "deviceId": revoked["deviceId"] }),
    )
    .await;
    assert_eq!(answer["revoked"], true);
    assert!(Phone::redeeming(&revoked, "Late phone").await.is_err());
    assert_eq!(devices().await.len(), 1);
    service.shutdown().await;
}

/// A backend that restarts while the app is closed still sends the sidebar
/// its screen last published, without what that screen observed live. A
/// remote server in it is named, with the reason the phone cannot reach it.
#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_backend_still_sends_the_kept_sidebar() {
    let dure_home = tempfile::tempdir().unwrap();
    let first = hosting(dure_home.path()).await;
    turn_on(&first, &relay()).await;
    let phone = Phone::pair(&first).await;
    let published: dure_phone_hub::layout::SidebarLayout = serde_json::from_value(json!({
        "placements": { "session-1": {
            "desktop": "Workspace", "project": "dure", "title": "Fix the build", "order": 0,
            "presentation": { "displayState": "working", "agentId": "agent-1" },
        } },
        "desktop_order": ["Workspace"],
        "remote_hosts": [{
            "id": "gate", "name": "Gate", "host": "gate.invalid", "port": 22, "user": "dev",
            "auth": "key", "secret_id": null, "key_path": "/keys/gate",
        }],
    }))
    .unwrap();
    first
        .kept_layout()
        .await
        .unwrap()
        .publish(published.clone());
    first.shutdown().await;

    let next = hosting(dure_home.path()).await;
    wait_registered(&next).await;
    let catalog = phone.catalog().await;
    assert_eq!(catalog.layout, published.to_catalog_layout());
    let away = catalog
        .unreachable
        .iter()
        .find(|it| it.box_id == "gate")
        .expect("the remote server is named");
    assert_eq!(away.box_label, "Gate");
    let told = "Open Dure on the computer to reach this server";
    assert_eq!(away.detail, told, "the app said nothing of how");
    assert_eq!(
        next.kept_layout().await.unwrap().layout().get(),
        published.kept()
    );
    next.shutdown().await;
}

/// The backend that starts after a reboot registers its phones' hub again,
/// also where macOS gave the volume another device number meanwhile.
#[tokio::test]
async fn phones_reach_the_hub_again_after_a_reboot_renumbers_the_volume() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    let before = turn_on(&service, &relay()).await;
    Phone::pair(&service).await;
    service.shutdown().await;
    let file = dure_home.path().join("phone-hub/hub-autostart.json");
    let mut record: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let device = record["home"]["device"].as_u64().unwrap();
    record["home"]["device"] = json!(device.wrapping_add(1));
    crate::private_record::write(&file, &record).unwrap();

    let next = hosting(dure_home.path()).await;
    let after = wait_registered(&next).await;
    assert_eq!(after["home"], "hosted");
    assert_eq!(after["serverId"], before["serverId"]);
    next.shutdown().await;
}

/// What Mina's app sends to found a team organization.
fn create_request(client_id: &str) -> Value {
    let key = |of: u8| {
        let mut bytes = [of; 32];
        bytes[31] = 0x21;
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    json!({
        "schemaVersion": 1,
        "clientId": client_id,
        "name": "Harbor",
        "displayName": "Mina",
        "personKey": key(1),
        "deviceKey": key(2),
        "deviceKind": "desktop",
        "keystoreClass": "os_bound",
    })
}

/// A push service that records each request, and answers a send the way the
/// test says.
struct RecordedPush {
    sent: std::sync::Mutex<Vec<Sent>>,
    send: Box<dyn Fn() -> Result<u16, Unreachable> + Send + Sync>,
}

/// One request the push service was sent.
#[derive(Debug, PartialEq)]
struct Sent {
    /// The phone's alert token.
    to: String,
    /// The alert, or `None` for a registration.
    event: Option<Value>,
}

impl RecordedPush {
    fn answering(
        send: impl Fn() -> Result<u16, Unreachable> + Send + Sync + 'static,
    ) -> (Arc<Self>, PushService) {
        let recorded = Arc::new(Self {
            sent: std::sync::Mutex::default(),
            send: Box::new(send),
        });
        let service =
            PushService::reached_through(Some("https://push.invalid/".into()), recorded.clone());
        (recorded, service)
    }

    /// What was sent since the last time this was asked.
    fn take(&self) -> Vec<Sent> {
        std::mem::take(&mut self.sent.lock().unwrap())
    }
}

impl PushHttp for RecordedPush {
    fn post(&self, _: &reqwest::Url, request: &SignedRequest) -> Result<Answer, Unreachable> {
        use base64::Engine as _;
        let request = serde_json::to_value(request).unwrap();
        let message = base64::engine::general_purpose::STANDARD
            .decode(request["message"].as_str().unwrap())
            .unwrap();
        let message: Value = serde_json::from_slice(&message).unwrap();
        let event = Some(message["event"].clone()).filter(|event| !event.is_null());
        let registering = event.is_none();
        self.sent.lock().unwrap().push(Sent {
            to: message["subscription"]["token"].as_str().unwrap().into(),
            event,
        });
        if registering {
            Ok(Answer::from(200))
        } else {
            (self.send)().map(Answer::from)
        }
    }
}

/// An agent's finished turn, as the desktop's notifier describes it.
fn done(episode: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "provider": "claude",
        "event": {
            "kind": "done",
            "eventId": format!("hmux:pane-1:7:turn:{episode}"),
            "sessionId": "managed_1",
            "reply": { "terminalEpoch": "7" },
        },
    })
}

/// The alert `episode` as the push service is sent it for the phone `to`.
fn alerted(to: &str, episode: &str) -> Sent {
    Sent {
        to: to.repeat(32),
        event: Some(done(episode)["event"].clone()),
    }
}

/// Pair a phone and turn its alerts on as it does: over the relay. Its alert
/// token is `alerts_to`, repeated.
async fn phone_with_alerts(
    service: &PhoneHubService,
    alerts_to: &str,
    preference: PushPreference,
) -> String {
    let phone = Phone::pair(service).await;
    let saved: PushSubscriptionResult = phone
        .ask(HubRequest::UpdatePushSubscriptionV1 {
            subscription: Some(PushSubscription {
                token: alerts_to.repeat(32).try_into().unwrap(),
                environment: ApnsEnvironment::Sandbox,
                preference,
                language: PushLanguage::En,
            }),
        })
        .await;
    assert_eq!(saved, PushSubscriptionResult::Saved);
    phone.field("deviceId").to_string()
}

async fn hosting_on_relay(dure_home: &Path, push: PushService) -> PhoneHubService {
    let service = hosting_with(dure_home, push).await;
    turn_on(&service, &relay()).await;
    service
}

/// With no app, a phone turns its alerts on through the relay and this
/// backend sends them: to the phones that accept the kind, until the phone is
/// revoked.
#[tokio::test(flavor = "multi_thread")]
async fn alerts_reach_the_phones_that_accept_them_until_they_are_revoked() {
    let dure_home = tempfile::tempdir().unwrap();
    let (push, service) = RecordedPush::answering(|| Ok(202));
    let service = hosting_on_relay(dure_home.path(), service).await;
    let phone = phone_with_alerts(&service, "aa", PushPreference::All).await;
    phone_with_alerts(&service, "bb", PushPreference::Approvals).await;
    let registered = ["aa", "bb"].map(|to| Sent {
        to: to.repeat(32),
        event: None,
    });
    assert_eq!(push.take(), registered, "each phone was registered once");

    let status = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    assert_eq!(
        status["pushService"],
        json!({ "kind": "custom", "origin": "https://push.invalid" })
    );
    operation(&service, ALERT, done("1")).await;
    assert_eq!(push.take(), [alerted("aa", "1")]);
    operation(&service, ALERT, done("1")).await;
    assert_eq!(
        push.take(),
        [],
        "an episode the app sends twice goes out once"
    );

    operation(
        &service,
        REVOKE,
        json!({ "schemaVersion": 1, "deviceId": phone }),
    )
    .await;
    operation(&service, ALERT, done("2")).await;
    assert_eq!(push.take(), []);
    service.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subscription_the_push_service_retires_is_not_sent_to_again() {
    let dure_home = tempfile::tempdir().unwrap();
    let (push, service) = RecordedPush::answering(|| Ok(410));
    let service = hosting_on_relay(dure_home.path(), service).await;
    phone_with_alerts(&service, "aa", PushPreference::All).await;
    push.take();

    operation(&service, ALERT, done("1")).await;
    assert_eq!(push.take().len(), 1);
    operation(&service, ALERT, done("2")).await;
    assert_eq!(push.take(), []);
    service.shutdown().await;
}

/// A service that fails for a while must not cost a phone its alerts: only
/// the answer that says the subscription is gone retires it.
#[tokio::test(flavor = "multi_thread")]
async fn a_push_service_that_fails_keeps_every_subscription() {
    let dure_home = tempfile::tempdir().unwrap();
    let answer = Arc::new(std::sync::Mutex::new(Ok(202)));
    let (push, service) = RecordedPush::answering({
        let answer = Arc::clone(&answer);
        move || *answer.lock().unwrap()
    });
    let service = hosting_on_relay(dure_home.path(), service).await;
    phone_with_alerts(&service, "aa", PushPreference::All).await;
    push.take();

    for (episode, failing) in [Ok(429), Ok(403), Ok(500), Ok(503), Err(Unreachable)]
        .into_iter()
        .enumerate()
    {
        let (failed_episode, next_episode) = (format!("{episode}-a"), format!("{episode}-b"));
        *answer.lock().unwrap() = failing;
        let failed = service
            .dispatch(ALERT, &done(&failed_episode))
            .await
            .unwrap_err();
        assert!(
            failed.code.starts_with("phone_hub_alert_failed"),
            "{failing:?}: {}",
            failed.code
        );
        // After a 403 the service is also asked whether it still takes the
        // phone, and here it does.
        let mut sent = push.take();
        sent.retain(|sent| sent.event.is_some());
        assert_eq!(sent, [alerted("aa", &failed_episode)], "{failing:?}");
        *answer.lock().unwrap() = Ok(202);
        operation(&service, ALERT, done(&next_episode)).await;
        assert_eq!(
            push.take(),
            [alerted("aa", &next_episode)],
            "after {failing:?}"
        );
    }
    service.shutdown().await;
}

/// What a home sent stays with that home: after starting over, an episode
/// goes out again, from the new identity to the phones paired with it.
#[tokio::test(flavor = "multi_thread")]
async fn starting_over_begins_with_nothing_sent() {
    let dure_home = tempfile::tempdir().unwrap();
    let (push, service) = RecordedPush::answering(|| Ok(202));
    let service = hosting_on_relay(dure_home.path(), service).await;
    phone_with_alerts(&service, "aa", PushPreference::All).await;
    operation(&service, ALERT, done("1")).await;
    assert_eq!(push.take().len(), 2, "registered, then alerted");

    std::fs::remove_file(dure_home.path().join("phone-hub/hub-certificate-key.der")).unwrap();
    operation(
        &service,
        START_OVER,
        json!({ "schemaVersion": 1, "ownerChannel": "stable" }),
    )
    .await;
    turn_on(&service, &relay()).await;
    phone_with_alerts(&service, "bb", PushPreference::All).await;
    push.take();
    operation(&service, ALERT, done("1")).await;
    assert_eq!(push.take(), [alerted("bb", "1")]);
    service.shutdown().await;
}

/// The alert record is the lock holder's. A send the old backend was still
/// making when it let the lock go writes nothing over what the next backend
/// recorded.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_that_outlives_its_host_writes_nothing() {
    let dure_home = tempfile::tempdir().unwrap();
    let (reached, sending) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let released = std::sync::Mutex::new(released);
    let (_, first_push) = RecordedPush::answering(move || {
        let _ = reached.send(());
        let _ = released
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10));
        Ok(202)
    });
    let first = Arc::new(hosting_on_relay(dure_home.path(), first_push).await);
    phone_with_alerts(&first, "aa", PushPreference::All).await;
    let late = tokio::spawn({
        let first = Arc::clone(&first);
        async move { first.dispatch(ALERT, &done("1")).await }
    });
    tokio::task::spawn_blocking(move || sending.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .expect("the old backend's alert reached the service");
    first.shutdown().await;

    let (_, next_push) = RecordedPush::answering(|| Ok(202));
    let next = hosting_on_relay(dure_home.path(), next_push).await;
    operation(&next, ALERT, done("2")).await;
    release.send(()).unwrap();
    late.await.unwrap().unwrap();
    let record = std::fs::read_to_string(dure_home.path().join("phone-hub/alerts.json")).unwrap();
    assert!(record.contains("turn:2"), "{record}");
    next.shutdown().await;
}

/// A phone paired with a full Host's own hub says so here, and a computer
/// that learned the Host told it leaves its own copy out, for that phone
/// alone. Nobody is sent the alert later either (#2247).
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_its_host_told_is_not_sent_the_alert_again() {
    let dure_home = tempfile::tempdir().unwrap();
    let (push, service) = RecordedPush::answering(|| Ok(202));
    let service = hosting_on_relay(dure_home.path(), service).await;
    let phone = Phone::pair(&service).await;
    assert!(phone.catalog().await.held_hosts);
    let held = vec![HeldHost {
        box_id: "ssh:build-box".into(),
        device_id: "device_there".into(),
    }];
    let answer: HubHeldHostsResult = phone
        .ask(HubRequest::HeldHostsV1 {
            hosts: held.clone(),
            not_held: Vec::new(),
        })
        .await;
    assert_eq!(answer, HubHeldHostsResult::of(true));
    let devices = operation(&service, DEVICES, json!({ "schemaVersion": 1 })).await;
    assert_eq!(
        devices["devices"][0]["held_hosts"],
        serde_json::to_value(held).unwrap()
    );

    let holder = phone_with_alerts(&service, "aa", PushPreference::All).await;
    phone_with_alerts(&service, "bb", PushPreference::All).await;
    push.take();
    let told = |episode: &str| {
        let mut alert = done(episode);
        alert["toldByHost"] = json!([holder]);
        alert
    };
    operation(&service, ALERT, told("1")).await;
    assert_eq!(push.take(), [alerted("bb", "1")]);
    operation(&service, ALERT, done("1")).await;
    assert_eq!(push.take(), []);
    operation(&service, ALERT, done("2")).await;
    assert_eq!(push.take().len(), 2, "the next alert is its own");

    messages_on(&service);
    let one = [holder.clone()];
    let part = to_phones_but(&service, "n.1", Some("managed_1"), &one);
    assert_eq!(part, notices::PhonePart::Queued);
    let sent = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let sent = push.take();
            if !sent.is_empty() {
                return sent;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the other phone's notice");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "bb".repeat(32));
    let devices = operation(&service, DEVICES, json!({ "schemaVersion": 1 })).await;
    let all: Vec<String> = devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|device| device["device_id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        to_phones_but(&service, "n.2", Some("managed_1"), &all),
        notices::PhonePart::NotSent("told_by_host")
    );
    service.shutdown().await;
}

/// The hub's state is not held while an alert goes out, so a phone can be
/// revoked between two of its sends. It is sent nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_revoked_while_an_alert_goes_out_is_not_sent_it() {
    let dure_home = tempfile::tempdir().unwrap();
    let (reached, sending) = mpsc::channel();
    let (answer, answered) = mpsc::channel::<()>();
    let answered = std::sync::Mutex::new(answered);
    let (push, service) = RecordedPush::answering(move || {
        // Only the first send is waited for.
        let _ = reached.send(());
        answered.lock().unwrap().recv().unwrap();
        Ok(202)
    });
    let service = hosting_on_relay(dure_home.path(), service).await;
    phone_with_alerts(&service, "aa", PushPreference::All).await;
    let revoked = phone_with_alerts(&service, "bb", PushPreference::All).await;
    push.take();
    let service = Arc::new(service);

    let alert = tokio::spawn({
        let service = Arc::clone(&service);
        async move { operation(&service, ALERT, done("1")).await }
    });
    tokio::task::spawn_blocking(move || sending.recv_timeout(Duration::from_secs(10)).unwrap())
        .await
        .unwrap();
    operation(
        &service,
        REVOKE,
        json!({ "schemaVersion": 1, "deviceId": revoked }),
    )
    .await;
    // One answer for each phone, so a send to the revoked one would end too.
    answer.send(()).unwrap();
    answer.send(()).unwrap();
    alert.await.unwrap();
    assert_eq!(push.take(), [alerted("aa", "1")]);
    service.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_push_service_does_not_hold_up_the_hub() {
    let dure_home = tempfile::tempdir().unwrap();
    let (reached, sending) = mpsc::channel();
    let (answer, answered) = mpsc::channel::<()>();
    let answered = std::sync::Mutex::new(answered);
    let (_, service) = RecordedPush::answering(move || {
        reached.send(()).unwrap();
        answered.lock().unwrap().recv().unwrap();
        Ok(202)
    });
    let service = hosting_on_relay(dure_home.path(), service).await;
    phone_with_alerts(&service, "aa", PushPreference::All).await;
    let service = Arc::new(service);

    let alert = tokio::spawn({
        let service = Arc::clone(&service);
        async move { operation(&service, ALERT, done("1")).await }
    });
    tokio::task::spawn_blocking(move || sending.recv_timeout(Duration::from_secs(10)).unwrap())
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(5),
        operation(&service, STATUS, json!({ "schemaVersion": 1 })),
    )
    .await
    .expect("the hub waited for the push service");
    answer.send(()).unwrap();
    alert.await.unwrap();
    service.shutdown().await;
}

/// An identity that went missing is reported: an alert signed by a new one
/// would replace the hub every paired phone pins.
#[tokio::test(flavor = "multi_thread")]
async fn an_alert_never_mints_an_identity() {
    let dure_home = tempfile::tempdir().unwrap();
    let (push, service) = RecordedPush::answering(|| Ok(202));
    let service = hosting_on_relay(dure_home.path(), service).await;
    phone_with_alerts(&service, "aa", PushPreference::All).await;
    push.take();
    let certificate = dure_home.path().join("phone-hub/hub-certificate.der");
    std::fs::remove_file(&certificate).unwrap();

    let refused = service.dispatch(ALERT, &done("1")).await.unwrap_err();
    assert!(
        refused.code.starts_with("phone_hub_alert_failed"),
        "{}",
        refused.code
    );
    assert_eq!(push.take(), []);
    assert!(!certificate.exists());
    service.shutdown().await;
}

/// A copied home holds the phones' subscriptions too. Until the person turns
/// the hub on there, it sends them nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_copied_home_sends_no_alerts() {
    let dure_home = tempfile::tempdir().unwrap();
    let (_, service) = RecordedPush::answering(|| Ok(202));
    let original = hosting_on_relay(dure_home.path(), service).await;
    phone_with_alerts(&original, "aa", PushPreference::All).await;
    original.shutdown().await;

    let copy = tempfile::tempdir().unwrap();
    let copied = crate::ensure_owner_subdirectory(copy.path(), "phone-hub").unwrap();
    for file in std::fs::read_dir(dure_home.path().join("phone-hub")).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), copied.join(file.file_name())).unwrap();
    }
    let (push, service) = RecordedPush::answering(|| Ok(202));
    let service = hosting_with(copy.path(), service).await;
    let refused = service.dispatch(ALERT, &done("1")).await.unwrap_err();
    assert_eq!(refused.code, "phone_hub_home_copied");

    // Turning the hub off there is not turning it on, also after a restart.
    let off = operation(&service, DISABLE, json!({ "schemaVersion": 1 })).await;
    assert_eq!(off["home"], "copied");
    let refused = service.dispatch(ALERT, &done("2")).await.unwrap_err();
    assert_eq!(refused.code, "phone_hub_home_copied");
    assert_eq!(push.take(), []);
    service.shutdown().await;
    let (push, service) = RecordedPush::answering(|| Ok(202));
    let service = hosting_with(copy.path(), service).await;
    let refused = service.dispatch(ALERT, &done("3")).await.unwrap_err();
    assert_eq!(refused.code, "phone_hub_home_copied");
    assert_eq!(push.take(), []);

    // Turning it on there makes this the hub's home, for the app that did: not
    // the one the original belongs to.
    operation(
        &service,
        ENABLE,
        json!({ "schemaVersion": 1, "relayEndpoint": relay(), "ownerChannel": "dev" }),
    )
    .await;
    operation(&service, ALERT, done("4")).await;
    assert_eq!(push.take(), [alerted("aa", "4")]);
    let record = std::fs::read(copied.join("hub-autostart.json")).unwrap();
    let record: Value = serde_json::from_slice(&record).unwrap();
    assert_eq!(record["owner_channel"], "dev");
    service.shutdown().await;
}

/// A screen that answers nothing and hands on the widths it is told.
struct Watching(std::sync::Mutex<mpsc::Sender<Snapshot>>);

impl screen_link::screen::Answers for Watching {
    fn serves(&self) -> Vec<String> {
        vec!["probe".into()]
    }

    /// Takes the question and says nothing, until the hub ends it.
    fn answer(&self, _: &str, mut stream: dure_phone_hub::screen_link::LinkStream) {
        let _ = std::io::Read::read(&mut stream, &mut [0]);
    }

    fn remote_rows(&self, _: &str, _: Duration) -> Result<ListedBox, String> {
        Err("it reaches nothing".into())
    }

    fn terminal_widths(&self, snapshot: Snapshot) {
        let _ = self.0.lock().unwrap().send(snapshot);
    }
}

/// Attach as the app does: at the address `phone_hub.status` gives now.
async fn attach(
    service: &PhoneHubService,
    channel: &str,
) -> Result<(Attachment, mpsc::Receiver<Snapshot>), AttachError> {
    let (told, widths) = mpsc::channel();
    let watching = Arc::new(Watching(std::sync::Mutex::new(told)));
    let attachment = attach_as(service, channel, watching).await?;
    Ok((attachment, widths))
}

async fn attached(service: &PhoneHubService) -> Value {
    operation(service, STATUS, json!({ "schemaVersion": 1 })).await["screen"]["attached"].clone()
}

async fn until(what: &str, mut reached: impl AsyncFnMut() -> bool) {
    for _ in 0..200 {
        if reached().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never: {what}");
}

/// The app of the home's channel becomes the screen: phones get the sidebar it
/// published, and keep it when it leaves. An app of another channel does not.
#[tokio::test(flavor = "multi_thread")]
async fn the_owners_app_is_the_screen_and_phones_get_its_layout() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let status = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    assert_eq!(status["ownerChannel"], "stable");
    assert_eq!(status["screen"]["attached"], false);
    #[cfg(unix)]
    {
        let mode = std::fs::metadata(status["screen"]["socket"].as_str().unwrap())
            .unwrap()
            .permissions();
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777,
            0o600
        );
    }

    let refused = attach(&service, "dev").await.expect_err("not the owner");
    assert!(matches!(refused, AttachError::Refused(Refusal::NotOwner)));
    assert_eq!(attached(&service).await, false);

    let phone = Phone::pair(&service).await;
    assert!(phone.catalog().await.layout.is_none());
    let (screen, widths) = attach(&service, "stable").await.expect("the owner");
    assert_eq!(attached(&service).await, true);
    widths
        .recv_timeout(Duration::from_secs(5))
        .expect("the phones' widths");

    screen.publish_layout(SidebarLayout {
        desktop_order: vec!["Workspace".into()],
        ..Default::default()
    });
    let order = async || {
        phone
            .catalog()
            .await
            .layout
            .map(|layout| layout.desktop_order)
    };
    until("the phone gets the layout", async || {
        order().await == Some(vec!["Workspace".into()])
    })
    .await;

    drop(screen);
    until("the screen left", async || {
        attached(&service).await == false
    })
    .await;
    assert_eq!(order().await, Some(vec!["Workspace".to_string()]));
    let socket = status["screen"]["socket"].as_str().unwrap().to_string();
    service.shutdown().await;
    let gone = dure_phone_hub::screen_link::LinkStream::connect(Path::new(&socket));
    assert!(gone.is_err(), "the socket goes with the hub");
    #[cfg(unix)]
    assert!(!Path::new(&socket).exists());
}

/// What the screen publishes is what the hub keeps: once the screen leaves,
/// phones get its seats without what it observed live, and so does the next
/// host.
#[tokio::test(flavor = "multi_thread")]
async fn the_screens_layout_is_kept_once_it_leaves() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    Phone::pair(&service).await;
    let (screen, _) = attach(&service, "stable").await.expect("the owner");
    let published: SidebarLayout = serde_json::from_value(json!({
        "placements": { "session-1": {
            "desktop": "Workspace", "project": "dure", "title": "Fix the build", "order": 0,
            "presentation": { "displayState": "working", "agentId": "agent-1" },
        } },
        "desktop_order": ["Workspace"],
    }))
    .unwrap();
    screen.publish_layout(published.clone());
    let kept = service.kept_layout().await.unwrap();
    until("the screen's layout is the hub's", async || {
        kept.layout().get() == published
    })
    .await;

    drop(screen);
    until(
        "the hub keeps the layout without its live state",
        async || kept.layout().get() == published.kept(),
    )
    .await;
    assert_eq!(attached(&service).await, false);
    service.shutdown().await;

    let next = hosting(dure_home.path()).await;
    assert_eq!(
        next.kept_layout().await.unwrap().layout().get(),
        published.kept()
    );
    next.shutdown().await;
}

/// A screen that lists every remote box it is asked for, and whose other
/// backends know no agent. It keeps which of them was asked.
#[derive(Default)]
struct Reaching(std::sync::Mutex<Vec<String>>);

impl screen_link::screen::Answers for Reaching {
    fn serves(&self) -> Vec<String> {
        vec![CHAT_REQUEST.into()]
    }

    fn answer(&self, _: &str, stream: dure_phone_hub::screen_link::LinkStream) {
        screen_link::chats::answer_request(stream, self);
    }

    fn remote_rows(&self, host_id: &str, _: Duration) -> Result<ListedBox, String> {
        let row = json!({
            "session_id": "far-session", "session_name": null, "workspace_id": "w",
            "session_class": "standalone", "lifecycle": "ready", "provider_id": "shell",
            "runner_principal": "p", "runner_instance": "i", "channel_epoch": "1",
            "host_instance_id": "h", "terminal_epoch": "t", "capabilities": [],
            "box_id": host_id, "box_label": "Gate",
        });
        Ok(vec![serde_json::from_value(row).unwrap()].into())
    }

    fn terminal_widths(&self, _: Snapshot) {}
}

impl ChatBackend for Reaching {
    fn request(
        &self,
        profile_id: &str,
        _: &str,
        _: Value,
        _: Duration,
        _: Option<dure_phone_hub::agent_chat::ChatHint>,
        _: dure_phone_hub::permission::Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        self.0.lock().unwrap().push(profile_id.to_string());
        Err(BackendFailure {
            private_kinds: None,
            code: "agent_conversation_not_found".into(),
            message: "no such agent".into(),
        })
    }

    fn subscribe(&self, _: &str, _: Value, _: Duration) -> Result<ChatChanges, BackendFailure> {
        unreachable!("no phone watches")
    }
}

/// While the app is attached, a phone sees the remote server and the agent on
/// another backend that the sidebar shows, and reaches them through the app.
/// Without it, the server is named with the reason. The agent is not listed, and
/// a phone that still shows it hears the reason, not that the agent is gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_reaches_what_only_the_app_reaches_while_it_is_attached() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let phone = Phone::pair(&service).await;
    let app = Arc::new(Reaching::default());
    let screen = attach_as(&service, "stable", app.clone())
        .await
        .expect("the owner");
    let sidebar = json!({
        "placements": {
            "far-agent": { "desktop": "Workspace", "project": "dure", "title": "Far", "order": 0 },
        },
        "desktop_order": ["Workspace"],
        "remote_hosts": [{
            "id": "gate", "name": "Gate", "host": "gate.invalid", "port": 22, "user": "dev",
            "auth": "agent",
        }],
        "chat_agents": [{
            "agent_id": "far-agent", "backend_profile_id": "remote", "provider_id": "claude",
        }],
    });
    screen.publish_layout(serde_json::from_value(sidebar).unwrap());

    let seen = async || {
        let catalog = phone.catalog().await;
        let rows = catalog.sessions.into_iter().map(|row| row.session_id);
        let chats = catalog.chat_sessions.into_iter().map(|row| row.agent_id);
        let mut unreachable = catalog.unreachable.into_iter();
        let away = unreachable.find(|it| it.box_id == "gate");
        let away = away.map(|it| it.detail);
        (rows.chain(chats).collect::<Vec<_>>(), away)
    };
    until("the phone sees both", async || {
        seen().await == (vec!["far-session".into(), "far-agent".into()], None)
    })
    .await;
    let read = async || -> Value {
        phone
            .ask(HubRequest::AgentChatTimelineV1 {
                box_id: THIS_BOX_ID.into(),
                agent_id: "far-agent".into(),
                before: None,
                limit: None,
                person_views: None,
            })
            .await
    };
    let answer = read().await;
    assert!(answer.to_string().contains("no such agent"), "{answer}");
    assert_eq!(*app.0.lock().unwrap(), ["remote"]);

    drop(screen);
    until("the screen left", async || {
        attached(&service).await == false
    })
    .await;
    let (listed, away) = seen().await;
    assert!(listed.is_empty(), "{listed:?}");
    assert!(away.unwrap().contains("Open Dure on the computer"));
    let answer = read().await;
    assert_eq!(answer["code"], "unavailable", "{answer}");
    assert_eq!(
        answer["detail"],
        "This agent is reached only while Dure is open (screen_unreachable)"
    );
    service.shutdown().await;
}

/// The address is a short alias in the OS's temporary tree, which macOS reaps.
/// The app asks for the status again, and that brings it back.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_reaped_address_is_back_with_the_next_status() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let status = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    let socket = PathBuf::from(status["screen"]["socket"].as_str().unwrap());
    let alias = socket.parent().unwrap().to_path_buf();
    assert!(std::fs::symlink_metadata(&alias).unwrap().is_symlink());
    std::fs::remove_file(&alias).unwrap();
    assert!(std::os::unix::net::UnixStream::connect(&socket).is_err());

    let (_screen, _) = attach(&service, "stable").await.expect("the new address");
    assert_eq!(attached(&service).await, true);
    service.shutdown().await;
}

/// Turning the hub off waits for the threads that serve phones. One of them
/// may be waiting for a screen that says nothing; it is answered at once.
#[tokio::test(flavor = "multi_thread")]
async fn turning_the_hub_off_does_not_wait_for_a_silent_screen() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let (_screen, _) = attach(&service, "stable").await.expect("the owner");
    let link = Arc::clone(&service.hosting.lock().await.as_ref().unwrap().screen.link);
    let asked = tokio::task::spawn_blocking(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(16);
        let mut stream = link
            .open("probe", deadline, dure_phone_hub::permission::Asks::Reads)
            .expect("a stream");
        let _ = std::io::Read::read(&mut stream, &mut [0]);
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!asked.is_finished());

    let off = tokio::time::timeout(
        Duration::from_secs(5),
        operation(&service, DISABLE, json!({ "schemaVersion": 1 })),
    )
    .await
    .expect("it waited for the screen");
    assert_eq!(off["relay"]["running"], false);
    assert_eq!(off["screen"]["attached"], true, "the screen stays");
    tokio::time::timeout(Duration::from_secs(5), asked)
        .await
        .expect("the question was not answered")
        .unwrap();
    service.shutdown().await;
}

/// A home that cannot be read has one way out, which deletes nothing and
/// touches no home that can.
#[tokio::test]
async fn starting_over_sets_a_broken_home_aside() {
    let dure_home = tempfile::tempdir().unwrap();
    let begin = json!({ "schemaVersion": 1, "ownerChannel": "stable" });
    let service = hosting(dure_home.path()).await;
    let refused = service.dispatch(START_OVER, &begin).await.unwrap_err();
    assert_eq!(
        refused.code, "phone_hub_home_not_broken",
        "there is none yet"
    );
    turn_on(&service, &relay()).await;
    Phone::pair(&service).await;
    let refused = service.dispatch(START_OVER, &begin).await.unwrap_err();
    assert_eq!(refused.code, "phone_hub_home_not_broken");
    let before = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    service.shutdown().await;

    let home = dure_home.path().join("phone-hub");
    std::fs::remove_file(home.join("hub-certificate-key.der")).unwrap();
    let service = hosting(dure_home.path()).await;
    let broken = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    assert_eq!(broken["home"], "broken");
    assert_eq!(broken["ownerChannel"], Value::Null);

    assert_eq!(broken["retiredFingerprints"], json!([]));

    let begun = operation(&service, START_OVER, begin).await;
    assert_eq!(begun["home"], "hosted");
    assert_eq!(begun["ownerChannel"], "stable");
    // The identity set aside, by its certificate: what this home hosted.
    assert_eq!(begun["retiredFingerprints"], json!([before["fingerprint"]]));
    assert_ne!(begun["fingerprint"], before["fingerprint"]);
    assert_eq!(begun["devices"], 0);
    assert_eq!(begun["relay"]["running"], false);
    assert_ne!(begun["serverId"], before["serverId"]);
    let aside = dure_home.path().join("phone-hub.broken-1");
    let kept = std::fs::read_to_string(aside.join("hub-devices.json")).unwrap();
    assert!(kept.contains("phone"), "{kept}");
    service.shutdown().await;
}

/// A saved certificate that can't serve leaves every phone out, so the home
/// reads as broken: the person is told, and may start over. Before, the hub
/// said that it hosted and only the log knew that no link ran.
#[tokio::test]
async fn a_certificate_that_cannot_serve_is_a_broken_home() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    turn_on(&service, &relay()).await;
    Phone::pair(&service).await;
    service.shutdown().await;

    // Another identity's key: whole, and not this certificate's.
    let other = tempfile::tempdir().unwrap();
    let other = identity::load_or_create_certificate(other.path()).unwrap();
    let key = dure_home.path().join("phone-hub/hub-certificate-key.der");
    std::fs::write(&key, &other.private_key_der).unwrap();
    let service = hosting(dure_home.path()).await;
    let status = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    assert_eq!(status["home"], "broken");
    assert!(status["detail"].as_str().unwrap().contains("certificate"));
    assert_eq!(status["relay"]["running"], false);

    let begin = json!({ "schemaVersion": 1, "ownerChannel": "stable" });
    let begun = operation(&service, START_OVER, begin).await;
    assert_eq!(begun["home"], "hosted");
    service.shutdown().await;
}

/// Make `directory` refuse new names while `run` runs.
#[cfg(unix)]
async fn read_only<T>(directory: &Path, run: impl Future<Output = T>) -> T {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |mode| std::fs::set_permissions(directory, std::fs::Permissions::from_mode(mode));
    mode(0o500).unwrap();
    let done = run.await;
    mode(0o700).unwrap();
    done
}

/// The move makes the home first and then renames the app's copies. When that
/// fails, turning the hub on fails, and the backend has the identity all the
/// same: it says so, and serves its phones.
#[cfg(unix)]
#[tokio::test]
async fn a_move_that_failed_after_the_home_was_made_is_one() {
    let (dure_home, app_data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let certificate = identity::load_or_create_certificate(app_data.path()).unwrap();
    let server_id = identity::load_or_create_server_id(app_data.path()).unwrap();
    let devices = DeviceRegistry::new(app_data.path());
    devices.register("phone".into()).unwrap();
    let endpoint = relay();
    let record = json!({
        "hub_autostart_version": 1, "address": "127.0.0.1", "relay_endpoint": endpoint,
    });
    let record_file = app_data.path().join("hub-autostart.json");
    std::fs::write(record_file, record.to_string()).unwrap();
    let service = hosting(dure_home.path()).await;
    let on = json!({
        "schemaVersion": 1, "relayEndpoint": endpoint, "ownerChannel": "stable",
        "appData": app_data.path(),
    });

    let refused = read_only(app_data.path(), service.dispatch(ENABLE, &on)).await;

    let code = refused.unwrap_err().code;
    assert!(code.starts_with("phone_hub_storage_failed"), "{code}");
    assert!(app_data.path().join(identity::CERTIFICATE_FILE).exists());
    let status = wait_registered(&service).await;
    assert_eq!(status["home"], "hosted");
    assert_eq!(status["ownerChannel"], "stable");
    assert_eq!(status["serverId"], server_id);
    assert_eq!(status["fingerprint"], certificate.fingerprint());
    assert_eq!(status["devices"], 1);
    service.shutdown().await;
}

/// Whether the hub dials its relay is what its record says, also after a request
/// that failed half way. This one stopped the link and could not write the
/// record: the phones would be cut off until the next start.
#[tokio::test]
async fn a_hub_whose_record_could_not_be_written_goes_on() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    turn_on(&service, &relay()).await;
    let off = json!({ "schemaVersion": 1 });

    let home = dure_home.path().join("phone-hub");
    #[cfg(unix)]
    let refused = read_only(&home, service.dispatch(DISABLE, &off)).await;
    #[cfg(windows)]
    let refused = {
        use std::os::windows::fs::OpenOptionsExt as _;
        // Open without the right to delete or replace it: reading and writing only.
        let record = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1 | 2)
            .open(home.join("hub-autostart.json"))
            .unwrap();
        let refused = service.dispatch(DISABLE, &off).await;
        drop(record);
        refused
    };

    let code = refused.unwrap_err().code;
    assert!(code.starts_with("phone_hub_storage_failed"), "{code}");
    wait_registered(&service).await;
    service.shutdown().await;
}

/// A home can be put right while this backend runs, from a backup say. It is
/// then used as it is, relay and all, and no request may still set it aside.
#[tokio::test]
async fn a_home_put_right_on_disk_is_used_again() {
    for asks in [STATUS, START_OVER] {
        let dure_home = tempfile::tempdir().unwrap();
        let service = hosting(dure_home.path()).await;
        let before = turn_on(&service, &relay()).await;
        Phone::pair(&service).await;
        service.shutdown().await;
        let key = dure_home.path().join("phone-hub/hub-certificate-key.der");
        let saved = dure_home.path().join("saved");
        std::fs::rename(&key, &saved).unwrap();
        let service = hosting(dure_home.path()).await;
        let broken = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
        assert_eq!(broken["home"], "broken");

        std::fs::rename(&saved, &key).unwrap();
        if asks == START_OVER {
            let begin = json!({ "schemaVersion": 1, "ownerChannel": "stable" });
            let refused = service.dispatch(START_OVER, &begin).await.unwrap_err();
            assert_eq!(refused.code, "phone_hub_home_not_broken");
        }
        let fixed = wait_registered(&service).await;
        assert_eq!(fixed["home"], "hosted", "{asks}");
        assert_eq!(fixed["serverId"], before["serverId"], "{asks}");
        assert_eq!(fixed["ownerChannel"], before["ownerChannel"], "{asks}");
        assert!(!dure_home.path().join("phone-hub.broken-1").exists());
        service.shutdown().await;
    }
}

/// A hub on in `dure_home` whose home keeps `sidebar` and is broken now.
async fn broken_with_a_kept_sidebar(dure_home: &Path, sidebar: &SidebarLayout) -> PhoneHubService {
    let service = hosting(dure_home).await;
    turn_on(&service, &relay()).await;
    Phone::pair(&service).await;
    service
        .kept_layout()
        .await
        .unwrap()
        .publish(sidebar.clone());
    let written = dure_home.join("phone-hub").join(kept_layout::FILE);
    for _ in 0..200 {
        if written.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(written.exists(), "the first home has the sidebar");
    std::fs::remove_file(dure_home.join("phone-hub/hub-certificate-key.der")).unwrap();
    service
}

/// What the next backend in `dure_home` reads as the kept sidebar.
async fn kept_by_the_next_backend(dure_home: &Path) -> SidebarLayout {
    let next = hosting(dure_home).await;
    let kept = next.kept_layout().await.unwrap().layout().get();
    next.shutdown().await;
    kept
}

fn work_sidebar() -> SidebarLayout {
    SidebarLayout {
        desktop_order: vec!["Work".into()],
        ..SidebarLayout::default()
    }
}

/// Starting over leaves no phone, so nothing is saved for one. The app attaches
/// to the new home and tells its sidebar, which the first phone that pairs there
/// is sent, by the next backend too.
#[tokio::test]
async fn starting_over_saves_the_sidebar_with_the_next_phone() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = broken_with_a_kept_sidebar(dure_home.path(), &work_sidebar()).await;
    // As the link tells it once the broken home is read.
    service.kept_layout().await.unwrap().screen_left();
    operation(
        &service,
        START_OVER,
        json!({ "schemaVersion": 1, "ownerChannel": "stable" }),
    )
    .await;
    let kept = dure_home.path().join("phone-hub").join(kept_layout::FILE);
    assert!(!kept.exists(), "no phone is left");
    let layout = service.kept_layout().await.unwrap();
    assert_eq!(layout.layout().get(), SidebarLayout::default());
    layout.publish(work_sidebar());
    turn_on(&service, &relay()).await;
    Phone::pair(&service).await;
    service.shutdown().await;

    assert_eq!(
        kept_by_the_next_backend(dure_home.path()).await,
        work_sidebar()
    );
}

/// Starting over can fail after the old home went aside, when the new one
/// cannot be made. The home the hub makes when it is turned on again still
/// gets the sidebar, though the screen publishes nothing new.
#[cfg(unix)]
#[tokio::test]
async fn a_start_over_that_failed_after_the_move_keeps_the_sidebar() {
    use std::os::unix::fs::PermissionsExt as _;
    let dure_home = tempfile::tempdir().unwrap();
    let service = broken_with_a_kept_sidebar(dure_home.path(), &work_sidebar()).await;
    // The new identity cannot be minted: its scratch folder cannot be cleared.
    let stuck = dure_home.path().join(".phone-hub.minting/stuck");
    std::fs::create_dir_all(&stuck).unwrap();
    std::fs::write(stuck.join("left"), b"").unwrap();
    let mode = |mode| std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(mode));
    mode(0o500).unwrap();
    let begin = json!({ "schemaVersion": 1, "ownerChannel": "stable" });
    let failed = service.dispatch(START_OVER, &begin).await;
    mode(0o700).unwrap();
    assert!(failed.is_err(), "{failed:?}");
    assert!(dure_home.path().join("phone-hub.broken-1").is_dir());
    assert!(!dure_home.path().join("phone-hub").exists());

    turn_on(&service, &relay()).await;
    // The screen publishes on change only; it may tell the same sidebar again.
    service.kept_layout().await.unwrap().publish(work_sidebar());
    Phone::pair(&service).await;
    service.shutdown().await;

    assert_eq!(
        kept_by_the_next_backend(dure_home.path()).await,
        work_sidebar()
    );
}

/// A home that breaks while its hub is on is still dialed for. Starting over
/// ends that: the old identity is not this computer's any more.
#[tokio::test]
async fn starting_over_ends_the_link_of_the_old_identity() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    let before = turn_on(&service, &relay()).await;
    std::fs::remove_file(dure_home.path().join("phone-hub/hub-certificate-key.der")).unwrap();

    let begun = operation(
        &service,
        START_OVER,
        json!({ "schemaVersion": 1, "ownerChannel": "stable" }),
    )
    .await;
    assert_eq!(begun["home"], "hosted");
    assert_ne!(begun["serverId"], before["serverId"]);
    assert_eq!(begun["relay"]["running"], false);
    assert_eq!(begun["relay"]["server_id"], Value::Null);
    service.shutdown().await;
}

/// A screen that answers the change list, and says so.
struct ChangeLists(std::sync::Mutex<mpsc::Sender<Value>>);

impl screen_link::screen::Answers for ChangeLists {
    fn serves(&self) -> Vec<String> {
        vec![
            <dure_hub_protocol::HubGitStatusResult as dure_phone_hub::roundtrip::RoundTrip>::PREFIX
                .into(),
        ]
    }

    fn answer(&self, _: &str, stream: dure_phone_hub::screen_link::LinkStream) {
        let asked = self.0.lock().unwrap().clone();
        screen_link::screen::answer_round_trip(stream, |question, _, _| {
            let _ = asked.send(question);
            dure_hub_protocol::HubGitStatusResult::refused("from the desktop's screen")
        });
    }

    fn remote_rows(&self, _: &str, _: Duration) -> Result<ListedBox, String> {
        Err("this screen answers the change list only".to_string())
    }

    fn terminal_widths(&self, _: Snapshot) {}
}

/// What only the desktop answers reaches the phone from the owner's screen:
/// the launch offer it published and the change list it reads. With no
/// screen, the phone hears at once that nobody can answer.
#[tokio::test(flavor = "multi_thread")]
async fn the_phone_asks_the_owners_screen_what_only_it_answers() {
    use dure_hub_protocol::hello::GitStatusWant;
    use dure_hub_protocol::launch_offer::HubLaunchOffer;
    use dure_phone_hub::roundtrip::RoundTrip as _;
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let phone = Phone::pair(&service).await;
    let change_list = async || -> dure_hub_protocol::HubGitStatusResult {
        phone
            .ask(HubRequest::GitStatus {
                session_id: "session-1".into(),
                want: GitStatusWant::Changes,
            })
            .await
    };
    assert_eq!(
        change_list().await,
        dure_hub_protocol::HubGitStatusResult::undeliverable()
    );

    let status = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    let socket = PathBuf::from(status["screen"]["socket"].as_str().unwrap());
    let (told, asked) = mpsc::channel();
    let screen = tokio::task::spawn_blocking(move || {
        screen_link::screen::attach(
            Arc::new(Socket(socket)),
            "stable",
            GENERATION,
            Arc::new(ChangeLists(std::sync::Mutex::new(told))),
            |_| {},
        )
    })
    .await
    .unwrap()
    .expect("the owner's screen");
    screen.publish_launch_offer(HubLaunchOffer::published(Vec::new(), Vec::new()));
    until("the phone gets the launch offer", async || {
        let offer: HubLaunchOffer = phone.ask(HubRequest::LaunchOffer).await;
        offer.published
    })
    .await;

    assert_eq!(
        change_list().await,
        dure_hub_protocol::HubGitStatusResult::refused("from the desktop's screen")
    );
    let question = asked.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(question["session_id"], "session-1");
    assert_eq!(question["intent"], "read");
    drop(screen);
    service.shutdown().await;
}

/// The home owner's app founds, lists, freezes and deletes a team
/// organization over the backend transport. Its members reach it under the team's own name at
/// the relay, never the phones', and only once the hub's relay is on.
#[tokio::test]
async fn the_home_owner_founds_lists_freezes_and_deletes_a_team_organization() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_teams(dure_home.path()).await;
    let refused = service
        .dispatch(team_ops::CREATE, &create_request("c-early"))
        .await
        .unwrap_err();
    assert_eq!(refused.code, "phone_hub_identity_absent");

    let relay = relay();
    let status = turn_on(&service, &relay).await;
    let created = operation(&service, team_ops::CREATE, create_request("c-harbor")).await;
    assert_eq!(created["host"]["fingerprint"], status["fingerprint"]);
    assert_eq!(created["host"]["relay"], relay);
    let team_name = created["host"]["serverId"].as_str().unwrap();
    assert_ne!(team_name, status["serverId"].as_str().unwrap());
    assert_eq!(created["handle"], "mina");
    let route = || async {
        let hosting = service.hosting.lock().await;
        hosting.as_ref().unwrap().team.route()
    };
    let expected = dure_team::host::Route {
        server_id: team_name.to_string(),
        relay: relay.clone(),
    };
    assert_eq!(
        route().await,
        Some(expected),
        "members are told another route"
    );
    let again = operation(&service, team_ops::CREATE, create_request("c-harbor")).await;
    assert_eq!(again, created, "the same request founded another");

    let listed = operation(&service, team_ops::LIST, json!({ "schemaVersion": 1 })).await;
    assert_eq!(
        listed["organizations"],
        json!([{
            "organizationId": created["organizationId"],
            "name": "Harbor",
            "state": "unsealed",
            "detail": null,
            "storeFailed": false,
        }])
    );
    // The home owner freezes it with no key, and the list says so. Opening it
    // again takes a command an owner's device signed: without one there is
    // nothing to open it with.
    let named = json!({ "schemaVersion": 1, "organizationId": created["organizationId"] });
    operation(&service, team_ops::FREEZE, named.clone()).await;
    let listed = operation(&service, team_ops::LIST, json!({ "schemaVersion": 1 })).await;
    assert_eq!(listed["organizations"][0]["state"], "frozen");
    assert_eq!(
        listed["organizations"][0]["freeze"], 1,
        "the freeze to answer"
    );
    let unsigned = service
        .dispatch(team_ops::UNFREEZE, &named)
        .await
        .unwrap_err();
    assert_eq!(unsigned.code, "phone_hub_request_invalid");
    let unknown = json!({
        "schemaVersion": 1,
        "organizationId": format!("org-{}", "0".repeat(32)),
    });
    let nowhere = service
        .dispatch(team_ops::FREEZE, &unknown)
        .await
        .unwrap_err();
    assert_eq!(nowhere.code, "team_organization_unknown");
    let deleted = json!({ "schemaVersion": 1, "organizationId": created["organizationId"] });
    operation(&service, team_ops::DELETE, deleted.clone()).await;
    let gone = service
        .dispatch(team_ops::DELETE, &deleted)
        .await
        .unwrap_err();
    assert_eq!(gone.code, "team_organization_unknown");
    let listed = operation(&service, team_ops::LIST, json!({ "schemaVersion": 1 })).await;
    assert_eq!(listed["organizations"], json!([]));

    operation(&service, DISABLE, json!({ "schemaVersion": 1 })).await;
    let off = service
        .dispatch(team_ops::CREATE, &create_request("c-off"))
        .await
        .unwrap_err();
    assert_eq!(off.code, "team_route_unavailable");
    assert_eq!(route().await, None, "a hub that is off still gives a route");
    service.shutdown().await;
}

/// What a build that offers the switch to everyone would say, and one that
/// only takes a maintainer's offer, as a macOS release does today.
const OFFERED: Offers = Offers {
    build: true,
    trial: false,
};
const TRIAL_ONLY: Offers = Offers {
    build: false,
    trial: true,
};

async fn hosting_offering(dure_home: &Path, offers: Offers) -> PhoneHubService {
    let service = unhosted(dure_home, PushService::new(None)).offering(offers);
    service.host(Weak::new()).await.unwrap();
    service
}

/// A hub whose person turned team chat on.
async fn hosting_teams(dure_home: &Path) -> PhoneHubService {
    let service = hosting_offering(dure_home, OFFERED).await;
    switch(&service, true).await;
    service
}

async fn switch(service: &PhoneHubService, on: bool) -> Value {
    let body = json!({ "schemaVersion": 1, "on": on });
    operation(service, TEAM_LINK_SET, body).await
}

async fn listed(service: &PhoneHubService) -> Value {
    operation(service, STATUS, json!({ "schemaVersion": 1 })).await["features"].clone()
}

/// Puts `said` where the switch keeps its choice or a trial offer, readable
/// by its owner alone as this backend writes it.
fn say(dure_home: &Path, name: &str, said: &str) {
    crate::private_record::write_bytes(&dure_home.join(name), said.as_bytes()).unwrap();
}

/// A yes of this version for `home`, with `more` fields, from before its
/// volume got the device number it has now: a restart may change that.
fn yes_for(home: &Path, version: u16, more: &str) -> String {
    let (device, inode) = dure_private_files::Entry::at(home).unwrap().node_id();
    format!(
        r#"{{"team_switch_version":{version},"on":true,"home":{{"device":{},"inode":{}}}{more}}}"#,
        device.wrapping_add(1),
        inode
    )
}

fn with_features(more: &[&str]) -> Value {
    let mut here = FEATURES.to_vec();
    if cfg!(windows) {
        here.retain(|feature| *feature != "host_hub.v1");
        here.push("phones_on_windows.v1");
    }
    json!([&here, more].concat())
}

/// A build that offers nothing shows no switch and takes no "on", also where
/// the person chose it under one that did.
#[tokio::test]
async fn where_team_chat_is_not_offered_nothing_turns_it_on() {
    let dure_home = tempfile::tempdir().unwrap();
    let offered = hosting_offering(dure_home.path(), OFFERED).await;
    switch(&offered, true).await;
    offered.shutdown().await;

    let service = hosting_offering(dure_home.path(), Offers::default()).await;
    assert_eq!(listed(&service).await, with_features(&[]));
    let on = json!({ "schemaVersion": 1, "on": true });
    let refused = service.dispatch(TEAM_LINK_SET, &on).await.unwrap_err();
    assert_eq!(refused.code, "team_link_not_offered");
    let create = create_request("c-harbor");
    let refused = service.dispatch(team_ops::CREATE, &create).await;
    assert_eq!(refused.unwrap_err().code, "team_link_off");
    let schema = json!({ "schemaVersion": 1 });
    let refused = service.dispatch(team_ops::PROTECT, &schema).await;
    assert_eq!(refused.unwrap_err().code, "team_link_not_offered");
    // Off is never refused.
    switch(&service, false).await;
    service.shutdown().await;
}

/// The person's choice: off until made, kept for the next backend, and the
/// team space listed only while it is on.
#[tokio::test]
async fn team_chat_is_off_until_the_person_turns_it_on_and_stays_as_chosen() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_offering(dure_home.path(), OFFERED).await;
    let off = with_features(&["team_link_choice.v1", "team_protect.v1"]);
    let on = with_features(&[
        "team_link_choice.v1",
        "team_protect.v1",
        "team_link.v1",
        "team_host.v1",
    ]);
    assert_eq!(listed(&service).await, off);
    assert_eq!(switch(&service, true).await["features"], on);
    service.shutdown().await;

    let next = hosting_offering(dure_home.path(), OFFERED).await;
    assert_eq!(listed(&next).await, on);
    assert_eq!(switch(&next, false).await["features"], off);
    next.shutdown().await;

    let last = hosting_offering(dure_home.path(), OFFERED).await;
    assert_eq!(listed(&last).await, off);
    last.shutdown().await;
}

/// Only a plain yes of this version, written for this very folder and
/// readable by its owner alone, is on; over anything else the person can
/// choose again.
#[tokio::test]
async fn a_choice_that_is_no_plain_yes_is_off_and_can_be_made_again() {
    let dure_home = tempfile::tempdir().unwrap();
    let home = dure_home.path();
    const CHOICE: &str = "phone-hub-team.json";
    let off = with_features(&["team_link_choice.v1", "team_protect.v1"]);
    let on = with_features(&[
        "team_link_choice.v1",
        "team_protect.v1",
        "team_link.v1",
        "team_host.v1",
    ]);

    say(home, CHOICE, &yes_for(home, 1, ""));
    let service = hosting_offering(home, OFFERED).await;
    assert_eq!(listed(&service).await, on, "the plain yes itself");
    service.shutdown().await;

    let elsewhere = tempfile::tempdir().unwrap();
    for said in [
        String::new(),
        "yes".to_string(),
        yes_for(home, 3, ""),
        yes_for(home, 1, r#","until":5"#),
        r#"{"team_switch_version":1,"on":true}"#.to_string(),
        yes_for(elsewhere.path(), 1, ""),
    ] {
        say(home, CHOICE, &said);
        let service = hosting_offering(home, OFFERED).await;
        assert_eq!(listed(&service).await, off, "{said}");
        assert_eq!(switch(&service, true).await["features"], on);
        service.shutdown().await;
    }

    // One another account could read or write says nothing.
    say(home, CHOICE, &yes_for(home, 1, ""));
    dure_backend_client::test_support::for_everyone(&home.join(CHOICE));
    let service = hosting_offering(home, OFFERED).await;
    assert_eq!(listed(&service).await, off);
    service.shutdown().await;
}

/// A Dure folder copied to another computer, or put back from a copy, carries
/// neither the offer nor the choice: that computer was offered nothing, and
/// turning its phone connection on starts no team link.
#[tokio::test]
async fn a_copied_folder_carries_neither_the_offer_nor_the_choice() {
    let first = tempfile::tempdir().unwrap();
    let endpoint = relay();
    let service = hosting_offering(first.path(), TRIAL_ONLY).await;
    let offer = json!({ "schemaVersion": 1, "offer": true });
    operation(&service, TEAM_TRIAL, offer.clone()).await;
    switch(&service, true).await;
    turn_on(&service, &endpoint).await;
    operation(&service, team_ops::CREATE, create_request("c-harbor")).await;
    service.shutdown().await;

    let copy = tempfile::tempdir().unwrap();
    let copied = std::process::Command::new("cp")
        .arg("-Rp")
        .arg(format!("{}/.", first.path().display()))
        .arg(copy.path())
        .status()
        .unwrap();
    assert!(copied.success());
    let service = hosting_offering(copy.path(), TRIAL_ONLY).await;
    assert_eq!(listed(&service).await, with_features(&[]));
    // "Turn on phone connection here?", which speaks only of phones.
    turn_on(&service, &endpoint).await;
    assert_eq!(listed(&service).await, with_features(&[]));
    assert!(!team_link_runs(&service).await);
    // Offered here, it is still this computer's person who chooses.
    operation(&service, TEAM_TRIAL, offer).await;
    assert_eq!(
        listed(&service).await,
        with_features(&["team_link_choice.v1", "team_protect.v1"])
    );
    assert!(!team_link_runs(&service).await);
    service.shutdown().await;
}

async fn team_link_runs(service: &PhoneHubService) -> bool {
    let hosting = service.hosting.lock().await;
    hosting.as_ref().unwrap().team_link.status().running
}

#[tokio::test]
async fn team_protection_keeps_the_choice_only_for_the_protected_host() {
    const CHOICE: &str = "phone-hub-team.json";
    for interrupted in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let service = hosting_offering(home, TRIAL_ONLY).await;
        let offer = json!({ "schemaVersion": 1, "offer": true });
        operation(&service, TEAM_TRIAL, offer).await;
        let on = json!({ "schemaVersion": 1, "protected": true, "on": true });
        let refused = service.dispatch(TEAM_LINK_SET, &on).await.unwrap_err();
        assert_eq!(refused.code, "phone_hub_request_invalid");

        let version = |name| {
            let bytes = std::fs::read(home.join(name)).unwrap();
            let said: Value = serde_json::from_slice(&bytes).unwrap();
            (said["team_switch_version"].clone(), said["on"].clone())
        };
        switch(&service, true).await;
        assert_eq!(version(CHOICE), (json!(1), json!(true)));
        turn_on(&service, &relay()).await;
        operation(&service, team_ops::CREATE, create_request("c-harbor")).await;
        let schema = json!({ "schemaVersion": 1 });
        if interrupted {
            service.shutdown().await;
            // Stopped after saving the choice, before making the new directory.
            say(home, CHOICE, &yes_for(home, 2, ""));
            assert!(!home.join("team/hosted-protected").exists());
        } else {
            operation(&service, team_ops::PROTECT, schema.clone()).await;
            service.shutdown().await;
        }
        // An older backend accepts only version 1. The trial offer stays.
        assert_eq!(version(CHOICE), (json!(2), json!(true)));
        assert_eq!(
            version("phone-hub-team-trial.json"),
            (json!(1), json!(true))
        );
        let next = hosting_offering(home, TRIAL_ONLY).await;
        assert!(team_link_runs(&next).await);
        let listed = operation(&next, team_ops::LIST, schema).await;
        assert_eq!(listed["organizations"], json!([]));
        switch(&next, false).await;
        assert_eq!(version(CHOICE), (json!(1), json!(false)));
        operation(&next, TEAM_LINK_SET, on).await;
        assert_eq!(version(CHOICE), (json!(2), json!(true)));
        next.shutdown().await;
    }
}

#[tokio::test]
async fn team_protection_persists_without_mixing_trial_and_new_foundings() {
    let home = tempfile::tempdir().unwrap();
    let service = hosting_teams(home.path()).await;
    turn_on(&service, &relay()).await;
    let trial = create_request("c-harbor");
    let old = operation(&service, team_ops::CREATE, trial.clone()).await;
    let list = json!({ "schemaVersion": 1, "protected": true });
    let refused = service.dispatch(team_ops::LIST, &list).await.unwrap_err();
    assert_eq!(refused.code, "phone_hub_request_invalid");
    let mut protected = trial.clone();
    protected["protected"] = json!(true);
    let refused = service
        .dispatch(team_ops::CREATE, &protected)
        .await
        .unwrap_err();
    assert_eq!(refused.code, "phone_hub_request_invalid");

    switch(&service, false).await;
    let schema = json!({ "schemaVersion": 1 });
    let names = json!({ "schemaVersion": 1, "listTrial": true });
    let retired = operation(&service, team_ops::PROTECT, names.clone()).await;
    assert_eq!(retired["organizations"], json!([]), "still unsealed");
    assert!(!team_link_runs(&service).await);
    let protected_list = operation(&service, team_ops::LIST, list).await;
    assert_eq!(protected_list["organizations"], json!([]));
    for invalid in [
        json!({ "schemaVersion": 1, "protected": "true" }),
        json!({ "schemaVersion": 1, "protected": null }),
        json!({ "schemaVersion": 1, "protected": true, "unexpected": true }),
    ] {
        let refused = service
            .dispatch(team_ops::LIST, &invalid)
            .await
            .unwrap_err();
        assert_eq!(refused.code, "phone_hub_request_invalid");
    }
    switch(&service, true).await;
    let refused = service
        .dispatch(team_ops::CREATE, &trial)
        .await
        .unwrap_err();
    assert_eq!(refused.code, "phone_hub_request_invalid");
    let new = operation(&service, team_ops::CREATE, protected.clone()).await;
    assert_ne!(old["organizationId"], new["organizationId"]);
    service.shutdown().await;

    let next = hosting_offering(home.path(), OFFERED).await;
    let listed = operation(&next, team_ops::LIST, schema).await;
    let rows = listed["organizations"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["organizationId"], new["organizationId"]);
    let gate = {
        let hosting = next.hosting.lock().await;
        Arc::clone(hosting.as_ref().unwrap().team_gate.as_ref().unwrap())
    };
    assert_eq!(operation(&next, team_ops::PROTECT, names).await, retired);
    assert!(!gate.has_ended(), "a repeated switch cut the new link");
    assert_eq!(operation(&next, team_ops::CREATE, protected).await, new);
    let id = &old["organizationId"];
    let delete = json!({ "schemaVersion": 1, "organizationId": id });
    let refused = next.dispatch(team_ops::DELETE, &delete).await.unwrap_err();
    assert_eq!(refused.code, "team_organization_unknown");
    let old_folder = home.path().join("team/hosted").join(id.as_str().unwrap());
    assert!(old_folder.join("team.sqlite3").is_file());
    next.shutdown().await;
}

#[tokio::test]
async fn team_protection_fails_closed_if_its_folder_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let service = hosting_teams(home.path()).await;
    turn_on(&service, &relay()).await;
    operation(&service, team_ops::CREATE, create_request("c-harbor")).await;
    assert!(team_link_runs(&service).await);
    std::fs::write(home.path().join("team/hosted-protected"), b"no folder").unwrap();
    let schema = json!({ "schemaVersion": 1 });
    assert!(service.dispatch(team_ops::PROTECT, &schema).await.is_err());
    let on = json!({ "schemaVersion": 1, "protected": true, "on": true });
    let refused = service.dispatch(TEAM_LINK_SET, &on).await.unwrap_err();
    assert_eq!(refused.code, "phone_hub_request_invalid");
    assert!(!team_link_runs(&service).await);
    service.shutdown().await;

    let next = hosting_offering(home.path(), OFFERED).await;
    assert!(next.dispatch(team_ops::LIST, &schema).await.is_err());
    assert!(next.dispatch(team_ops::PROTECT, &schema).await.is_err());
    next.shutdown().await;
}

/// Turning it off, and taking the trial offer back, stop the link also where
/// that can't be kept: the caller is told, since it may come back with the
/// next backend. It is kept as soon as it can be: at the next request, and at
/// the latest as this backend ends. Turning it on, or offering it, then
/// changes nothing: what was on stays on.
#[cfg(unix)]
#[tokio::test]
async fn what_cannot_be_kept_still_stops_the_team_link() {
    let off = (
        TEAM_LINK_SET,
        json!({ "schemaVersion": 1, "on": false }),
        with_features(&["team_link_choice.v1", "team_protect.v1"]),
    );
    let withdrawn = (
        TEAM_TRIAL,
        json!({ "schemaVersion": 1, "offer": false }),
        with_features(&[]),
    );
    for (asked_again, (name, body, features)) in [
        (true, off.clone()),
        (false, off),
        (true, withdrawn.clone()),
        (false, withdrawn),
    ] {
        let dure_home = tempfile::tempdir().unwrap();
        let service = hosting_offering(dure_home.path(), TRIAL_ONLY).await;
        let offer = json!({ "schemaVersion": 1, "offer": true });
        operation(&service, TEAM_TRIAL, offer).await;
        switch(&service, true).await;
        turn_on(&service, &relay()).await;
        operation(&service, team_ops::CREATE, create_request("c-harbor")).await;
        assert!(team_link_runs(&service).await);

        let mut again = body.clone();
        again[if name == TEAM_LINK_SET { "on" } else { "offer" }] = json!(true);
        let refused = read_only(dure_home.path(), service.dispatch(name, &again)).await;
        assert_eq!(refused.unwrap_err().code, "team_switch_not_kept", "{name}");
        assert!(team_link_runs(&service).await, "{name}");

        let refused = read_only(dure_home.path(), service.dispatch(name, &body)).await;
        assert_eq!(refused.unwrap_err().code, "team_switch_not_kept", "{name}");
        assert!(!team_link_runs(&service).await, "{name}");
        if asked_again {
            assert_eq!(listed(&service).await, features);
            assert!(!saved_on(&service, dure_home.path()).await, "{name}");
        }
        service.shutdown().await;
        let next = hosting_offering(dure_home.path(), TRIAL_ONLY).await;
        assert_eq!(listed(&next).await, features, "the next backend, {name}");
        next.shutdown().await;
    }

    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_offering(dure_home.path(), OFFERED).await;
    let on = json!({ "schemaVersion": 1, "on": true });
    let refused = read_only(dure_home.path(), service.dispatch(TEAM_LINK_SET, &on)).await;
    assert_eq!(refused.unwrap_err().code, "team_switch_not_kept");
    assert_eq!(
        listed(&service).await,
        with_features(&["team_link_choice.v1", "team_protect.v1"])
    );
    service.shutdown().await;
}

/// A computer that restarts gives its backend no time to save anything, so an
/// off that could not be saved is saved as soon as it can be, also while
/// nobody asks the hub for anything.
#[cfg(unix)]
#[tokio::test]
async fn an_off_that_could_not_be_saved_is_saved_by_itself() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_teams(dure_home.path()).await;
    let off = json!({ "schemaVersion": 1, "on": false });
    let refused = read_only(dure_home.path(), service.dispatch(TEAM_LINK_SET, &off)).await;
    assert_eq!(refused.unwrap_err().code, "team_switch_not_kept");
    assert!(saved_on(&service, dure_home.path()).await);
    let saved = async {
        while saved_on(&service, dure_home.path()).await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        () = service.save_what_was_stopped(Duration::from_millis(5)) => unreachable!(),
        saved = tokio::time::timeout(Duration::from_secs(10), saved) => saved.unwrap(),
    }
    service.shutdown().await;
}

/// The person's last word counts: an off that could not be saved is never
/// saved over a later on, though that could not be saved either.
#[cfg(unix)]
#[tokio::test]
async fn an_unsaved_off_is_never_saved_over_a_later_on() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_teams(dure_home.path()).await;
    read_only(dure_home.path(), async {
        for on in [false, true] {
            let body = json!({ "schemaVersion": 1, "on": on });
            let refused = service.dispatch(TEAM_LINK_SET, &body).await;
            assert_eq!(refused.unwrap_err().code, "team_switch_not_kept");
        }
    })
    .await;
    let on = with_features(&[
        "team_link_choice.v1",
        "team_protect.v1",
        "team_link.v1",
        "team_host.v1",
    ]);
    assert_eq!(listed(&service).await, on);
    assert!(saved_on(&service, dure_home.path()).await);
    service.shutdown().await;
}

/// What the next backend would read, were this one to end without a word.
#[cfg(unix)]
async fn saved_on(service: &PhoneHubService, dure_home: &Path) -> bool {
    let next = SwitchHome::new(dure_home.to_path_buf(), service.switch.offers);
    let hosting = service.hosting.lock().await;
    next.read(&hosting.as_ref().unwrap().lock).on()
}

/// Off, members find this computer offline, as when it sleeps, while its
/// phones are not touched; on again, they reach it at the same address.
#[tokio::test(flavor = "multi_thread")]
async fn turning_team_chat_off_takes_only_the_team_link_from_the_relay() {
    let dure_home = tempfile::tempdir().unwrap();
    let relay = relay();
    let service = hosting_teams(dure_home.path()).await;
    turn_on(&service, &relay).await;
    let created = operation(&service, team_ops::CREATE, create_request("c-harbor")).await;
    let teams = created["host"]["serverId"].as_str().unwrap().to_string();
    let phones = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await["serverId"]
        .as_str()
        .unwrap()
        .to_string();
    let reached = |server: String| {
        let relay = relay.clone();
        async move {
            tokio::task::spawn_blocking(move || {
                dure_phone_hub::test_phone::through_relay(&relay, &server).map(|_| ())
            })
            .await
            .unwrap()
        }
    };
    let reachable = || async {
        for _ in 0..200 {
            if reached(teams.clone()).await.is_ok() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    };
    assert!(reachable().await, "members never reached the host");
    // A phone and a member, each on the line as it is turned off.
    let on_the_line = |server: String| {
        let relay = relay.clone();
        async move {
            let dial = move || dure_phone_hub::test_phone::through_relay(&relay, &server);
            tokio::task::spawn_blocking(dial).await.unwrap().unwrap()
        }
    };
    // Whether the line ends within `wait`.
    let cut_off = |mut line: std::net::TcpStream, wait: Duration| async move {
        tokio::task::spawn_blocking(move || {
            use std::io::{ErrorKind, Read as _};
            // macOS refuses a timeout on a socket whose connection is over.
            match line.set_read_timeout(Some(wait)) {
                Err(error) if error.kind() == ErrorKind::InvalidInput => return true,
                set => set.unwrap(),
            }
            let waiting = [ErrorKind::WouldBlock, ErrorKind::TimedOut];
            let read = line.read(&mut [0; 1]);
            !matches!(read, Err(error) if waiting.contains(&error.kind()))
        })
        .await
        .unwrap()
    };
    let (phone, member) = (
        on_the_line(phones.clone()).await,
        on_the_line(teams.clone()).await,
    );

    let gate = {
        let hosting = service.hosting.lock().await;
        Arc::clone(hosting.as_ref().unwrap().team_gate.as_ref().unwrap())
    };
    assert!(!gate.has_ended());

    switch(&service, false).await;
    // So an idle watch ends now, and not once its wait is up.
    assert!(gate.has_ended());
    // A dial that comes before the relay has noticed the link go hears the
    // same, once the relay does.
    let offline = reached(teams.clone()).await.unwrap_err();
    assert!(offline.contains("Offline"), "{offline}");
    // The relay passes the hub's close on to a member in its own time, which a
    // loaded runner can stretch. A phone cut off by mistake would end with the
    // members, so once a member's line has ended, half a second says enough.
    assert!(
        cut_off(member, Duration::from_secs(10)).await,
        "a member stayed on the line"
    );
    assert!(
        !cut_off(phone, Duration::from_millis(500)).await,
        "a phone was cut off"
    );
    reached(phones).await.expect("the phones' link stays");

    switch(&service, true).await;
    assert!(reachable().await, "members never came back");
    service.shutdown().await;
}

/// While it is off nothing is founded, sealed or unfrozen, and what is hosted
/// can still be listed, frozen and deleted: an incident is never blocked
/// (D0 6).
#[tokio::test]
async fn while_team_chat_is_off_only_what_takes_away_works() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_teams(dure_home.path()).await;
    turn_on(&service, &relay()).await;
    let created = operation(&service, team_ops::CREATE, create_request("c-harbor")).await;
    let named = json!({ "schemaVersion": 1, "organizationId": created["organizationId"] });
    switch(&service, false).await;

    for (gives, body) in [
        (team_ops::CREATE, create_request("c-other")),
        (team_ops::SEAL, named.clone()),
        (team_ops::UNFREEZE, named.clone()),
    ] {
        let refused = service.dispatch(gives, &body).await.unwrap_err();
        assert_eq!(refused.code, "team_link_off", "{gives}");
    }
    let listed = || operation(&service, team_ops::LIST, json!({ "schemaVersion": 1 }));
    assert_eq!(listed().await["organizations"].as_array().unwrap().len(), 1);
    operation(&service, team_ops::FREEZE, named.clone()).await;
    assert_eq!(listed().await["organizations"][0]["state"], "frozen");
    operation(&service, team_ops::DELETE, named).await;
    assert_eq!(listed().await["organizations"], json!([]));
    service.shutdown().await;
}

/// A maintainer's offer lets this one computer choose, and chooses nothing.
/// Taking it back turns the link off and keeps what was chosen.
#[tokio::test]
async fn a_trial_offer_lets_one_computer_choose_until_it_is_taken_back() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_offering(dure_home.path(), TRIAL_ONLY).await;
    let trial = |offer: Option<bool>| {
        let mut body = json!({ "schemaVersion": 1 });
        if let Some(offer) = offer {
            body["offer"] = json!(offer);
        }
        let service = &service;
        async move { operation(service, TEAM_TRIAL, body).await }
    };
    let stands = |by: Value, chosen: bool, on: bool| json!({ "schemaVersion": 1, "offeredBy": by, "chosen": chosen, "on": on, "unsaved": false });

    assert_eq!(trial(None).await, stands(Value::Null, false, false));
    assert_eq!(listed(&service).await, with_features(&[]));

    assert_eq!(
        trial(Some(true)).await,
        stands(json!("trial"), false, false)
    );
    assert_eq!(
        listed(&service).await,
        with_features(&["team_link_choice.v1", "team_protect.v1"])
    );
    switch(&service, true).await;
    assert_eq!(trial(None).await, stands(json!("trial"), true, true));

    assert_eq!(trial(Some(false)).await, stands(Value::Null, true, false));
    assert_eq!(listed(&service).await, with_features(&[]));
    service.shutdown().await;
}

/// The offer is this build's to take: one that does not take any refuses it,
/// and passes over a file that says yes. An offer that can't be read is none.
#[tokio::test]
async fn a_build_without_a_trial_takes_no_offer() {
    let dure_home = tempfile::tempdir().unwrap();
    const TRIAL: &str = "phone-hub-team-trial.json";
    let yes = yes_for(dure_home.path(), 1, "");
    say(dure_home.path(), TRIAL, &yes);
    let service = hosting_offering(dure_home.path(), TRIAL_ONLY).await;
    assert_eq!(
        listed(&service).await,
        with_features(&["team_link_choice.v1", "team_protect.v1"]),
        "the offer itself"
    );
    service.shutdown().await;

    let service = hosting(dure_home.path()).await;
    assert_eq!(listed(&service).await, with_features(&[]));
    let offer = json!({ "schemaVersion": 1, "offer": true });
    let refused = service.dispatch(TEAM_TRIAL, &offer).await.unwrap_err();
    assert_eq!(refused.code, "team_trial_unavailable");
    service.shutdown().await;

    say(dure_home.path(), TRIAL, &yes_for(dure_home.path(), 2, ""));
    let service = hosting_offering(dure_home.path(), TRIAL_ONLY).await;
    assert_eq!(listed(&service).await, with_features(&[]));
    service.shutdown().await;
}

/// An incident is answered with the hub off: the home owner freezes an
/// organization hosted here all the same, and it is frozen once the hub is
/// on again (lead review of #1514).
#[tokio::test]
async fn the_home_owner_freezes_with_the_hub_off() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_teams(dure_home.path()).await;
    let relay = relay();
    turn_on(&service, &relay).await;
    let created = operation(&service, team_ops::CREATE, create_request("c-harbor")).await;
    operation(&service, DISABLE, json!({ "schemaVersion": 1 })).await;
    let named = json!({ "schemaVersion": 1, "organizationId": created["organizationId"] });
    operation(&service, team_ops::FREEZE, named).await;

    turn_on(&service, &relay).await;
    let listed = operation(&service, team_ops::LIST, json!({ "schemaVersion": 1 })).await;
    assert_eq!(listed["organizations"][0]["state"], "frozen");
    assert_eq!(listed["organizations"][0]["freeze"], 1);
    service.shutdown().await;
}

/// A notice from `agent-1`, listed on the phone under `managed_1`.
fn notice_sender() -> notices::Sender {
    notices::Sender {
        agent_id: dure_app::AgentIdV1::new("agent-1").unwrap(),
        key: "managed_1".into(),
        name: "Builder".into(),
        project: None,
        provider: Some("claude".into()),
        workspace_id: None,
    }
}

fn messages_on(service: &PhoneHubService) {
    service
        .alerting()
        .expect("hosting")
        .owner
        .follow_rules(dure_phone_hub::alerts::AlertRules {
            agent_messages: true,
        });
}

fn to_phones(service: &PhoneHubService, id: &str, key: Option<&str>) -> notices::PhonePart {
    to_phones_but(service, id, key, &[])
}

fn to_phones_but(
    service: &PhoneHubService,
    id: &str,
    key: Option<&str>,
    told_by_host: &[String],
) -> notices::PhonePart {
    let sender = notice_sender();
    service.notice_to_phones(notices::PhoneNotice {
        id,
        text: Some("canary-phone-7d2e"),
        summary_count: None,
        limit_count: None,
        limit_facts: None,
        server: None,
        key,
        sender: key.map(|_| &sender),
        told_by_host,
        unless_read: None,
        answer_finished_at_ms: None,
    })
}

/// The push of an agent's message a desktop was told of goes once its wait
/// is over, and not at all when a desktop read the message meanwhile (#2968).
#[tokio::test(flavor = "multi_thread")]
async fn a_held_push_goes_after_its_wait_unless_a_desktop_read_it() {
    use super::personal_direct::KeptAt;
    let home = tempfile::tempdir().unwrap();
    let (push, recorded) = RecordedPush::answering(|| Ok(202));
    let service = hosting_on_relay(home.path(), recorded).await;
    messages_on(&service);
    let phone = phone_with_alerts(&service, "aa", PushPreference::All).await;
    let alerting = service.alerting().unwrap();
    for _ in 0..200 {
        let devices = alerting.registry.load().unwrap();
        if devices
            .iter()
            .any(|device| device.device_id == phone && device.registered)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    push.take();
    let wait = Duration::from_millis(500);
    service.notices.hold_phones_for(wait);
    let kept = |conversation: &str| KeptAt {
        organization: dure_team::id::OrgId::new("org-1").unwrap(),
        conversation: dure_team::id::ResourceId::new(conversation).unwrap(),
        seq: 1,
        answers_the_person: false,
        secret: false,
    };
    let (read, unread) = (kept("cnv-read"), kept("cnv-unread"));
    let sender = notice_sender();
    let held = |at: &KeptAt, summary_count| {
        service.notice_to_phones(notices::PhoneNotice {
            id: &at.notice(),
            text: Some("2 new messages in Work"),
            summary_count,
            limit_count: None,
            limit_facts: None,
            server: None,
            key: Some("managed_1"),
            sender: Some(&sender),
            told_by_host: &[],
            unless_read: Some(at),
            answer_finished_at_ms: None,
        })
    };
    let began = std::time::Instant::now();
    assert_eq!(held(&read, None), notices::PhonePart::Queued);
    assert_eq!(held(&unread, Some(2)), notices::PhonePart::Queued);
    service.notices.read_on_desktop(&read.conversation, 1);
    // A computer that would relay either leaves this phone out at once.
    for at in [&read, &unread] {
        let event = format!("notify:{}", at.notice());
        let asked = std::slice::from_ref(&phone);
        assert_eq!(alerting.owner.told_by_now(&event, asked), asked);
    }

    let mut events = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        while events.is_empty() {
            events.extend(push.take().into_iter().filter_map(|sent| sent.event));
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the unread one went out");
    assert!(began.elapsed() >= wait, "it waited");
    tokio::time::sleep(wait).await;
    events.extend(push.take().into_iter().filter_map(|sent| sent.event));
    // Only the paired phone's private read carries the count.
    let answer = service
        .notices
        .store
        .answer(&unread.notice(), &phone, std::time::Instant::now());
    assert_eq!(answer.summary_count, Some(2));
    assert_eq!(
        events[0],
        json!({
            "kind": "message",
            "eventId": format!("notify:{}", unread.notice()),
            "sessionId": "managed_1",
            "notice": unread.notice(),
        })
    );
    let notices: Vec<_> = events.iter().map(|event| &event["notice"]).collect();
    assert_eq!(
        notices,
        [&json!(unread.notice())],
        "the read one is not sent"
    );
}

/// `queued` only when something can send it: a push service, a phone that
/// takes messages, registered with it, and an agent the person did not
/// silence (#1246 S3 PR 7, change 3).
#[tokio::test(flavor = "multi_thread")]
async fn a_notice_is_queued_for_a_phone_only_when_something_can_send_it() {
    use notices::PhonePart::{NotSent, Queued};
    // A backend the CLI started has no push service.
    let unserved = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(unserved.path(), PushService::new(None)).await;
    messages_on(&service);
    assert_eq!(
        to_phones(&service, "n.1", Some("managed_1")),
        NotSent("no_push_service")
    );

    let home = tempfile::tempdir().unwrap();
    let (push, recorded) = RecordedPush::answering(|| Ok(202));
    let service = hosting_on_relay(home.path(), recorded).await;
    assert_eq!(
        to_phones(&service, "n.1", Some("managed_1")),
        NotSent("off"),
        "messages from agents is off until the app says it is on"
    );
    messages_on(&service);
    assert_eq!(
        to_phones(&service, "n.1", Some("managed_1")),
        NotSent("no_phone")
    );
    let approvals_only = phone_with_alerts(&service, "bb", PushPreference::Approvals).await;
    assert_eq!(
        to_phones(&service, "n.1", Some("managed_1")),
        NotSent("no_phone")
    );
    let phone = phone_with_alerts(&service, "aa", PushPreference::All).await;
    let alerting = service.alerting().unwrap();
    for _ in 0..200 {
        let devices = alerting.registry.load().unwrap();
        if devices
            .iter()
            .any(|device| device.device_id == phone && device.registered)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    // A command's notice goes out as the service's own sentence: no agent, and
    // nothing kept for a phone to read.
    push.take();
    assert_eq!(to_phones(&service, "n.0", None), Queued);
    let command = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(sent) = push.take().into_iter().find(|sent| sent.event.is_some()) {
                return sent;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the command's message went out");
    assert_eq!(
        command.event,
        Some(json!({ "kind": "message", "eventId": "notify:n.0" }))
    );
    assert_eq!(
        service
            .notices
            .store
            .answer("n.0", &phone, std::time::Instant::now()),
        dure_hub_protocol::notice::HubNoticeAnswer::gone()
    );
    // A command's notice relayed from a server names no agent either. Its
    // words are kept under that server's name for the phone it is pushed to
    // alone, without what looks like a secret. Taking one out can lengthen
    // them, so they are cut to what a phone's reader takes (#1297).
    let said = format!("{}{}", "password=abcdefgh ".repeat(4), "x".repeat(208));
    let most = dure_hub_protocol::notice::MAX_NOTICE_CODE_POINTS;
    assert_eq!(said.chars().count(), most);
    assert!(dure_team::redact::redact(&said).text.chars().count() > most);
    let relayed = service.notice_to_phones(notices::PhoneNotice {
        id: "n.3",
        text: Some(&said),
        summary_count: None,
        limit_count: None,
        limit_facts: None,
        server: Some("build box"),
        key: None,
        sender: None,
        told_by_host: &[],
        unless_read: None,
        answer_finished_at_ms: None,
    });
    assert_eq!(relayed, Queued);
    let command = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(sent) = push.take().into_iter().find(|sent| sent.event.is_some()) {
                return sent;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the relayed command's message went out");
    assert_eq!(
        command.event,
        Some(json!({ "kind": "message", "eventId": "notify:n.3", "notice": "n.3" }))
    );
    let kept =
        |device: &str| (service.notices.store).answer("n.3", device, std::time::Instant::now());
    let answer = kept(&phone);
    let dure_hub_protocol::notice::NoticeStatus::Found { text, server, key } = &answer.status
    else {
        panic!("{answer:?}");
    };
    assert_eq!(
        (server.as_deref(), key.as_deref()),
        (Some("build box"), None)
    );
    assert!(
        text.starts_with("password=[redacted] ") && !text.contains("abcdefgh"),
        "{text}"
    );
    let frame = dure_hub_protocol::notice::encode(&answer).unwrap();
    assert_eq!(
        dure_hub_protocol::notice::read(&mut frame.as_slice()).unwrap(),
        answer
    );
    assert_eq!(
        kept(&approvals_only),
        dure_hub_protocol::notice::HubNoticeAnswer::gone()
    );
    // The person muted the agent, by its seat.
    alerting.layout.set(SidebarLayout {
        placements: [(
            "managed_1".to_owned(),
            dure_phone_hub::layout::SessionPlacement {
                desktop: "Workspace".into(),
                project: "dure".into(),
                title: "Builder".into(),
                order: 0,
                branch: None,
                presentation: Some(dure_hub_protocol::catalog::SessionPresentation {
                    agent_id: Some("agent-1".into()),
                    notifications_muted: Some(true),
                    ..Default::default()
                }),
            },
        )]
        .into(),
        desktop_order: vec!["Workspace".into()],
        ..SidebarLayout::default()
    });
    assert_eq!(
        to_phones(&service, "n.1", Some("managed_1")),
        NotSent("muted")
    );
    alerting.layout.set(SidebarLayout::default());

    let device = alerting
        .registry
        .load()
        .unwrap()
        .into_iter()
        .find(|device| device.device_id == phone)
        .unwrap();
    let subscription = device.push.clone().unwrap();
    alerting
        .registry
        .note_registration(&phone, &subscription, false)
        .unwrap();
    assert_eq!(
        to_phones(&service, "n.1", Some("managed_1")),
        NotSent("not_registered")
    );
    alerting
        .registry
        .note_registration(&phone, &subscription, true)
        .unwrap();
    push.take();

    assert_eq!(to_phones(&service, "n.2", Some("managed_1")), Queued);
    let sent = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let sent: Vec<Sent> = push.take();
            if let Some(sent) = sent.into_iter().find(|sent| sent.event.is_some()) {
                return sent;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the message went out");
    // Identifiers only: the text stays here, for the phone to read.
    assert_eq!(sent.to, "aa".repeat(32));
    assert_eq!(
        sent.event,
        Some(json!({
            "kind": "message",
            "eventId": "notify:n.2",
            "sessionId": "managed_1",
            "notice": "n.2",
        }))
    );
    // Only the phone it was pushed to reads it; one whose alerts take no
    // messages is told it is gone.
    assert_eq!(
        service
            .notices
            .store
            .answer("n.2", &approvals_only, std::time::Instant::now()),
        dure_hub_protocol::notice::HubNoticeAnswer::gone()
    );
    assert_eq!(
        service
            .notices
            .store
            .answer("n.2", &phone, std::time::Instant::now()),
        dure_hub_protocol::notice::HubNoticeAnswer::found(
            "canary-phone-7d2e".into(),
            None,
            "managed_1".into()
        )
    );
    for file in files_under(home.path()) {
        let bytes = std::fs::read(&file).unwrap_or_default();
        assert!(
            !bytes
                .windows(b"canary-phone-7d2e".len())
                .any(|window| window == b"canary-phone-7d2e"),
            "{}",
            file.display()
        );
    }
}

/// Every file under `root`.
fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files
}

/// A backend that takes notices says so in its status, and only then.
#[tokio::test]
async fn the_status_lists_notices_only_while_they_are_on() {
    for on in [false, true] {
        let dure_home = tempfile::tempdir().unwrap();
        let mut service = unhosted(dure_home.path(), PushService::new(None));
        service.notices = notices::Notices::new(dure_home.path(), on);
        service.host(Weak::new()).await.unwrap();
        let status = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
        let listed = status["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|feature| feature == notices::FEATURE);
        assert_eq!(listed, on);
        assert_eq!(
            status["features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|feature| feature == dure_hub_protocol::notice::LIMIT_COUNT_FEATURE),
            on
        );
        assert_eq!(
            status["features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|feature| feature == dure_hub_protocol::notice::LIMIT_FACTS_FEATURE),
            on
        );
    }
}

impl PhoneHubService {
    /// Pair a phone and read the next message push and the notice it names.
    pub(crate) async fn message_reader(
        &mut self,
    ) -> impl AsyncFn() -> (Value, dure_hub_protocol::notice::HubNoticeAnswer) + use<> {
        let (push, recorded) = RecordedPush::answering(|| Ok(202));
        self.push = Arc::new(recorded);
        self.host(Weak::new()).await.unwrap();
        turn_on(self, &relay()).await;
        messages_on(self);
        let phone = phone_with_alerts(self, "aa", PushPreference::All).await;
        until("registered for push", async || {
            self.alerting()
                .unwrap()
                .registry
                .load()
                .unwrap()
                .iter()
                .any(|device| device.device_id == phone && device.registered)
        })
        .await;
        let store = Arc::clone(&self.notices.store);
        async move || {
            let mut message = None;
            until("message push", async || {
                message = push.take().into_iter().find_map(|sent| sent.event);
                message.is_some()
            })
            .await;
            let event = message.unwrap();
            let notice = event["notice"].as_str().unwrap();
            let answer = store.answer(notice, &phone, std::time::Instant::now());
            (event, answer)
        }
    }
}
