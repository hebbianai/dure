use std::sync::Mutex as StdMutex;

use dure_backend_client::local_stream::LocalListener;
use futures_util::{SinkExt, StreamExt};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::{accept_async, tungstenite::Message};

use super::*;
use crate::provider_timeline_journal::HydratedTimeline;
use crate::timeline_bridge_test_support::{
    ConversationService, conversation_fixture, conversation_with_reference, newest_page,
    outlive_the_first_receipt, replace_runtime, turn_ends,
};

const SESSION: &str = "acp-session-1";

/// What the ACP driver and its agent answer, as one.
#[derive(Default)]
struct Agent {
    /// The mode the agent reports, and whether it refuses to change it.
    mode: String,
    keeps_mode: bool,
    without_modes: bool,
    /// The updates `session/load` replays before its answer.
    replay: Vec<Value>,
    /// The session's `configOptions`, if it lists any.
    options: Option<Value>,
    /// The options it lists once its model is set, if they change.
    options_of_model: Option<Value>,
    /// The requests the driver says the agent still waits on.
    open: Vec<Value>,
    /// The driver's prompt receipts, by client message ID.
    receipts: BTreeMap<String, Value>,
    skip_next_status: bool,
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
        let mut session = json!({"sessionId": SESSION, "modes": {"currentModeId": self.mode}});
        if self.without_modes {
            session["modes"].take();
        }
        if let Some(options) = &self.options {
            session["configOptions"] = options.clone();
        }
        let result = match method {
            "initialize" => json!({"protocolVersion": 1}),
            "session/new" => session,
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
            "_dure/prompt_status" if std::mem::take(&mut self.skip_next_status) => return vec![],
            "_dure/prompt_status" => {
                let message = message["params"]["clientMessageId"].as_str().unwrap();
                self.receipts
                    .get(message)
                    .cloned()
                    .unwrap_or_else(|| json!({"status": "missing"}))
            }
            "_dure/open_requests" => json!({"requests": self.open}),
            "session/set_config_option" => match self.options_of_model.clone() {
                Some(options) => json!({"configOptions": options}),
                None => json!({}),
            },
            "session/prompt" => {
                self.prompt = Some(id);
                return Vec::new();
            }
            "_dure/steer" if !self.open.is_empty() => {
                return vec![
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": "Answer it first"}}),
                ];
            }
            "_dure/steer" => json!({}),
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

/// A reply chunk that names no message.
fn unnamed(text: &str) -> Value {
    json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}})
}

fn tool(id: &str, title: &str, status: &str) -> Value {
    json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": title, "status": status})
}

fn tool_done(id: &str) -> Value {
    json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "status": "completed"})
}

