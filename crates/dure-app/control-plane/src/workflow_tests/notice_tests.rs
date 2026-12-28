//! `dure notify` through the backend's socket (#1246 S3 PR 7c): a backend
//! that hosts no hub admits, feeds and takes receipts; the sender is what the
//! backend resolves; a relayed notice is checked, charged to its server and
//! told to no app.
use super::native_session_lookup_tests::{seed_agent, seed_native_owner};
use super::*;
use crate::phone_hub::notices::{self, Notices};
use std::path::{Path, PathBuf};

const CANARY: &str = "canary-notice-41c9";
const LEAD: &str = "lead-agent";
const LEAD_SESSION: &str = "lead-session";
const WORKSPACE: &str = "lead-workspace";

/// A backend whose notices are on, as every build's are.
async fn backend() -> (TempDir, Arc<ServiceState>) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.phone_hub.notices = Notices::new(root.path(), true);
    // A notice waits for its receipts in one request slot while the receipts
    // come in others, as on a running backend.
    state.request_slots = Arc::new(Semaphore::new(crate::MAX_ACTIVE_REQUESTS));
    (root, Arc::new(state))
}

async fn notify(state: &Arc<ServiceState>, body: Value) -> Value {
    request_over_test_connection(Arc::clone(state), notices::NOTIFY, "phone_hub.v1", body).await
}

fn text(text: &str) -> Value {
    json!({ "schemaVersion": 1, "text": text })
}

fn claimed(claim: Value) -> Value {
    json!({ "schemaVersion": 1, "text": CANARY, "sender": claim })
}

fn relayed(server: &str, notice: &str, key: Option<&str>) -> Value {
    let mut origin = json!({ "server": server, "notice": notice });
    if let Some(key) = key {
        origin["key"] = json!(key);
    }
    json!({ "schemaVersion": 1, "text": CANARY, "origin": origin })
}

fn error_code(response: &Value) -> &str {
    response["error"]["code"].as_str().unwrap_or_default()
}

/// Every file under `root`, read whole.
fn every_file(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                files.push((path, bytes));
            }
        }
    }
    files
}

#[tokio::test]
async fn off_the_notices_answer_as_a_backend_from_before_them() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let mut state = state;
    make_fixture_mutation_authority(&mut state);
    state.phone_hub.notices = Notices::new(Path::new("/nonexistent"), false);
    let state = Arc::new(state);
    for (operation, body) in [
        (notices::NOTIFY, text("hi")),
        (
            notices::RECEIPT,
            json!({ "schemaVersion": 1, "notice": "n.1", "subscriber": "s.1",
                    "desktop": { "status": "shown" } }),
        ),
        (notices::SUBSCRIBE_OPERATION, json!({ "schemaVersion": 1 })),
    ] {
        let response =
            request_over_test_connection(Arc::clone(&state), operation, "phone_hub.v1", body).await;
        assert_eq!(
            error_code(&response),
            "backend_operation_unsupported",
            "{operation}"
        );
    }
}

/// A backend that hosts no hub, such as a server's: the notice is admitted,
/// told to the subscribed app, answered by its receipt, and nothing of it is
/// written but the day's count.
#[tokio::test(flavor = "multi_thread")]
async fn a_backend_with_no_hub_home_admits_feeds_and_takes_receipts() {
    let (root, state) = backend().await;
    let (subscriber, mut events) = state.phone_hub.notices.join().unwrap();
    let reader = tokio::spawn({
        let state = Arc::clone(&state);
        async move {
            let event = events.recv().await.unwrap();
            let receipt = json!({
                "schemaVersion": 1,
                "notice": event.id,
                "subscriber": subscriber,
                "desktop": { "status": "shown" },
            });
            let answered =
                request_over_test_connection(state, notices::RECEIPT, "phone_hub.v1", receipt)
                    .await;
            ((event.id, event.text), answered)
        }
    });
    let answer = notify(&state, text(CANARY)).await;
    let ((id, said), receipt) = reader.await.unwrap();
    assert_eq!(said, CANARY);
    assert_eq!(
        receipt["result"],
        json!({ "schemaVersion": 1 }),
        "{receipt}"
    );
    let result = &answer["result"];
    assert_eq!(result["status"], "delivered", "{answer}");
    assert_eq!(result["notice"], id);
    assert_eq!(result["agent"], Value::Null);
    assert_eq!(result["desktop"], json!({ "status": "shown" }));
    // No hub here, so no phone, a command's notice as an agent's.
    assert_eq!(
        result["phone"],
        json!({ "status": "not_sent", "reason": "no_phone" })
    );

    // No app: the desktop part says so at once.
    let alone = notify(&state, text("second")).await;
    assert_eq!(alone["result"]["status"], "not_delivered");
    assert_eq!(
        alone["result"]["desktop"],
        json!({ "status": "not_sent", "reason": "no_app" })
    );

    let notice_id = id.as_bytes();
    for (path, bytes) in every_file(root.path()) {
        let holds = |needle: &[u8]| bytes.windows(needle.len()).any(|window| window == needle);
        assert!(!holds(CANARY.as_bytes()), "{}", path.display());
        assert!(!holds(notice_id), "{}", path.display());
    }
    let day = std::fs::read_to_string(root.path().join(notices::DAY_FILE)).unwrap();
    assert!(day.contains("\"count\":2"), "{day}");
}

