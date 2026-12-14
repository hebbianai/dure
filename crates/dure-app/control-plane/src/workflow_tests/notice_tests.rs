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

/// A backend whose notices are on, as `DURE_QA_NOTICES=1` turns them on in a
/// debug build.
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
    assert_eq!(
        result["phone"],
        json!({ "status": "not_sent", "reason": "no_agent" })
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
    let (_root, state) = backend().await;
    seed_native_owner(&state, LEAD, LEAD_SESSION, WORKSPACE).await;
    seed_native_owner(&state, "other-agent", "other-session", WORKSPACE).await;
    seed_agent(&state, "unbound-agent").await;
    let session = |id: &str| json!({ "sessionId": id, "workspaceId": WORKSPACE });
    for (claim, agent) in [
        (json!({ "agentId": LEAD }), Some(LEAD)),
        (json!({ "session": session(LEAD_SESSION) }), Some(LEAD)),
        (
            json!({ "agentId": LEAD, "session": session("other-session") }),
            Some(LEAD),
        ),
        (json!({ "agentId": "nobody-here" }), None),
        (json!({ "agentId": "unbound-agent" }), None),
        (json!({ "session": session("no-such-session") }), None),
    ] {
        let answer = notify(&state, claimed(claim.clone())).await;
        let result = &answer["result"];
        match agent {
            Some(agent) => {
                assert_eq!(result["agent"]["id"], agent, "{claim}");
                assert_eq!(result["agent"]["name"], agent, "{claim}");
            }
            None => assert_eq!(result["agent"], Value::Null, "{claim}"),
        }
        // No hub here: an agent's notice reaches no phone.
        let reason = if agent.is_some() {
            "no_phone"
        } else {
            "no_agent"
        };
        assert_eq!(result["phone"]["reason"], reason, "{claim}");
    }
    let refused = notify(
        &state,
        claimed(json!({ "session": { "sessionId": "x y" } })),
    )
    .await;
    assert_eq!(error_code(&refused), "phone_hub_notice_invalid");
}

/// A relayed notice is told to no app, charged to its server once, and may
/// not name an agent of this backend.
#[tokio::test]
async fn a_relayed_notice_is_checked_charged_to_its_server_and_told_to_no_app() {
    let (_root, state) = backend().await;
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
            relayed("build box", &format!("n.remote-{id}"), None),
        )
        .await;
        assert_ne!(answer["result"]["status"], "rate_limited", "{id}");
    }
    let fourth = notify(&state, relayed("build box", "n.remote-4", None)).await;
    assert_eq!(fourth["result"]["status"], "rate_limited");
    // Another server has a budget of its own.
    let other = notify(&state, relayed("other box", "n.remote-1", None)).await;
    assert_ne!(other["result"]["status"], "rate_limited");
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