/// The agent's request `id` for approval to run `ls`.
fn permission(id: u64) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "session/request_permission", "params": {
        "sessionId": SESSION,
        "toolCall": {"toolCallId": "t1", "title": "Run ls", "rawInput": {"command": "ls"}},
        "options": [
            {"optionId": "once", "name": "Allow", "kind": "allow_once"},
            {"optionId": "no", "name": "Reject", "kind": "reject_once"},
        ],
    }})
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
    fn start(listener: LocalListener, agent: Agent) -> Self {
        let agent = Arc::new(StdMutex::new(agent));
        let (to_bridge, mut outgoing) = mpsc::unbounded_channel::<Value>();
        let server = tokio::spawn({
            let agent = Arc::clone(&agent);
            async move {
                let stream = crate::fixture_stream::accepted(&listener).await;
                let mut socket = accept_async(stream).await.unwrap();
                loop {
                    let replies = tokio::select! {
                        biased;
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
            body @ AgentTimelineItemBodyV1::ProviderEvidence { .. } => {
                AgentTurnFailureCauseV1::read(body).map(|cause| format!("Cause {:?}", cause.error))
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
    let (acp, attached) = attach_again(
        &temporary,
        &service,
        &binding,
        "agent.sock",
        agent,
        settings(mode),
    )
    .await;
    (temporary, service, binding, acp, attached)
}

async fn attach_again(
    temporary: &TempDir,
    service: &Arc<ConversationService>,
    binding: &AgentInteractionBindingV1,
    socket: &str,
    agent: Agent,
    settings: ProviderTurnSettings,
) -> (FakeAcp, Result<AttachedProviderConnection, Error>) {
    let endpoint = crate::fixture_stream::endpoint(temporary.path(), socket);
    let acp = FakeAcp::start(LocalListener::bind(&endpoint).unwrap(), agent);
    let login = AttachLogin::Serves {
        home: None,
        running: false,
    };
    let attached = attach_inner(
        binding,
        &endpoint,
        temporary.path(),
        login,
        &settings,
        Arc::clone(service),
        std::future::ready(None),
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
    send_text(
        service,
        binding,
        attached,
        number,
        &format!("Prompt {number}"),
    )
    .await;
}

async fn send_text(
    service: &ConversationService,
    binding: &AgentInteractionBindingV1,
    attached: &AttachedProviderConnection,
    number: usize,
    text: &str,
) {
    let intent = AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new(format!("turn-{number}")).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(format!("client-{number}")).unwrap(),
        input: text.into(),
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

/// A new conversation and one opened again both get Dure's tools, for their
/// own agent, and the words that say which agent that is.
#[tokio::test]
async fn a_conversation_opens_with_dures_tools_for_its_agent() {
    for (reference, method) in [(None, "session/new"), (Some(SESSION), "session/load")] {
        let (temporary, service, binding) =
            conversation_with_reference("antigravity", reference).await;
        let endpoint = crate::fixture_stream::endpoint(temporary.path(), "agent.sock");
        let acp = FakeAcp::start(
            LocalListener::bind(&endpoint).unwrap(),
            Agent::in_mode("default"),
        );
        let _attached = attach_inner(
            &binding,
            &endpoint,
            temporary.path(),
            AttachLogin::Serves {
                home: None,
                running: false,
            },
            &settings(ProviderPermissionModeV1::Default),
            Arc::clone(&service),
            std::future::ready(Some(DureTools {
                command: "/opt/dure".into(),
                args: vec!["relay".into()],
            })),
        )
        .await
        .unwrap();
        let agent = acp.agent();
        let opened = agent
            .sent
            .iter()
            .find(|message| message["method"] == method);
        let params = &opened.unwrap()["params"];
        assert_eq!(params["mcpServers"][0]["name"], "dure-orchestration");
        assert_eq!(
            params["mcpServers"][0]["env"],
            json!([{"name": "DURE_AGENT_ID", "value": binding.agent_id}])
        );
        let words = params["_meta"]["antigravity"]["systemPrompt"]["append"].as_str();
        assert!(words.unwrap().contains(binding.agent_id.as_str()));
    }
}

/// A conversation that began in a terminal opens in Chat with what it said:
/// the timeline holds none of it, and the agent's replay all of it.
#[tokio::test]
async fn a_conversation_from_a_terminal_opens_with_its_history() {
    let agent = Agent {
        replay: vec![
            prompted("Read the notes"),
            thought("step-1", "They are short"),
            tool("t1", "Read notes", "completed"),
            reply("step-2", "Two items"),
            prompted("Do the first"),
            reply("step-3", "Done"),
        ],
        ..Agent::in_mode("default")
    };
    let (_temporary, service, binding, _acp, attached) =
        attach_fake(agent, ProviderPermissionModeV1::Default).await;
    let _attached = attached.unwrap();
    let page = newest_page(&service, &binding).await;
    assert_eq!(
        said(&page),
        [
            "User: Read the notes",
            "Thought: They are short",
            "Tool Read notes Completed",
            "Assistant: Two items",
            "User: Do the first",
            "Assistant: Done",
        ]
    );
    assert_eq!(page.active_turn, None);
    assert_eq!(turn_ends(&page), ["TurnCompleted", "TurnCompleted"]);
}

/// Chat, then a terminal, then Chat again: only what the terminal added is
/// new. A turn that failed in Chat left no reply to know it by, only its
/// prompt; one that failed in the terminal is no failure of now, which
/// recovery would send again.
#[tokio::test]
async fn a_conversation_back_from_a_terminal_adds_only_the_turns_that_ran_there() {
    const QUOTA: &str = "You have exhausted your quota on this model.";
    let (temporary, service, binding, acp, attached) =
        attach_fake(Agent::in_mode("default"), ProviderPermissionModeV1::Default).await;
    let attached = attached.unwrap();
    send(&service, &binding, &attached, 1).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    acp.update(reply("step-1", "First"));
    acp.end_prompt(json!({"result": {"stopReason": "end_turn"}}))
        .await;
    until(&service, &binding, |page| turn_ends(page).len() == 1).await;
    send(&service, &binding, &attached, 2).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    acp.update(failure("step-3", "Busy"));
    acp.end_prompt(json!({"result": {"stopReason": "end_turn"}}))
        .await;
    until(&service, &binding, |page| turn_ends(page).len() == 2).await;
    drop(acp);
    drop(attached);

    let chat = [
        prompted("Prompt 1"),
        reply("step-1", "First"),
        prompted("Prompt 2"),
        failure("step-3", "Busy"),
    ];
    let terminal = [
        prompted("Prompt 1"),
        reply("step-5", "Again"),
        prompted("Go on"),
        failure("step-7", QUOTA),
    ];
    let warned = format!("Assistant: \n⚠ {QUOTA}\n");
    let all = [
        "User: Prompt 1",
        "Assistant: First",
        "User: Prompt 2",
        "Error provider_error: Busy",
        "User: Prompt 1",
        "Assistant: Again",
        "User: Go on",
        warned.as_str(),
    ];
    // A restart in Chat adds nothing; nor does one after the terminal's
    // turns are in.
    for (socket, replay, shown) in [
        ("restart.sock", chat.to_vec(), 4),
        ("back.sock", [&chat[..], &terminal[..]].concat(), 8),
        ("later.sock", [&chat[..], &terminal[..]].concat(), 8),
    ] {
        let binding = service
            .binding(&binding.interaction_session_id)
            .await
            .unwrap()
            .unwrap();
        let agent = Agent {
            replay,
            ..Agent::in_mode("default")
        };
        let (_acp, attached) = attach_again(
            &temporary,
            &service,
            &binding,
            socket,
            agent,
            settings(ProviderPermissionModeV1::Default),
        )
        .await;
        let _attached = attached.unwrap();
        let page = newest_page(&service, &binding).await;
        assert_eq!(said(&page), all[..shown], "{socket}");
        if shown == 8 {
            assert_eq!(page.latest_failure, None);
        }
    }
}

/// What an attach adds to `rows` for `replay`, in words.
fn added(replay: &[Value], rows: &[AgentTimelineRowV1]) -> Vec<String> {
    let timeline = HydratedTimeline {
        rows: rows.to_vec(),
        ..HydratedTimeline::default()
    };
    replayed(replay, &timeline)
        .iter()
        .filter_map(|row| match &row.body {
            AgentTimelineItemBodyV1::Message { markdown, .. } => Some(markdown.clone()),
            _ => None,
        })
        .collect()
}

fn replayed(replay: &[Value], timeline: &HydratedTimeline) -> Vec<AgentTimelineItemDraftV1> {
    let replay: Vec<Value> = replay.iter().map(|u| update(u)["params"].clone()).collect();
    history::missing_rows(SESSION, &epoch(1), replay.iter(), timeline, 1).unwrap()
}

fn epoch(number: usize) -> AgentTimelineEpochV1 {
    AgentTimelineEpochV1::new(format!("epoch-{number}")).unwrap()
}

/// Row `sequence` of the timeline, in Chat turn `turn`.
fn held(sequence: i64, turn: &str, body: AgentTimelineItemBodyV1) -> AgentTimelineRowV1 {
    let context = TurnContext {
        turn_id: AgentTurnIdV1::new(turn).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(turn).unwrap(),
    };
    let key = format!("row:{sequence}");
    row_at(
        sequence,
        item(SESSION, &key, Some(&context), body, 1).unwrap(),
    )
}

fn row_at(sequence: i64, item: AgentTimelineItemDraftV1) -> AgentTimelineRowV1 {
    let epoch = epoch(1);
    AgentTimelineRowV1 {
        cursor: AgentTimelineCursorV1 { epoch, sequence },
        item,
    }
}

fn sent(text: &str) -> AgentTimelineItemBodyV1 {
    AgentTimelineItemBodyV1::Message {
        role: AgentTimelineMessageRoleV1::User,
        markdown: text.into(),
    }
}

/// Chat turns that left no reply are known by what Dure sent, in order,
/// however the timeline's pages were read.
#[test]
fn a_chat_turn_without_a_reply_is_known_by_its_prompt() {
    let goal = AgentTimelineItemBodyV1::GoalContinuation {
        objective: "Ship it".into(),
        goal_revision: 3,
    };
    // Recovery sends the text of an earlier revision again.
    let goal_input = "Dure is continuing the explicit goal for agent a, revision 2. Ship it";
    let replay = [
        prompted("continue"),
        failure("step-1", "Busy"),
        prompted(goal_input),
        failure("step-2", "Busy"),
        prompted("fix X"),
        reply("step-4", "Fixed"),
        prompted("continue"),
        reply("step-6", "Went on"),
    ];
    // The newest page first.
    let rows = [held(9, "goal", goal), held(1, "first", sent("continue"))];
    let terminal = ["fix X", "Fixed", "continue", "Went on"];
    assert_eq!(added(&replay, &rows), terminal);
}

/// agy replays a stopped prompt with nothing after it: it is a turn of its
/// own, not the start of the next one.
#[test]
fn a_stopped_prompt_stays_apart_from_the_next() {
    let replay = [
        prompted("Stopped"),
        prompted("Next"),
        reply("step-2", "Done"),
    ];
    let rows = [held(1, "stopped", sent("Stopped"))];
    assert_eq!(added(&replay, &rows), ["Next", "Done"]);
    let first = replayed(&replay[..1], &HydratedTimeline::default());
    let imported: Vec<_> = (1..).zip(first).map(|(at, row)| row_at(at, row)).collect();
    assert_eq!(added(&replay, &imported), ["Next", "Done"]);
}

/// A message Chat refused or lost, sent again in a terminal, ran there.
#[test]
fn a_prompt_that_never_ran_hides_no_turn_with_the_same_words() {
    let rows = [held(1, "refused", sent("Go"))];
    let replay = [prompted("Go"), reply("step-1", "Gone")];
    assert_eq!(added(&replay, &rows), ["Go", "Gone"]);
}

/// A turn that ended while its runtime was replaced stays before the Chat
/// turn that failed after it: added now, it would hide that failure.
#[test]
fn no_turn_is_added_before_one_the_timeline_holds() {
    let rows = [held(1, "cut", sent("One")), held(2, "failed", sent("Two"))];
    let replay = [
        prompted("One"),
        reply("step-1", "Done"),
        prompted("Two"),
        failure("step-3", "Busy"),
    ];
    assert_eq!(added(&replay, &rows), Vec::<String>::new());
}

/// An older Dure left a terminal turn out and Chat went on after it: the Chat
/// turn that failed since is still known, so its failure stays the newest.
#[test]
fn a_terminal_turn_left_out_before_hides_no_chat_turn_after_it() {
    let rows = [held(1, "failed", sent("Two"))];
    let replay = [
        prompted("In the terminal"),
        reply("step-1", "Done"),
        prompted("Two"),
        failure("step-3", "Busy"),
        prompted("Three"),
        reply("step-5", "New"),
    ];
    assert_eq!(added(&replay[..4], &rows), Vec::<String>::new());
    assert_eq!(added(&replay, &rows), ["Three", "New"]);
}

/// The rows that Dure 0.3.93 and older wrote name OpenCode's messages, so the
/// first replay over ACP adds only the turns after them. What OpenCode told
/// the model itself is no turn, and a prompt in parts is one.
#[test]
fn opencodes_older_rows_hold_their_turns() {
    let part = |message: &str, text: &str| json!({"sessionUpdate": "user_message_chunk", "messageId": message, "content": {"type": "text", "text": text}});
    let mut internal = part("msg_5", "Continue if you have next steps");
    internal["content"]["annotations"] = json!({"audience": ["assistant"]});
    let replay = [
        part("msg_1", "One"),
        reply("msg_2", "Done"),
        part("msg_3", "Two, "),
        part("msg_3", "in parts"),
        reply("msg_4", "Summary"),
        internal,
        reply("msg_6", "Done too"),
    ];
    let mut row = held(1, "older", sent("One"));
    row.item.provider_message_id = Some(AgentProviderMessageIdV1::new("opencode-msg_1").unwrap());
    let new = ["Two, in parts", "Summary", "Done too"];
    assert_eq!(added(&replay, &[row.clone()]), new);
    row.item.provider_message_id = Some(AgentProviderMessageIdV1::new("opencode-msg_6").unwrap());
    assert_eq!(added(&replay, &[row.clone()]), Vec::<String>::new());
    // The same prompt again in a terminal, after that turn ended.
    row.item.provider_message_id = Some(AgentProviderMessageIdV1::new("opencode-msg_1").unwrap());
    let again = [
        part("msg_1", "One"),
        reply("msg_2", "Done"),
        part("msg_3", "One"),
        reply("msg_4", "Done again"),
    ];
    assert_eq!(added(&again, &[row.clone()]), ["One", "Done again"]);
    // Rows before Dure 0.2.72 name only the prompt, one Dure sent or not.
    row.item.provider_message_id = None;
    row.item.client_message_id = Some(AgentClientMessageIdV1::new("opencode-user-msg_1").unwrap());
    assert_eq!(added(&replay, &[row.clone()]), new);
    let sent_by_dure = format!("msg_dure_{}", digest("client-1"));
    let replay = [part(&sent_by_dure, "One"), reply("msg_2", "Done")];
    row.item.client_message_id = Some(AgentClientMessageIdV1::new("client-1").unwrap());
    assert_eq!(added(&replay, &[row]), Vec::<String>::new());
}

/// A terminal that undoes a turn and runs another puts it in the same place.
#[test]
fn a_turn_in_the_place_of_an_undone_one_is_added() {
    let turn = |id: &str, text: &str| {
        let mut prompt = prompted(text);
        prompt["messageId"] = json!(id);
        [
            prompt,
            reply(&format!("{id}-reply"), &format!("{text} done")),
        ]
    };
    let before = [turn("a", "One"), turn("b", "Two")].concat();
    let rows = replayed(&before, &HydratedTimeline::default());
    let rows: Vec<_> = (1..).zip(rows).map(|(at, row)| row_at(at, row)).collect();
    let after = [turn("a", "One"), turn("c", "Three")].concat();
    assert_eq!(added(&after, &rows), ["Three", "Three done"]);
}

/// OpenCode records a turn's prompt once more when it compacts during it.
#[test]
fn a_prompt_repeated_after_a_compaction_is_no_turn_of_its_own() {
    let named = |id: &str, text: &str| {
        let mut prompt = prompted(text);
        prompt["messageId"] = json!(id);
        prompt
    };
    let mut replay = vec![named("a", "Go"), reply("b", "Summary"), named("c", "Go")];
    assert_eq!(added(&replay, &[]), ["Go", "Summary"]);
    let start = |replay: &[Value]| {
        let replay: Vec<_> = replay
            .iter()
            .map(|shown| update(shown)["params"].clone())
            .collect();
        history::newest_turn(SESSION, replay.iter(), &HydratedTimeline::default(), None)
    };
    assert_eq!(start(&replay), Some(0));
    replay.push(reply("d", "Gone"));
    assert_eq!(start(&replay), Some(0));
    replay.push(named("e", "Next"));
    assert_eq!(start(&replay), Some(4));
}

/// Back in a conversation after another one, its rows are new ones: the store
/// takes no ID of an earlier epoch again.
#[test]
fn a_conversation_opened_again_has_new_rows() {
    let replay: Vec<Value> = [prompted("Go"), reply("step-1", "Gone")]
        .iter()
        .map(|shown| update(shown)["params"].clone())
        .collect();
    let ids = |number| -> std::collections::BTreeSet<_> {
        let empty = HydratedTimeline::default();
        let rows = history::missing_rows(SESSION, &epoch(number), replay.iter(), &empty, 1);
        rows.unwrap().into_iter().map(|row| row.item_id).collect()
    };
    assert_eq!(ids(1).len(), 4);
    assert!(ids(1).is_disjoint(&ids(2)));
}

/// The next attach goes on with an import that was cut off inside a turn, and
/// adds nothing to a whole one. A NUL stops neither.
#[test]
fn an_import_that_was_cut_off_goes_on() {
    let replay = [prompted("G\0o"), reply("step-1", "Go\0ne")];
    let rows = replayed(&replay, &HydratedTimeline::default());
    let all: Vec<_> = (1..).zip(rows).map(|(at, row)| row_at(at, row)).collect();
    assert_eq!(added(&replay, &all), Vec::<String>::new());
    let words = ["G\u{FFFD}o", "Go\u{FFFD}ne"];
    assert_eq!(added(&replay, &all[..2]), words);
    assert!(history::is_replayed(all[0].item.turn_id.as_ref().unwrap()));
}

/// The message agy 1.6.4 ends a failed turn with, whole in one chunk.
fn failure(message: &str, words: &str) -> Value {
    reply(message, &format!("\n⚠ {words}\n"))
}

/// agy answers a failed turn's prompt as it answers a finished one's, and
/// says only in a last message of its own that the turn failed (#1925).
#[tokio::test]
async fn a_turn_whose_last_message_is_the_agents_failure_ends_failed_with_its_words() {
    const QUOTA: &str = "You have exhausted your quota on this model.";
    const CAUSE: &str = "Cause Some(\"model_quota_exhausted\")";
    let (temporary, service, binding, acp, attached) =
        attach_fake(Agent::in_mode("default"), ProviderPermissionModeV1::Default).await;
    let attached = attached.unwrap();
    let end_turn = || json!({"result": {"stopReason": "end_turn"}});

    send(&service, &binding, &attached, 1).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    acp.update(reply("step-1", "I will start"));
    acp.update(failure("step-2", QUOTA));
    acp.update(reply("step-2", ""));
    acp.update(unnamed(""));
    acp.end_prompt(end_turn()).await;
    let page = until(&service, &binding, |page| turn_ends(page).len() == 1).await;
    assert_eq!(turn_ends(&page), ["TurnFailed usage_limit"]);
    let failed = format!("Error usage_limit: {QUOTA}");
    assert_eq!(
        said(&page),
        [
            "User: Prompt 1",
            "Assistant: I will start",
            CAUSE,
            failed.as_str()
        ]
    );

    // A warning the agent goes on after is its text, in its place, and so is
    // one in a turn the person stopped.
    send(&service, &binding, &attached, 2).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    acp.update(failure("step-4", "Careful"));
    acp.update(tool("t1", "Read notes", "completed"));
    acp.update(reply("step-6", "Done"));
    acp.end_prompt(end_turn()).await;
    until(&service, &binding, |page| turn_ends(page).len() == 2).await;
    send(&service, &binding, &attached, 3).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    acp.update(failure("step-8", "Stopping"));
    acp.end_prompt(json!({"result": {"stopReason": "cancelled"}}))
        .await;
    let page = until(&service, &binding, |page| turn_ends(page).len() == 3).await;
    assert_eq!(
        turn_ends(&page)[1..],
        ["TurnCompleted".to_owned(), "TurnCanceled".to_owned()]
    );
    assert_eq!(
        said(&page)[4..],
        [
            "User: Prompt 2",
            "Assistant: \n⚠ Careful\n",
            "Tool Read notes Completed",
            "Assistant: Done",
            "User: Prompt 3",
            "Assistant: \n⚠ Stopping\n",
        ]
    );

    // A turn that failed while no backend listened reads the same.
    send(&service, &binding, &attached, 4).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    attached.handler.abort();
    drop((attached, acp));
    let current = service
        .binding(&binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    let agent = Agent {
        replay: vec![prompted("Prompt 4"), failure("step-10", QUOTA)],
        receipts: BTreeMap::from([(
            "client-4".into(),
            json!({"status": "answered", "answer": end_turn()}),
        )]),
        ..Agent::in_mode("default")
    };
    let (acp, attached) = attach_again(
        &temporary,
        &service,
        &current,
        "again.sock",
        agent,
        settings(ProviderPermissionModeV1::Default),
    )
    .await;
    let attached = attached.unwrap();
    let page = until(&service, &binding, |page| turn_ends(page).len() == 4).await;
    assert_eq!(turn_ends(&page)[3], "TurnFailed usage_limit");
    assert_eq!(
        said(&page)[10..],
        ["User: Prompt 4", CAUSE, failed.as_str()]
    );

    // A limit inside agy's wording shows the provider's sentence. Any other
    // words are a failure, though they speak of a quota.
    let refused = |status: &str, message: &str| {
        format!(
            "agent executor error: generating and executing: \
             Error {status}, Message: {message}, Status: RESOURCE_EXHAUSTED, Details: []"
        )
    };
    let server = refused("500", "quota reached");
    for (index, (words, reason, shown)) in [
        (
            refused("429", "5-hour usage limit reached"),
            "usage_limit",
            "5-hour usage limit reached",
        ),
        (
            refused("429", "individual quota reached"),
            "usage_limit",
            "individual quota reached",
        ),
        (
            refused("429", "Too many requests"),
            "rate_limit",
            "Too many requests",
        ),
        (server.clone(), "provider_error", server.as_str()),
        (
            "Could not read the quota settings.".into(),
            "provider_error",
            "Could not read the quota settings.",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        send(&service, &binding, &attached, index + 5).await;
        until_agent(&acp, |agent| agent.prompt.is_some()).await;
        acp.update(failure(&format!("step-{}", index + 12), &words));
        acp.end_prompt(end_turn()).await;
        let page = until(&service, &binding, |page| {
            turn_ends(page).len() == index + 5
        })
        .await;
        assert_eq!(turn_ends(&page)[index + 4], format!("TurnFailed {reason}"));
        assert_eq!(
            said(&page).last().unwrap(),
            &format!("Error {reason}: {shown}")
        );
        // Only agy's own sentence is about the model that ran.
        assert_eq!(said(&page).iter().filter(|row| *row == CAUSE).count(), 2);
    }
}

/// A warning the timeline holds as live text, replayed whole to a reattach,
/// is shown once when the turn goes on after it.
#[tokio::test]
async fn a_replayed_warning_the_timeline_holds_is_shown_once() {
    let (temporary, service, binding, acp, attached) =
        attach_fake(Agent::in_mode("default"), ProviderPermissionModeV1::Default).await;
    let attached = attached.unwrap();
    send(&service, &binding, &attached, 1).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    acp.update(reply("step-1", "\n⚠ Care"));
    acp.update(reply("step-1", "ful\n"));
    until(&service, &binding, |page| {
        page.live_text
            .iter()
            .any(|text| text.text == "\n⚠ Careful\n")
    })
    .await;
    attached.handler.abort();
    drop((attached, acp));
    let current = service
        .binding(&binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    let agent = Agent {
        replay: vec![prompted("Prompt 1"), failure("step-1", "Careful")],
        receipts: BTreeMap::from([("client-1".into(), json!({"status": "pending"}))]),
        ..Agent::in_mode("default")
    };
    let (acp, attached) = attach_again(
        &temporary,
        &service,
        &current,
        "again.sock",
        agent,
        settings(ProviderPermissionModeV1::Default),
    )
    .await;
    let _attached = attached.unwrap();
    acp.update(reply("step-2", "Done"));
    acp.agent().receipts.insert(
        "client-1".into(),
        json!({"status": "answered", "answer": {"result": {"stopReason": "end_turn"}}}),
    );
    let page = until(&service, &binding, |page| turn_ends(page).len() == 1).await;
    assert_eq!(turn_ends(&page), ["TurnCompleted"]);
    assert_eq!(
        said(&page),
        [
            "User: Prompt 1",
            "Assistant: \n⚠ Careful\n",
            "Assistant: Done"
        ]
    );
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
    let inputs: Vec<_> = page
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Tool { input, .. } => Some(input.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        inputs,
        [None, Some(json!({"path": "notes"}))],
        "the ended call has its input"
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

#[tokio::test]
async fn long_tool_titles_use_tool_summary_or_clip_within_the_contract_bound() {
    let (_temporary, service, binding, acp, attached) =
        attach_fake(Agent::in_mode("default"), ProviderPermissionModeV1::Default).await;
    let attached = attached.unwrap();

    send(&service, &binding, &attached, 1).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    let huge_command = format!("python3 -c 'print(\"{}\")'", "가".repeat(500));
    acp.update(json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "t-summary",
        "title": huge_command,
        "status": "completed",
        "rawInput": {
            "CommandLine": huge_command,
            "toolSummary": "Inspect SQLite timeline"
        }
    }));
    let huge_title_only = format!("echo \"{}\"\nsecond line", "x".repeat(1200));
    acp.update(json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "t-clipped",
        "title": huge_title_only,
        "status": "completed",
        "rawInput": {
            "CommandLine": huge_title_only
        }
    }));
    acp.end_prompt(json!({"result": {"stopReason": "end_turn"}}))
        .await;

    let page = until(&service, &binding, |page| {
        turn_ends(page) == ["TurnCompleted"]
    })
    .await;
    let tools: Vec<_> = page
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Tool {
                tool_call_id,
                name,
                input,
                ..
            } => Some((tool_call_id.as_str(), name.as_str(), input.is_some())),
            _ => None,
        })
        .collect();
    assert_eq!(tools.len(), 2, "{tools:?}");
    assert_eq!(tools[0], ("t-summary", "Inspect SQLite timeline", true));
    assert_eq!(tools[1].0, "t-clipped");
    assert!(tools[1].1.len() <= dure_app::MAX_AGENT_TIMELINE_TOOL_NAME_BYTES_V1);
    assert!(tools[1].1.ends_with('…'));
    assert!(!tools[1].1.contains('\n'));
    assert!(tools[1].2);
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
    acp.send(permission(5));
    until(&service, &binding, |page| !page.pending_requests.is_empty()).await;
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
    // A client that cancels answers the approvals it holds as cancelled.
    assert_eq!(
        acp.answer_to(json!(5)).await,
        json!({"outcome": {"outcome": "cancelled"}})
    );
    // So is one the agent asks before it reads the cancel.
    acp.send(permission(6));
    assert_eq!(
        acp.answer_to(json!(6)).await,
        json!({"outcome": {"outcome": "cancelled"}})
    );
    acp.end_prompt(json!({"result": {"stopReason": "cancelled"}}))
        .await;
    let page = until(&service, &binding, |page| {
        turn_ends(page) == ["TurnCanceled"] && page.pending_requests.is_empty()
    })
    .await;
    assert!(
        !said(&page)
            .iter()
            .any(|row| row.contains("approval_closed"))
    );

    send(&service, &binding, &attached, 2).await;
    acp.end_prompt(json!({"error": {"code": -32000, "message": "Authentication required"}}))
        .await;
    until(&service, &binding, |page| turn_ends(page).len() == 2).await;
    // Other refusals share ACP's sign-in code.
    send(&service, &binding, &attached, 3).await;
    acp.end_prompt(json!({"error": {"code": -32000, "message": "Quota exhausted"}}))
        .await;
    until(&service, &binding, |page| turn_ends(page).len() == 3).await;
    // OpenCode names the provider's refusal after JSON-RPC's own words.
    send(&service, &binding, &attached, 4).await;
    acp.end_prompt(json!({"error": {"code": -32603, "message": "Internal error: No such key"}}))
        .await;
    let page = until(&service, &binding, |page| turn_ends(page).len() == 4).await;

    assert_eq!(
        turn_ends(&page),
        [
            "TurnCanceled",
            "TurnFailed authentication_failed",
            "TurnFailed provider_error",
            "TurnFailed provider_error"
        ]
    );
    assert!(said(&page).contains(&"Error provider_error: No such key".into()));
    assert!(said(&page).contains(&"Error authentication_failed: Authentication required".into()));
    assert!(said(&page).contains(&"Error provider_error: Quota exhausted".into()));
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

    // agy names Dure's models and thinking levels in its options.
    let (temporary, service, binding) = conversation_fixture("antigravity", SESSION).await;
    let model = json!({"id": "model", "category": "model", "currentValue": "gemini-4-neon"});
    let thought =
        json!({"id": "thought_level", "category": "thought_level", "currentValue": "high"});
    let agent = Agent {
        options: Some(json!([model, thought])),
        ..Agent::in_mode("default")
    };
    let model = AgentSpawnModelSelectionV1::parse("gemini-4-carbon").unwrap();
    let effort = AgentSpawnEffortSelectionV1::parse("low").unwrap();
    let mode = ProviderPermissionModeV1::Default;
    let chosen = ProviderTurnSettings::new(mode, Some(model), Some(effort));
    let (acp, started) =
        attach_again(&temporary, &service, &binding, "model.sock", agent, chosen).await;
    assert!(started.is_ok());
    let set: Vec<Value> = acp
        .agent()
        .sent
        .iter()
        .filter(|message| message["method"] == "session/set_config_option")
        .map(|message| message["params"].clone())
        .collect();
    assert_eq!(
        set,
        [
            json!({"sessionId": SESSION, "configId": "model", "value": "gemini-4-carbon"}),
            json!({"sessionId": SESSION, "configId": "thought_level", "value": "low"}),
        ]
    );
}

/// OpenCode has no permission modes, lists the thinking levels of the model
/// that is set, and opens a conversation in the mode a terminal left it in.
#[tokio::test]
async fn a_conversation_a_terminal_left_planning_builds_in_chat() {
    let option = |category: &str, value: &str| json!({"id": category, "category": category, "currentValue": value});
    let (temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let agent = Agent {
        options: Some(json!([option("model", "one"), option("mode", "plan")])),
        options_of_model: Some(json!([
            {"id": "model", "category": "model", "currentValue": "fixture/two", "options": [
                {"value": "fixture/one", "name": "Fixture/One"},
                {"value": "fixture/two", "name": "Fixture/Two"},
            ]},
            option("mode", "build"),
            {"id": "thought_level", "category": "thought_level", "currentValue": "low", "options": [
                {"value": "low"}, {"value": "high"}, {"value": "default"},
            ]},
        ])),
        without_modes: true,
        ..Agent::default()
    };
    let chosen = ProviderTurnSettings::new(
        ProviderPermissionModeV1::Default,
        Some(AgentSpawnModelSelectionV1::parse("fixture/two").unwrap()),
        Some(AgentSpawnEffortSelectionV1::parse("high").unwrap()),
    );
    let (acp, started) =
        attach_again(&temporary, &service, &binding, "open.sock", agent, chosen).await;
    let attached = started.unwrap();
    let sent = acp.agent().sent.clone();
    let set: Vec<_> = sent
        .iter()
        .filter(|message| message["method"] == "session/set_config_option")
        .map(|message| (&message["params"]["configId"], &message["params"]["value"]))
        .collect();
    assert_eq!(
        set,
        [
            (&json!("mode"), &json!("build")),
            (&json!("model"), &json!("fixture/two")),
            (&json!("thought_level"), &json!("high")),
        ]
    );
    assert!(
        sent.iter()
            .all(|message| message["method"] != "session/set_mode")
    );

    // OpenCode answers a turn stopped while it waits to ask the model again
    // as if it had finished.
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
    let commands = &attached.commands;
    commands.interrupt_turn(&binding, &stop).await.unwrap();
    acp.end_prompt(json!({"result": {"stopReason": "end_turn"}}))
        .await;
    let page = until(&service, &binding, |page| !turn_ends(page).is_empty()).await;
    assert_eq!(turn_ends(&page), ["TurnCanceled"]);
    let models = page.rows.iter().find_map(|row| match &row.item.body {
        AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. }
            if kind == "provider_catalog" =>
        {
            Some(&value["models"])
        }
        _ => None,
    });
    let model = |value: &str, name: &str, efforts: &[&str]| json!({"value": value, "displayName": name, "supportsEffort": !efforts.is_empty(), "supportedEffortLevels": efforts});
    assert_eq!(
        models,
        Some(&json!([
            model("fixture/one", "One", &[]),
            model("fixture/two", "Two", &["low", "high"]),
        ]))
    );
}

/// An OpenCode of Dure 0.3.93 went on with a turn after the update that left
/// it running, so its replacement closed the turn. The rest of the turn is on
/// the timeline once, after the rows the older Dure stored, and an answered
/// turn ends as completed, so the agent isn't told that it was cut. The same
/// prompt sent again in Chat is a turn of its own, also where a restart finds
/// it running.
#[tokio::test]
async fn a_turn_an_older_dure_left_to_opencode_shows_its_rest() {
    let part = |key: &str, body| AgentTimelineItemDraftV1 {
        item_id: AgentTimelineItemIdV1::new(format!("opencode-{}", digest(key))).unwrap(),
        turn_id: Some(AgentTurnIdV1::new("turn-1").unwrap()),
        client_message_id: Some(AgentClientMessageIdV1::new("client-1").unwrap()),
        provider_message_id: Some(
            AgentProviderMessageIdV1::new(format!("opencode-{key}")).unwrap(),
        ),
        body,
        created_at_ms: 1,
    };
    let old_tool = |id: &str, state| AgentTimelineItemBodyV1::Tool {
        tool_call_id: id.into(),
        name: "bash".into(),
        state,
        input: None,
        output: None,
    };
    let mut prompt = prompted("Prompt 1");
    prompt["messageId"] = json!(format!("msg_dure_{}", digest("client-1")));
    let replay = vec![
        prompt,
        reply("msg_2", "OK"),
        tool("t1", "First", "pending"),
        tool("t1", "First", "completed"),
        tool("t2", "Second", "pending"),
        tool("t2", "Second", "completed"),
        reply("msg_3", "OK"),
        tool("t3", "Third", "pending"),
        reply("msg_4", "Done"),
    ];
    let held = [
        "User: Prompt 1",
        "Assistant: OK",
        "Tool bash Running",
        "Tool bash Completed",
        "Tool bash Running",
    ];
    for (through, rest, ends) in [
        (
            9,
            vec![
                "Tool Second Completed",
                "Assistant: OK",
                "Tool Third Running",
                "Tool Third Completed",
                "Assistant: Done",
            ],
            vec!["TurnFailed runtime_replaced", "TurnCompleted"],
        ),
        // One that was cut off inside a tool is still the cut turn it was.
        (
            8,
            vec![
                "Tool Second Completed",
                "Assistant: OK",
                "Tool Third Running",
            ],
            vec!["TurnFailed runtime_replaced"],
        ),
        // OpenCode did nothing after the rows that are stored.
        (5, vec![], vec!["TurnFailed runtime_replaced"]),
    ] {
        let (temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
        let agent = |replay: &[Value]| Agent {
            without_modes: true,
            replay: replay.to_vec(),
            ..Agent::default()
        };
        let mode = || settings(ProviderPermissionModeV1::Default);
        let (acp, attached) =
            attach_again(&temporary, &service, &binding, "a.sock", agent(&[]), mode()).await;
        let attached = attached.unwrap();
        send(&service, &binding, &attached, 1).await;
        until_agent(&acp, |agent| agent.prompt.is_some()).await;
        drop(acp);
        drop(attached);
        let current = || async {
            let id = &binding.interaction_session_id;
            service.binding(id).await.unwrap().unwrap()
        };
        let binding = current().await;
        let cursor = service
            .provider_cursor(&binding.interaction_session_id, &binding.runtime)
            .await
            .unwrap();
        let stored = [
            part(
                "prt_1",
                AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::Assistant,
                    markdown: "OK".into(),
                },
            ),
            part("prt_2", old_tool("t1", AgentTimelineToolStateV1::Running)),
            part(
                "prt_2:end",
                old_tool("t1", AgentTimelineToolStateV1::Completed),
            ),
            part("prt_3", old_tool("t2", AgentTimelineToolStateV1::Running)),
        ];
        service
            .commit_provider_event(&AgentProviderEventCommitV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                event: AgentProviderEventIdentityV1 {
                    runtime: binding.runtime.clone(),
                    sequence: cursor.committed_through_sequence + 1,
                },
                source_fingerprint: "older-rows".into(),
                mutations: stored
                    .into_iter()
                    .map(|item| AgentTimelineMutationV1::Append { item })
                    .collect(),
                recorded_at_ms: binding.updated_at_ms,
            })
            .await
            .unwrap();
        let binding = replace_runtime(&service, &binding, "newer").await;

        // The second attach finds the rest on the timeline.
        for socket in ["b.sock", "c.sock"] {
            let agent = agent(&replay[..through]);
            let (_acp, attached) =
                attach_again(&temporary, &service, &binding, socket, agent, mode()).await;
            let _attached = attached.unwrap();
            let page = newest_page(&service, &binding).await;
            assert_eq!(said(&page), [&held[..], &rest[..]].concat(), "{through}");
            assert_eq!(turn_ends(&page), ends, "{through}");
            assert!(page.active_turn.is_none());
        }

        let (acp, attached) = attach_again(
            &temporary,
            &service,
            &binding,
            "d.sock",
            agent(&replay[..through]),
            mode(),
        )
        .await;
        let attached = attached.unwrap();
        send_text(&service, &binding, &attached, 2, "Prompt 1").await;
        until_agent(&acp, |agent| agent.prompt.is_some()).await;
        acp.update(tool("t5", "Again", "pending"));
        acp.update(tool_done("t5"));
        until(&service, &binding, |page| {
            said(page).last().unwrap() == "Tool Again Completed"
        })
        .await;
        drop(acp);
        drop(attached);
        let mut again = prompted("Prompt 1");
        again["messageId"] = json!("msg_6");
        let sent_again = [
            again,
            tool("t5", "Again", "completed"),
            reply("msg_7", "Done again"),
        ];
        let replay = [&replay[..through], &sent_again].concat();
        let answered =
            json!({"status": "answered", "answer": {"result": {"stopReason": "end_turn"}}});
        for socket in ["e.sock", "f.sock"] {
            let binding = current().await;
            let agent = Agent {
                receipts: BTreeMap::from([("client-2".into(), answered.clone())]),
                ..agent(&replay)
            };
            let (_acp, attached) =
                attach_again(&temporary, &service, &binding, socket, agent, mode()).await;
            let _attached = attached.unwrap();
            let page = until(&service, &binding, |page| page.active_turn.is_none()).await;
            let own = [
                "User: Prompt 1",
                "Tool Again Running",
                "Tool Again Completed",
                "Assistant: Done again",
            ];
            assert_eq!(
                said(&page),
                [&held[..], &rest[..], &own].concat(),
                "{through}"
            );
            assert_eq!(
                turn_ends(&page),
                [&ends[..], &["TurnCompleted"]].concat(),
                "{through}"
            );
        }
    }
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
        settings(ProviderPermissionModeV1::Default),
    )
    .await;
    let attached = attached.unwrap();
    send(&service, &binding, &attached, 1).await;
    acp.update(reply("m0", "Earlier"));
    acp.update(unnamed("Looking"));
    acp.update(tool("t0", "Search", "pending"));
    acp.update(tool_done("t0"));
    acp.update(unnamed("Found it"));
    acp.end_prompt(json!({"result": {"stopReason": "end_turn"}}))
        .await;
    until(&service, &binding, |page| {
        turn_ends(page) == ["TurnCompleted"]
    })
    .await;
    send(&service, &binding, &attached, 2).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    acp.update(unnamed(""));
    acp.update(tool("t1", "Check", "pending"));
    acp.update(tool_done("t1"));
    acp.update(unnamed("Checking"));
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
    // A load replays a tool as its last state, without its updates, and
    // leaves out empty chunks.
    let agent = Agent {
        replay: vec![
            prompted("Prompt 1"),
            reply("m0", "Earlier"),
            unnamed("Looking"),
            tool("t0", "Search", "completed"),
            unnamed("Found it"),
            prompted("Prompt 2"),
            tool("t1", "Check", "completed"),
            unnamed("Checking"),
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
        settings(ProviderPermissionModeV1::Default),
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
            "Assistant: Looking",
            "Tool Search Running",
            "Tool Search Completed",
            "Assistant: Found it",
            "User: Prompt 2",
            "Tool Check Running",
            "Tool Check Completed",
            "Assistant: Checking",
            "Thought: Hmm",
            "Assistant: Hello there",
        ]
    );
}

/// Sends message `number` into turn 1: its state, or the agent's refusal.
async fn steer(
    service: &ConversationService,
    binding: &AgentInteractionBindingV1,
    attached: &AttachedProviderConnection,
    number: usize,
) -> Result<AgentTurnEffectStateV1, String> {
    let intent = AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new("turn-1").unwrap(),
        client_message_id: AgentClientMessageIdV1::new(format!("client-{number}")).unwrap(),
        input: format!("Prompt {number}"),
        requested_at_ms: now_ms().unwrap(),
    };
    match service
        .steer_turn(attached.commands.as_ref(), &intent, None)
        .await
    {
        Ok(receipt) => Ok(receipt.state),
        Err(crate::agent_conversation::AgentConversationErrorV1::Provider(refused)) => {
            Err(refused.detail)
        }
        Err(error) => panic!("{error}"),
    }
}

/// Stops turn 1: the messages in it that the agent never read.
async fn cut_off_by_stop(
    binding: &AgentInteractionBindingV1,
    attached: &AttachedProviderConnection,
) -> Value {
    let stop = AgentInterruptTurnRequestV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new("turn-1").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("client-1").unwrap(),
        interrupt_request_id: "stop-1".into(),
        requested_at_ms: now_ms().unwrap(),
    };
    let stopped = attached.commands.interrupt_turn(binding, &stop).await;
    stopped.unwrap()["cancelledClientMessageIds"].clone()
}

/// A Stop names a message the agent hadn't read. agy keeps it for the next
/// turn, and its replay adds no second turn for it, though what the agent said
/// before it was finished only after it was sent. A later turn in a terminal
/// is added alone.
#[tokio::test]
async fn a_message_a_stop_cut_off_is_named_and_shown_once() {
    let (temporary, service, binding, acp, attached) =
        attach_fake(Agent::in_mode("default"), ProviderPermissionModeV1::Default).await;
    let attached = attached.unwrap();
    send(&service, &binding, &attached, 1).await;
    acp.update(reply("m1", "Look"));
    until(&service, &binding, |page| {
        page.live_text.iter().any(|text| text.text == "Look")
    })
    .await;
    let taken = steer(&service, &binding, &attached, 2).await;
    assert_eq!(taken, Ok(AgentTurnEffectStateV1::Accepted));
    acp.update(reply("m1", "ing"));
    until(&service, &binding, |page| {
        page.live_text.iter().any(|text| text.text == "Looking")
    })
    .await;
    assert_eq!(
        cut_off_by_stop(&binding, &attached).await,
        json!(["client-2"])
    );
    acp.end_prompt(json!({"result": {"stopReason": "cancelled"}}))
        .await;
    let page = until(&service, &binding, |page| !turn_ends(page).is_empty()).await;
    let before = said(&page);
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
            reply("m1", "Looking"),
            prompted("Prompt 2"),
            prompted("Prompt 3"),
            reply("m3", "Three"),
        ],
        ..Agent::in_mode("default")
    };
    let (_acp, attached) = attach_again(
        &temporary,
        &service,
        &binding,
        "second.sock",
        agent,
        settings(ProviderPermissionModeV1::Default),
    )
    .await;
    let _attached = attached.unwrap();
    let page = newest_page(&service, &binding).await;
    assert_eq!(turn_ends(&page), ["TurnCanceled", "TurnCompleted"]);
    let after = ["User: Prompt 3".to_owned(), "Assistant: Three".to_owned()];
    assert_eq!(said(&page), [before.as_slice(), &after].concat());
}

/// The agent has read a message once it writes the next one.
#[tokio::test]
async fn a_stop_names_no_message_the_agent_read() {
    let (_temporary, service, binding, acp, attached) =
        attach_fake(Agent::in_mode("default"), ProviderPermissionModeV1::Default).await;
    let attached = attached.unwrap();
    send(&service, &binding, &attached, 1).await;
    let taken = steer(&service, &binding, &attached, 2).await;
    assert_eq!(taken, Ok(AgentTurnEffectStateV1::Accepted));
    acp.update(reply("m2", "Both"));
    until(&service, &binding, |page| {
        page.live_text.iter().any(|text| text.text == "Both")
    })
    .await;
    assert_eq!(cut_off_by_stop(&binding, &attached).await, json!([]));
}

/// A message sent while the agent works joins the turn, which its prompt's
/// answer still ends. One the agent refuses waits for the next turn. After a
/// reattach the replay tells the message as a prompt of its own, and what the
/// agent said before it is not lost.
#[tokio::test]
async fn a_message_joins_the_running_turn() {
    let (temporary, service, binding, acp, attached) =
        attach_fake(Agent::in_mode("default"), ProviderPermissionModeV1::Default).await;
    let attached = attached.unwrap();
    send(&service, &binding, &attached, 1).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    acp.update(reply("m1", "Look"));
    until(&service, &binding, |page| {
        page.live_text.iter().any(|text| text.text == "Look")
    })
    .await;
    let steer = async |number: usize| steer(&service, &binding, &attached, number).await;
    assert_eq!(steer(2).await, Ok(AgentTurnEffectStateV1::Accepted));
    {
        let agent = acp.agent();
        let sent = agent.sent.iter().find(|m| m["method"] == "_dure/steer");
        assert_eq!(
            sent.unwrap()["params"],
            json!({
                "sessionId": SESSION,
                "prompt": [{"type": "text", "text": "Prompt 2"}],
                "joinsClientMessageId": "client-1",
            })
        );
    }
    acp.agent().open.push(permission(7));
    assert_eq!(steer(3).await, Err("Answer it first".into()));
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
            reply("m1", "Looking"),
            prompted("Prompt 2"),
            reply("m2", "Both done"),
        ],
        receipts: BTreeMap::from([(
            "client-1".into(),
            json!({"status": "answered", "answer": {"result": {"stopReason": "end_turn"}}}),
        )]),
        ..Agent::in_mode("default")
    };
    let (_acp, attached) = attach_again(
        &temporary,
        &service,
        &binding,
        "second.sock",
        agent,
        settings(ProviderPermissionModeV1::Default),
    )
    .await;
    let _attached = attached.unwrap();
    let page = until(&service, &binding, |page| !turn_ends(page).is_empty()).await;
    assert_eq!(turn_ends(&page), ["TurnCompleted"]);
    let said = said(&page);
    for words in [
        "User: Prompt 1",
        "User: Prompt 2",
        "Assistant: Looking",
        "Assistant: Both done",
    ] {
        let times = said.iter().filter(|row| *row == words).count();
        assert_eq!(times, 1, "{words}: {said:?}");
    }
}

