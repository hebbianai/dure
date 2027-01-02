use std::sync::Mutex as StdMutex;

use dure_backend_client::local_stream::LocalListener;
use futures_util::{SinkExt, StreamExt};
use tempfile::TempDir;
use tokio_tungstenite::{accept_async, tungstenite::Message};

use super::*;
use crate::activity::AgentBusyReason;
use crate::timeline_bridge_test_support::{
    ConversationService, conversation_fixture, newest_page, replace_runtime,
    replace_runtime_during_a_turn, session_starts, told_activity, told_failure, turn_boundaries,
    turn_ends,
};

const SESSION: &str = "f4be7e67-9d77-492b-9f6e-a0bc4bf968a1";

/// What the managed Pi driver answers for one session, whose conversation is
/// one branch.
#[derive(Default)]
struct FakeSession {
    entries: Vec<Value>,
    /// Whether an agent run is still going, as Pi's `isStreaming` says.
    running: bool,
    compacting: bool,
    quiet_since_ms: Option<u64>,
    /// Whether Pi refuses the next prompt, as without a key for its model.
    refuses: bool,
    /// Each prompt's status, by its client message ID.
    prompts: BTreeMap<String, &'static str>,
    /// What the run waits on from the person, as Pi's `pendingUi` lists it.
    pending_ui: Vec<Value>,
    /// Whether Pi takes a request for its models and never answers it. Half a
    /// minute then passes at once.
    hides_models: bool,
    miss_read: bool,
    silent: bool,
    missed: usize,
    slash: Option<Value>,
    answered: usize,
    loses_answer: bool,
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

    /// A tool call and its result.
    fn use_tool(&mut self) {
        self.record(json!({
            "role": "assistant", "stopReason": "toolUse",
            "content": [{"type": "toolCall", "id": "call", "name": "finish", "arguments": {}}],
        }));
        self.record(json!({
            "role": "toolResult", "toolCallId": "call", "toolName": "finish",
            "content": [{"type": "text", "text": "Done"}], "isError": false,
        }));
    }

    fn handle(&mut self, transcript: &Path, request: &Value) -> Result<Value, &'static str> {
        let params = &request["params"];
        Ok(match request["method"].as_str().unwrap() {
            "get_state" => json!({
                "sessionId": SESSION, "sessionFile": transcript, "isStreaming": self.running,
                "quietSinceMs": self.quiet_since_ms, "isCompacting": self.compacting, "pendingMessageCount": 0, "pendingPrompt": false, "pendingUi": self.pending_ui,
                "thinkingLevel": "off", "model": {"provider": "fixture", "id": "model"},
            }),
            "get_entries" => {
                let start = params["since"].as_str().map_or(0, |since| {
                    let newest = |entry: &Value| entry["id"] == since;
                    1 + self.entries.iter().position(newest).unwrap()
                });
                json!({
                    "entries": self.entries[start..],
                    "leafId": self.entries.last().map(|entry| &entry["id"]),
                })
            }
            "prompt" => {
                let id = params["clientMessageId"].as_str().unwrap().to_owned();
                if self.refuses {
                    self.prompts.insert(id, "rejected");
                    return Err("No API key found for fixture.");
                }
                self.prompts.insert(id, "accepted");
                self.prompt();
                json!({})
            }
            "prompt_status" => {
                let id = params["clientMessageId"].as_str().unwrap();
                json!({"status": self.prompts.get(id).unwrap_or(&"unknown")})
            }
            "abort" => {
                self.running = false;
                json!({})
            }
            // A Pi that lists no models, which an attach tolerates.
            "get_available_models" | "get_available_thinking_levels" => {
                return Err("Method not available.");
            }
            method => panic!("unexpected Pi request {method}"),
        })
    }
}

struct FakePi {
    session: Arc<StdMutex<FakeSession>>,
    server: tokio::task::JoinHandle<()>,
}

