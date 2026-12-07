use super::*;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::push::{
    ApnsEnvironment, PushLanguage, PushPreference, PushSubscription, PushSubscriptionResult,
};
use dure_phone_hub::push::{PushHttp, SignedRequest, Unreachable};
use dure_phone_hub::test_phone;
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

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
        roots: dure_provider_profile::transcript::ProviderStateRoots::resolve(
            Path::new("/nonexistent-home"),
            None,
            None,
        ),
        home: None,
    }
}

/// A real relay on loopback.
fn relay() -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    let relay = Arc::new(dure_relay::Relay::new());
    std::thread::spawn(move || dure_relay::serve(&listener, &relay));
    endpoint
}

/// This service, holding the host lock, as `host_when_active` leaves it.
async fn hosting(dure_home: &Path) -> PhoneHubService {
    hosting_with(dure_home, PushService::new(None)).await
}

async fn hosting_with(dure_home: &Path, push: PushService) -> PhoneHubService {
    let service = PhoneHubService::new(dure_home, toolchain(dure_home), nowhere(), push);
    service.host().await.unwrap();
    service
}

async fn ask(service: &PhoneHubService, operation: &str, body: Value) -> Value {
    service
        .dispatch(operation, &body)
        .await
        .unwrap_or_else(|error| panic!("{operation}: {}", error.code))
}

