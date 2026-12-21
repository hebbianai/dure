use std::sync::Mutex as StdMutex;

use futures_util::{SinkExt, StreamExt};
use tempfile::TempDir;
use tokio::net::UnixListener;
use tokio::sync::mpsc;
use tokio_tungstenite::{accept_async, tungstenite::Message};

use super::*;
use crate::timeline_bridge_test_support::{
    ConversationService, conversation_fixture, newest_page, turn_ends,
};

const SESSION: &str = "acp-session-1";

/// What the ACP driver and its agent answer, as one.
#[derive(Default)]
struct Agent {
    /// The mode the agent reports, and whether it refuses to change it.
    mode: String,
    keeps_mode: bool,
    /// The updates `session/load` replays before its answer.
    replay: Vec<Value>,
    /// The driver's prompt receipts, by client message ID.
    receipts: BTreeMap<String, Value>,
    /// Everything the bridge sent, in order.
    sent: Vec<Value>,
    /// The request ID of the prompt the agent runs.
    prompt: Option<Value>,
}

impl Agent {
    fn in_mode(mode: &str) -> Self {
        Self {
            mode: mode.into(),
            ..Self::default()
        }
    }

    fn handle(&mut self, message: Value) -> Vec<Value> {
        self.sent.push(message.clone());
        let (Some(method), Some(id)) = (message["method"].as_str(), message.get("id").cloned())
        else {
            return Vec::new();
        };
        let session = json!({"sessionId": SESSION, "modes": {"currentModeId": self.mode}});
        let result = match method {
            "initialize" => json!({"protocolVersion": 1}),
            "session/load" => {
                let mut out = self.replay.iter().map(update).collect::<Vec<_>>();
                out.push(json!({"jsonrpc": "2.0", "id": id, "result": session}));
                return out;
            }
            "session/set_mode" if self.keeps_mode => {
                return vec![
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": "Unknown mode"}}),
                ];
            }
            "session/set_mode" => {
                self.mode = message["params"]["modeId"].as_str().unwrap().into();
                json!({})
            }
            "_dure/prompt_status" => {
                let message = message["params"]["clientMessageId"].as_str().unwrap();
                self.receipts
                    .get(message)
                    .cloned()
                    .unwrap_or_else(|| json!({"status": "missing"}))
            }
            "_dure/open_requests" => json!({"requests": []}),
            "session/prompt" => {
                self.prompt = Some(id);
                return Vec::new();
            }
            other => panic!("unexpected ACP request {other}"),
        };
        vec![json!({"jsonrpc": "2.0", "id": id, "result": result})]
    }
}

fn update(update: &Value) -> Value {
    json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": SESSION, "update": update}})
}

fn reply(message: &str, text: &str) -> Value {
    json!({"sessionUpdate": "agent_message_chunk", "messageId": message, "content": {"type": "text", "text": text}})
}

fn thought(message: &str, text: &str) -> Value {
    json!({"sessionUpdate": "agent_thought_chunk", "messageId": message, "content": {"type": "text", "text": text}})
}

fn prompted(text: &str) -> Value {
    json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": text}})
}

struct FakeAcp {
    agent: Arc<StdMutex<Agent>>,
    to_bridge: mpsc::UnboundedSender<Value>,
    server: tokio::task::JoinHandle<()>,
}