impl FakePi {
    fn start(listener: LocalListener, transcript: std::path::PathBuf) -> Self {
        let session = Arc::new(StdMutex::new(FakeSession::default()));
        let server = tokio::spawn({
            let session = Arc::clone(&session);
            async move {
                let stream = crate::fixture_stream::accepted(&listener).await;
                let mut socket = accept_async(stream).await.unwrap();
                while let Some(Ok(Message::Text(source))) = socket.next().await {
                    let request: Value = serde_json::from_str(&source).unwrap();
                    if request["method"] == "get_available_models"
                        && session.lock().unwrap().hides_models
                    {
                        tokio::time::pause();
                        tokio::time::advance(std::time::Duration::from_secs(31)).await;
                        tokio::time::resume();
                        continue;
                    }
                    if request["method"] == "prompt" && request["params"]["message"] == "/work" {
                        {
                            let mut pi = session.lock().unwrap();
                            pi.prompts.insert(
                                request["params"]["clientMessageId"]
                                    .as_str()
                                    .unwrap()
                                    .to_owned(),
                                "accepted",
                            );
                            pi.slash = Some(request["id"].clone());
                            pi.running = true;
                        }
                        socket
                            .send(Message::Text(
                                json!({"method":"pi/changed","params":{}})
                                    .to_string()
                                    .into(),
                            ))
                            .await
                            .unwrap();
                        continue;
                    }
                    if request["method"] == "get_state" && session.lock().unwrap().silent {
                        session.lock().unwrap().missed += 1;
                        continue;
                    }
                    if request["method"] == "extension_ui_response" {
                        session.lock().unwrap().answered += 1;
                        session.lock().unwrap().pending_ui.clear();
                        tokio::time::pause();
                        tokio::time::advance(std::time::Duration::from_secs(31)).await;
                        tokio::time::resume();
                        continue;
                    }
                    if request["method"] == "get_state" && session.lock().unwrap().miss_read {
                        tokio::time::pause();
                        tokio::time::advance(std::time::Duration::from_secs(31)).await;
                        tokio::task::yield_now().await;
                        tokio::time::advance(std::time::Duration::from_secs(2)).await;
                        tokio::time::resume();
                        session.lock().unwrap().miss_read = false;
                        continue;
                    }
                    let mut reply = json!({"jsonrpc": "2.0", "id": request["id"]});
                    match session.lock().unwrap().handle(&transcript, &request) {
                        Ok(result) => reply["result"] = result,
                        Err(message) => {
                            reply["error"] = json!({"code": -32000, "message": message});
                        }
                    }
                    if request["method"] == "prompt" && session.lock().unwrap().loses_answer {
                        break;
                    }
                    socket
                        .send(Message::Text(reply.to_string().into()))
                        .await
                        .unwrap();
                    if request["method"] == "prompt" && request["params"]["message"] == "silent" {
                        session.lock().unwrap().silent = true;
                        socket
                            .send(Message::Text(
                                json!({"method":"pi/changed","params":{}})
                                    .to_string()
                                    .into(),
                            ))
                            .await
                            .unwrap();
                    }
                    if request["method"] == "get_entries" {
                        let slash = session.lock().unwrap().slash.take();
                        if let Some(id) = slash {
                            session.lock().unwrap().running = false;
                            tokio::time::pause();
                            tokio::time::advance(std::time::Duration::from_secs(31)).await;
                            tokio::time::resume();
                            socket
                                .send(Message::Text(
                                    json!({"id":id, "result":{}}).to_string().into(),
                                ))
                                .await
                                .unwrap();
                        }
                    }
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

/// Pi is busy when its idle drain would refuse: while it runs and while a
/// request for the person waits, which names why. A prompt Pi refused, which
/// no event settles, holds nothing back (#2662).
#[tokio::test]
async fn activity_is_busy_while_pi_runs_and_names_a_request_it_waits_on() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    let busy = || async {
        bridge
            .activity()
            .await
            .map(|activity| activity.busy_reason())
    };

    assert_eq!(busy().await, Some(None));
    pi.session().running = true;
    assert_eq!(busy().await, Some(Some(AgentBusyReason::Working)));
    pi.session()
        .pending_ui
        .push(json!({"id": "ui-1", "method": "confirm"}));
    assert_eq!(busy().await, Some(Some(AgentBusyReason::AttentionRequired)));
    pi.session().running = false;
    pi.session().pending_ui.clear();
    assert_eq!(busy().await, Some(None));
    pi.session().refuses = true;
    send(&service, &binding, &bridge, 1).await.unwrap_err();
    assert_eq!(busy().await, Some(None), "a prompt Pi refused");
    assert!(bridge.begin_idle_drain().await, "the drain agrees");
}

/// A Pi that says nothing gets longer when it was already running than when
/// it was just started (#2512).
#[tokio::test]
async fn a_running_pi_gets_longer_to_answer() {
    let (temporary, service, binding) = conversation_fixture("pi", SESSION).await;
    let settings = ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None);
    tokio::time::pause();
    for (running, waits) in [(false, 30), (true, 90)] {
        let endpoint =
            crate::fixture_stream::endpoint(temporary.path(), format!("silent-{running}.sock"));
        let listener = LocalListener::bind(&endpoint).unwrap();
        let pi = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.unwrap();
            while let Some(Ok(_)) = socket.next().await {}
        });
        let asked = tokio::time::Instant::now();
        let login = AttachLogin::Serves {
            home: None,
            running,
        };

        let attached = attach(
            &binding,
            &endpoint,
            temporary.path(),
            login,
            &settings,
            Arc::clone(&service),
        )
        .await;

        assert!(attached.is_err());
        let waited = asked.elapsed().as_secs();
        assert!((waits..waits + 10).contains(&waited), "{running}: {waited}");
        pi.await.unwrap();
    }
}

/// A running Pi that never lists its models stays attached, and nobody waits
/// longer than usual for the list (#2512). Before, the unanswered request
/// closed the connection, and the recovery stopped Pi.
#[tokio::test]
async fn a_pi_that_never_lists_its_models_stays_attached() {
    let (temporary, service, binding) = conversation_fixture("pi", SESSION).await;
    let endpoint = crate::fixture_stream::endpoint(temporary.path(), "pi.sock");
    let transcript = temporary.path().join("session.jsonl");
    let header = json!({"type": "session", "id": SESSION, "cwd": temporary.path()});
    std::fs::write(&transcript, format!("{header}\n")).unwrap();
    let pi = FakePi::start(LocalListener::bind(&endpoint).unwrap(), transcript);
    pi.session().hides_models = true;
    let settings = ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None);
    let login = AttachLogin::Serves {
        home: None,
        running: true,
    };
    let asked = tokio::time::Instant::now();

    let attached = attach(
        &binding,
        &endpoint,
        temporary.path(),
        login,
        &settings,
        service,
    )
    .await
    .unwrap();

    let waited = asked.elapsed().as_secs();
    assert!((30..60).contains(&waited), "{waited}");
    assert!(attached.connection.activity().await.is_some());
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
    let endpoint = crate::fixture_stream::endpoint(temporary.path(), "pi.sock");
    let transcript = temporary.path().join("session.jsonl");
    let header = json!({"type": "session", "id": SESSION, "cwd": temporary.path()});
    std::fs::write(&transcript, format!("{header}\n")).unwrap();
    let pi = FakePi::start(LocalListener::bind(&endpoint).unwrap(), transcript);
    let (client, _events) =
        PiSessionClient::connect(&endpoint, temporary.path(), &binding, Default::default())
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
        replies: Default::default(),
        established: AtomicBool::new(true),
        compaction: Default::default(),
        quiet_since: Default::default(),
        idle: AtomicBool::new(false),
        connected: AtomicBool::new(true),
        accepting: AtomicBool::new(true),
    };
    (temporary, service, binding, pi, bridge)
}