#[tokio::test]
async fn a_text_or_request_the_rules_refuse_is_invalid() {
    let (_root, state) = backend().await;
    for (body, reason) in [
        (text("a\u{200B}b"), "format_character"),
        (text("a\tb"), "control_character"),
        (text(""), "empty"),
        (text(&"x".repeat(281)), "too_long"),
        (text(&"한".repeat(400)), "too_long"),
        (
            json!({ "schemaVersion": 1, "text": "hi", "sender": { "agentId": LEAD },
                    "origin": { "server": "box", "notice": "n.1" } }),
            "request",
        ),
        (json!({ "schemaVersion": 2, "text": "hi" }), "request"),
        (
            json!({ "schemaVersion": 1, "text": "hi", "extra": 1 }),
            "request",
        ),
        (relayed("two\nlines", "n.1", None), "control_character"),
        (relayed("box\u{202E}", "n.1", None), "format_character"),
        (relayed(&"s".repeat(65), "n.1", None), "too_long"),
        (relayed("box", "n 1", None), "origin"),
        // A group count belongs to an agent's notice: a command's has none.
        (
            json!({ "schemaVersion": 1, "text": "2 agents stopped. Studio is at its usage limit.",
                    "origin": { "server": "box", "notice": "n.1", "limitCount": 2 } }),
            "origin",
        ),
        // Only an agent's notice, which is kept, asks (#2843).
        (
            json!({ "schemaVersion": 1, "text": "hi", "origin": { "server": "box", "notice": "n.1" },
                    "ask": { "response": { "kind": "fields", "fields": [{ "id": "1", "label": "Day" }] } } }),
            "ask",
        ),
    ] {
        let response = notify(&state, body.clone()).await;
        assert_eq!(error_code(&response), "phone_hub_notice_invalid", "{body}");
        assert_eq!(response["error"]["details"]["reason"], reason, "{body}");
    }
}

/// The sender is what this backend resolves from the claim. A claimed agent it
/// does not bind, or a session no binding names, sends as a command.
#[tokio::test]
async fn the_sender_is_the_agent_this_backend_binds() {
    let session = |id: &str| json!({ "sessionId": id, "workspaceId": WORKSPACE });
    let bound = [
        (json!({ "agentId": LEAD }), Some(LEAD)),
        (json!({ "session": session(LEAD_SESSION) }), Some(LEAD)),
        (
            json!({ "agentId": LEAD, "session": session("other-session") }),
            Some(LEAD),
        ),
    ];
    let unbound = [
        (json!({ "agentId": "nobody-here" }), None),
        (json!({ "agentId": "unbound-agent" }), None),
        (json!({ "session": session("no-such-session") }), None),
    ];
    // A backend for each half: the six together are more than a computer
    // alerts at once for notices that ask nothing.
    for claims in [bound, unbound] {
        let (_root, state) = backend().await;
        seed_native_owner(&state, LEAD, LEAD_SESSION, WORKSPACE).await;
        seed_native_owner(&state, "other-agent", "other-session", WORKSPACE).await;
        seed_agent(&state, "unbound-agent").await;
        for (claim, agent) in claims {
            let answer = notify(&state, claimed(claim.clone())).await;
            let result = &answer["result"];
            match agent {
                Some(agent) => {
                    assert_eq!(result["agent"]["id"], agent, "{claim}");
                    assert_eq!(result["agent"]["name"], agent, "{claim}");
                }
                None => assert_eq!(result["agent"], Value::Null, "{claim}"),
            }
            // No hub here: no notice reaches a phone, an agent's or a command's.
            assert_eq!(result["phone"]["reason"], "no_phone", "{claim}");
        }
    }
    let (_root, state) = backend().await;
    let refused = notify(
        &state,
        claimed(json!({ "session": { "sessionId": "x y" } })),
    )
    .await;
    assert_eq!(error_code(&refused), "phone_hub_notice_invalid");
}