impl FakeAcp {
    fn start(listener: UnixListener, agent: Agent) -> Self {
        let agent = Arc::new(StdMutex::new(agent));
        let (to_bridge, mut outgoing) = mpsc::unbounded_channel::<Value>();
        let server = tokio::spawn({
            let agent = Arc::clone(&agent);
            async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut socket = accept_async(stream).await.unwrap();
                loop {
                    let replies = tokio::select! {
                        message = outgoing.recv() => match message {
                            Some(message) => vec![message],
                            None => break,
                        },
                        message = socket.next() => match message {
                            Some(Ok(Message::Text(text))) => {
                                agent.lock().unwrap().handle(serde_json::from_str(&text).unwrap())
                            }
                            _ => break,
                        },
                    };
                    for message in replies {
                        if socket
                            .send(Message::Text(message.to_string().into()))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
        });
        Self {
            agent,
            to_bridge,
            server,
        }
    }

    fn agent(&self) -> std::sync::MutexGuard<'_, Agent> {
        self.agent.lock().unwrap()
    }

    fn send(&self, message: Value) {
        self.to_bridge.send(message).unwrap();
    }

    fn update(&self, value: Value) {
        self.send(update(&value));
    }

    /// Answers the running prompt with `answer`, its `result` or `error`.
    async fn end_prompt(&self, answer: Value) {
        until_agent(self, |agent| agent.prompt.is_some()).await;
        let id = self.agent().prompt.take().unwrap();
        let mut message = answer;
        message["jsonrpc"] = json!("2.0");
        message["id"] = id;
        self.send(message);
    }

    /// The bridge's answer to the agent's request `id`: its result, or its
    /// error.
    async fn answer_to(&self, id: Value) -> Value {
        until_agent(self, |agent| {
            agent
                .sent
                .iter()
                .any(|message| message["id"] == id && message.get("method").is_none())
        })
        .await;
        let agent = self.agent();
        let answer = agent.sent.iter().rev().find(|message| message["id"] == id);
        let answer = answer.unwrap();
        answer.get("result").unwrap_or(&answer["error"]).clone()
    }
}

impl Drop for FakeAcp {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn until_agent(acp: &FakeAcp, done: impl Fn(&Agent) -> bool) {
    timeout(Duration::from_secs(10), async {
        while !done(&acp.agent()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the agent never got there");
}

async fn until(
    service: &ConversationService,
    binding: &AgentInteractionBindingV1,
    done: impl Fn(&AgentTimelinePageV1) -> bool,
) -> AgentTimelinePageV1 {
    timeout(Duration::from_secs(10), async {
        loop {
            let page = newest_page(service, binding).await;
            if done(&page) {
                return page;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the timeline never got there")
}

/// What the conversation says, oldest first, without its lifecycle.
fn said(page: &AgentTimelinePageV1) -> Vec<String> {
    page.rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Message { role, markdown } => {
                Some(format!("{role:?}: {markdown}"))
            }
            AgentTimelineItemBodyV1::Reasoning { text } => Some(format!("Thought: {text}")),
            AgentTimelineItemBodyV1::Tool { name, state, .. } => {
                Some(format!("Tool {name} {state:?}"))
            }
            AgentTimelineItemBodyV1::Plan { value } => Some(format!("Plan {}", value["steps"])),
            AgentTimelineItemBodyV1::Error { code, message } => {
                Some(format!("Error {code}: {message}"))
            }
            _ => None,
        })
        .collect()
}

fn settings(mode: ProviderPermissionModeV1) -> ProviderTurnSettings {
    ProviderTurnSettings::new(mode, None, None)
}

/// The bridge's attach to a fake agent, in a conversation of its own.
async fn attach_fake(
    agent: Agent,
    mode: ProviderPermissionModeV1,
) -> (
    TempDir,
    Arc<ConversationService>,
    AgentInteractionBindingV1,
    FakeAcp,
    Result<AttachedProviderConnection, Error>,
) {
    let (temporary, service, binding) = conversation_fixture("antigravity", SESSION).await;
    let (acp, attached) =
        attach_again(&temporary, &service, &binding, "agent.sock", agent, mode).await;
    (temporary, service, binding, acp, attached)
}

async fn attach_again(
    temporary: &TempDir,
    service: &Arc<ConversationService>,
    binding: &AgentInteractionBindingV1,
    socket: &str,
    agent: Agent,
    mode: ProviderPermissionModeV1,
) -> (FakeAcp, Result<AttachedProviderConnection, Error>) {
    let endpoint = temporary.path().join(socket);
    let acp = FakeAcp::start(UnixListener::bind(&endpoint).unwrap(), agent);
    let login = AttachLogin::Serves {
        home: None,
        running: false,
    };
    let attached = attach_inner(
        binding,
        &endpoint,
        temporary.path(),
        login,
        &settings(mode),
        Arc::clone(service),
    )
    .await;
    (acp, attached)
}

async fn send(
    service: &ConversationService,
    binding: &AgentInteractionBindingV1,
    attached: &AttachedProviderConnection,
    number: usize,
) {
    let intent = AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new(format!("turn-{number}")).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(format!("client-{number}")).unwrap(),
        input: format!("Prompt {number}"),
        requested_at_ms: now_ms().unwrap(),
    };
    service
        .start_turn(attached.commands.as_ref(), &intent, None)
        .await
        .unwrap();
}

async fn answer(
    service: &ConversationService,
    binding: &AgentInteractionBindingV1,
    attached: &AttachedProviderConnection,
    pending: &AgentPendingRequestV1,
    answer: Value,
) {
    service
        .answer_pending(
            attached.commands.as_ref(),
            &AgentPendingAnswerIntentV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                request_id: pending.request.request_id.clone(),
                client_message_id: pending.request.client_message_id.clone(),
                idempotency_key: format!("answer-{}", pending.request.request_id),
                answer,
                requested_at_ms: now_ms().unwrap(),
            },
        )
        .await
        .unwrap();
}

/// A turn is one prompt, and the agent's answer to it ends the turn. What
/// the agent thinks, says and does streams in between, each in its place.
#[tokio::test]
async fn a_turn_streams_thinking_replies_tools_and_plans_until_its_prompt_is_answered() {
    let (_temporary, service, binding, acp, attached) =
        attach_fake(Agent::in_mode("default"), ProviderPermissionModeV1::Default).await;
    let attached = attached.unwrap();

    send(&service, &binding, &attached, 1).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    acp.update(thought("m1", "Thinking"));
    acp.update(reply("m2", "Hello "));
    acp.update(reply("m2", "world"));
    acp.update(json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read notes", "status": "pending", "rawInput": {"path": "notes"}}));
    acp.update(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed", "rawOutput": "notes"}));
    acp.update(json!({"sessionUpdate": "plan", "entries": [{"content": "Read", "status": "completed", "priority": "high"}]}));
    acp.update(reply("m3", "Done"));
    acp.end_prompt(json!({"result": {"stopReason": "end_turn"}}))
        .await;

    let page = until(&service, &binding, |page| {
        turn_ends(page) == ["TurnCompleted"]
    })
    .await;
    assert_eq!(
        said(&page),
        [
            "User: Prompt 1",
            "Thought: Thinking",
            "Assistant: Hello world",
            "Tool Read notes Running",
            "Tool Read notes Completed",
            r#"Plan [{"content":"Read","priority":"high","status":"completed"}]"#,
            "Assistant: Done",
        ]
    );
    let prompt = acp
        .agent()
        .sent
        .iter()
        .find(|message| message["method"] == "session/prompt")
        .cloned();
    assert_eq!(
        prompt.unwrap()["params"],
        json!({"sessionId": SESSION, "prompt": [{"type": "text", "text": "Prompt 1"}], "clientMessageId": "client-1"})
    );
    let activity = attached.connection.activity().await.unwrap();
    assert!(!activity.working && !activity.attention_required);
}

/// Stop asks the agent to cancel, and its answer ends the turn as stopped.
/// A turn the agent fails ends with its own words and the reason.
#[tokio::test]
async fn a_stopped_turn_ends_canceled_and_a_failed_one_says_what_the_agent_said() {
    let (_temporary, service, binding, acp, attached) =
        attach_fake(Agent::in_mode("default"), ProviderPermissionModeV1::Default).await;
    let attached = attached.unwrap();

    send(&service, &binding, &attached, 1).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    let stop = AgentInterruptTurnRequestV1 {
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
        .interrupt_turn(&binding, &stop)
        .await
        .unwrap();
    until_agent(&acp, |agent| {
        agent
            .sent
            .iter()
            .any(|message| message["method"] == "session/cancel")
    })
    .await;
    acp.end_prompt(json!({"result": {"stopReason": "cancelled"}}))
        .await;
    until(&service, &binding, |page| {
        turn_ends(page) == ["TurnCanceled"]
    })
    .await;

    send(&service, &binding, &attached, 2).await;
    acp.end_prompt(json!({"error": {"code": -32000, "message": "Authentication required"}}))
        .await;
    let page = until(&service, &binding, |page| turn_ends(page).len() == 2).await;

    assert_eq!(
        turn_ends(&page),
        ["TurnCanceled", "TurnFailed authentication_failed"]
    );
    assert!(said(&page).contains(&"Error authentication_failed: Authentication required".into()));
}

/// The agent must not ask before less than the person chose. It may ask
/// before more, and a mode it takes is set at launch.
#[tokio::test]
async fn only_a_mode_that_asks_before_less_than_chosen_refuses_the_launch() {
    let wider = Agent {
        keeps_mode: true,
        ..Agent::in_mode("auto")
    };
    let (.., refused) = attach_fake(wider, ProviderPermissionModeV1::Default).await;
    let error = refused.err().expect("an agent in a wider mode is refused");
    assert_eq!(error.code, "provider_permission_mode_wider");

    let narrower = Agent {
        keeps_mode: true,
        ..Agent::in_mode("plan")
    };
    let (.., started) = attach_fake(narrower, ProviderPermissionModeV1::AutoEdit).await;
    assert!(started.is_ok());

    let (.., acp, started) =
        attach_fake(Agent::in_mode("auto"), ProviderPermissionModeV1::AutoEdit).await;
    assert!(started.is_ok());
    assert_eq!(acp.agent().mode, "accept-edits");
}

/// An approval shows on the permission card, whose answer picks the agent's
/// own one-time option.
#[tokio::test]
async fn an_approval_is_a_permission_card_answered_with_the_agents_own_option() {
    let (_temporary, service, binding, acp, attached) =
        attach_fake(Agent::in_mode("default"), ProviderPermissionModeV1::Default).await;
    let attached = attached.unwrap();
    send(&service, &binding, &attached, 1).await;

    acp.send(
        json!({"jsonrpc": "2.0", "id": 7, "method": "session/request_permission", "params": {
            "sessionId": SESSION,
            "toolCall": {"toolCallId": "t1", "title": "Run ls", "rawInput": {"command": "ls"}},
            "options": [
                {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
                {"optionId": "once", "name": "Allow", "kind": "allow_once"},
                {"optionId": "no", "name": "Reject", "kind": "reject_once"},
            ],
        }}),
    );
    let page = until(&service, &binding, |page| !page.pending_requests.is_empty()).await;
    let pending = &page.pending_requests[0];
    assert_eq!(pending.request.kind, AgentPendingRequestKindV1::Permission);
    assert_eq!(pending.request.payload["presentation"]["title"], "Run ls");
    assert_eq!(pending.request.payload["input"], json!({"command": "ls"}));
    assert!(
        attached
            .connection
            .activity()
            .await
            .unwrap()
            .attention_required
    );

    answer(
        &service,
        &binding,
        &attached,
        pending,
        json!({"decision": "allow"}),
    )
    .await;

    assert_eq!(
        acp.answer_to(json!(7)).await,
        json!({"outcome": {"outcome": "selected", "optionId": "once"}})
    );
    assert!(
        newest_page(&service, &binding)
            .await
            .pending_requests
            .is_empty()
    );

    // Dure takes no forms, so agy asks in its reply, and a form it sends
    // anyway is refused rather than shown.
    let initialize = acp.agent().sent[0].clone();
    assert_eq!(initialize["method"], "initialize");
    assert!(
        initialize["params"]["clientCapabilities"]
            .get("elicitation")
            .is_none()
    );
    acp.send(
        json!({"jsonrpc": "2.0", "id": 8, "method": "elicitation/create", "params": {
            "sessionId": SESSION, "mode": "form", "message": "Pick one",
            "requestedSchema": {"type": "object", "properties": {}},
        }}),
    );
    assert_eq!(
        acp.answer_to(json!(8)).await["message"],
        "Dure does not answer elicitation/create"
    );
    assert!(
        newest_page(&service, &binding)
            .await
            .pending_requests
            .is_empty()
    );
}

/// A backend that restarts during a turn finds the agent still running it.
/// The reattach adds what the agent said meanwhile from the newest turn of
/// the replay, without what the timeline holds or the turns before, and ends
/// the turn when the driver's receipt says it ended.
#[tokio::test]
async fn a_reattach_takes_up_the_turn_the_agent_ran_while_nobody_listened() {
    let (temporary, service, binding) = conversation_fixture("antigravity", SESSION).await;
    let (acp, attached) = attach_again(
        &temporary,
        &service,
        &binding,
        "first.sock",
        Agent::in_mode("default"),
        ProviderPermissionModeV1::Default,
    )
    .await;
    let attached = attached.unwrap();
    send(&service, &binding, &attached, 1).await;
    acp.update(reply("m0", "Earlier"));
    acp.end_prompt(json!({"result": {"stopReason": "end_turn"}}))
        .await;
    until(&service, &binding, |page| {
        turn_ends(page) == ["TurnCompleted"]
    })
    .await;
    send(&service, &binding, &attached, 2).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    acp.update(thought("m1", "Hmm"));
    acp.update(reply("m2", "Hel"));
    until(&service, &binding, |page| {
        page.live_text.iter().any(|text| text.text == "Hel")
    })
    .await;
    drop(acp);
    drop(attached);

    let binding = service
        .binding(&binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    let agent = Agent {
        replay: vec![
            prompted("Prompt 1"),
            reply("m0", "Earlier"),
            prompted("Prompt 2"),
            thought("m1", "Hmm"),
            reply("m2", "Hel"),
            reply("m2", "lo"),
        ],
        receipts: BTreeMap::from([("client-2".into(), json!({"status": "pending"}))]),
        ..Agent::in_mode("default")
    };
    let (acp, attached) = attach_again(
        &temporary,
        &service,
        &binding,
        "second.sock",
        agent,
        ProviderPermissionModeV1::Default,
    )
    .await;
    let _attached = attached.unwrap();
    acp.update(reply("m2", " there"));
    acp.agent().receipts.insert(
        "client-2".into(),
        json!({"status": "answered", "answer": {"result": {"stopReason": "end_turn"}}}),
    );

    let page = until(&service, &binding, |page| turn_ends(page).len() == 2).await;
    assert_eq!(turn_ends(&page), ["TurnCompleted", "TurnCompleted"]);
    assert_eq!(
        said(&page),
        [
            "User: Prompt 1",
            "Assistant: Earlier",
            "User: Prompt 2",
            "Thought: Hmm",
            "Assistant: Hello there",
        ]
    );
}