/// Pi's own attach of `binding`'s runtime, to a fake Pi listening on
/// `socket`, in the conversation [`conversation_fixture`] made in `temporary`.
async fn attach_to_fake(
    temporary: &TempDir,
    service: &Arc<ConversationService>,
    binding: &AgentInteractionBindingV1,
    socket: &str,
) -> (FakePi, AttachedProviderConnection) {
    attach_to_fake_with(temporary, service, binding, socket, Vec::new()).await
}

/// As [`attach_to_fake`], to a Pi whose session already holds `entries`.
async fn attach_to_fake_with(
    temporary: &TempDir,
    service: &Arc<ConversationService>,
    binding: &AgentInteractionBindingV1,
    socket: &str,
    entries: Vec<Value>,
) -> (FakePi, AttachedProviderConnection) {
    let session = FakeSession {
        entries,
        ..Default::default()
    };
    attach_to_session(temporary, service, binding, socket, session).await
}

/// As [`attach_to_fake`], to a Pi that stands at `session`.
async fn attach_to_session(
    temporary: &TempDir,
    service: &Arc<ConversationService>,
    binding: &AgentInteractionBindingV1,
    socket: &str,
    session: FakeSession,
) -> (FakePi, AttachedProviderConnection) {
    let endpoint = crate::fixture_stream::endpoint(temporary.path(), socket);
    let transcript = temporary.path().join("session.jsonl");
    let header = json!({"type": "session", "id": SESSION, "cwd": temporary.path()});
    std::fs::write(&transcript, format!("{header}\n")).unwrap();
    let pi = FakePi::start(LocalListener::bind(&endpoint).unwrap(), transcript);
    *pi.session() = session;
    let settings = ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None);
    let login = AttachLogin::Serves {
        home: None,
        running: false,
    };
    let attached = attach(
        binding,
        &endpoint,
        temporary.path(),
        login,
        &settings,
        Arc::clone(service),
    )
    .await
    .unwrap();
    (pi, attached)
}

async fn sync(bridge: &PiTimelineBridge<crate::SqliteDomainStore>) {
    bridge
        .sync(&mut *bridge.projection.lock().await)
        .await
        .unwrap();
}

fn turn_intent(
    binding: &AgentInteractionBindingV1,
    turn: &str,
    message: &str,
    input: &str,
) -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new(turn).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(message).unwrap(),
        input: input.into(),
        requested_at_ms: now_ms().unwrap(),
    }
}