/// A conversation whose first runtime showed an approval in turn 1, and the
/// reattach of `second` after its backend restarted.
async fn restart_during_an_approval(
    second: Agent,
) -> (
    TempDir,
    Arc<ConversationService>,
    AgentInteractionBindingV1,
    FakeAcp,
    AttachedProviderConnection,
) {
    let (temporary, service, binding) = conversation_fixture("antigravity", SESSION).await;
    let first = settings(ProviderPermissionModeV1::Default);
    let (acp, attached) = attach_again(
        &temporary,
        &service,
        &binding,
        "first.sock",
        Agent::in_mode("default"),
        first,
    )
    .await;
    let attached = attached.unwrap();
    send(&service, &binding, &attached, 1).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    acp.send(permission(7));
    until(&service, &binding, |page| !page.pending_requests.is_empty()).await;
    drop(acp);
    drop(attached);
    let binding = service
        .binding(&binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    let again = settings(ProviderPermissionModeV1::Default);
    let (acp, attached) =
        attach_again(&temporary, &service, &binding, "second.sock", second, again).await;
    (temporary, service, binding, acp, attached.unwrap())
}

const STOPPED_ROW: &str = "Error approval_closed: Dure reconnected to the agent while it waited for your approval, so the agent stopped the turn. Send your message again to go on.";

/// An approval open when the backend restarts is never left waiting. agy
/// stops its turn at the reattach's load (the signed-in round, #1925), and
/// the card closes in plain words.
#[tokio::test]
async fn an_approval_the_reattach_stopped_closes_in_words() {
    let agent = Agent {
        receipts: BTreeMap::from([(
            "client-1".into(),
            json!({"status": "answered", "answer": {"result": {"stopReason": "cancelled"}}}),
        )]),
        ..Agent::in_mode("default")
    };
    let (_temporary, service, binding, _acp, _attached) = restart_during_an_approval(agent).await;

    let page = until(&service, &binding, |page| {
        turn_ends(page) == ["TurnCanceled"] && page.pending_requests.is_empty()
    })
    .await;
    assert_eq!(said(&page), ["User: Prompt 1", STOPPED_ROW]);
}

/// When agy stops the turn just after the reattach read the driver, the
/// card shows again, and closes in the same words when the turn ends.
#[tokio::test]
async fn an_approval_shown_again_closes_in_words_when_the_load_stops_its_turn() {
    let agent = Agent {
        receipts: BTreeMap::from([("client-1".into(), json!({"status": "pending"}))]),
        open: vec![permission(7)],
        ..Agent::in_mode("default")
    };
    let (_temporary, service, binding, acp, attached) = restart_during_an_approval(agent).await;
    // The card agy shows again stays the one the person sees.
    let page = newest_page(&service, &binding).await;
    assert_eq!(page.pending_requests.len(), 1);
    assert!(
        !said(&page)
            .iter()
            .any(|row| row.contains("approval_closed"))
    );

    acp.agent().receipts.insert(
        "client-1".into(),
        json!({"status": "answered", "answer": {"result": {"stopReason": "cancelled"}}}),
    );
    let page = until(&service, &binding, |page| {
        turn_ends(page) == ["TurnCanceled"] && page.pending_requests.is_empty()
    })
    .await;
    assert_eq!(said(&page), ["User: Prompt 1", STOPPED_ROW]);

    // A later turn the agent stops while it asks is no reconnect's doing.
    send(&service, &binding, &attached, 2).await;
    acp.send(permission(8));
    until(&service, &binding, |page| !page.pending_requests.is_empty()).await;
    acp.end_prompt(json!({"result": {"stopReason": "cancelled"}}))
        .await;
    let page = until(&service, &binding, |page| {
        turn_ends(page).len() == 2 && page.pending_requests.is_empty()
    })
    .await;
    assert_eq!(
        said(&page)[2..],
        [
            "User: Prompt 2",
            "Error approval_closed: The agent no longer waits for this approval."
        ]
    );
}

/// A turn whose prompt the driver never received fails, and says to send
/// the message again.
#[tokio::test]
async fn a_turn_the_agent_never_received_asks_to_send_it_again() {
    let (temporary, service, binding) = conversation_fixture("antigravity", SESSION).await;
    let first = settings(ProviderPermissionModeV1::Default);
    let (acp, attached) = attach_again(
        &temporary,
        &service,
        &binding,
        "first.sock",
        Agent::in_mode("default"),
        first,
    )
    .await;
    let attached = attached.unwrap();
    send(&service, &binding, &attached, 1).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    drop(acp);
    drop(attached);
    let binding = service
        .binding(&binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap();

    // A driver started again holds no receipt of the prompt.
    let again = settings(ProviderPermissionModeV1::Default);
    let (_acp, attached) = attach_again(
        &temporary,
        &service,
        &binding,
        "second.sock",
        Agent::in_mode("default"),
        again,
    )
    .await;
    let _attached = attached.unwrap();
    let page = until(&service, &binding, |page| turn_ends(page).len() == 1).await;
    assert_eq!(turn_ends(&page), ["TurnFailed provider_error"]);
    assert!(said(&page).contains(
        &"Error provider_error: The agent stopped before it answered this message. Send it again.".into()
    ));
}

/// The journal numbers its events from the committed cursor, so a turn runs
/// after receipts were removed, and an event replayed without one is neither
/// written nor refused.
#[tokio::test]
async fn a_turn_runs_after_the_oldest_receipts_are_gone() {
    let (temporary, service, binding) = conversation_fixture("antigravity", SESSION).await;
    let first = outlive_the_first_receipt(&temporary, &service, &binding).await;
    let (acp, attached) = attach_again(
        &temporary,
        &service,
        &binding,
        "agent.sock",
        Agent::in_mode("default"),
        settings(ProviderPermissionModeV1::Default),
    )
    .await;
    let attached = attached.unwrap();

    assert!(
        service
            .commit_provider_event(&first)
            .await
            .unwrap()
            .duplicate
    );
    send(&service, &binding, &attached, 1).await;
    until_agent(&acp, |agent| agent.prompt.is_some()).await;
    acp.update(reply("m1", "Done"));
    acp.end_prompt(json!({"result": {"stopReason": "end_turn"}}))
        .await;

    let page = until(&service, &binding, |page| {
        turn_ends(page) == ["TurnCompleted"]
    })
    .await;
    assert_eq!(said(&page), ["User: Prompt 1", "Assistant: Done"]);
}

#[tokio::test]
async fn a_receipt_watcher_survives_a_timed_out_read() {
    let (root, service, binding, first, attached) =
        attach_fake(Agent::in_mode("default"), ProviderPermissionModeV1::Default).await;
    send(&service, &binding, &attached.unwrap(), 1).await;
    drop(first);
    let mut agent = Agent::in_mode("default");
    agent
        .receipts
        .insert("client-1".into(), json!({"status":"pending"}));
    let (acp, attached) = attach_again(
        &root,
        &service,
        &binding,
        "again.sock",
        agent,
        settings(ProviderPermissionModeV1::Default),
    )
    .await;
    let attached = attached.unwrap();
    acp.agent().skip_next_status = true;
    tokio::time::pause();
    timeout(Duration::from_secs(5), async {
        while acp.agent().skip_next_status {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(!acp.agent().skip_next_status);
    tokio::time::advance(Duration::from_secs(31)).await;
    acp.agent().receipts.insert(
        "client-1".into(),
        json!({"status":"answered","answer":{"result":{"stopReason":"end_turn"}}}),
    );
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    tokio::time::resume();
    assert!(attached.connection.is_connected());
    until(&service, &binding, |page| {
        turn_ends(page) == ["TurnCompleted"]
    })
    .await;
}

#[tokio::test]
async fn idle_acp_reattach_releases_an_abandoned_queued_start_for_registration() {
    use crate::agent_conversation::registry::AgentConversationRuntimeRegistry;
    use crate::timeline_bridge_test_support::abandon_queued_start;

    let (temporary, service, binding) = conversation_fixture("antigravity", SESSION).await;
    abandon_queued_start(&temporary.path().join("domain.sqlite"), &binding, 1).await;

    let (_acp, attached) = attach_again(
        &temporary,
        &service,
        &binding,
        "idle.sock",
        Agent::in_mode("default"),
        settings(ProviderPermissionModeV1::Default),
    )
    .await;
    let attached = attached.unwrap();
    assert!(attached.commands.attached_idle());
    // Attach leaves the abandoned queued start open for registration to settle.
    assert!(newest_page(&service, &binding).await.active_turn.is_some());

    let registry = AgentConversationRuntimeRegistry::default();
    registry
        .register_attached(&service, &binding, attached.commands.clone())
        .await
        .unwrap();

    let page = newest_page(&service, &binding).await;
    assert!(page.active_turn.is_none());
    assert_eq!(turn_ends(&page), ["TurnFailed provider_error"]);
    assert!(page.rows.iter().any(|row| {
        matches!(
            &row.item.body,
            AgentTimelineItemBodyV1::Error { code, .. }
                if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
        )
    }));
    let queued: Vec<_> = page
        .queued_inputs
        .inputs
        .iter()
        .map(|item| item.client_message_id.as_str())
        .collect();
    assert_eq!(queued, ["client-delivery-1-queued"]);
}