/// A relayed notice a phone would take is told to no app, charged to its
/// server once, and may not name an agent of this backend.
#[tokio::test]
async fn a_relayed_notice_is_checked_charged_to_its_server_and_told_to_no_app() {
    let (_root, state) = backend().await;
    state.phone_hub.notices.let_a_phone_take_relays();
    seed_native_owner(&state, LEAD, LEAD_SESSION, WORKSPACE).await;
    let (_subscriber, mut events) = state.phone_hub.notices.join().unwrap();
    let first = notify(
        &state,
        relayed("build box", "n.remote-1", Some("managed_r1")),
    )
    .await;
    let result = &first["result"];
    assert_eq!(
        result["desktop"],
        json!({ "status": "not_sent", "reason": "relayed" })
    );
    assert_eq!(result["agent"], Value::Null);
    // The same notice again is answered as the first, and charges nothing:
    // the server's budget of three at once still holds two.
    let again = notify(
        &state,
        relayed("build box", "n.remote-1", Some("managed_r1")),
    )
    .await;
    assert_eq!(again["result"], first["result"]);
    for id in 2..=3 {
        let answer = notify(
            &state,
            relayed("build box", &format!("n.remote-{id}"), Some("managed_r1")),
        )
        .await;
        assert_ne!(answer["result"]["status"], "rate_limited", "{id}");
    }
    let fourth = notify(
        &state,
        relayed("build box", "n.remote-4", Some("managed_r1")),
    )
    .await;
    assert_eq!(fourth["result"]["status"], "rate_limited");
    // Another server has a budget of its own, and its agent's notice is its
    // own too: one with the same id is not the first server's, and is sent.
    let other = notify(
        &state,
        relayed("other box", "n.remote-1", Some("managed_r1")),
    )
    .await;
    assert_ne!(other["result"]["status"], "rate_limited");
    assert!(other["result"]["notice"].is_string(), "{other}");
    assert_ne!(other["result"]["notice"], first["result"]["notice"]);
    // A command's notice names no agent of its server. It is relayed all the
    // same, within that server's budget and told to no app (#1297).
    let command = notify(&state, relayed("build box", "n.remote-5", None)).await;
    assert_eq!(command["result"]["status"], "rate_limited");
    let command = notify(&state, relayed("third box", "n.remote-5", None)).await;
    assert_ne!(command["result"]["status"], "rate_limited", "{command}");
    assert!(command["result"]["notice"].is_string(), "{command}");
    assert_eq!(
        command["result"]["desktop"],
        json!({ "status": "not_sent", "reason": "relayed" })
    );
    assert!(
        events.try_recv().is_err(),
        "no app is told a relayed notice"
    );

    for own in [LEAD, LEAD_SESSION] {
        let refused = notify(&state, relayed("other box", "n.own", Some(own))).await;
        assert_eq!(
            error_code(&refused),
            "phone_hub_notice_origin_refused",
            "{own}"
        );
    }
}