/// Sends a prompt from Chat, whose turn is `number`.
async fn send(
    service: &ConversationService,
    binding: &AgentInteractionBindingV1,
    bridge: &PiTimelineBridge<crate::SqliteDomainStore>,
    number: usize,
) -> Result<(), String> {
    let intent = turn_intent(
        binding,
        &format!("turn-{number}"),
        &format!("client-{number}"),
        "Prompt",
    );
    service
        .start_turn(bridge, &intent, None)
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Stops the turn [`send`] started as `number`.
async fn stop(
    binding: &AgentInteractionBindingV1,
    bridge: &PiTimelineBridge<crate::SqliteDomainStore>,
    number: usize,
) {
    let request = AgentInterruptTurnRequestV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new(format!("turn-{number}")).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(format!("client-{number}")).unwrap(),
        interrupt_request_id: format!("stop-{number}"),
        requested_at_ms: now_ms().unwrap(),
    };
    bridge.interrupt_turn(binding, &request).await.unwrap();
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

/// A Pi Chat agent whose session ended inside a turn reads waiting, not
/// error, as soon as its relaunched runtime is up: the relaunch's session
/// start follows the turn its replacement closed. Before, Pi started a
/// conversation's session once, and the relaunch replayed that row, so the
/// agent read error until its next turn. A repeated start from the same
/// runtime adds no row.
#[tokio::test]
async fn a_relaunch_reads_waiting_once_pi_is_up_after_the_turn_it_closed() {
    let (temporary, service, binding) = conversation_fixture("pi", SESSION).await;
    let _first = attach_to_fake(&temporary, &service, &binding, "pi.sock").await;
    let replacement = replace_runtime_during_a_turn(&service, &binding, "pi-relaunched").await;
    let page = newest_page(&service, &replacement).await;
    assert!(told_failure(&page).is_some(), "until Pi is back up");

    let _relaunched = attach_to_fake(&temporary, &service, &replacement, "relaunched.sock").await;

    let page = newest_page(&service, &replacement).await;
    assert_eq!(
        told_activity(&page),
        json!({"activity": "waiting", "attention": "none"})
    );
    assert_eq!(turn_ends(&page), ["TurnFailed runtime_replaced"]);
    assert_eq!(session_starts(&page), 2);
    let _reattached = attach_to_fake(&temporary, &service, &replacement, "reattached.sock").await;
    assert_eq!(
        session_starts(&newest_page(&service, &replacement).await),
        2,
        "the same runtime starts its session once"
    );
}

#[tokio::test]
async fn quiet_time_belongs_to_the_live_foreground_turn() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    pi.session().quiet_since_ms = Some(321);
    sync(&bridge).await;
    assert_eq!(bridge.quiet_since_ms(), None);
    send(&service, &binding, &bridge, 1).await.unwrap();
    sync(&bridge).await;
    assert_eq!(bridge.quiet_since_ms(), Some(321));
    pi.session().compacting = true;
    sync(&bridge).await;
    assert_eq!(bridge.quiet_since_ms(), None);
    pi.session().compacting = false;
    sync(&bridge).await;
    assert_eq!(bridge.quiet_since_ms(), Some(321));
    stop(&binding, &bridge, 1).await;
    assert_eq!(bridge.quiet_since_ms(), None);
    sync(&bridge).await;
    assert_eq!(bridge.quiet_since_ms(), None);
}

#[tokio::test]
async fn a_pi_stop_clears_compaction_even_if_the_session_still_reports_it() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    send(&service, &binding, &bridge, 1).await.unwrap();
    pi.session().compacting = true;
    sync(&bridge).await;
    assert!(bridge.compacting_since_ms().is_some());
    stop(&binding, &bridge, 1).await;
    assert_eq!(bridge.compacting_since_ms(), None);
    sync(&bridge).await;
    assert_eq!(bridge.compacting_since_ms(), None);
    assert_eq!(bridge.compaction.since(), None);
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

/// Pi cancels its wait to retry when the turn is stopped, and records nothing
/// after the error it waited on. The turn is the person's stop, not a failure.
/// The next failure is one again.
#[tokio::test]
async fn a_turn_stopped_while_pi_waits_to_retry_is_canceled() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    send(&service, &binding, &bridge, 1).await.unwrap();
    pi.session().answer("error");
    sync(&bridge).await;
    stop(&binding, &bridge, 1).await;

    sync(&bridge).await;

    let page = newest_page(&service, &binding).await;
    assert_eq!(turn_ends(&page), ["TurnCanceled"]);
    assert!(told_failure(&page).is_none());
    assert!(page.active_turn.is_none());

    send(&service, &binding, &bridge, 2).await.unwrap();
    pi.session().answer("error");
    pi.session().running = false;
    sync(&bridge).await;

    let page = newest_page(&service, &binding).await;
    assert_eq!(
        turn_ends(&page),
        ["TurnCanceled", "TurnFailed provider_error"]
    );
    assert!(told_failure(&page).is_some());
}

/// A Pi tool can end its turn, so the turn's last message is the tool's
/// result. Pi recorded no error, so the turn did not fail.
#[tokio::test]
async fn a_turn_a_tool_ends_is_completed() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    send(&service, &binding, &bridge, 1).await.unwrap();
    pi.session().use_tool();
    sync(&bridge).await;
    assert!(
        newest_page(&service, &binding).await.active_turn.is_some(),
        "Pi still runs the turn"
    );
    pi.session().running = false;

    sync(&bridge).await;

    let page = newest_page(&service, &binding).await;
    assert_eq!(turn_ends(&page), ["TurnCompleted"]);
    assert!(told_failure(&page).is_none());
}

