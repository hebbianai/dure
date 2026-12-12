use std::sync::Mutex as StdMutex;

use futures_util::{SinkExt, StreamExt};
use tempfile::TempDir;
use tokio::net::UnixListener;
use tokio_tungstenite::{accept_async, tungstenite::Message};

use super::*;
use crate::timeline_bridge_test_support::{
    ConversationService, conversation_fixture, newest_page, told_failure, turn_boundaries,
};

const SESSION: &str = "f4be7e67-9d77-492b-9f6e-a0bc4bf968a1";

/// What the managed Pi driver answers for one session, whose conversation is
/// one branch.
#[derive(Default)]
struct FakeSession {
    entries: Vec<Value>,
    /// Whether an agent run is still going, as Pi's `isStreaming` says.
    running: bool,
}

impl FakeSession {
    /// Records a message the way Pi 0.85.1 appends it.
    fn record(&mut self, mut message: Value) {
        let index = self.entries.len();
        message["timestamp"] = json!(index);
        let parent = self.entries.last().map(|entry| entry["id"].clone());
        self.entries.push(json!({
            "type": "message", "id": format!("entry-{index}"), "parentId": parent, "message": message,
        }));
    }

    fn prompt(&mut self) {
        self.running = true;
        self.record(json!({"role": "user", "content": "Prompt"}));
    }

    /// An assistant message that stopped for `reason`.
    fn answer(&mut self, reason: &str) {
        self.record(json!({"role": "assistant", "content": [], "stopReason": reason}));
    }
}

struct FakePi {
    session: Arc<StdMutex<FakeSession>>,
    server: tokio::task::JoinHandle<()>,
}

impl FakePi {
    fn start(listener: UnixListener, transcript: std::path::PathBuf) -> Self {
        let session = Arc::new(StdMutex::new(FakeSession::default()));
        let server = tokio::spawn({
            let session = Arc::clone(&session);
            async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut socket = accept_async(stream).await.unwrap();
                while let Some(Ok(Message::Text(source))) = socket.next().await {
                    let request: Value = serde_json::from_str(&source).unwrap();
                    let result = answer(&session.lock().unwrap(), &transcript, &request);
                    let reply = json!({"jsonrpc": "2.0", "id": request["id"], "result": result});
                    socket
                        .send(Message::Text(reply.to_string().into()))
                        .await
                        .unwrap();
                }
            }
        });
        Self { session, server }
    }

    fn session(&self) -> std::sync::MutexGuard<'_, FakeSession> {
        self.session.lock().unwrap()
    }
}

impl Drop for FakePi {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn answer(session: &FakeSession, transcript: &Path, request: &Value) -> Value {
    match request["method"].as_str().unwrap() {
        "get_state" => json!({
            "sessionId": SESSION, "sessionFile": transcript, "isStreaming": session.running,
            "isCompacting": false, "pendingMessageCount": 0, "pendingPrompt": false, "pendingUi": [],
            "thinkingLevel": "off", "model": {"provider": "fixture", "id": "model"},
        }),
        "get_entries" => {
            let since = request["params"]["since"].as_str();
            let start = since.map_or(0, |since| {
                1 + session
                    .entries
                    .iter()
                    .position(|entry| entry["id"] == since)
                    .unwrap()
            });
            json!({
                "entries": session.entries[start..],
                "leafId": session.entries.last().map(|entry| &entry["id"]),
            })
        }
        method => panic!("unexpected Pi request {method}"),
    }
}

/// A bridge attached to the fake Pi, as `attach` builds one.
async fn attached() -> (
    TempDir,
    Arc<ConversationService>,
    AgentInteractionBindingV1,
    FakePi,
    PiTimelineBridge<crate::SqliteDomainStore>,
) {
    let (temporary, service, binding) = conversation_fixture("pi", SESSION).await;
    let endpoint = temporary.path().join("pi.sock");
    let transcript = temporary.path().join("session.jsonl");
    let header = json!({"type": "session", "id": SESSION, "cwd": temporary.path()});
    std::fs::write(&transcript, format!("{header}\n")).unwrap();
    let pi = FakePi::start(UnixListener::bind(&endpoint).unwrap(), transcript);
    let (client, _events) = PiSessionClient::connect(&endpoint, temporary.path(), &binding)
        .await
        .unwrap();
    let journal = ProviderTimelineJournal::new(Arc::clone(&service), &binding)
        .await
        .unwrap();
    let bridge = PiTimelineBridge {
        binding: binding.clone(),
        client,
        service: Arc::clone(&service),
        journal,
        projection: Mutex::default(),
        established: AtomicBool::new(true),
        connected: AtomicBool::new(true),
        accepting: AtomicBool::new(true),
    };
    (temporary, service, binding, pi, bridge)
}

async fn sync(bridge: &PiTimelineBridge<crate::SqliteDomainStore>) {
    bridge
        .sync(&mut *bridge.projection.lock().await)
        .await
        .unwrap();
}

/// A failed turn tells the person: the conversation's outcome is an error
/// that names the failed turn's row. Pi gives its reason only in prose.
#[tokio::test]
async fn a_failed_turn_is_the_conversations_error() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    pi.session().prompt();
    sync(&bridge).await;
    pi.session().answer("error");
    pi.session().running = false;