/// A command's relayed notice is one notice under whatever names an app
/// hands it on: a server saved under two is sent and charged once. This
/// computer's own command's notice, handed back by an app that follows this
/// computer as a server too, reaches no phone again (#1297).
#[tokio::test]
async fn a_commands_relayed_notice_is_sent_and_charged_once_under_any_name() {
    let (root, state) = backend().await;
    state.phone_hub.notices.let_a_phone_take_relays();
    let day = || std::fs::read_to_string(root.path().join(notices::DAY_FILE)).unwrap();
    let first = notify(&state, relayed("build box", "n.remote-1", None)).await;
    assert!(first["result"]["notice"].is_string(), "{first}");
    let copy = notify(&state, relayed("the same box", "n.remote-1", None)).await;
    assert_eq!(copy["result"], first["result"]);
    assert!(day().contains("\"count\":1"), "{}", day());

    let own = notify(&state, text("from this computer")).await;
    let id = own["result"]["notice"].as_str().expect("its own notice");
    let back = notify(&state, relayed("this computer", id, None)).await;
    assert_eq!(
        back["result"]["phone"],
        json!({ "status": "not_sent", "reason": "told_by_host" })
    );
    assert!(back["result"].get("notice").is_none(), "nothing was minted");
    assert!(day().contains("\"count\":2"), "{}", day());
}

/// This computer's own command's notice is claimed before its alert goes
/// out. An app that follows this computer as a server too is told it on that
/// feed as well, and may hand it back while the notify still waits for the
/// app's receipt: that copy reaches no phone either (#1297).
#[tokio::test(flavor = "multi_thread")]
async fn an_own_notice_handed_back_before_its_receipt_reaches_no_phone() {
    let (_root, state) = backend().await;
    state.phone_hub.notices.let_a_phone_take_relays();
    let (subscriber, mut events) = state.phone_hub.notices.join().unwrap();
    let own = tokio::spawn({
        let state = Arc::clone(&state);
        async move { notify(&state, text("from this computer")).await }
    });
    let event = events.recv().await.expect("the app is told the notice");
    let back = notify(&state, relayed("this computer", &event.id, None)).await;
    assert_eq!(
        back["result"]["phone"],
        json!({ "status": "not_sent", "reason": "told_by_host" })
    );
    assert!(back["result"].get("notice").is_none(), "nothing was minted");
    // The notify was still waiting for this app.
    receipt(&state, &event.id, &subscriber).await;
    assert_eq!(
        own.await.unwrap()["result"]["desktop"],
        json!({ "status": "shown" })
    );
}

/// A push service that takes every request, and keeps each alert it is sent.
#[derive(Default)]
#[cfg(unix)]
struct TakingPush(std::sync::Mutex<Vec<Value>>);

#[cfg(unix)]
impl dure_phone_hub::push::PushHttp for TakingPush {
    fn post(
        &self,
        _: &reqwest::Url,
        request: &dure_phone_hub::push::SignedRequest,
    ) -> Result<dure_phone_hub::push::Answer, dure_phone_hub::push::Unreachable> {
        use base64::Engine as _;
        let request = serde_json::to_value(request).unwrap();
        let message = base64::engine::general_purpose::STANDARD
            .decode(request["message"].as_str().unwrap())
            .unwrap();
        let message: Value = serde_json::from_slice(&message).unwrap();
        if message["event"].is_null() {
            return Ok(dure_phone_hub::push::Answer::from(200));
        }
        self.0.lock().unwrap().push(message["event"].clone());
        Ok(dure_phone_hub::push::Answer::from(202))
    }
}

/// An app's screen that answers nothing: it only says the person's choices.
#[cfg(unix)]
pub(super) struct QuietScreen;

#[cfg(unix)]
impl dure_phone_hub::screen_link::screen::Answers for QuietScreen {
    fn serves(&self) -> Vec<String> {
        Vec::new()
    }

    fn answer(&self, _: &str, _: std::os::unix::net::UnixStream) {}

    fn remote_rows(&self, _: &str, _: Duration) -> Result<dure_phone_hub::host::ListedBox, String> {
        Err("it reaches nothing".into())
    }

    fn terminal_widths(&self, _: dure_phone_hub::terminal_width::Snapshot) {}
}