/// The conversation ends a turn whose prompt Pi refused, and the bridge adds
/// no second failure: each one would tell a parent again.
#[tokio::test]
async fn a_refused_prompt_fails_its_turn_once() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    pi.session().refuses = true;
    let refusal = send(&service, &binding, &bridge, 1).await.unwrap_err();
    assert!(refusal.contains("No API key"), "{refusal}");
    let page = newest_page(&service, &binding).await;
    let told = told_failure(&page).unwrap().item.item_id.clone();

    sync(&bridge).await;

    let page = newest_page(&service, &binding).await;
    assert_eq!(turn_ends(&page), ["TurnFailed provider_error"]);
    assert_eq!(told_failure(&page).unwrap().item.item_id, told);

    pi.session().refuses = false;
    send(&service, &binding, &bridge, 2).await.unwrap();
    pi.session().answer("stop");
    pi.session().running = false;
    sync(&bridge).await;
    assert_eq!(
        turn_ends(&newest_page(&service, &binding).await),
        ["TurnFailed provider_error", "TurnCompleted"]
    );
}

/// Pi took the prompt and its answer was lost with the connection: nobody
/// knows whether it has the message. The session the next attachment reads
/// holds what Pi did with it, and the turn reads as that one turn: ended as
/// Pi ended it, or running until it does. A Pi that was replaced runs nothing
/// more, so its turn was cut (#4817).
#[tokio::test]
async fn a_prompt_whose_answer_was_lost_goes_on_with_what_pi_recorded() {
    let unconfirmed = |page: &AgentTimelinePageV1| {
        page.rows.iter().any(|row| {
            matches!(&row.item.body, AgentTimelineItemBodyV1::Error { code, .. }
                if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        })
    };
    type Did = fn(&mut FakeSession);
    let settled: Did = |pi| pi.running = false;
    let cases: [(&str, Did, bool, &str); 7] = [
        ("completed", |pi| pi.answer("stop"), false, "TurnCompleted"),
        (
            "failed",
            |pi| pi.answer("error"),
            false,
            "TurnFailed provider_error",
        ),
        (
            "interrupted",
            |pi| pi.answer("aborted"),
            false,
            "TurnCanceled",
        ),
        ("tool", FakeSession::use_tool, true, ""),
        (
            "text",
            |pi| {
                pi.record(json!({"role": "assistant", "stopReason": "toolUse",
                "content": [{"type": "text", "text": "On it."}]}));
            },
            true,
            "",
        ),
        ("message", |_| (), true, ""),
        // Pi settled the turn and recorded no end, as a tool can end its run.
        ("no end", |_| (), false, "TurnCompleted"),
    ];
    for (case, did, running, end) in cases {
        for replaced in [false, true] {
            let case = format!("{case}, replaced: {replaced}");
            let (temporary, service, binding, pi, bridge) = attached().await;
            pi.session().loses_answer = true;
            let lost = send(&service, &binding, &bridge, 1).await.unwrap_err();
            assert!(
                lost.contains(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE),
                "{lost}"
            );
            let page = newest_page(&service, &binding).await;
            assert!(unconfirmed(&page), "{:?}", rows(&page));
            assert_eq!(turn_ends(&page), ["TurnFailed provider_error"]);

            let mut session = FakeSession {
                entries: pi.session().entries.clone(),
                ..Default::default()
            };
            did(&mut session);
            settled(&mut session);
            let binding = if replaced {
                replace_runtime(&service, &binding, "pi-relaunched").await
            } else {
                session.prompts = pi.session().prompts.clone();
                session.running = running;
                binding
            };
            let (pi, attached) =
                attach_to_session(&temporary, &service, &binding, "next.sock", session).await;

            let page = newest_page(&service, &binding).await;
            assert!(!unconfirmed(&page), "{case}: {:?}", rows(&page));
            let recorded = matches!(end, "TurnFailed provider_error" | "TurnCanceled")
                || case.starts_with("completed");
            let expected = match (replaced, running) {
                (true, _) if !recorded => vec!["TurnFailed runtime_replaced"],
                (false, true) => Vec::new(),
                _ => vec![end],
            };
            assert_eq!(turn_ends(&page), expected, "{case}");
            let active = page.active_turn.as_ref().map(|turn| turn.turn_id.as_str());
            let runs = running && !replaced;
            assert_eq!(active, runs.then_some("turn-1"), "{case}");
            let failed = end == "TurnFailed provider_error";
            assert_eq!(page.latest_failure.is_some(), failed, "{case}");
            assert_eq!(told_failure(&page).is_some(), failed, "{case}");
            let activity = attached.connection.activity().await.unwrap();
            assert_eq!(activity.working, runs, "{case}");
            if !runs {
                // Read again, it says nothing twice.
                let again = newest_page(&service, &binding).await;
                assert_eq!(again.rows, page.rows, "{case}");
                continue;
            }

            // The turn can be stopped, and ends when Pi ends it.
            let request = AgentInterruptTurnRequestV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: AgentTurnIdV1::new("turn-1").unwrap(),
                client_message_id: AgentClientMessageIdV1::new("client-1").unwrap(),
                interrupt_request_id: "stop-1".into(),
                requested_at_ms: now_ms().unwrap(),
            };
            attached
                .commands
                .interrupt_turn(&binding, &request)
                .await
                .unwrap();
            pi.session().answer("aborted");
            let activity = attached.connection.activity().await.unwrap();
            assert!(!activity.working, "{case}");
            let page = newest_page(&service, &binding).await;
            assert_eq!(turn_ends(&page), ["TurnCanceled"], "{case}");
            assert_eq!(page.active_turn, None, "{case}");
        }
    }
}