    sync(&bridge).await;

    let page = newest_page(&service, &binding).await;
    assert_eq!(
        turn_boundaries(&page),
        ["TurnStarted", "TurnFailed provider_error"]
    );
    let failed = told_failure(&page).expect("the outcome is the failed turn's error");
    assert_eq!(
        failed.item.turn_id.as_ref().unwrap().as_str(),
        "pi-turn-entry-0"
    );
    assert_eq!(failed.item.item_id, page.rows.last().unwrap().item.item_id);
}

/// A turn someone stopped is canceled, not a failure to look at.
#[tokio::test]
async fn a_stopped_turn_is_canceled() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    pi.session().prompt();
    sync(&bridge).await;
    pi.session().answer("aborted");
    pi.session().running = false;

    sync(&bridge).await;

    let page = newest_page(&service, &binding).await;
    assert_eq!(turn_boundaries(&page), ["TurnStarted", "TurnCanceled"]);
    assert!(told_failure(&page).is_none());
    assert!(page.active_turn.is_none());
}

/// Pi records an error it retries as a message of the turn and goes on, so
/// the turn still runs: nobody is told of a failure Pi recovers from.
#[tokio::test]
async fn an_error_pi_retries_does_not_end_the_turn() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    pi.session().prompt();
    for _ in 0..2 {
        pi.session().answer("error");
        sync(&bridge).await;

        let page = newest_page(&service, &binding).await;
        assert_eq!(turn_boundaries(&page), ["TurnStarted"]);
        assert!(told_failure(&page).is_none());
        assert!(page.active_turn.is_some(), "Pi waits to retry");
    }
    pi.session().answer("stop");
    pi.session().running = false;

    sync(&bridge).await;

    let page = newest_page(&service, &binding).await;
    assert_eq!(turn_boundaries(&page), ["TurnStarted", "TurnCompleted"]);
    assert!(told_failure(&page).is_none());
}

/// Once Pi gives up, the last error ends the turn.
#[tokio::test]
async fn an_error_pi_gives_up_on_ends_the_turn_once_pi_rests() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    pi.session().prompt();
    pi.session().answer("error");
    sync(&bridge).await;
    pi.session().answer("error");
    sync(&bridge).await;
    pi.session().running = false;

    sync(&bridge).await;

    let page = newest_page(&service, &binding).await;
    assert_eq!(
        turn_boundaries(&page),
        ["TurnStarted", "TurnFailed provider_error"]
    );
    assert!(told_failure(&page).is_some());
}

/// A Terminal conversation that moved into Chat opens with the end each of
/// its turns had, whether Pi runs another one now or not.
#[tokio::test]
async fn history_keeps_how_each_turn_ended() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    for reasons in [&["error"][..], &["aborted"], &["error", "stop"], &[]] {
        pi.session().prompt();
        for reason in reasons {
            pi.session().answer(reason);
        }
    }

    sync(&bridge).await;

    assert_eq!(
        turn_boundaries(&newest_page(&service, &binding).await),
        [
            "TurnStarted",
            "TurnFailed provider_error",
            "TurnStarted",
            "TurnCanceled",
            "TurnStarted",
            "TurnCompleted",
            "TurnStarted"
        ]
    );
}