/// A command's relayed notice reaches a registered phone through
/// `phone_hub.notify` and the route every notice takes, with no test's word
/// for it: its push names the notice and no agent, and the phone that asks
/// its computer by that id reads the words under the server's name (#1297).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_commands_relayed_notice_reaches_a_registered_phone() {
    use crate::phone_hub::test_support::{Phone, attach_as, relay, turn_on};
    use dure_hub_protocol::hello::HubRequest;
    use dure_hub_protocol::notice::HubNoticeAnswer;
    use dure_hub_protocol::push::{
        ApnsEnvironment, PushLanguage, PushPreference, PushSubscription, PushSubscriptionResult,
    };
    use dure_phone_hub::push::PushService;

    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let pushes = Arc::new(TakingPush::default());
    let endpoint = Some("https://push.invalid/".into());
    state.phone_hub = crate::phone_hub::PhoneHubService::new(
        root.path(),
        state.hmux_identity.clone(),
        no_transcripts(),
        PushService::reached_through(endpoint, pushes.clone()),
        ensure_backend_root(root.path()).unwrap(),
        &state.descriptor.generation,
    );
    state.phone_hub.notices = Notices::new(root.path(), true);
    state.request_slots = Arc::new(Semaphore::new(crate::MAX_ACTIVE_REQUESTS));
    let state = Arc::new(state);
    let hub = &state.phone_hub;
    hub.host(Arc::downgrade(&state)).await.unwrap();
    turn_on(hub, &relay()).await;
    // Messages from agents is on, as the app's screen says it.
    let screen = attach_as(hub, "stable", Arc::new(QuietScreen))
        .await
        .expect("the app's screen");
    screen.publish_alert_rules(dure_phone_hub::alerts::AlertRules {
        agent_messages: true,
    });
    let phone = Phone::pair(hub).await;
    let saved: PushSubscriptionResult = phone
        .ask(HubRequest::UpdatePushSubscriptionV1 {
            subscription: Some(PushSubscription {
                token: "aa".repeat(32).try_into().unwrap(),
                environment: ApnsEnvironment::Sandbox,
                preference: PushPreference::All,
                language: PushLanguage::En,
            }),
        })
        .await;
    assert_eq!(saved, PushSubscriptionResult::Saved);

    // Until the hub has the screen's choice and the push service has taken
    // the phone, no phone would take the relay, and asking costs nothing.
    // Then it is sent.
    let soon = Duration::from_secs(20);
    let sent = tokio::time::timeout(soon, async {
        loop {
            let answer = notify(&state, relayed("build box", "n.remote-1", None)).await;
            if answer["result"]["phone"]["status"] == "queued" {
                return answer;
            }
            let reason = answer["result"]["phone"]["reason"].as_str();
            assert!(matches!(reason, Some("off" | "not_registered")), "{answer}");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the relay reached the phone");
    let id = sent["result"]["notice"].as_str().expect("its id here");
    let pushed = tokio::time::timeout(soon, async {
        loop {
            let pushed = std::mem::take(&mut *pushes.0.lock().unwrap());
            if !pushed.is_empty() {
                return pushed;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the relayed command's message went out");
    assert_eq!(
        pushed,
        [json!({ "kind": "message", "eventId": format!("notify:{id}"), "notice": id })]
    );
    let asked = HubRequest::NoticeV1 { notice: id.into() };
    let read = tokio::task::spawn_blocking(move || {
        dure_hub_protocol::notice::read(&mut phone.connect(asked)).unwrap()
    });
    assert_eq!(
        read.await.unwrap(),
        HubNoticeAnswer::from_server_command(CANARY.into(), "build box".into())
    );
    let day = std::fs::read_to_string(root.path().join(notices::DAY_FILE)).unwrap();
    assert!(day.contains("\"count\":1"), "{day}");
}

/// Relays from servers stop at 70 of the day's 100 notices, an agent's and
/// a command's alike, and this computer's own command still goes (#1297).
#[tokio::test]
async fn relays_stop_at_their_share_of_the_day_and_this_computers_own_go_on() {
    let (root, state) = backend().await;
    state.phone_hub.notices.let_a_phone_take_relays();
    let relays = notices::DAY_LIMIT - notices::Reserve::FOR_THIS_COMPUTER.day;
    super::kept_notice_tests::put_day_count(root.path(), relays - 1);
    let last = notify(&state, relayed("build box", "n.remote-1", None)).await;
    assert!(last["result"]["notice"].is_string(), "{last}");
    for (server, key) in [("build box", None), ("other box", Some("managed_r1"))] {
        let held = notify(&state, relayed(server, "n.remote-2", key)).await;
        assert_eq!(held["result"]["status"], "rate_limited", "{held}");
    }
    let own = notify(&state, text("from this computer")).await;
    assert!(own["result"]["notice"].is_string(), "{own}");
}

/// A relay no phone would take spends nothing of this computer's: however
/// many a server sends, this computer's own notices still get through, and
/// only they are counted for the day (the lead's gate on #2140).
#[tokio::test]
async fn relays_no_phone_would_take_cost_this_computer_nothing() {
    let (root, state) = backend().await;
    // More than the hub's pace and the server's budget let through at once.
    for id in 0..12 {
        let answer = notify(
            &state,
            relayed("build box", &format!("n.remote-{id}"), Some("managed_r1")),
        )
        .await;
        let result = &answer["result"];
        assert_eq!(result["status"], "not_delivered", "{answer}");
        assert_eq!(
            result["phone"],
            json!({ "status": "not_sent", "reason": "no_phone" })
        );
        assert_eq!(
            result["desktop"],
            json!({ "status": "not_sent", "reason": "relayed" })
        );
        assert!(result.get("notice").is_none(), "nothing was minted");
    }
    let local = notify(&state, text("from this computer")).await;
    assert_ne!(local["result"]["status"], "rate_limited", "{local}");
    assert!(local["result"]["notice"].is_string(), "{local}");
    let day = std::fs::read_to_string(root.path().join(notices::DAY_FILE)).unwrap();
    assert!(day.contains("\"count\":1"), "{day}");
}

/// Gives `agent` a runtime selection, as a Run or a managed launch does.
async fn select_runtime(state: &ServiceState, agent: &str, profile: AgentInteractionProfileV1) {
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: AgentIdV1::new(agent).unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            interaction_profile: profile,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
}

/// The key the phone lists the sender under: the bound session in a
/// terminal, the agent's id on chat. An agent the backend manages but binds
/// to nothing now sends as a command.
#[tokio::test]
async fn the_sender_is_keyed_as_the_phone_lists_it() {
    let (_root, state) = backend().await;
    seed_native_owner(&state, LEAD, LEAD_SESSION, WORKSPACE).await;
    select_runtime(&state, LEAD, AgentInteractionProfileV1::NativeCli).await;
    seed_agent(&state, "chat-agent").await;
    select_runtime(
        &state,
        "chat-agent",
        AgentInteractionProfileV1::StructuredProtocol,
    )
    .await;
    seed_agent(&state, "unbound-agent").await;
    select_runtime(
        &state,
        "unbound-agent",
        AgentInteractionProfileV1::NativeCli,
    )
    .await;
    for (agent, key) in [
        (LEAD, Some(LEAD_SESSION)),
        ("chat-agent", Some("chat-agent")),
        ("unbound-agent", None),
    ] {
        let (subscriber, mut events) = state.phone_hub.notices.join().unwrap();
        let sent = tokio::spawn({
            let state = Arc::clone(&state);
            async move { notify(&state, claimed(json!({ "agentId": agent }))).await }
        });
        let event = events.recv().await.unwrap();
        state.phone_hub.notices.leave(&subscriber);
        assert_eq!(
            event.sender.as_ref().map(|sender| sender.key.as_str()),
            key,
            "{agent}"
        );
        let answer = sent.await.unwrap();
        let named = answer["result"]["agent"]["id"].as_str();
        assert_eq!(named, key.map(|_| agent), "{agent}");
    }
}

/// Opens the notice feed over the socket, as an app does, and returns the
/// subscriber its opening named, with the connection to read events from.
async fn subscribe(
    state: &Arc<ServiceState>,
) -> (
    String,
    tokio::io::BufReader<dure_backend_client::local_stream::LocalStream>,
) {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};
    let request = json!({
        "schemaVersion": 1,
        "apiVersion": BACKEND_PROTOCOL_API,
        "kind": BACKEND_REQUEST_KIND,
        "requestId": "notice-feed-1",
        "operation": notices::SUBSCRIBE_OPERATION,
        "expected": {
            "backendId": state.descriptor.backend_id,
            "generation": state.descriptor.generation,
            "protocol": {
                "minimum": { "major": 1, "minor": 0 },
                "maximum": { "major": 1, "minor": 0 }
            },
            "requiredCapabilities": ["phone_hub.v1", crate::PERSISTENT_CONNECTION_CAPABILITY]
        },
        "body": { "schemaVersion": 1 },
        "connection": { "mode": "persistent_v1" },
    });
    let (client, server) = crate::fixture_stream::pair().await;
    tokio::spawn(handle_connection(Arc::clone(state), server.into()));
    let mut client = tokio::io::BufReader::new(client);
    let mut line = serde_json::to_vec(&request).unwrap();
    line.push(b'\n');
    client.get_mut().write_all(&line).await.unwrap();
    let mut opening = String::new();
    client.read_line(&mut opening).await.unwrap();
    let opening: Value = serde_json::from_str(&opening).unwrap();
    let subscriber = opening["result"]["subscriber"]
        .as_str()
        .unwrap_or_else(|| panic!("{opening}"))
        .to_owned();
    (subscriber, client)
}

async fn next_event(
    feed: &mut tokio::io::BufReader<dure_backend_client::local_stream::LocalStream>,
) -> Value {
    use tokio::io::AsyncBufReadExt as _;
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(10), feed.read_line(&mut line))
        .await
        .expect("an event within 10 s")
        .unwrap();
    serde_json::from_str::<Value>(&line).unwrap()["event"].clone()
}

async fn receipt(state: &Arc<ServiceState>, notice: &str, subscriber: &str) -> Value {
    request_over_test_connection(
        Arc::clone(state),
        notices::RECEIPT,
        "phone_hub.v1",
        json!({ "schemaVersion": 1, "notice": notice, "subscriber": subscriber,
                "desktop": { "status": "shown" } }),
    )
    .await
}

/// An app on the feed is told each notice with the subscriber it is, and
/// answers under it. Only that subscriber's answer counts, and only within
/// the notice's wait; a closed connection leaves the feed (#1246 S3 PR 8b,
/// the lead's conditions on `subscriber`).
#[tokio::test(flavor = "multi_thread")]
async fn an_app_answers_a_notice_under_the_subscriber_it_was_told() {
    let (_root, state) = backend().await;
    let (subscriber, mut feed) = subscribe(&state).await;
    assert!(
        subscriber.starts_with("s.") && subscriber.len() == 34,
        "{subscriber}"
    );
    let forged = format!("s.{}", "0".repeat(32));

    let first = tokio::spawn({
        let state = Arc::clone(&state);
        async move { notify(&state, text(CANARY)).await }
    });
    let event = next_event(&mut feed).await;
    assert_eq!(event["topic"], "phone_hub.notices");
    assert_eq!(event["subscriber"], subscriber);
    assert_eq!(event["notice"]["text"], CANARY);
    let id = event["notice"]["id"].as_str().unwrap().to_owned();
    receipt(&state, &id, &forged).await;
    receipt(&state, &id, &subscriber).await;
    assert_eq!(
        first.await.unwrap()["result"]["desktop"],
        json!({ "status": "shown" })
    );

    // Another subscriber's answer alone counts for nothing.
    let second = tokio::spawn({
        let state = Arc::clone(&state);
        async move { notify(&state, text("second")).await }
    });
    let event = next_event(&mut feed).await;
    let id = event["notice"]["id"].as_str().unwrap().to_owned();
    receipt(&state, &id, &forged).await;
    assert_eq!(
        second.await.unwrap()["result"]["desktop"],
        json!({ "status": "unconfirmed", "reason": "no_answer" })
    );
    // An answer after the wait is taken, and nothing waits for it any longer.
    assert_eq!(state.phone_hub.notices.waiting(), 0);
    assert_eq!(
        receipt(&state, &id, &subscriber).await["result"],
        json!({ "schemaVersion": 1 })
    );
    assert_eq!(state.phone_hub.notices.waiting(), 0);

    // Closed, the app leaves the feed, and the next notice tells no app.
    drop(feed);
    for _ in 0..200 {
        if state.phone_hub.notices.subscribers() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(state.phone_hub.notices.subscribers(), 0);
    assert_eq!(
        notify(&state, text("third")).await["result"]["desktop"],
        json!({ "status": "not_sent", "reason": "no_app" })
    );
}