/// A backend ended while it waited for Pi's answer to a prompt. What its
/// successor learns of that prompt confirms it, also of one Pi took without
/// recording a message.
#[tokio::test]
async fn a_prompt_no_one_heard_of_is_confirmed_by_the_pi_that_took_it() {
    for recorded in [true, false] {
        let (temporary, service, binding) = conversation_fixture("pi", SESSION).await;
        let store = crate::SqliteDomainStore::open(temporary.path().join("domain.sqlite"))
            .await
            .unwrap();
        let intent = turn_intent(&binding, "turn-1", "client-1", "Prompt");
        store.record_agent_turn_intent(&intent, None).await.unwrap();
        let context = TurnContext {
            turn_id: intent.turn_id.clone(),
            client_message_id: intent.client_message_id.clone(),
        };
        let anchor = PromptAnchor {
            context: context.clone(),
            previous_leaf: None,
            runtime: binding.runtime.clone(),
        };
        let journal = ProviderTimelineJournal::new(Arc::clone(&service), &binding)
            .await
            .unwrap();
        journal
            .append_once(vec![
                item(
                    "prompt:client-1",
                    Some(&context),
                    None,
                    AgentTimelineItemBodyV1::ProviderEvidence {
                        namespace: "provider.pi".into(),
                        kind: "prompt_anchor".into(),
                        value: serde_json::to_value(&anchor).unwrap(),
                    },
                    1,
                )
                .unwrap(),
            ])
            .await
            .unwrap();
        let mut session = FakeSession::default();
        session.prompts.insert("client-1".into(), "accepted");
        if recorded {
            session.prompt();
        }
        let _attached =
            attach_to_session(&temporary, &service, &binding, "next.sock", session).await;
        let effect = store
            .agent_input_effect(&binding.interaction_session_id, &intent.client_message_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(effect.state, AgentTurnEffectStateV1::Accepted, "{recorded}");
    }
}

/// A timeline written before a stopped turn was told apart from a failed one
/// holds its end as a failure without a reason. Reading the turn again adds
/// no second end.
#[tokio::test]
async fn a_stopped_turn_an_earlier_version_recorded_does_not_end_twice() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    pi.session().prompt();
    pi.session().answer("aborted");
    pi.session().running = false;
    let context = TurnContext {
        turn_id: AgentTurnIdV1::new("pi-turn-entry-0").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("pi-user-entry-0").unwrap(),
    };
    let held = ["TurnStarted", "TurnFailed"].map(|name| {
        let state = if name == "TurnStarted" {
            AgentTimelineLifecycleStateV1::TurnStarted
        } else {
            AgentTimelineLifecycleStateV1::TurnFailed
        };
        item(
            &format!("turn:pi-turn-entry-0:{name}"),
            Some(&context),
            None,
            AgentTimelineItemBodyV1::Lifecycle {
                state,
                detail: None,
            },
            1,
        )
        .unwrap()
    });
    bridge.journal.append_once(held.into()).await.unwrap();

    sync(&bridge).await;

    assert_eq!(
        turn_boundaries(&newest_page(&service, &binding).await),
        ["TurnStarted", "TurnFailed"]
    );
}

/// Each row in timeline order, as its turn and what it is.
fn rows(page: &AgentTimelinePageV1) -> Vec<String> {
    page.rows
        .iter()
        .map(|row| {
            let turn = row.item.turn_id.as_ref().map_or("-", |turn| turn.as_str());
            let what = match &row.item.body {
                AgentTimelineItemBodyV1::Lifecycle { state, .. } => format!("{state:?}"),
                AgentTimelineItemBodyV1::ProviderEvidence { kind, .. } => kind.clone(),
                AgentTimelineItemBodyV1::Message { role, .. } => format!("{role:?}"),
                other => format!("{other:?}"),
            };
            format!("{turn} | {what}")
        })
        .collect()
}

fn compaction(id: &str, parent: &Value) -> Value {
    json!({"type":"compaction","id":id,"parentId":parent,"timestamp":"1970-01-01T00:00:01.500Z",
        "summary":"## Goal","firstKeptEntryId":"entry-0","tokensBefore":1})
}