async fn wait_registered(service: &PhoneHubService) -> Value {
    for _ in 0..200 {
        let status = ask(service, STATUS, json!({ "schemaVersion": 1 })).await;
        if status["relay"]["registered"] == true {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the hub never registered with the relay");
}

#[tokio::test]
async fn a_backend_that_does_not_host_answers_nothing() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = PhoneHubService::new(
        dure_home.path(),
        toolchain(dure_home.path()),
        nowhere(),
        PushService::new(None),
    );

    for (operation, body) in [(STATUS, json!({ "schemaVersion": 1 })), (ALERT, done("1"))] {
        let refused = service.dispatch(operation, &body).await.unwrap_err();
        assert_eq!(refused.code, "phone_hub_not_hosted");
    }
}

/// Turning the hub on with no identity anywhere mints one, registers with
/// the relay, and pairs, lists and revokes phones as their one writer.
#[tokio::test]
async fn turning_the_hub_on_registers_and_pairs_phones() {
    let dure_home = tempfile::tempdir().unwrap();
    let relay = relay();
    let service = hosting(dure_home.path()).await;
    let status = ask(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    assert_eq!(status["features"], json!(["host.v1"]));
    assert_eq!(status["home"], "absent");

    ask(
        &service,
        ENABLE,
        json!({ "schemaVersion": 1, "relayEndpoint": relay, "ownerChannel": "stable" }),
    )
    .await;
    let status = wait_registered(&service).await;
    assert_eq!(status["home"], "hosted");
    assert_eq!(status["devices"], 0);

    let paired = ask(
        &service,
        PAIR,
        json!({ "schemaVersion": 1, "label": "phone" }),
    )
    .await;
    assert_eq!(paired["serverId"], status["serverId"]);
    assert_eq!(paired["fingerprint"], status["fingerprint"]);
    assert_eq!(paired["relayEndpoint"], relay);
    let devices = ask(&service, DEVICES, json!({ "schemaVersion": 1 })).await;
    assert_eq!(devices["devices"][0]["device_id"], paired["deviceId"]);

    let revoked = ask(
        &service,
        REVOKE,
        json!({ "schemaVersion": 1, "deviceId": paired["deviceId"] }),
    )
    .await;
    assert_eq!(revoked["revoked"], true);

    let off = ask(&service, DISABLE, json!({ "schemaVersion": 1 })).await;
    assert_eq!(off["relay"]["running"], false);
    service.shutdown().await;
}

/// A replacement backend waits for the host lock, which the first lets go
/// only after its relay link has stopped and been joined. It then restores
/// the relay from the home's record and takes the route.
#[tokio::test]
async fn a_replacement_takes_the_relay_route_when_the_first_lets_go() {
    let dure_home = tempfile::tempdir().unwrap();
    let relay = relay();
    let first = hosting(dure_home.path()).await;
    ask(
        &first,
        ENABLE,
        json!({ "schemaVersion": 1, "relayEndpoint": relay, "ownerChannel": "stable" }),
    )
    .await;
    let registered = wait_registered(&first).await;

    let next = tokio::spawn({
        let dure_home = dure_home.path().to_path_buf();
        async move { hosting(&dure_home).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !next.is_finished(),
        "two backends hosted one identity at once"
    );

    first.shutdown().await;
    let next = tokio::time::timeout(Duration::from_secs(10), next)
        .await
        .expect("the replacement never got the host lock")
        .unwrap();
    let status = wait_registered(&next).await;
    assert_eq!(status["serverId"], registered["serverId"]);
    assert_eq!(status["fingerprint"], registered["fingerprint"]);
    next.shutdown().await;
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
            PushService::reached_through(Some("https://push.invalid/v1/".into()), recorded.clone());
        (recorded, service)
    }

    /// What was sent since the last time this was asked.
    fn take(&self) -> Vec<Sent> {
        std::mem::take(&mut self.sent.lock().unwrap())
    }
}

impl PushHttp for RecordedPush {
    fn post(&self, _: &reqwest::Url, request: &SignedRequest) -> Result<u16, Unreachable> {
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
        if registering { Ok(200) } else { (self.send)() }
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
    relay: &str,
    alerts_to: &str,
    preference: PushPreference,
) -> String {
    let paired = ask(
        service,
        PAIR,
        json!({ "schemaVersion": 1, "label": "phone" }),
    )
    .await;
    let field = |name: &str| paired[name].as_str().unwrap().to_string();
    let (relay, server, fingerprint, token) = (
        relay.to_string(),
        field("serverId"),
        field("fingerprint"),
        field("token"),
    );
    let alerts_to = alerts_to.repeat(32);
    let saved = tokio::task::spawn_blocking(move || {
        let subscription = PushSubscription {
            token: alerts_to.try_into().unwrap(),
            environment: ApnsEnvironment::Sandbox,
            preference,
            language: PushLanguage::En,
        };
        let request = HubRequest::UpdatePushSubscriptionV1 {
            subscription: Some(subscription),
        };
        let (_, mut stream) =
            test_phone::ask(&relay, &server, &fingerprint, &token, request).unwrap();
        test_phone::answer::<PushSubscriptionResult>(&mut stream).unwrap()
    })
    .await
    .unwrap();
    assert_eq!(saved, PushSubscriptionResult::Saved);
    field("deviceId")
}

async fn hosting_on_relay(dure_home: &Path, push: PushService) -> (PhoneHubService, String) {
    let relay = relay();
    let service = hosting_with(dure_home, push).await;
    ask(
        &service,
        ENABLE,
        json!({ "schemaVersion": 1, "relayEndpoint": relay, "ownerChannel": "stable" }),
    )
    .await;
    wait_registered(&service).await;
    (service, relay)
}

/// With no app, a phone turns its alerts on through the relay and this
/// backend sends them: to the phones that accept the kind, until the phone is
/// revoked.
#[tokio::test(flavor = "multi_thread")]
async fn alerts_reach_the_phones_that_accept_them_until_they_are_revoked() {
    let dure_home = tempfile::tempdir().unwrap();
    let (push, service) = RecordedPush::answering(|| Ok(202));
    let (service, relay) = hosting_on_relay(dure_home.path(), service).await;
    let phone = phone_with_alerts(&service, &relay, "aa", PushPreference::All).await;
    phone_with_alerts(&service, &relay, "bb", PushPreference::Approvals).await;
    let registered = ["aa", "bb"].map(|to| Sent {
        to: to.repeat(32),
        event: None,
    });
    assert_eq!(push.take(), registered, "each phone was registered once");

    ask(&service, ALERT, done("1")).await;
    assert_eq!(push.take(), [alerted("aa", "1")]);

    ask(
        &service,
        REVOKE,
        json!({ "schemaVersion": 1, "deviceId": phone }),
    )
    .await;
    ask(&service, ALERT, done("2")).await;
    assert_eq!(push.take(), []);
    service.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subscription_the_push_service_retires_is_not_sent_to_again() {
    let dure_home = tempfile::tempdir().unwrap();
    let (push, service) = RecordedPush::answering(|| Ok(410));
    let (service, relay) = hosting_on_relay(dure_home.path(), service).await;
    phone_with_alerts(&service, &relay, "aa", PushPreference::All).await;
    push.take();

    ask(&service, ALERT, done("1")).await;
    assert_eq!(push.take().len(), 1);
    ask(&service, ALERT, done("2")).await;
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
    let (service, relay) = hosting_on_relay(dure_home.path(), service).await;
    phone_with_alerts(&service, &relay, "aa", PushPreference::All).await;
    push.take();

    for failing in [Ok(429), Ok(403), Ok(500), Ok(503), Err(Unreachable)] {
        *answer.lock().unwrap() = failing;
        let failed = service.dispatch(ALERT, &done("1")).await.unwrap_err();
        assert!(
            failed.code.starts_with("phone_hub_alert_failed"),
            "{failing:?}: {}",
            failed.code
        );
        assert_eq!(push.take(), [alerted("aa", "1")], "{failing:?}");
        *answer.lock().unwrap() = Ok(202);
        ask(&service, ALERT, done("2")).await;
        assert_eq!(push.take(), [alerted("aa", "2")], "after {failing:?}");
    }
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
    let (service, relay) = hosting_on_relay(dure_home.path(), service).await;
    phone_with_alerts(&service, &relay, "aa", PushPreference::All).await;
    let revoked = phone_with_alerts(&service, &relay, "bb", PushPreference::All).await;
    push.take();
    let service = Arc::new(service);

    let alert = tokio::spawn({
        let service = Arc::clone(&service);
        async move { ask(&service, ALERT, done("1")).await }
    });
    tokio::task::spawn_blocking(move || sending.recv_timeout(Duration::from_secs(10)).unwrap())
        .await
        .unwrap();
    ask(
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
    let (service, relay) = hosting_on_relay(dure_home.path(), service).await;
    phone_with_alerts(&service, &relay, "aa", PushPreference::All).await;
    let service = Arc::new(service);

    let alert = tokio::spawn({
        let service = Arc::clone(&service);
        async move { ask(&service, ALERT, done("1")).await }
    });
    tokio::task::spawn_blocking(move || sending.recv_timeout(Duration::from_secs(10)).unwrap())
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(5),
        ask(&service, STATUS, json!({ "schemaVersion": 1 })),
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
    let (service, relay) = hosting_on_relay(dure_home.path(), service).await;
    phone_with_alerts(&service, &relay, "aa", PushPreference::All).await;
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
    let (original, relay) = hosting_on_relay(dure_home.path(), service).await;
    phone_with_alerts(&original, &relay, "aa", PushPreference::All).await;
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
    let off = ask(&service, DISABLE, json!({ "schemaVersion": 1 })).await;
    assert_eq!(off["home"], "copied");
    let refused = service.dispatch(ALERT, &done("2")).await.unwrap_err();
    assert_eq!(refused.code, "phone_hub_home_copied");
    service.shutdown().await;
    let service = {
        let (_, unused) = RecordedPush::answering(|| Ok(202));
        hosting_with(copy.path(), unused).await
    };
    let refused = service.dispatch(ALERT, &done("3")).await.unwrap_err();
    assert_eq!(refused.code, "phone_hub_home_copied");
    assert_eq!(push.take(), []);
    service.shutdown().await;
}