/// A timeline an earlier version stored left Pi's compactions out. When the
/// runtime attaches again and reads them, one before rows the timeline holds
/// is not appended after them; a later one is.
#[tokio::test]
async fn a_compaction_stored_before_is_not_appended_after_newer_turns() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    pi.session().prompt();
    pi.session().answer("stop");
    {
        let mut session = pi.session();
        let parent = session.entries.last().unwrap()["id"].clone();
        // An entry the earlier version skipped as it skipped compactions.
        let mut skipped = compaction("compaction-0", &parent);
        skipped["type"] = json!("custom");
        session.entries.push(skipped);
    }
    pi.session().prompt();
    pi.session().answer("stop");
    pi.session().running = false;
    sync(&bridge).await;
    let stored = rows(&newest_page(&service, &binding).await);

    pi.session().entries[2]["type"] = json!("compaction");
    {
        let mut projection = bridge.projection.lock().await;
        projection.entries = None;
        projection.holds_turns = true;
    }
    sync(&bridge).await;
    assert_eq!(rows(&newest_page(&service, &binding).await), stored);

    {
        let mut session = pi.session();
        let parent = session.entries.last().unwrap()["id"].clone();
        session.entries.push(compaction("compaction-1", &parent));
    }
    sync(&bridge).await;
    let after = rows(&newest_page(&service, &binding).await);
    assert_eq!(after.len(), stored.len() + 1);
    assert_eq!(after.last().unwrap(), "- | conversation_summary");
}

/// A turn a tool ended has no answer that stopped it. A compaction after it
/// follows the turn's end too.
#[tokio::test]
async fn a_compaction_after_a_turn_a_tool_ended_is_in_no_turn() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    send(&service, &binding, &bridge, 1).await.unwrap();
    pi.session().use_tool();
    pi.session().running = false;
    sync(&bridge).await;
    {
        let mut session = pi.session();
        let parent = session.entries.last().unwrap()["id"].clone();
        session.entries.push(compaction("compaction-0", &parent));
    }
    sync(&bridge).await;
    let rows = rows(&newest_page(&service, &binding).await);
    assert_eq!(
        rows.last().unwrap(),
        "- | conversation_summary",
        "{rows:#?}"
    );
}

fn push_compaction(pi: &FakePi, id: &str) {
    let mut session = pi.session();
    let parent = session.entries.last().unwrap()["id"].clone();
    session.entries.push(compaction(id, &parent));
}

/// Pi also compacts after it gave up on an error, and does not go on with
/// the turn: the compaction follows the failed turn's end. While Pi still
/// runs, which it is is not known, and no row is written yet.
#[tokio::test]
async fn a_compaction_after_a_failed_turn_is_in_no_turn() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    send(&service, &binding, &bridge, 1).await.unwrap();
    pi.session().answer("error");
    push_compaction(&pi, "compaction-0");
    sync(&bridge).await;
    let running = rows(&newest_page(&service, &binding).await);
    assert!(
        !running
            .iter()
            .any(|row| row.ends_with("conversation_summary")),
        "{running:#?}"
    );
    pi.session().running = false;
    sync(&bridge).await;
    let rows = rows(&newest_page(&service, &binding).await);
    assert_eq!(
        rows[rows.len() - 2..],
        ["turn-1 | TurnFailed", "- | conversation_summary"]
    );
}

/// Pi compacts after an answer the model's context cut off and goes on with
/// the turn. The compaction is in it, whether a sync read the cut-off answer
/// before.
#[tokio::test]
async fn a_compaction_pi_goes_on_after_is_in_the_turn() {
    for synced_between in [true, false] {
        let (_temporary, service, binding, pi, bridge) = attached().await;
        send(&service, &binding, &bridge, 1).await.unwrap();
        pi.session().answer("length");
        if synced_between {
            pi.session().compacting = true;
            sync(&bridge).await;
            let since = bridge.compacting_since_ms().unwrap();
            sync(&bridge).await;
            assert_eq!(bridge.compacting_since_ms(), Some(since));
            pi.session().compacting = false;
            // Activity reads use only the last pushed state.
            assert_eq!(bridge.compacting_since_ms(), Some(since));
        }
        push_compaction(&pi, "compaction-0");
        pi.session().answer("stop");
        pi.session().running = false;
        sync(&bridge).await;
        assert_eq!(bridge.compacting_since_ms(), None);
        let rows = rows(&newest_page(&service, &binding).await);
        assert_eq!(
            rows.iter()
                .filter(|row| row.ends_with("conversation_summary"))
                .collect::<Vec<_>>(),
            ["turn-1 | conversation_summary"],
            "{synced_between}: {rows:#?}"
        );
    }
}

/// The same with only Dure's own turns after the compaction, which name no
/// entry of Pi's when their answers hold nothing, as a failed one's does.
#[tokio::test]
async fn a_compaction_stored_before_dure_turns_without_answers_stays_out() {
    let (_temporary, service, binding, pi, bridge) = attached().await;
    send(&service, &binding, &bridge, 1).await.unwrap();
    pi.session().record(
        json!({"role": "assistant", "stopReason": "stop", "content": [{"type": "text", "text": "Done"}]}),
    );
    pi.session().running = false;
    sync(&bridge).await;
    let skipped = {
        let mut session = pi.session();
        let parent = session.entries.last().unwrap()["id"].clone();
        let mut skipped = compaction("compaction-0", &parent);
        skipped["type"] = json!("custom");
        session.entries.push(skipped);
        session.entries.len() - 1
    };
    send(&service, &binding, &bridge, 2).await.unwrap();
    pi.session().answer("error");
    pi.session().running = false;
    sync(&bridge).await;
    let stored = rows(&newest_page(&service, &binding).await);

    pi.session().entries[skipped]["type"] = json!("compaction");
    {
        let mut projection = bridge.projection.lock().await;
        projection.entries = None;
        projection.holds_turns = true;
    }
    sync(&bridge).await;
    assert_eq!(rows(&newest_page(&service, &binding).await), stored);
}

#[tokio::test]
async fn an_unanswered_permission_refreshes_the_list_without_another_change_event() {
    let (root, service, binding) = conversation_fixture("pi", SESSION).await;
    let (pi, attached) = attach_to_fake(&root, &service, &binding, "pi.sock").await;
    pi.session()
        .pending_ui
        .push(json!({"id":"one","method":"confirm","title":"Run?"}));
    attached.connection.activity().await.unwrap();
    let pending = newest_page(&service, &binding)
        .await
        .pending_requests
        .remove(0);
    let answer = AgentPendingAnswerIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        request_id: pending.request.request_id,
        client_message_id: pending.request.client_message_id,
        idempotency_key: "answer-one".into(),
        answer: json!({"decision":"allow"}),
        requested_at_ms: now_ms().unwrap(),
    };
    pi.session().miss_read = true;
    let receipt = service
        .answer_pending(attached.commands.as_ref(), &answer)
        .await
        .unwrap();
    assert_eq!(receipt.state, AgentPendingAnswerStateV1::Uncertain);
    // The first refresh also misses its 30-second deadline.
    tokio::time::timeout(std::time::Duration::from_secs(40), async {
        // Advancing Pi's clock would also expire a concurrent SQLite pool wait.
        while pi.session().miss_read {
            tokio::task::yield_now().await;
        }
        while !newest_page(&service, &binding)
            .await
            .pending_requests
            .is_empty()
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(attached.connection.is_connected());
    assert_eq!(pi.session().answered, 1);
}

#[tokio::test]
async fn a_pi_slash_command_ends_on_its_reply_and_releases_the_queue() {
    let (root, service, binding) = conversation_fixture("pi", SESSION).await;
    let (pi, attached) = attach_to_fake(&root, &service, &binding, "pi.sock").await;
    let intent = |id: &str, input: &str| turn_intent(&binding, id, id, input);
    let commands = attached.commands.as_ref();
    let receipt = service
        .start_turn(commands, &intent("command", "/work"), None)
        .await
        .unwrap();
    assert_eq!(receipt.state, AgentTurnEffectStateV1::Uncertain);
    service
        .enqueue_turn(
            &intent("next", "Prompt"),
            None,
            AgentQueuedInputRouteV1::Sent,
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while turn_ends(&newest_page(&service, &binding).await) != ["TurnCompleted"] {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("Pi sends no change after the command finishes");
    assert!(
        service
            .start_queued_turn(commands, &binding)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(pi.session().prompts.len(), 2);
}

#[tokio::test]
async fn a_pi_that_stops_answering_changes_mid_turn_is_eventually_replaced() {
    let (root, service, binding) = conversation_fixture("pi", SESSION).await;
    let (pi, attached) = attach_to_fake(&root, &service, &binding, "pi.sock").await;
    let intent = turn_intent(&binding, "turn", "turn", "silent");
    service
        .start_turn(attached.commands.as_ref(), &intent, None)
        .await
        .unwrap();
    tokio::time::pause();
    for _ in 0..120 {
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
    }
    tokio::time::resume();
    assert!(pi.session().missed >= 2);
    assert!(
        !attached.connection.is_connected(),
        "a provider that no longer answers any read should be replaced"
    );
}

#[tokio::test]
async fn pi_with_pending_prompt_is_not_idle_during_attach() {
    use crate::agent_conversation::registry::AgentConversationRuntimeRegistry;
    use crate::timeline_bridge_test_support::abandon_queued_start;

    let (root, service, binding) = conversation_fixture("pi", SESSION).await;
    abandon_queued_start(&root.path().join("domain.sqlite"), &binding, 1).await;

    let session = FakeSession {
        running: false,
        prompts: BTreeMap::from([("client-delivery-1".into(), "pending")]),
        ..Default::default()
    };
    let (_pi, attached) =
        attach_to_session(&root, &service, &binding, "pi-pending.sock", session).await;

    assert!(
        !attached.commands.attached_idle(),
        "a pending prompt must not be treated as idle even before isStreaming flips"
    );
    let registry = AgentConversationRuntimeRegistry::default();
    registry
        .register_attached(&service, &binding, attached.commands.clone())
        .await
        .unwrap();

    let page = newest_page(&service, &binding).await;
    assert!(
        page.active_turn.is_some(),
        "pending prompt turn must stay open during reattach"
    );
    assert!(
        page.queued_inputs.inputs.is_empty(),
        "pending prompt must not be requeued as a duplicate"
    );
}
