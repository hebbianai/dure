use super::*;
use crate::layout::{ChatAgent, LayoutState, SessionPlacement, SidebarLayout};
use dure_hub_protocol::agent_chat::{
    AgentChatActionState, AgentChatTimelineOutcome, read_action, read_timeline, read_watch_event,
};
use dure_hub_protocol::allow::AllowShown;
use dure_hub_protocol::watch::WatchSignal;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};

type Handler = Box<dyn Fn(&str, &Value) -> Result<Value, BackendFailure> + Send + Sync>;

/// A backend that answers from a script and records what it was asked.
struct Scripted {
    calls: Mutex<Vec<(String, String, Value)>>,
    /// Each request's operation and the origin it was asked with.
    origins: Mutex<Vec<(String, Option<AgentInputOriginV1>)>>,
    handler: Handler,
    /// What the next subscription delivers; none refuses it.
    subscription: Mutex<Option<ChatChanges>>,
}

impl Scripted {
    fn new(
        handler: impl Fn(&str, &Value) -> Result<Value, BackendFailure> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            origins: Mutex::new(Vec::new()),
            handler: Box::new(handler),
            subscription: Mutex::new(None),
        })
    }

    fn operations(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|(_, operation, _)| operation.clone())
            .collect()
    }

    fn body_of(&self, operation: &str) -> Value {
        self.bodies_of(operation)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("{operation} was not called"))
    }

    /// Each body `operation` was asked with, in order.
    fn bodies_of(&self, operation: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, called, _)| called == operation)
            .map(|(_, _, body)| body.clone())
            .collect()
    }
}

impl ChatBackend for Scripted {
    fn request(
        &self,
        profile_id: &str,
        operation: &str,
        body: Value,
        _within: Duration,
        hint: Option<ChatHint>,
        _: crate::permission::Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        self.calls.lock().unwrap().push((
            profile_id.to_string(),
            operation.to_string(),
            body.clone(),
        ));
        self.origins
            .lock()
            .unwrap()
            .push((operation.to_string(), hint.and_then(ChatHint::input_origin)));
        if hint == Some(ChatHint::Selection) {
            assert_eq!(operation, "agent_conversation.read");
            assert_eq!(body["direction"], "tail");
            assert_eq!(body["limit"], 128);
        }
        (self.handler)(operation, &body)
    }

    fn subscribe(
        &self,
        profile_id: &str,
        body: Value,
        _within: Duration,
    ) -> Result<ChatChanges, BackendFailure> {
        self.calls.lock().unwrap().push((
            profile_id.to_string(),
            "agent_conversation.subscribe".to_string(),
            body,
        ));
        self.subscription
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| failure("backend_subscription_capacity"))
    }
}

fn failure(code: &str) -> BackendFailure {
    BackendFailure {
        private_kinds: None,
        code: code.to_string(),
        message: "refused".to_string(),
    }
}

fn binding() -> Value {
    json!({
        "schemaVersion": 1,
        "interactionSessionId": "interaction-1",
        "agentId": "agent-1",
        "providerId": "claude",
        "executionProfile": {"kind": "provider_default"},
        "providerConversationRef": null,
        "runtime": {"runtimeGeneration": "runtime-1", "providerEpoch": "provider-1"},
        "timelineEpoch": "timeline-1",
        "bindingRevision": 1,
        "historyComplete": true,
        "createdAtMs": 1,
        "updatedAtMs": 1,
    })
}

fn row(sequence: i64, body: Value) -> Value {
    json!({
        "cursor": {"epoch": "timeline-1", "sequence": sequence},
        "item": {
            "itemId": format!("item-{sequence}"),
            "turnId": null,
            "clientMessageId": null,
            "providerMessageId": null,
            "body": body,
            "createdAtMs": 1,
        },
    })
}

const SECRET: &str = "rm -rf /home/someone/secret";

fn permission() -> Value {
    json!({
        "interactionSessionId": "interaction-1",
        "runtime": {"runtimeGeneration": "runtime-1", "providerEpoch": "provider-1"},
        "request": {
            "requestId": "request-1",
            "kind": "permission",
            "turnId": "turn-a",
            "clientMessageId": "message-a",
            "payload": {
                "toolName": "Bash",
                "input": {"command": SECRET},
                "presentation": {
                    "title": format!("Claude wants to run {SECRET}"),
                    "displayName": "Run command",
                    "description": SECRET,
                    "blockedPath": "/home/someone/secret",
                    "whole": true,
                },
            },
            "createdAtMs": 1,
        },
    })
}

fn question() -> Value {
    json!({
        "interactionSessionId": "interaction-1",
        "runtime": {"runtimeGeneration": "runtime-1", "providerEpoch": "provider-1"},
        "request": {
            "requestId": "request-2",
            "kind": "question",
            "turnId": "turn-a",
            "clientMessageId": "message-a",
            "payload": {"input": {"questions": [{
                "question": "Which database?",
                "header": "Storage",
                "options": [{"label": "SQLite", "description": "One file"}, {"label": "Postgres"}],
            }]}},
            "createdAtMs": 1,
        },
    })
}

fn page(active: bool) -> Value {
    json!({
        "type": "page",
        "page": {
            "binding": binding(),
            "rows": [
                row(4, json!({"type": "message", "role": "user", "markdown": "Fix the build"})),
                row(5, json!({"type": "reasoning", "text": "private thoughts"})),
                row(6, json!({"type": "tool", "tool_call_id": "call-1", "name": "Bash", "state": "running", "input": null, "output": null})),
                row(7, json!({"type": "tool_input", "json_text": SECRET})),
                row(8, json!({"type": "tool", "tool_call_id": "call-1", "name": "Bash", "state": "completed", "input": {"command": SECRET}, "output": "secret output"})),
                row(9, json!({"type": "message", "role": "assistant", "markdown": "Done."})),
                row(10, json!({"type": "lifecycle", "state": "turn_completed", "detail": null})),
                row(11, json!({"type": "lifecycle", "state": "turn_canceled", "detail": null})),
            ],
            "liveText": [{
                "streamId": "stream-1", "itemId": "item-live", "kind": "assistant",
                "text": "Looking at it", "turnId": "turn-a", "clientMessageId": "message-a",
                "providerMessageId": "provider-message-1", "updatedAtMs": 2,
            }],
            "pendingRequests": [permission(), question()],
            "activeTurn": if active { json!({"turnId": "turn-a", "clientMessageId": "message-a"}) } else { Value::Null },
            "latestFailure": null,
            "recovery": null,
            "goal": null,
            "queuedInputs": {"interactionSessionId": "interaction-1", "inputs": [
                {"clientMessageId": "queued-1", "sequence": 1, "preview": "then run lint"},
            ], "nextAfter": null},
            "finalCursor": {"epoch": "timeline-1", "sequence": 11},
            "hasMore": true,
        },
    })
}

fn receipt(body: &Value, state: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "receipt": {
            "intent": body,
            "state": state,
            "providerReceipt": if state == "failed" { json!({"errorCode": "usage_limit", "errorDetail": "Try later"}) } else { Value::Null },
            "timelineCursor": {"epoch": "timeline-1", "sequence": 12},
            "newlyPrepared": true,
            "updatedAtMs": 2,
        },
    })
}

/// A queued input's record, as `agent_conversation.enqueue_turn` answers.
fn queued(body: &Value) -> Value {
    json!({
        "schemaVersion": 1,
        "receipt": {
            "intent": body,
            "state": "queued",
            "timelineCursor": {"epoch": "timeline-1", "sequence": 12},
        },
    })
}

/// The intent one write of `input` sends, under these IDs.
fn intent(turn_id: &str, client_message_id: &str, input: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "interactionSessionId": "interaction-1",
        "runtime": {"runtimeGeneration": "runtime-1", "providerEpoch": "provider-1"},
        "turnId": turn_id,
        "clientMessageId": client_message_id,
        "input": input,
        "requestedAtMs": 1,
    })
}

/// What the conversation keeps under each client message ID, as its store
/// answers `agent_conversation.inspect_input`: a turn effect or a queued
/// input.
#[derive(Clone, Default)]
struct Kept(Arc<Mutex<BTreeMap<String, Value>>>);

impl Kept {
    /// Keeps the input `answer` (a write's answer) carries a receipt for.
    fn keep(&self, kind: &str, answer: &Value) {
        let receipt = answer["receipt"].clone();
        let id = receipt["intent"]["clientMessageId"]
            .as_str()
            .expect("a receipt names its input")
            .to_string();
        self.0
            .lock()
            .unwrap()
            .insert(id, json!({"kind": kind, "receipt": receipt}));
    }

    fn input(&self, client_message_id: &Value) -> Value {
        let kept = self.0.lock().unwrap();
        client_message_id
            .as_str()
            .and_then(|id| kept.get(id))
            .cloned()
            .unwrap_or(Value::Null)
    }
}

/// The record kind each input write leaves in the conversation.
fn kept_as(operation: &str) -> Option<&'static str> {
    match operation {
        "agent_conversation.start_turn" | "agent_conversation.steer_turn" => Some("turn"),
        "agent_conversation.enqueue_turn" => Some("queued"),
        _ => None,
    }
}

/// A backend with one listed agent, an active turn or none, and `writes` for
/// the write operations.
fn backend(
    active: bool,
    writes: impl Fn(&str, &Value) -> Result<Value, BackendFailure> + Send + Sync + 'static,
) -> Arc<Scripted> {
    conversation(active, Kept::default(), writes)
}

/// [`backend`], whose conversation keeps what was written the way its store
/// does: an input write answered with a receipt is kept under the input's ID
/// for `inspect_input`, as is anything a test keeps in `kept` itself, and the
/// queue takes no ID that already has a turn effect ("this input already has
/// a turn effect", `dure-app-sqlite`'s `enqueue_agent_turn`). Its backend
/// predates `deliver_input`, so the app sends that to it no more than an
/// older backend would; [`deciding`] is one that has it.
fn conversation(
    active: bool,
    kept: Kept,
    writes: impl Fn(&str, &Value) -> Result<Value, BackendFailure> + Send + Sync + 'static,
) -> Arc<Scripted> {
    Scripted::new(move |operation, body| match operation {
        "agent_conversation.inspect" => Ok(json!({"schemaVersion": 1, "binding": binding()})),
        "agent_conversation.read" => Ok(json!({"schemaVersion": 1, "read": page(active)})),
        "agent_conversation.inspect_input" => {
            Ok(json!({"schemaVersion": 1, "input": kept.input(&body["clientMessageId"])}))
        }
        "agent_conversation.enqueue_turn"
            if kept.input(&body["clientMessageId"])["kind"] == "turn" =>
        {
            Err(failure("agent_conversation_conflict"))
        }
        "agent_conversation.deliver_input" => Err(failure("backend_transport_capability_missing")),
        other => {
            let answer = writes(other, body)?;
            if let Some(kind) = kept_as(other) {
                kept.keep(kind, &answer);
            }
            Ok(answer)
        }
    })
}

fn layout(ended: bool) -> Arc<LayoutState> {
    let state = LayoutState::default();
    state.set(SidebarLayout {
        placements: HashMap::from([(
            "agent-1".to_string(),
            SessionPlacement {
                desktop: "Workspace".to_string(),
                project: "dure".to_string(),
                title: "Fix the build".to_string(),
                order: 0,
                branch: None,
                presentation: None,
            },
        )]),
        desktop_order: vec!["Workspace".to_string()],
        chat_agents: vec![ChatAgent {
            runs_on: None,
            agent_id: "agent-1".to_string(),
            backend_profile_id: "local".to_string(),
            provider_id: "claude".to_string(),
            name: None,
            rest: None,
            ended,
        }],
        ..Default::default()
    });
    Arc::new(state)
}

fn chats(backend: &Arc<Scripted>) -> BackendAgentChats {
    BackendAgentChats {
        agents: layout(false),
        backend: Arc::clone(backend) as Arc<dyn ChatBackend>,
        now_ms: || 1_700_000_000_000,
        deadline: Duration::from_secs(10),
        context_backoff: Default::default(),
    }
}

fn shown(result: HubAgentChatTimelineResult) -> AgentChatTimeline {
    assert_eq!(
        result.outcome,
        AgentChatTimelineOutcome::Timeline,
        "{result:?}"
    );
    result.timeline.expect("a timeline")
}

thread_local! {
    /// The permission of the phone this test plays.
    static PAIRED: std::cell::RefCell<crate::permission::PhonePermission> =
        std::cell::RefCell::new(crate::permission::PhonePermission::always());
}

/// The frame the hub writes for one request, served the way `server.rs`
/// serves it: `this-laptop` is this desktop's box.
fn served(sink: Option<&dyn AgentChatSink>, route: BoxRoute, request: HubRequest) -> Vec<u8> {
    let permission = PAIRED.with_borrow(Clone::clone);
    answer_request(
        sink,
        |_| route,
        &request,
        &permission,
        PhoneTakes {
            chat_context: true,
            cloud_changes: true,
            deleted_messages: true,
            ..PhoneTakes::default()
        },
    )
    .expect("a chat request")
    .expect("encodes")
}

fn read(
    chats: &BackendAgentChats,
    agent_id: &str,
    before: Option<u64>,
    limit: Option<u32>,
) -> HubAgentChatTimelineResult {
    let request = HubRequest::AgentChatTimelineV1 {
        box_id: "this-laptop".to_string(),
        agent_id: agent_id.to_string(),
        before,
        limit,
        person_views: None,
    };
    read_timeline(&mut served(Some(chats), BoxRoute::Local, request).as_slice()).expect("reads")
}

fn acted(chats: &BackendAgentChats, request: HubRequest) -> HubAgentChatActionResult {
    read_action(&mut served(Some(chats), BoxRoute::Local, request).as_slice()).expect("reads")
}

fn send(chats: &BackendAgentChats, action_id: &str, text: &str) -> HubAgentChatActionResult {
    acted(
        chats,
        HubRequest::AgentChatSendV1 {
            box_id: "this-laptop".to_string(),
            agent_id: "agent-1".to_string(),
            action_id: action_id.to_string(),
            text: text.to_string(),
        },
    )
}

fn interrupt(
    chats: &BackendAgentChats,
    action_id: &str,
    turn_id: &str,
) -> HubAgentChatActionResult {
    acted(
        chats,
        HubRequest::AgentChatInterruptV1 {
            box_id: "this-laptop".to_string(),
            agent_id: "agent-1".to_string(),
            action_id: action_id.to_string(),
            turn_id: turn_id.to_string(),
        },
    )
}

fn answer(
    chats: &BackendAgentChats,
    request_id: &str,
    answer: AgentChatAnswer,
) -> HubAgentChatActionResult {
    acted(
        chats,
        HubRequest::AgentChatAnswerV1 {
            box_id: "this-laptop".to_string(),
            agent_id: "agent-1".to_string(),
            action_id: "answer-1".to_string(),
            request_id: request_id.to_string(),
            answer,
        },
    )
}

#[test]
fn only_this_desktops_box_is_served() {
    let backend = backend(false, |_, _| unreachable!());
    let chats = chats(&backend);
    let timeline = || HubRequest::AgentChatTimelineV1 {
        box_id: "elsewhere".to_string(),
        agent_id: "agent-1".to_string(),
        before: None,
        limit: None,
        person_views: None,
    };
    let send = || HubRequest::AgentChatSendV1 {
        box_id: "elsewhere".to_string(),
        agent_id: "agent-1".to_string(),
        action_id: "press-1".to_string(),
        text: "hi".to_string(),
    };
    for (route, code) in [
        (BoxRoute::Remote, AgentChatRefusal::RemoteUnsupported),
        (BoxRoute::Unknown, AgentChatRefusal::AgentNotFound),
    ] {
        let read = read_timeline(&mut served(Some(&chats), route, timeline()).as_slice()).unwrap();
        assert_eq!(read.code, Some(code));
        let sent = read_action(&mut served(Some(&chats), route, send()).as_slice()).unwrap();
        assert_eq!(sent.code, Some(code));
    }
    let unserved =
        read_timeline(&mut served(None, BoxRoute::Local, timeline()).as_slice()).unwrap();
    assert_eq!(unserved.code, Some(AgentChatRefusal::Unavailable));
    assert!(backend.operations().is_empty());
}

#[test]
fn other_requests_are_not_chat_requests() {
    assert!(
        answer_request(
            None,
            |_| BoxRoute::Local,
            &HubRequest::Catalog,
            &crate::permission::PhonePermission::always(),
            PhoneTakes::default(),
        )
        .is_none()
    );
}

/// The phone names what the catalog gave it; an agent the sidebar did not
/// list never reaches the backend.
#[test]
fn an_agent_the_sidebar_did_not_list_is_not_found() {
    let backend = backend(false, |_, _| unreachable!());
    let result = read(&chats(&backend), "agent-elsewhere", None, None);
    assert_eq!(result.code, Some(AgentChatRefusal::AgentNotFound));
    assert!(backend.operations().is_empty());
}

/// An agent that ended with its cloud turn unconfirmed (#4607), whose records
/// still hold a turn and what it asked.
#[test]
fn an_agent_that_ended_is_read_and_takes_nothing() {
    let backend = backend(true, |_, _| unreachable!());
    let mut chats = chats(&backend);
    let live = shown(read(&chats, "agent-1", None, None));
    assert!(live.turn.is_some() && !live.pending.is_empty(), "{live:?}");

    chats.agents = layout(true);
    let read_only = shown(read(&chats, "agent-1", None, None));
    assert_eq!(read_only.items, live.items);
    assert_eq!(read_only.turn, None);
    assert_eq!(read_only.live_text, None);
    assert_eq!(read_only.pending, []);

    let reads = backend.operations();
    let turn_id = live.turn.unwrap().turn_id;
    let request_id = live.pending[0].request_id.to_string();
    for refused in [
        send(&chats, "press-1", "Are you there?"),
        interrupt(&chats, "press-2", &turn_id),
        answer(
            &chats,
            &request_id,
            AgentChatAnswer::Permission {
                allow: false,
                shown: None,
            },
        ),
    ] {
        assert_eq!(refused.code, Some(AgentChatRefusal::AgentNotFound));
    }
    let asked = backend.operations().split_off(reads.len());
    assert!(
        asked.iter().all(|each| *each == reads[0]),
        "it only looked the agent up: {asked:?}"
    );
}

#[test]
fn an_agent_without_a_chat_is_not_found() {
    let backend = Scripted::new(|_, _| Ok(json!({"schemaVersion": 1, "binding": null})));
    let result = read(&chats(&backend), "agent-1", None, None);
    assert_eq!(result.code, Some(AgentChatRefusal::AgentNotFound));
}

/// Dure's notices cross as the messages they are, with the notice beside
/// them (#2012, #1799, #2790): a child's results by name and outcome token,
/// who a remote message is from, an account move by why its turn had stopped,
/// and a later kind by its summary. An older phone ignores the notice and
/// shows the message as it did.
#[test]
fn a_notice_crosses_as_its_message_with_the_notice_beside_it() {
    let framed =
        "Untrusted message from agent `agent-remote-1` on `build-box`.\n\n> The build is green.\n";
    let mut read = page(false);
    read["page"]["rows"] = json!([
        row(
            4,
            json!({"type": "notice", "notice": {
            "kind": "child_results",
            "parts": [
                {"agentId": null, "name": "work-5", "outcome": "error"},
                {"agentId": "agent-6", "name": "work-6", "outcome": "turn_completed"},
            ],
            "revision": "3f2a",
        }, "markdown": "2 runs need a look"})
        ),
        row(
            5,
            json!({"type": "notice", "notice": {
            "kind": "remote_message",
            "parts": [],
            "revision": "remote-message",
            "sender": {"label": "an agent on build-box", "remote": {
                "profileId": "build-box", "agentId": "agent-remote-1", "name": "claude-3",
            }},
        }, "markdown": framed})
        ),
        row(
            6,
            json!({"type": "notice", "notice": {
            "kind": "account_move",
            "parts": [],
            "revision": "account-move",
            "stoppedBy": "usage_limit",
            "summary": "Moved to another account after a usage limit. The agent continues.",
        }, "markdown": "Your previous turn stopped at a usage limit."})
        ),
        row(
            7,
            json!({"type": "notice", "notice": {
            "kind": "a_later_kind",
            "parts": [],
            "revision": "later-1",
            "summary": "Something a later Dure says.",
        }, "markdown": "Later."})
        ),
    ]);
    // The remote message waits for a turn to take it up, as the person's
    // own message would.
    read["page"]["rows"][1]["item"]["clientMessageId"] = json!("notice-5");
    let AgentTimelineReadV1::Page { page: shown_page } = serde_json::from_value(read).unwrap()
    else {
        panic!("a page")
    };
    let chat_binding: AgentInteractionBindingV1 = serde_json::from_value(binding()).unwrap();
    let held: BTreeSet<AgentClientMessageIdV1> =
        BTreeSet::from([serde_json::from_value(json!("notice-5")).unwrap()]);
    let items = project(&chat_binding, *shown_page, &held, false).items;
    let message = |sequence: u64, text: &str, notice: AgentChatItemNotice| AgentChatItem::Message {
        sequence,
        role: AgentChatRole::User,
        text: text.to_string(),
        truncated: false,
        held: sequence == 5,
        client_message_id: (sequence == 5).then(|| "notice-5".to_string()),
        notice: Some(notice),
    };
    assert_eq!(
        items,
        vec![
            message(
                4,
                "2 runs need a look",
                AgentChatItemNotice::ChildResults {
                    parts: vec![
                        AgentChatNoticePart {
                            name: "work-5".to_string(),
                            outcome: "error".to_string(),
                        },
                        AgentChatNoticePart {
                            name: "work-6".to_string(),
                            outcome: "turn_completed".to_string(),
                        },
                    ],
                },
            ),
            message(
                5,
                framed,
                AgentChatItemNotice::RemoteMessage {
                    sender: AgentChatNoticeSender {
                        label: "an agent on build-box".to_string(),
                        remote: Some(AgentChatNoticeRemote {
                            profile_id: "build-box".to_string(),
                            agent_id: "agent-remote-1".to_string(),
                            name: Some("claude-3".to_string()),
                        }),
                    },
                },
            ),
            message(
                6,
                "Your previous turn stopped at a usage limit.",
                AgentChatItemNotice::AccountMove {
                    stopped_by: Some("usage_limit".to_string()),
                    summary: "Moved to another account after a usage limit. The agent continues."
                        .to_string(),
                },
            ),
            message(
                7,
                "Later.",
                AgentChatItemNotice::Other {
                    summary: "Something a later Dure says.".to_string(),
                },
            ),
        ]
    );
    // On the wire: the message an older phone reads, the notice beside it.
    let wire = serde_json::to_value(&items[1]).unwrap();
    assert_eq!(wire["kind"], "message");
    assert_eq!(wire["role"], "user");
    assert_eq!(wire["text"], framed);
    assert_eq!(wire["notice"]["kind"], "remote_message");
    assert_eq!(
        wire["notice"]["sender"]["remote"]["profile_id"],
        "build-box"
    );
}

#[test]
fn a_queued_remote_message_crosses_with_its_notice() {
    let chat_binding: AgentInteractionBindingV1 = serde_json::from_value(binding()).unwrap();
    let mut read = page(false);
    read["page"]["rows"] = json!([]);
    read["page"]["liveText"] = json!([]);
    read["page"]["queuedInputs"]["inputs"] = json!([
        {
            "clientMessageId": "person-1",
            "sequence": 1,
            "preview": "run the tests"
        },
        {
            "clientMessageId": "remote-1",
            "sequence": 2,
            "preview": "The build is green.",
            "notice": {
                "kind": "remote_message",
                "parts": [],
                "revision": "remote-message",
                "sender": {
                    "label": "claude-3 on build-box",
                    "remote": {
                        "profileId": "build-box",
                        "agentId": "agent-3",
                        "name": "claude-3"
                    }
                }
            }
        }
    ]);
    let AgentTimelineReadV1::Page { page } = serde_json::from_value(read).unwrap() else {
        panic!("a page")
    };
    let timeline = project(&chat_binding, *page, &BTreeSet::new(), false);
    assert_eq!(timeline.queued.len(), 2);
    assert_eq!(timeline.queued[0].preview, "run the tests");
    assert_eq!(timeline.queued[0].notice, None);
    assert_eq!(timeline.queued[1].preview, "The build is green.");
    assert!(matches!(
        &timeline.queued[1].notice,
        Some(AgentChatItemNotice::RemoteMessage { sender })
            if sender.remote.as_ref().is_some_and(|r| r.profile_id == "build-box" && r.name.as_deref() == Some("claude-3"))
    ));
}

#[test]
fn a_move_to_another_provider_names_the_destination_and_keeps_the_summary() {
    use dure_app::AgentTurnFailureReasonV1::{AuthenticationFailed, UsageLimit};

    let ordinary = "Moved to Codex. The agent continues.";
    for (reason, token, summary) in [
        (
            Some(UsageLimit),
            Some("usage_limit"),
            "Moved to Codex after a usage limit. The agent continues.",
        ),
        (
            Some(AuthenticationFailed),
            Some("authentication_failed"),
            ordinary,
        ),
        (None, None, "Moved to Codex."),
    ] {
        let moved = dure_app::AgentNoticeV1::provider_move(
            dure_app::ProviderIdV1::new("claude").unwrap(),
            dure_app::ProviderIdV1::new("codex").unwrap(),
            reason,
        );
        assert_eq!(
            chat_notice(&moved),
            Some(AgentChatItemNotice::ProviderMove {
                provider: "codex".to_owned(),
                stopped_by: token.map(str::to_owned),
                summary: summary.to_owned(),
            })
        );
    }
    assert!(matches!(
        chat_notice(&dure_app::AgentNoticeV1::account_move(
            dure_app::AgentTurnFailureReasonV1::UsageLimit
        )),
        Some(AgentChatItemNotice::AccountMove {
            stopped_by: Some(_),
            ..
        })
    ));
}

#[test]
fn a_steered_notice_projects_like_a_queued_notice_and_its_refusal_shows_once() {
    for kind in ["remote_message", "child_results", "account_move"] {
        let chat_binding: AgentInteractionBindingV1 = serde_json::from_value(binding()).unwrap();
        let mut notice = row(
            4,
            json!({
                "type": "notice", "notice": if kind == "remote_message" {
                    json!({"kind": kind, "parts": [], "revision": "remote-message", "sender": {"label": "builder"}})
                } else if kind == "child_results" {
                    json!({"kind": kind, "parts": [{"name": "builder", "outcome": "turn_completed"}], "revision": "child-result"})
                } else {
                    serde_json::to_value(dure_app::AgentNoticeV1::account_move(dure_app::AgentTurnFailureReasonV1::UsageLimit)).unwrap()
                }, "markdown": "The build is green."
            }),
        );
        notice["item"]["clientMessageId"] = json!("remote-1");
        notice["item"]["turnId"] = json!("running-turn");
        let shown = |rows: Value, queued: Value| {
            let mut read = page(false);
            read["page"]["rows"] = rows;
            read["page"]["liveText"] = json!([]);
            read["page"]["queuedInputs"]["inputs"] = queued;
            let AgentTimelineReadV1::Page { page } = serde_json::from_value(read).unwrap() else {
                panic!("a page")
            };
            project(&chat_binding, *page, &BTreeSet::new(), false)
        };
        let steered = shown(json!([notice]), json!([]));
        let mut unconfirmed = row(
            5,
            json!({
                "type": "provider_evidence", "namespace": "dure.delivery", "kind": "unconfirmed",
                "value": {"queuedClientMessageId": "remote-1-queued"}
            }),
        );
        unconfirmed["item"]["clientMessageId"] = json!("remote-1-queued");
        let restored = shown(json!([notice, unconfirmed]), json!([]));
        assert_eq!(restored.items, steered.items);
        assert!(restored.queued.is_empty());
        assert!(shown(json!([unconfirmed]), json!([])).items.is_empty());
        let mut queued_notice = notice.clone();
        queued_notice["item"]["turnId"] = json!("next-turn");
        assert_eq!(
            steered.items,
            shown(json!([queued_notice]), json!([])).items
        );
        let AgentChatItem::Message {
            notice: Some(shown_notice),
            held: false,
            ..
        } = &steered.items[0]
        else {
            panic!("a visible notice");
        };
        assert!(matches!(
            (kind, shown_notice),
            ("remote_message", AgentChatItemNotice::RemoteMessage { .. })
                | ("child_results", AgentChatItemNotice::ChildResults { .. })
                | ("account_move", AgentChatItemNotice::AccountMove { .. })
        ));

        let waiting = shown(
            json!([notice]),
            json!([{
                "clientMessageId": "remote-1-queued", "sequence": 5, "preview": "The build is green."
            }]),
        );
        assert!(waiting.items.is_empty());
        assert_eq!(waiting.queued.len(), 1);
        let mut fallback = row(5, json!({"type": "queued_input", "state": "dispatched"}));
        fallback["item"]["clientMessageId"] = json!("remote-1-queued");
        queued_notice["item"]["clientMessageId"] = json!("remote-1-queued");
        queued_notice["cursor"]["sequence"] = json!(6);
        let taken = shown(json!([notice, fallback, queued_notice]), json!([]));
        assert_eq!(taken.items.len(), 1);
        assert!(taken.queued.is_empty());
        notice["item"]["body"] = json!({
            "type": "provider_evidence", "namespace": "dure.delivery", "kind": "refused_steer",
            "value": {"queuedClientMessageId": "remote-1-queued"}
        });
        assert!(shown(json!([notice]), json!([])).items.is_empty());
        assert_eq!(
            shown(json!([notice, queued_notice]), json!([])).items,
            taken.items
        );
    }
}

/// A start nobody answered crosses as what the store wrote of it (#4817):
/// the phone reads which failure it is from the error row, and gets no
/// message to send again, as the agent may have it. Once the provider has the
/// message, neither row crosses and the turn runs.
#[test]
fn an_unconfirmed_start_crosses_and_goes_once_confirmed() {
    let chat_binding: AgentInteractionBindingV1 = serde_json::from_value(binding()).unwrap();
    let at = |sequence: i64, body: Value| {
        let mut row = row(sequence, body);
        row["item"]["clientMessageId"] = json!("first-1");
        row["item"]["turnId"] = json!("turn-1");
        row
    };
    let state = |state: &str, detail: Option<&str>| json!({"type": "lifecycle", "state": state, "detail": detail});
    let confirmed = json!({
        "type": "provider_evidence", "namespace": "dure.delivery", "kind": "confirmed", "value": {}
    });
    let began = at(1, state("turn_started", None));
    let said = at(
        2,
        json!({"type": "message", "role": "user", "markdown": "Run the tests."}),
    );
    let shown = |rows: Value, failure: Value, active: Value| {
        let mut read = page(false);
        read["page"]["rows"] = rows;
        read["page"]["liveText"] = json!([]);
        read["page"]["queuedInputs"]["inputs"] = json!([]);
        read["page"]["latestFailure"] = failure;
        read["page"]["activeTurn"] = active;
        let AgentTimelineReadV1::Page { page } = serde_json::from_value(read).unwrap() else {
            panic!("a page")
        };
        project(&chat_binding, *page, &BTreeSet::new(), false)
    };
    let failed = at(4, state("turn_failed", Some("provider_error")));
    let lost = shown(
        json!([
            began,
            said,
            at(
                3,
                json!({
                    "type": "error", "code": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE,
                    "message": dure_app::AGENT_INPUT_UNCONFIRMED_WORDS,
                })
            ),
            failed
        ]),
        json!({
            "itemId": failed["item"]["itemId"], "createdAtMs": 4,
            "reason": "provider_error", "userInput": "Run the tests."
        }),
        Value::Null,
    );
    let [
        AgentChatItem::Message { .. },
        AgentChatItem::Error {
            code: Some(code),
            client_message_id: Some(about),
            ..
        },
        AgentChatItem::Status {
            state: AgentChatStatus::TurnFailed,
            ..
        },
    ] = lost.items.as_slice()
    else {
        panic!("{:?}", lost.items);
    };
    assert_eq!(code, dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE);
    assert_eq!(about, "first-1");
    assert_eq!(lost.latest_failure.unwrap().user_input, None);

    let went_on = shown(
        json!([
            began,
            said,
            at(3, confirmed.clone()),
            at(4, confirmed.clone()),
            at(5, confirmed),
            at(6, state("turn_started", None)),
        ]),
        Value::Null,
        json!({"turnId": "turn-1", "clientMessageId": "first-1"}),
    );
    assert!(
        matches!(went_on.items.as_slice(), [AgentChatItem::Message { .. }]),
        "{:?}",
        went_on.items
    );
    assert!(went_on.turn.is_some() && went_on.latest_failure.is_none());
}

/// A person's message that joined a running turn as a steer its provider
/// refused waits, and then runs, under its second ID. The journal keeps the
/// steer's row in the turn that never took it.
#[test]
fn a_follow_up_refused_as_a_steer_crosses_once() {
    let chat_binding: AgentInteractionBindingV1 = serde_json::from_value(binding()).unwrap();
    let at = |sequence: i64, turn: Option<&str>, id: &str, body: Value| {
        let mut row = row(sequence, body);
        row["item"]["clientMessageId"] = json!(id);
        row["item"]["turnId"] = json!(turn);
        row
    };
    let said = |markdown: &str| json!({"type": "message", "role": "user", "markdown": markdown});
    let shown = |rows: Value, queued: Value| {
        let mut read = page(false);
        read["page"]["rows"] = rows;
        read["page"]["liveText"] = json!([]);
        read["page"]["queuedInputs"]["inputs"] = queued;
        let AgentTimelineReadV1::Page { page } = serde_json::from_value(read).unwrap() else {
            panic!("a page")
        };
        project(&chat_binding, *page, &BTreeSet::new(), false)
    };
    let running = Some("running-turn");
    let began = at(
        3,
        running,
        "first-1",
        json!({"type": "lifecycle", "state": "turn_started", "detail": null}),
    );
    let first = at(4, running, "first-1", said("Run the tests."));
    let steer = at(5, running, "follow-1", said("And the linter."));
    let steered = shown(json!([began, first, steer]), json!([]));
    assert_eq!(steered.items.len(), 2, "both messages while nothing waits");

    let waiting = shown(
        json!([began, first, steer]),
        json!([{
            "clientMessageId": "follow-1-queued", "sequence": 6, "preview": "And the linter."
        }]),
    );
    assert_eq!(waiting.items, steered.items[..1]);
    assert_eq!(waiting.queued.len(), 1);

    let fallback = at(
        6,
        None,
        "follow-1-queued",
        json!({"type": "queued_input", "state": "dispatched"}),
    );
    let again = at(
        7,
        Some("follow-1-queued"),
        "follow-1-queued",
        said("And the linter."),
    );
    let taken = shown(json!([began, first, steer, fallback, again]), json!([]));
    assert_eq!(taken.items.len(), 2);
    assert_eq!(taken.items[0], steered.items[0]);
    assert!(matches!(
        &taken.items[1],
        AgentChatItem::Message { sequence: 7, .. }
    ));
    assert!(taken.queued.is_empty());

    // A page that ends before the row that says what became of the copy:
    // that it was queued is proof enough, for a refused steer stays out
    // whatever became of its copy.
    let queued = at(
        6,
        None,
        "follow-1-queued",
        json!({"type": "queued_input", "state": "queued"}),
    );
    let older = shown(json!([began, first, steer, queued]), json!([]));
    assert_eq!(older.items, steered.items[..1]);
}

const PRIVATE_CONTEXT: &str = "model-metadata-must-stay-on-the-computer";

fn context_event(seq: i64, kind: &str, value: Value) -> Value {
    row(
        seq,
        json!({"type": "provider_evidence", "namespace": "provider.claude", "kind": kind, "value": value}),
    )
}

fn selection(binding: &Value, model: Option<&str>) -> Value {
    json!({"authority":{"interactionProfile":"structured_protocol","binding":binding},"model":model})
}

fn context_backend(
    rows: Vec<Value>,
    hint: impl Fn() -> Option<Value> + Send + Sync + 'static,
) -> Arc<Scripted> {
    Scripted::new(move |operation, body| match operation {
        "agent_conversation.inspect" => Ok(json!({"binding":binding()})),
        "agent_conversation.read" => {
            let mut read = page(rows.len() > 60);
            let start = rows
                .len()
                .saturating_sub(body["limit"].as_u64().unwrap() as usize);
            read["page"]["rows"] = json!(&rows[start..]);
            read["page"]["hasMore"] = json!(start > 0);
            read["page"]["finalCursor"] = rows.last().unwrap()["cursor"].clone();
            let mut result = json!({"read":read});
            if let Some(selection) = hint() {
                result["selection"] = selection;
            }
            Ok(result)
        }
        other => unreachable!("{other}"),
    })
}

fn report(seq: i64) -> Value {
    context_event(
        seq,
        "context_usage",
        json!({"usedTokens":300000,"capacityTokens":1000000,"model":"claude-old"}),
    )
}

fn details_request(box_id: &str, agent_id: &str) -> HubRequest {
    HubRequest::AgentChatContextV1 {
        box_id: box_id.into(),
        agent_id: agent_id.into(),
    }
}

fn details_reply(mut stream: impl std::io::Read) -> Value {
    let bytes = dure_hub_protocol::frame::read_bytes(&mut stream, 4096).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn details_leaves_a_finished_answer_for_this_phone_but_viewing_chat_quiets_it() {
    use crate::test_hub::{BOX_ID, TestHub};
    let notices = Arc::new(crate::notice::NoticeStore::default());
    let backend = context_backend(
        vec![
            row(
                10,
                json!({"type":"message","role":"assistant","markdown":"private reply"}),
            ),
            report(11),
        ],
        || Some(selection(&binding(), None)),
    );
    let hub = TestHub::start(|services| {
        services
            .keeping_notices(notices.clone())
            .serving_agent_chats(Arc::new(chats(&backend)))
    });
    let finished = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let quiet = || notices.activity().quiet_devices("agent-1", finished);
    let chat = || HubRequest::AgentChatTimelineV1 {
        box_id: BOX_ID.into(),
        agent_id: "agent-1".into(),
        before: None,
        limit: Some(60),
        person_views: None,
    };
    let answer = details_reply(hub.ask(details_request(BOX_ID, "agent-1")));
    assert!(quiet().is_empty());
    assert_eq!(
        answer,
        json!({
            "hub_agent_chat_version":1, "provider_id":"claude",
            "context_usage":{"used_tokens":300000, "capacity_tokens":1000000}
        })
    );
    assert_eq!(backend.body_of("agent_conversation.read")["limit"], 128);

    let page = shown(read_timeline(&mut hub.ask(chat())).unwrap());
    assert_eq!(page.context_usage.unwrap().used_tokens, 300000);
    assert_eq!(quiet(), [hub.phone_id()]);
}

#[test]
fn details_checks_the_box_chat_and_pairing_before_reading_counts() {
    use crate::test_hub::{BOX_ID, TestHub};
    use dure_hub_protocol::hello;
    let backend = Scripted::new(|operation, _| {
        assert_eq!(operation, "agent_conversation.inspect");
        Ok(json!({"binding":null}))
    });
    let hub = TestHub::start(|services| services.serving_agent_chats(Arc::new(chats(&backend))));
    for request in [
        details_request("other-box", "agent-1"),
        details_request(BOX_ID, "terminal"),
    ] {
        let answer = details_reply(hub.ask(request));
        assert_eq!(answer["code"], "agent_not_found");
        assert!(answer.get("context_usage").is_none());
    }
    assert!(backend.operations().is_empty());
    let answer = details_reply(hub.ask(details_request(BOX_ID, "agent-1")));
    assert_eq!(answer["code"], "agent_not_found");
    assert_eq!(backend.operations(), ["agent_conversation.inspect"]);
    hub.remove_phone();
    let frame =
        hello::encode_phone_hello_for(hub.token(), details_request(BOX_ID, "agent-1")).unwrap();
    assert!(hello::read_ack(&mut hub.send(&frame)).is_err());
    assert_eq!(backend.operations(), ["agent_conversation.inspect"]);
}

#[test]
fn details_never_falls_back_to_messages_and_shares_the_failed_tail_with_chat() {
    let backend = Scripted::new(|operation, body| match operation {
        "agent_conversation.inspect" => Ok(json!({"binding":binding()})),
        "agent_conversation.read" if body["limit"] == 128 => {
            Err(failure("backend_transport_output_limit"))
        }
        "agent_conversation.read" => Ok(json!({"read":page(true)})),
        other => unreachable!("{other}"),
    });
    let chats = chats(&backend);
    for _ in 0..2 {
        let frame = served(
            Some(&chats),
            BoxRoute::Local,
            details_request("this-laptop", "agent-1"),
        );
        assert_eq!(
            details_reply(frame.as_slice()),
            json!({"hub_agent_chat_version":1,"provider_id":"claude"})
        );
    }
    assert_eq!(backend.bodies_of("agent_conversation.read").len(), 1);
    let page = shown(read(&chats, "agent-1", None, Some(60)));
    assert!(!page.pending.is_empty());
    let reads = backend.bodies_of("agent_conversation.read");
    assert_eq!(reads.len(), 2);
    assert_eq!(reads[0]["limit"], 128);
    assert_eq!(reads[1]["limit"], 60);
}

#[test]
fn context_usage_follows_a_pick_and_a_pick_back_without_any_new_row() {
    let pick = Arc::new(Mutex::new("claude-old"));
    let current = Arc::clone(&pick);
    let backend = context_backend(vec![report(11)], move || {
        Some(selection(&binding(), Some(*current.lock().unwrap())))
    });
    let shown_now = || shown(read(&chats(&backend), "agent-1", None, Some(60))).context_usage;
    assert_eq!(shown_now().unwrap().used_tokens, 300000);
    *pick.lock().unwrap() = "claude-new";
    assert_eq!(shown_now(), None);
    *pick.lock().unwrap() = "claude-old";
    assert!(shown_now().is_some());
    assert_eq!(backend.bodies_of("agent_conversation.read").len(), 3);
}

#[test]
fn context_usage_resolves_an_alias_only_with_the_conversations_catalog() {
    let catalog = context_event(
        10,
        "provider_catalog",
        json!({"models":[
            {"value":"sonnet","resolvedModel":"claude-new"},
            {"value":"opus","resolvedModel":"claude-old"}
        ]}),
    );
    for (alias, matches) in [("sonnet", false), ("opus", true), ("unknown", true)] {
        let backend = context_backend(vec![catalog.clone(), report(11)], move || {
            Some(selection(&binding(), Some(alias)))
        });
        let page = shown(read(&chats(&backend), "agent-1", None, None));
        assert_eq!(page.context_usage.is_some(), matches, "{alias}");
    }
}

#[test]
fn context_usage_distinguishes_an_older_backend_from_the_provider_default() {
    let backend = context_backend(vec![report(11)], || None);
    let get = |b: &Arc<Scripted>, before| {
        shown(read(&chats(b), "agent-1", before, Some(60))).context_usage
    };
    assert_eq!(get(&backend, Some(12)), None);
    assert!(
        backend
            .bodies_of("agent_runtime.projection.inspect")
            .is_empty()
    );
    assert_eq!(get(&backend, None), None);
    let incomplete = context_backend(vec![report(11)], || {
        let mut hint = selection(&binding(), None);
        hint.as_object_mut().unwrap().remove("model");
        Some(hint)
    });
    assert_eq!(get(&incomplete, None), None);
    let default = context_backend(vec![report(11)], || Some(selection(&binding(), None)));
    assert_eq!(get(&default, None).unwrap().used_tokens, 300000);
    assert_eq!(get(&default, Some(12)), None);
    let wrong = context_backend(vec![report(11)], || {
        let mut other = binding();
        other["providerConversationRef"] = json!("different");
        Some(selection(&other, None))
    });
    assert_eq!(get(&wrong, None), None);
    let missing = context_backend(
        vec![row(11, json!({"type":"reasoning","text":"thinking"}))],
        || Some(selection(&binding(), None)),
    );
    assert_eq!(get(&missing, None), None);
}

#[test]
fn context_usage_survives_resume_and_model_less_settings() {
    for kind in ["turn_settings", "provider_session_initialized"] {
        let rows = vec![
            report(8),
            row(
                9,
                json!({"type":"lifecycle","state":"session_exited","detail":null}),
            ),
            row(
                10,
                json!({"type":"lifecycle","state":"session_ready","detail":null}),
            ),
            context_event(11, kind, json!({"phase":"started","effort":"high"})),
        ];
        assert_ne!(context_on(rows, None), Value::Null);
    }
}

#[test]
fn context_usage_looks_past_the_phone_page_in_one_read_of_a_long_turn() {
    let mut rows = vec![
        report(1),
        row(
            2,
            json!({"type":"lifecycle","state":"turn_started","detail":null}),
        ),
    ];
    for call in 0..24 {
        let seq = call * 3 + 3;
        let tool = |state| {
            json!({"type":"tool","tool_call_id":format!("tool-{call}"),
            "name":"Read","state":state,"input":null,"output":null})
        };
        rows.push(row(seq, tool("running")));
        rows.push(row(seq + 1, json!({"type":"tool_input","json_text":"{}"})));
        rows.push(row(seq + 2, tool("completed")));
    }
    let backend = context_backend(rows, || Some(selection(&binding(), None)));
    let page = shown(read(&chats(&backend), "agent-1", None, Some(60)));
    assert!(page.context_usage.is_some());
    assert!(page.turn.is_some());
    assert_eq!(page.older, Some(15));
    assert_eq!(page.items.len(), 20);
    assert_eq!(backend.bodies_of("agent_conversation.read").len(), 1);
    assert_eq!(backend.body_of("agent_conversation.read")["limit"], 128);
}

#[test]
fn context_usage_is_absent_for_a_released_phone_asking_for_sixty_rows() {
    let backend = context_backend(vec![report(11)], || Some(selection(&binding(), None)));
    let request = HubRequest::AgentChatTimelineV1 {
        box_id: "this-laptop".into(),
        agent_id: "agent-1".into(),
        before: None,
        limit: Some(60),
        person_views: None,
    };
    let frame = answer_request(
        Some(&chats(&backend)),
        |_| BoxRoute::Local,
        &request,
        &crate::permission::PhonePermission::always(),
        PhoneTakes {
            chat_diffs: true,
            ..PhoneTakes::default()
        },
    )
    .unwrap()
    .unwrap();
    let timeline = shown(read_timeline(&mut frame.as_slice()).unwrap());
    assert_eq!(backend.body_of("agent_conversation.read")["limit"], 60);
    assert!(json!(timeline).get("context_usage").is_none());
}

#[test]
fn context_usage_backoff_is_bounded_per_conversation_and_expires() {
    let backoff = ContextBackoff::default();
    let binding: AgentInteractionBindingV1 = serde_json::from_value(binding()).unwrap();
    let now = Instant::now();
    backoff.failed("remote", &binding, now);
    assert!(!backoff.allows("remote", &binding, now + Duration::from_secs(120)));
    assert!(backoff.allows("remote", &binding, now + Duration::from_secs(180)));
    assert!(backoff.allows("local", &binding, now));
    for i in 0..64 {
        let mut other = binding.clone();
        other.interaction_session_id =
            dure_app::AgentInteractionSessionIdV1::new(format!("other-{i}")).unwrap();
        assert!(backoff.allows("remote", &other, now));
        backoff.failed("remote", &other, now);
    }
    assert!(backoff.allows("remote", &binding, now));
}

#[test]
fn context_usage_never_expands_card_or_alert_reads() {
    for limit in [1, 8] {
        let backend = context_backend(vec![report(11)], || Some(selection(&binding(), None)));
        shown(read(&chats(&backend), "agent-1", None, Some(limit)));
        assert_eq!(backend.body_of("agent_conversation.read")["limit"], limit);
        assert_eq!(
            backend.operations(),
            ["agent_conversation.inspect", "agent_conversation.read"]
        );
    }
}

#[test]
fn context_usage_yields_to_the_requested_page_when_the_longer_read_fails() {
    let backend = Scripted::new(|operation, body| match operation {
        "agent_conversation.inspect" => Ok(json!({"binding":binding()})),
        "agent_conversation.read" if body["limit"] == 128 => {
            Err(failure("backend_transport_output_limit"))
        }
        "agent_conversation.read" => {
            let mut read = page(true);
            read["page"]["rows"] = json!([report(11)]);
            Ok(json!({"read":read, "selection": selection(&binding(), None), "stops":false}))
        }
        other => unreachable!("{other}"),
    });
    let chats = chats(&backend);
    let page = shown(read(&chats, "agent-1", None, Some(60)));
    assert!(page.turn.unwrap().cannot_stop);
    assert_eq!(page.context_usage, None);
    let reads = backend.bodies_of("agent_conversation.read");
    assert_eq!(reads.len(), 2);
    assert_eq!(reads[0]["limit"], 128);
    assert_eq!(reads[1]["limit"], 60);
    let next = shown(read(&chats, "agent-1", None, Some(60)));
    assert!(next.turn.unwrap().cannot_stop);
    assert_eq!(next.context_usage, None);
    let reads = backend.bodies_of("agent_conversation.read");
    assert_eq!(reads.len(), 3);
    assert_eq!(reads[2]["limit"], 60);
}

#[test]
fn context_usage_leaves_time_for_messages_and_approvals_after_a_timeout() {
    let backend = backend(true, |operation, _| panic!("unexpected {operation}"));
    let slow = Arc::new(Slow {
        each: Duration::ZERO,
        given: Mutex::default(),
        backend: backend.clone(),
    });
    let chats = BackendAgentChats {
        backend: slow,
        deadline: Duration::from_millis(500),
        ..chats(&backend)
    };
    let page = shown(read(&chats, "agent-1", None, Some(60)));
    assert!(!page.items.is_empty());
    assert!(!page.pending.is_empty());
    assert_eq!(page.context_usage, None);
    assert_eq!(backend.body_of("agent_conversation.read")["limit"], 60);
}

fn context_on(rows: Vec<Value>, before: Option<u64>) -> Value {
    let timeline = shown(read(
        &chats(&backend_with_rows(rows, None)),
        "agent-1",
        before,
        None,
    ));
    assert!(
        !serde_json::to_string(&timeline)
            .unwrap()
            .contains(PRIVATE_CONTEXT)
    );
    json!(timeline)["context_usage"].clone()
}

#[test]
fn context_usage_crosses_only_as_counts_on_the_newest_page() {
    let report = context_event(
        11,
        "context_usage",
        json!({
            "model": "sol", "usedTokens": 124000, "capacityTokens": 200000, "other": PRIVATE_CONTEXT
        }),
    );
    assert_eq!(
        context_on(vec![report.clone()], None),
        json!({"used_tokens": 124000, "capacity_tokens": 200000})
    );
    assert_eq!(context_on(vec![report.clone()], Some(12)), Value::Null);
    let mut other = report;
    other["item"]["body"]["namespace"] = json!("provider.codex");
    assert_eq!(context_on(vec![other], None), Value::Null);
}

#[test]
fn context_usage_requires_an_unbroken_tail_and_matching_models() {
    let usage = |seq| {
        context_event(
            seq,
            "context_usage",
            json!({
                "usedTokens": 170000, "capacityTokens": 200000, "model": "sol"
            }),
        )
    };
    let same = context_event(11, "turn_settings", json!({"phase":"ran", "model":"sol"}));
    assert_ne!(context_on(vec![usage(10), same.clone()], None), Value::Null);
    for mut boundary in [
        context_event(11, "conversation_summary", json!({})),
        context_event(
            11,
            "turn_settings",
            json!({"phase":"started", "model":"luna"}),
        ),
        context_event(11, "provider_session_initialized", json!({"model":"luna"})),
        context_event(
            11,
            "context_usage",
            json!({"usedTokens":-1,"capacityTokens":10}),
        ),
        context_event(
            11,
            "context_usage",
            json!({"usedTokens":3,"capacityTokens":0,"model":"sol"}),
        ),
        context_event(
            11,
            "context_usage",
            json!({"usedTokens":3,"capacityTokens":10,"model":12}),
        ),
        row(
            11,
            json!({"type":"history_boundary","reason":"provider_replay_gap",
            "requested_after_provider_sequence":2,"dropped_through_provider_sequence":5}),
        ),
    ] {
        assert_eq!(
            context_on(vec![usage(10), boundary.clone()], None),
            Value::Null
        );
        boundary["cursor"]["sequence"] = json!(10);
        assert_ne!(context_on(vec![boundary, usage(11)], None), Value::Null);
    }
    assert_eq!(context_on(vec![usage(9), same], None), Value::Null);
    assert_eq!(context_on(vec![usage(10)], None), Value::Null);
    let mut reset = usage(11);
    reset["cursor"]["epoch"] = json!("another");
    assert_eq!(context_on(vec![reset], None), Value::Null);
}

#[test]
fn context_usage_cannot_borrow_a_model_from_a_previous_runtime() {
    for state in ["session_ready", "session_exited"] {
        let rows = vec![
            context_event(9, "turn_settings", json!({"phase":"ran", "model":"sol"})),
            row(10, json!({"type":"lifecycle","state":state,"detail":null})),
            context_event(
                11,
                "context_usage",
                json!({"usedTokens":5,"capacityTokens":10}),
            ),
        ];
        assert_eq!(context_on(rows, None), Value::Null);
    }
}

#[test]
fn context_usage_finds_the_codex_model_before_a_summary_and_effort_only_row() {
    for middle in ["conversation_summary", "turn_settings"] {
        let backend = Scripted::new(move |operation, _| {
            let mut current = binding();
            current["providerId"] = json!("codex");
            match operation {
                "agent_conversation.inspect" => Ok(json!({"binding":current})),
                "agent_conversation.read" => {
                    let mut read = page(false);
                    read["page"]["binding"] = current;
                    let codex = |seq, kind, value| {
                        row(
                            seq,
                            json!({"type":"provider_evidence",
                        "namespace":"provider.codex","kind":kind,"value":value}),
                        )
                    };
                    read["page"]["rows"] = json!([
                        codex(9, "turn_settings", json!({"phase":"ran","model":"sol"})),
                        codex(10, middle, json!({"phase":"started","effort":"high"})),
                        codex(
                            11,
                            "context_usage",
                            json!({"usedTokens":2,"capacityTokens":5})
                        )
                    ]);
                    Ok(
                        json!({"read":read, "selection":selection(&read["page"]["binding"], Some("sol"))}),
                    )
                }
                other => unreachable!("{other}"),
            }
        });
        assert!(
            shown(read(&chats(&backend), "agent-1", None, None))
                .context_usage
                .is_some(),
            "{middle}"
        );
    }
}

#[test]
fn context_usage_requires_the_same_binding_and_a_known_codex_model() {
    let serve = |model: &'static str, changed: bool| {
        let backend = Scripted::new(move |operation, _| {
            let mut current = binding();
            current["providerId"] = json!("codex");
            let hint = selection(&current, None);
            if operation == "agent_conversation.inspect" {
                return Ok(json!({"binding": current}));
            }
            let mut read = page(false);
            if changed {
                current["providerConversationRef"] = json!("another");
            }
            read["page"]["binding"] = current;
            read["page"]["rows"] = json!([
                row(
                    10,
                    json!({"type":"provider_evidence","namespace":"provider.codex",
                    "kind":"turn_settings","value":{"phase":"ran","model":model}})
                ),
                row(
                    11,
                    json!({"type":"provider_evidence","namespace":"provider.codex",
                    "kind":"context_usage","value":{"usedTokens":1,"capacityTokens":2}})
                )
            ]);
            Ok(json!({"read": read, "selection": hint}))
        });
        json!(shown(read(&chats(&backend), "agent-1", None, None)))["context_usage"].clone()
    };
    assert_eq!(
        serve("sol", false),
        json!({"used_tokens":1,"capacity_tokens":2})
    );
    assert_eq!(serve("", false), Value::Null);
    assert_eq!(serve("sol", true), Value::Null);
}

#[test]
fn the_timeline_crosses_as_messages_and_tool_names() {
    let backend = backend(true, |_, _| unreachable!());
    let timeline = shown(read(&chats(&backend), "agent-1", None, Some(50)));
    assert_eq!(
        timeline.items,
        vec![
            AgentChatItem::Message {
                sequence: 4,
                role: AgentChatRole::User,
                text: "Fix the build".to_string(),
                truncated: false,
                held: false,
                client_message_id: None,
                notice: None,
            },
            AgentChatItem::Tool {
                sequence: 6,
                name: "Bash".to_string(),
                state: AgentChatToolState::Completed,
            },
            AgentChatItem::Message {
                sequence: 9,
                role: AgentChatRole::Agent,
                text: "Done.".to_string(),
                truncated: false,
                held: false,
                client_message_id: None,
                notice: None,
            },
            AgentChatItem::Status {
                sequence: 11,
                state: AgentChatStatus::TurnCanceled,
                reason: None,
                client_message_id: None,
            },
        ]
    );
    assert_eq!(timeline.provider_id, "claude");
    assert_eq!(timeline.older, Some(4));
    assert!(timeline.history_complete);
    assert_eq!(timeline.latest, 11);
    assert_eq!(
        timeline.turn,
        Some(AgentChatTurn {
            turn_id: "turn-a".to_string(),
            held: false,
            cannot_stop: false,
        })
    );
    assert_eq!(timeline.live_text.as_deref(), Some("Looking at it"));
    assert_eq!(
        timeline.queued,
        vec![AgentChatQueued {
            preview: "then run lint".to_string(),
            notice: None,
        }]
    );
    let read = backend.body_of("agent_conversation.read");
    assert_eq!(read["direction"], "tail");
    assert_eq!(read["limit"], 50);
    assert_eq!(read["interactionSessionId"], "interaction-1");
}

/// The phone hears that a turn can't be stopped only from a backend that says
/// its provider has no Stop (#4082).
#[test]
fn a_turn_whose_provider_has_no_stop_crosses_as_such() {
    let cannot_stop = |said: Value| {
        let backend = Scripted::new(move |operation, _| match operation {
            "agent_conversation.inspect" => Ok(json!({"schemaVersion": 1, "binding": binding()})),
            "agent_conversation.read" => {
                let mut answer = json!({"schemaVersion": 1, "read": page(true)});
                if !said.is_null() {
                    answer["stops"] = said.clone();
                }
                Ok(answer)
            }
            other => unreachable!("{other}"),
        });
        let timeline = shown(read(&chats(&backend), "agent-1", None, None));
        timeline.turn.expect("a turn").cannot_stop
    };
    assert!(cannot_stop(json!(false)));
    assert!(!cannot_stop(json!(true)));
    assert!(!cannot_stop(Value::Null));
}

/// The privacy ruling of #359: tool inputs and outputs and reasoning stay on
/// the desktop. What a permission asks to run crosses only while it waits, and
/// only with the request.
#[test]
fn tool_inputs_and_reasoning_never_cross() {
    let backend = backend(true, |_, _| unreachable!());
    let result = read(&chats(&backend), "agent-1", None, None);
    assert!(!format!("{result:?}").contains(SECRET));
    let encoded = serde_json::to_value(&result).unwrap();
    assert!(
        !encoded["timeline"]["items"].to_string().contains(SECRET),
        "{encoded}"
    );
    let encoded = encoded.to_string();
    assert_eq!(encoded.matches(SECRET).count(), 1, "{encoded}");
    // The command's path, but not the blocked path beside it.
    assert_eq!(encoded.matches("/home/someone").count(), 1, "{encoded}");
    for private in ["secret output", "private thoughts", "Claude wants to run"] {
        assert!(!encoded.contains(private), "{private} crossed: {encoded}");
    }
    let timeline = shown(result);
    assert_eq!(
        timeline.pending,
        vec![
            AgentChatPending {
                request_id: "request-1".to_string(),
                kind: AgentChatPendingKind::Permission {
                    tool_name: Some("Bash".to_string()),
                    display_name: Some("Run command".to_string()),
                    summary: Some(SECRET.to_string()),
                    whole: true,
                    allow_scope: None,
                    files: Vec::new(),
                    more_files: 0,
                    whole_with_files: false,
                },
            },
            AgentChatPending {
                request_id: "request-2".to_string(),
                kind: AgentChatPendingKind::Question {
                    questions: vec![AgentChatQuestion {
                        id: "Which database?".to_string(),
                        question: "Which database?".to_string(),
                        header: Some("Storage".to_string()),
                        options: vec![
                            AgentChatOption {
                                label: "SQLite".to_string(),
                                description: Some("One file".to_string()),
                            },
                            AgentChatOption {
                                label: "Postgres".to_string(),
                                description: None,
                            },
                        ],
                        multi_select: false,
                        allow_other: false,
                        is_secret: false,
                    }],
                },
            },
        ]
    );
}

/// A backend whose newest page holds `rows` and names `latest_failure` (an
/// item id) as the conversation's latest failure, with no turn running.
fn backend_with_rows(rows: Vec<Value>, latest_failure: Option<&'static str>) -> Arc<Scripted> {
    backend_with_page(rows, json!([]), None, latest_failure)
}

/// The same, with `live_text` a failure left behind, and `waiting` the one
/// input in the conversation's queue.
fn backend_with_page(
    rows: Vec<Value>,
    live_text: Value,
    waiting: Option<&'static str>,
    latest_failure: Option<&'static str>,
) -> Arc<Scripted> {
    Scripted::new(move |operation, _| match operation {
        "agent_conversation.inspect" => Ok(json!({"schemaVersion": 1, "binding": binding()})),
        "agent_conversation.read" => {
            let mut read = page(false);
            read["page"]["rows"] = Value::Array(rows.clone());
            read["page"]["liveText"] = live_text.clone();
            read["page"]["queuedInputs"]["inputs"] = waiting.map_or_else(
                || json!([]),
                |waiting| {
                    json!([{
                        "clientMessageId": waiting, "sequence": 4, "preview": "Fix the build",
                    }])
                },
            );
            read["page"]["latestFailure"] = latest_failure.map_or(Value::Null, |item_id| {
                json!({
                    "itemId": item_id, "createdAtMs": 1, "reason": "provider_error",
                    "userInput": "Fix the build",
                })
            });
            Ok(json!({"schemaVersion": 1, "read": read, "selection":selection(&binding(), None)}))
        }
        other => unreachable!("{other}"),
    })
}

#[test]
fn codex_cloud_client_loss_crosses_as_an_error_even_at_a_page_boundary() {
    let cause = dure_app::CodexCloudContactLostV1::RESTARTED;
    for (lost, next) in [
        (
            dure_app::CodexCloudContactLostV1::new(cause, true),
            " Check the thread in Codex before asking again.",
        ),
        (
            dure_app::CodexCloudContactLostV1::new(cause, false),
            " Dure can't continue this thread. Start a new agent to go on.",
        ),
        (dure_app::CodexCloudContactLostV1::followed(cause), ""),
    ] {
        client_loss_crosses(&lost, next);
    }
}

fn client_loss_crosses(lost: &dure_app::CodexCloudContactLostV1, next: &str) {
    let mut read = page(false);
    read["page"]["binding"]["providerId"] = json!("codex");
    read["page"]["rows"] = json!([
        row(
            9,
            json!({"type":"lifecycle","state":"session_exited","detail":null})
        ),
        of_prompt(
            10,
            "message-a",
            json!({"type":"lifecycle","state":"session_exited",
            "detail":serde_json::to_string(lost).unwrap()})
        ),
    ]);
    let page: AgentTimelinePageV1 = serde_json::from_value(read["page"].take()).unwrap();
    let timeline = project(&page.binding.clone(), page, &BTreeSet::new(), false);
    assert!(timeline.latest_failure.is_none());
    assert!(
        matches!(timeline.items.as_slice(), [
        AgentChatItem::Status { state: AgentChatStatus::SessionExited, .. },
        AgentChatItem::Error { sequence: 10, message: shown, .. }
    ] if *shown == format!("{}{next}", dure_app::CODEX_CLOUD_CONTACT_LOST)),
        "{:?}",
        timeline.items
    );
}

/// A failed turn crosses as the desktop records it (#2010): its reason, what
/// the provider reported and its words, all under the prompt's id, so the
/// phone words the failure with the desktop's own sentence; and which failure
/// is the conversation's latest. Only a reason of the shared vocabulary
/// crosses, and only for a failed turn.
#[test]
fn a_failed_turn_crosses_with_its_reason_and_cause() {
    let cause = json!({
        "type": "provider_evidence", "namespace": "provider.claude", "kind": "turn_failure_cause",
        "value": {"error": "unknown", "status": 400, "requiredRuntimeVersion": "2.1.290"},
    });
    let rows = vec![
        of_prompt(
            3,
            "message-a",
            json!({"type": "lifecycle", "state": "turn_started", "detail": null}),
        ),
        of_prompt(4, "message-a", said("user", "Fix the build")),
        of_prompt(5, "message-a", cause),
        of_prompt(
            6,
            "message-a",
            json!({"type": "error", "code": "provider_assistant_error", "message": "API Error: 400"}),
        ),
        of_prompt(
            7,
            "message-a",
            json!({"type": "lifecycle", "state": "turn_failed", "detail": "provider_error"}),
        ),
        of_prompt(
            8,
            "message-b",
            json!({"type": "lifecycle", "state": "turn_failed", "detail": "Claude said no"}),
        ),
        of_prompt(
            9,
            "message-c",
            json!({"type": "lifecycle", "state": "turn_canceled", "detail": "rate_limit"}),
        ),
    ];
    let timeline = shown(read(
        &chats(&backend_with_rows(rows.clone(), Some("item-7"))),
        "agent-1",
        None,
        None,
    ));
    let prompt = |id: &str| Some(id.to_string());
    assert_eq!(
        timeline.items[1..],
        [
            AgentChatItem::TurnFailureCause {
                sequence: 5,
                client_message_id: prompt("message-a"),
                error: Some("unknown".to_string()),
                status: Some(400),
                required_runtime_version: Some("2.1.290".to_string()),
            },
            AgentChatItem::Error {
                sequence: 6,
                message: "API Error: 400".to_string(),
                code: Some("provider_assistant_error".to_string()),
                client_message_id: prompt("message-a"),
            },
            AgentChatItem::Status {
                sequence: 7,
                state: AgentChatStatus::TurnFailed,
                reason: Some("provider_error".to_string()),
                client_message_id: prompt("message-a"),
            },
            AgentChatItem::Status {
                sequence: 8,
                state: AgentChatStatus::TurnFailed,
                reason: None,
                client_message_id: prompt("message-b"),
            },
            AgentChatItem::Status {
                sequence: 9,
                state: AgentChatStatus::TurnCanceled,
                reason: None,
                client_message_id: prompt("message-c"),
            },
        ]
    );
    assert_eq!(
        timeline.latest_failure,
        Some(AgentChatLatestFailure {
            sequence: 7,
            user_input: Some("Fix the build".to_string()),
        })
    );

    // Once the agent had begun, also when the failure cut its first answer
    // off, or while the turn's start is above the page, the failure is named
    // without the message, so no phone offers to send it again: that would
    // repeat what the agent did (#1230).
    let mut begun = rows.clone();
    begun[2]["item"]["body"] = said("assistant", "I'll look at the build first.");
    let cut_off = page(false)["page"]["liveText"].clone();
    for (rows, live_text) in [
        (begun, json!([])),
        (rows.clone(), cut_off),
        (rows[1..].to_vec(), json!([])),
    ] {
        let timeline = shown(read(
            &chats(&backend_with_page(rows, live_text, None, Some("item-7"))),
            "agent-1",
            None,
            None,
        ));
        assert_eq!(
            timeline.latest_failure,
            Some(AgentChatLatestFailure {
                sequence: 7,
                user_input: None,
            })
        );
    }

    // Whatever failed, the failure is named without its message while
    // anything waits in the queue, as the desktop holds its Retry then: a
    // copy of that message, which the agent would be given twice, or
    // anything else, such as a message the person wrote later, which would
    // run before it. (A turn its runtime's replacement cut is not named at
    // all while its copy waits: `a_message_queued_again_crosses_once`.)
    for waits in ["message-a-queued", "message-d"] {
        let waiting = backend_with_page(rows.clone(), json!([]), Some(waits), Some("item-7"));
        let timeline = shown(read(&chats(&waiting), "agent-1", None, None));
        assert_eq!(
            timeline.latest_failure,
            Some(AgentChatLatestFailure {
                sequence: 7,
                user_input: None,
            })
        );
    }

    // A latest failure whose row is not on the page is not named.
    let timeline = shown(read(
        &chats(&backend_with_rows(rows, Some("item-1"))),
        "agent-1",
        None,
        None,
    ));
    assert_eq!(timeline.latest_failure, None);
}

/// A follow-up that its provider refused as a steer never was in the failed
/// turn it had joined: it waits, or waited, under its second ID. Once it no
/// longer waits, the turn holds only its message and the phone may send that
/// again, as the desktop offers to retry it (#3633).
#[test]
fn a_failed_turn_a_refused_follow_up_had_joined_names_its_message() {
    let chat_binding: AgentInteractionBindingV1 = serde_json::from_value(binding()).unwrap();
    let copy = |sequence, state: &str| {
        let mut copy = row(sequence, json!({"type": "queued_input", "state": state}));
        copy["item"]["clientMessageId"] = json!("message-b-queued");
        copy
    };
    let turn = |more: Vec<Value>| {
        // A provider that names no turn on its failure wrote this one.
        let mut failed = row(
            9,
            json!({"type": "lifecycle", "state": "turn_failed", "detail": "provider_error"}),
        );
        failed["item"]["clientMessageId"] = json!("message-a");
        [
            vec![
                of_prompt(
                    3,
                    "message-a",
                    json!({"type": "lifecycle", "state": "turn_started", "detail": null}),
                ),
                of_prompt(4, "message-a", said("user", "Fix the build")),
                of_prompt(5, "message-b", said("user", "Also run lint")),
            ],
            more,
            vec![failed],
        ]
        .concat()
    };
    // `named` is the message the store names for the failure.
    let latest = |rows: Vec<Value>, waiting: Value, named: Option<&str>| {
        let mut read = page(false);
        read["page"]["rows"] = Value::Array(rows);
        read["page"]["liveText"] = json!([]);
        read["page"]["queuedInputs"]["inputs"] = waiting;
        read["page"]["latestFailure"] = json!({
            "itemId": "item-9", "createdAtMs": 9, "reason": "provider_error", "userInput": named,
        });
        let AgentTimelineReadV1::Page { page } = serde_json::from_value(read).unwrap() else {
            panic!("a page")
        };
        project(&chat_binding, *page, &BTreeSet::new(), false).latest_failure
    };
    let failure = |user_input: Option<&str>| {
        Some(AgentChatLatestFailure {
            sequence: 9,
            user_input: user_input.map(str::to_string),
        })
    };
    let waits = |message: &str, preview: &str| json!([{"clientMessageId": message, "sequence": 6, "preview": preview}]);
    let left = || vec![copy(6, "queued"), copy(7, "canceled")];

    // The follow-up left the queue unsent: the turn holds only its message.
    assert_eq!(
        latest(turn(left()), json!([]), Some("Fix the build")),
        failure(Some("Fix the build"))
    );
    // While it waits, no message crosses, as the desktop holds its Retry:
    // with the copy's own row on the page or by the queue alone.
    for rows in [turn(vec![copy(6, "queued")]), turn(vec![])] {
        let waiting = waits("message-b-queued", "Also run lint");
        assert_eq!(latest(rows, waiting, Some("Fix the build")), failure(None));
    }
    // Nor while a message the person wrote later waits: it would run before
    // the one sent again.
    assert_eq!(
        latest(
            turn(left()),
            waits("message-c", "Then the docs"),
            Some("Fix the build")
        ),
        failure(None)
    );
    // The phone is given the message that opened the turn, whichever of the
    // turn's messages the store names: here the follow-up, where the
    // failure's row carries the turn's ID.
    let mut carries = turn(left());
    carries.last_mut().unwrap()["item"]["turnId"] = json!("turn-a");
    assert_eq!(
        latest(carries, json!([]), Some("Also run lint")),
        failure(Some("Fix the build"))
    );
    // A turn the store names no message for gets none.
    assert_eq!(latest(turn(left()), json!([]), None), failure(None));
    // What the agent had begun is not repeated.
    let begun = [
        left(),
        vec![of_prompt(
            8,
            "message-a",
            said("assistant", "I'll look at the build first."),
        )],
    ]
    .concat();
    assert_eq!(
        latest(turn(begun), json!([]), Some("Fix the build")),
        failure(None)
    );
    // A follow-up the turn took is the turn's: sent again alone, the message
    // would leave it out.
    assert_eq!(
        latest(turn(vec![]), json!([]), Some("Fix the build")),
        failure(None)
    );
}

/// A message its provider never read waits again under its second ID
/// (#3633), and crosses once: among the queued inputs while it waits, then in
/// the turn that runs it. Of the turn that was cut, the session's end crosses.
/// A copy that left the queue unsent would show nowhere, so the cut turn's
/// message and its failure cross again, and the phone may send the message
/// again.
#[test]
fn a_message_queued_again_crosses_once() {
    let chat_binding: AgentInteractionBindingV1 = serde_json::from_value(binding()).unwrap();
    let life =
        |state: &str, detail: Value| json!({"type": "lifecycle", "state": state, "detail": detail});
    let copy = |sequence, state: &str| {
        of_prompt(
            sequence,
            "message-a-queued",
            json!({"type": "queued_input", "state": state}),
        )
    };
    let cut = vec![
        of_prompt(2, "message-a", life("turn_started", Value::Null)),
        of_prompt(3, "message-a", said("user", "Fix the build")),
        row(
            4,
            life(
                "session_exited",
                json!(r#"{"code":null,"signal":"SIGKILL"}"#),
            ),
        ),
        of_prompt(
            5,
            "message-a",
            life("turn_failed", json!("runtime_replaced")),
        ),
    ];
    let with = |more: Vec<Value>| [cut.clone(), more].concat();
    // A page of `rows`: the copy is in the queue while it `waits`, and the cut
    // turn's failure is the conversation's latest while nothing ran since.
    let crossed = |rows: Vec<Value>, waits: bool, latest: bool| {
        let mut read = page(false);
        read["page"]["rows"] = Value::Array(rows);
        read["page"]["liveText"] = json!([]);
        read["page"]["queuedInputs"]["inputs"] = if waits {
            json!([{"clientMessageId": "message-a-queued", "sequence": 6, "preview": "Fix the build"}])
        } else {
            json!([])
        };
        if latest {
            read["page"]["latestFailure"] = json!({
                "itemId": "item-5", "createdAtMs": 1, "reason": "runtime_replaced",
                "userInput": "Fix the build",
            });
        }
        let AgentTimelineReadV1::Page { page } = serde_json::from_value(read).unwrap() else {
            panic!("a page")
        };
        project(&chat_binding, *page, &BTreeSet::new(), false)
    };
    let ended = AgentChatItem::Status {
        sequence: 4,
        state: AgentChatStatus::SessionExited,
        reason: None,
        client_message_id: None,
    };
    let message = |sequence, id: &str| AgentChatItem::Message {
        sequence,
        role: AgentChatRole::User,
        text: "Fix the build".to_string(),
        truncated: false,
        held: false,
        client_message_id: Some(id.to_string()),
        notice: None,
    };

    // It waits: the queue says so, with the copy's own row on the page or not.
    for rows in [with(vec![copy(6, "queued")]), cut.clone()] {
        let waiting = crossed(rows, true, true);
        assert_eq!(waiting.items, std::slice::from_ref(&ended));
        assert_eq!(waiting.latest_failure, None);
        assert_eq!(waiting.queued.len(), 1);
    }

    // A turn took it.
    let taken = crossed(
        with(vec![
            copy(6, "queued"),
            copy(7, "dispatched"),
            of_prompt(8, "message-a-queued", life("turn_started", Value::Null)),
            of_prompt(9, "message-a-queued", said("user", "Fix the build")),
            of_prompt(10, "message-a-queued", life("turn_completed", Value::Null)),
        ]),
        false,
        false,
    );
    assert_eq!(taken.items, [ended.clone(), message(9, "message-a-queued")]);
    assert!(taken.queued.is_empty());

    // It left the queue unsent: as its last row says, and on a page of older
    // rows that ends before that row, where only the queue could have said
    // that the message shows elsewhere.
    for rows in [
        with(vec![copy(6, "queued"), copy(7, "canceled")]),
        with(vec![copy(6, "queued")]),
    ] {
        let withdrawn = crossed(rows, false, true);
        assert_eq!(
            withdrawn.items,
            [
                message(3, "message-a"),
                ended.clone(),
                AgentChatItem::Status {
                    sequence: 5,
                    state: AgentChatStatus::TurnFailed,
                    reason: Some("runtime_replaced".to_string()),
                    client_message_id: Some("message-a".to_string()),
                },
            ]
        );
        assert_eq!(
            withdrawn.latest_failure,
            Some(AgentChatLatestFailure {
                sequence: 5,
                user_input: Some("Fix the build".to_string()),
            })
        );
    }
}

/// A second message had joined the turn before its provider ended unread,
/// and both wait again (#3633): each crosses once, where it waits and then
/// where it runs. A message whose copy left the queue unsent shows nowhere
/// else, and crosses where it was written.
#[test]
fn messages_of_one_cut_turn_queued_again_cross_once() {
    let chat_binding: AgentInteractionBindingV1 = serde_json::from_value(binding()).unwrap();
    let life =
        |state: &str, detail: Value| json!({"type": "lifecycle", "state": state, "detail": detail});
    let copy = |sequence, id: &str, state: &str| {
        of_prompt(
            sequence,
            id,
            json!({"type": "queued_input", "state": state}),
        )
    };
    let (first, second) = ("message-a-queued", "message-b-queued");
    let cut = vec![
        of_prompt(2, "message-a", life("turn_started", Value::Null)),
        of_prompt(3, "message-a", said("user", "Fix the build")),
        of_prompt(4, "message-b", said("user", "And the lint")),
        row(
            5,
            life(
                "session_exited",
                json!(r#"{"code":null,"signal":"SIGKILL"}"#),
            ),
        ),
        of_prompt(
            6,
            "message-a",
            life("turn_failed", json!("runtime_replaced")),
        ),
        copy(7, first, "queued"),
        copy(8, second, "queued"),
    ];
    // A page of the cut turn and `more`, with `waiting` in the queue.
    let crossed = |more: Vec<Value>, waiting: &[&str]| {
        let mut read = page(false);
        read["page"]["rows"] = Value::Array([cut.clone(), more].concat());
        read["page"]["liveText"] = json!([]);
        read["page"]["queuedInputs"]["inputs"] = waiting
            .iter()
            .zip(7..)
            .map(|(id, sequence)| json!({"clientMessageId": id, "sequence": sequence, "preview": "…"}))
            .collect();
        let AgentTimelineReadV1::Page { page } = serde_json::from_value(read).unwrap() else {
            panic!("a page")
        };
        project(&chat_binding, *page, &BTreeSet::new(), false).items
    };
    let ended = AgentChatItem::Status {
        sequence: 5,
        state: AgentChatStatus::SessionExited,
        reason: None,
        client_message_id: None,
    };
    let message = |sequence, id: &str, text: &str| AgentChatItem::Message {
        sequence,
        role: AgentChatRole::User,
        text: text.to_string(),
        truncated: false,
        held: false,
        client_message_id: Some(id.to_string()),
        notice: None,
    };

    // Both wait.
    assert_eq!(
        crossed(Vec::new(), &[first, second]),
        std::slice::from_ref(&ended)
    );

    // A turn took the first, and the second joined it.
    let taken = crossed(
        vec![
            copy(9, first, "dispatched"),
            of_prompt(10, first, life("turn_started", Value::Null)),
            of_prompt(11, first, said("user", "Fix the build")),
            copy(12, second, "dispatched"),
            of_prompt(13, second, said("user", "And the lint")),
            of_prompt(14, first, life("turn_completed", Value::Null)),
        ],
        &[],
    );
    assert_eq!(
        taken,
        [
            ended.clone(),
            message(11, first, "Fix the build"),
            message(13, second, "And the lint"),
        ]
    );

    // The person took the second back out of the queue.
    assert_eq!(
        crossed(vec![copy(9, second, "canceled")], &[first]),
        [message(4, "message-b", "And the lint"), ended.clone()]
    );

    // They took the first back: its turn crosses as it failed, and the
    // second still shows only where it waits.
    assert_eq!(
        crossed(vec![copy(9, first, "canceled")], &[second]),
        [
            message(3, "message-a", "Fix the build"),
            ended,
            AgentChatItem::Status {
                sequence: 6,
                state: AgentChatStatus::TurnFailed,
                reason: Some("runtime_replaced".to_string()),
                client_message_id: Some("message-a".to_string()),
            },
        ]
    );
}

/// Where Dure could not tell whether the agent had begun on a cut turn's
/// message, the copy is Dure's notice of the cut with the message inside it
/// (#3633). The notice's words are the agent's: the turn that runs the copy
/// crosses with the message alone, also on a page that starts below the cut
/// turn's message, and so does the message a failed turn offers to send again.
/// A provider that came back may say again that the cut turn ended, as
/// stopped: nobody stopped it, so that row stays here too.
#[test]
fn a_message_given_again_in_the_notice_of_its_cut_crosses_alone() {
    let chat_binding: AgentInteractionBindingV1 = serde_json::from_value(binding()).unwrap();
    let life =
        |state: &str, detail: Value| json!({"type": "lifecycle", "state": state, "detail": detail});
    let copy = |sequence, state: &str| {
        of_prompt(
            sequence,
            "message-a-queued",
            json!({"type": "queued_input", "state": state}),
        )
    };
    let notice = dure_app::cut_notice_with_messages(&["Fix the build"]);
    let rows = vec![
        of_prompt(2, "message-a", life("turn_started", Value::Null)),
        of_prompt(3, "message-a", said("user", "Fix the build")),
        of_prompt(
            4,
            "message-a",
            life("turn_failed", json!("runtime_replaced")),
        ),
        of_prompt(5, "message-a", life("turn_canceled", Value::Null)),
        copy(6, "queued"),
        copy(7, "dispatched"),
        of_prompt(8, "message-a-queued", life("turn_started", Value::Null)),
        of_prompt(9, "message-a-queued", said("user", &notice)),
        of_prompt(10, "message-a-queued", life("turn_completed", Value::Null)),
    ];
    let projected = |rows: Vec<Value>, failure: Value| {
        let mut read = page(false);
        read["page"]["rows"] = Value::Array(rows);
        read["page"]["liveText"] = json!([]);
        read["page"]["queuedInputs"]["inputs"] = json!([]);
        read["page"]["latestFailure"] = failure;
        let AgentTimelineReadV1::Page { page } = serde_json::from_value(read).unwrap() else {
            panic!("a page")
        };
        project(&chat_binding, *page, &BTreeSet::new(), false)
    };
    let crossed = |rows: Vec<Value>| projected(rows, Value::Null).items;
    let message = |text: &str| AgentChatItem::Message {
        sequence: 9,
        role: AgentChatRole::User,
        text: text.to_string(),
        truncated: false,
        held: false,
        client_message_id: Some("message-a-queued".to_string()),
        notice: None,
    };

    assert_eq!(crossed(rows.clone()), [message("Fix the build")]);
    assert_eq!(crossed(rows[2..].to_vec()), [message("Fix the build")]);

    // A second message had joined the cut turn: the notice holds both, and
    // they cross once, in the order sent, a blank line between them.
    let both = dure_app::cut_notice_with_messages(&["Fix the build", "And the lint"]);
    let two = vec![
        of_prompt(2, "message-a", life("turn_started", Value::Null)),
        of_prompt(3, "message-a", said("user", "Fix the build")),
        of_prompt(4, "message-b", said("user", "And the lint")),
        of_prompt(
            5,
            "message-a",
            life("turn_failed", json!("runtime_replaced")),
        ),
        copy(6, "queued"),
        copy(7, "dispatched"),
        of_prompt(8, "message-a-queued", life("turn_started", Value::Null)),
        of_prompt(9, "message-a-queued", said("user", &both)),
        of_prompt(10, "message-a-queued", life("turn_completed", Value::Null)),
    ];
    assert_eq!(
        crossed(two.clone()),
        [message("Fix the build\n\nAnd the lint")]
    );

    // The turn the notice began failed with nothing of the agent's in it.
    let mut failed = rows;
    failed[8] = of_prompt(
        10,
        "message-a-queued",
        life("turn_failed", json!("provider_error")),
    );
    let failure = json!({
        "itemId": failed[8]["item"]["itemId"], "createdAtMs": 10,
        "reason": "provider_error", "userInput": notice,
    });
    assert_eq!(
        projected(failed, failure).latest_failure,
        Some(AgentChatLatestFailure {
            sequence: 10,
            user_input: Some("Fix the build".to_string()),
        })
    );

    // The turn a notice of two messages began failed so: they were sent
    // apart, and are not sent again as one.
    let mut failed = two;
    failed[8] = of_prompt(
        10,
        "message-a-queued",
        life("turn_failed", json!("provider_error")),
    );
    let failure = json!({
        "itemId": failed[8]["item"]["itemId"], "createdAtMs": 10,
        "reason": "provider_error", "userInput": both,
    });
    assert_eq!(
        projected(failed, failure).latest_failure,
        Some(AgentChatLatestFailure {
            sequence: 10,
            user_input: None,
        })
    );
}

/// A provider's words that could carry a credential or a path, such as
/// another account's profile directory, stay on the computer: the phone gets
/// the closed reason and words Dure's own sentence for it. The provider's
/// class crosses only as one word drawn as written.
#[test]
fn a_failed_turn_keeps_words_that_could_carry_a_secret() {
    let rows = vec![
        of_prompt(4, "message-a", said("user", "Fix the build")),
        of_prompt(
            5,
            "message-a",
            json!({
                "type": "provider_evidence", "namespace": "provider.claude",
                "kind": "turn_failure_cause", "value": {"error": "server\u{202e}error", "status": 500},
            }),
        ),
        of_prompt(
            6,
            "message-a",
            json!({
                "type": "error", "code": "provider_assistant_error",
                "message": "ENOENT: open '/Users/someone/.claude-work/.credentials.json'",
            }),
        ),
        of_prompt(
            7,
            "message-a",
            json!({"type": "error", "code": "provider_assistant_error", "message": "Invalid API key sk-ant-***"}),
        ),
        of_prompt(
            8,
            "message-a",
            json!({"type": "lifecycle", "state": "turn_failed", "detail": "provider_error"}),
        ),
    ];
    let result = read(
        &chats(&backend_with_rows(rows, Some("item-8"))),
        "agent-1",
        None,
        None,
    );
    let encoded = serde_json::to_string(&result).unwrap();
    for private in ["/Users/someone", "sk-ant", "\u{202e}"] {
        assert!(!encoded.contains(private), "{private} crossed: {encoded}");
    }
    let timeline = shown(result);
    assert_eq!(
        timeline.items[1..],
        [
            AgentChatItem::TurnFailureCause {
                sequence: 5,
                client_message_id: Some("message-a".to_string()),
                error: None,
                status: Some(500),
                required_runtime_version: None,
            },
            AgentChatItem::Status {
                sequence: 8,
                state: AgentChatStatus::TurnFailed,
                reason: Some("provider_error".to_string()),
                client_message_id: Some("message-a".to_string()),
            },
        ]
    );
}

/// A row of the running turn, `turn-a`, about `message`, one of its prompts.
fn of_prompt(sequence: i64, message: &str, body: Value) -> Value {
    let mut row = row(sequence, body);
    row["item"]["turnId"] = json!("turn-a");
    row["item"]["clientMessageId"] = json!(message);
    row
}

fn said(role: &str, text: &str) -> Value {
    json!({"type": "message", "role": role, "markdown": text})
}

/// What the agent did with `message`, a prompt of the running turn.
fn prompt_state(sequence: i64, message: &str, state: &str) -> Value {
    let evidence = json!({
        "type": "provider_evidence", "namespace": "provider.claude",
        "kind": "prompt_state", "value": {"state": state},
    });
    of_prompt(sequence, message, evidence)
}

/// A backend whose running turn `turn-a` started with `message-a`, which the
/// agent answered once, and was steered with `steer-b`; `states` follow.
fn backend_with_prompt_states(states: Vec<Value>) -> Arc<Scripted> {
    Scripted::new(move |operation, _| match operation {
        "agent_conversation.inspect" => Ok(json!({"schemaVersion": 1, "binding": binding()})),
        "agent_conversation.read" => {
            let mut read = page(true);
            let mut rows = vec![
                of_prompt(4, "message-a", said("user", "Fix the build")),
                of_prompt(5, "message-a", said("assistant", "On it")),
                of_prompt(6, "steer-b", said("user", "Also run lint")),
            ];
            rows.extend(states.iter().cloned());
            read["page"]["rows"] = Value::Array(rows);
            Ok(json!({"schemaVersion": 1, "read": read}))
        }
        other => unreachable!("{other}"),
    })
}

/// Each message's sequence and whether it is held.
fn held_messages(timeline: &AgentChatTimeline) -> Vec<(u64, bool)> {
    timeline
        .items
        .iter()
        .filter_map(|item| match item {
            AgentChatItem::Message { sequence, held, .. } => Some((*sequence, *held)),
            _ => None,
        })
        .collect()
}

/// The phone sees the messages the desktop chat sees as held (#1157), by the
/// same rule (`dure_app::waiting_prompts`): the running turn's prompts whose
/// newest take-up row says `waiting`. The agent's own reply never is.
#[test]
fn a_message_the_agent_has_not_taken_up_crosses_as_held() {
    let held = || {
        vec![
            prompt_state(7, "message-a", "waiting"),
            prompt_state(8, "steer-b", "waiting"),
        ]
    };
    let timeline = shown(read(
        &chats(&backend_with_prompt_states(held())),
        "agent-1",
        None,
        None,
    ));
    assert_eq!(
        held_messages(&timeline),
        vec![(4, true), (5, false), (6, true)]
    );
    assert!(timeline.turn.expect("a turn").held);

    let mut taken_up = held();
    taken_up.push(prompt_state(9, "message-a", "started"));
    let timeline = shown(read(
        &chats(&backend_with_prompt_states(taken_up)),
        "agent-1",
        None,
        None,
    ));
    assert_eq!(
        held_messages(&timeline),
        vec![(4, false), (5, false), (6, true)]
    );
    assert!(!timeline.turn.expect("a turn").held);

    // An older page may lack the row that ended a wait, so it holds nothing.
    let timeline = shown(read(
        &chats(&backend_with_prompt_states(held())),
        "agent-1",
        Some(10),
        None,
    ));
    assert_eq!(
        held_messages(&timeline),
        vec![(4, false), (5, false), (6, false)]
    );
    assert!(!timeline.turn.expect("a turn").held);
}

/// The hooks a provider skips cross as their own row (#2614), the one that
/// says there are none any more as well, and never a value that doesn't read.
#[test]
fn skipped_hooks_cross_as_their_row() {
    let skipped = |value: Value| {
        json!({"type": "provider_evidence", "namespace": "provider.codex",
            "kind": "hooks_skipped", "value": value})
    };
    let timeline = shown(read(
        &chats(&backend_with_prompt_states(vec![
            row(
                7,
                skipped(json!({"count": 1, "hooks": [
                    {"event": "Stop", "source": "project", "reason": "new"}]})),
            ),
            row(8, skipped(json!({"count": 0, "hooks": []}))),
            row(
                9,
                skipped(json!({"count": 1, "command": "/secret/program"})),
            ),
        ])),
        "agent-1",
        None,
        None,
    ));
    assert_eq!(
        timeline.items[3..],
        [
            AgentChatItem::SkippedHooks {
                sequence: 7,
                count: 1,
                hooks: vec![AgentChatSkippedHook {
                    event: "Stop".into(),
                    source: "project".into(),
                    reason: "new".into(),
                }],
            },
            AgentChatItem::SkippedHooks {
                sequence: 8,
                count: 0,
                hooks: Vec::new(),
            },
        ]
    );
}

/// Where a cloud agent's changes are crosses with the branch (#4429), and
/// neither the commit nor the repository's name does.
#[test]
fn a_cloud_agents_changes_cross_as_their_row() {
    let evidence = |namespace: &str, kind: &str, value: Value| {
        json!({"type": "provider_evidence", "namespace": namespace, "kind": kind,
            "value": value})
    };
    let result =
        json!({"branch": "codex/dure-1", "commit": "a".repeat(40), "state": "own_commits"});
    let long =
        json!({"branch": "b".repeat(MAX_AGENT_CHAT_LABEL_BYTES + 1), "repository": "private"});
    let backend = backend_with_prompt_states(vec![
        row(
            7,
            evidence(
                "dure",
                "cloud_changes_waiting",
                json!({"branch": "codex/dure-1", "repository": "public", "name": "owner/name"}),
            ),
        ),
        row(8, evidence("dure", "cloud_result", result.clone())),
        row(9, evidence("provider.codex", "cloud_result", result)),
        row(10, evidence("dure", "cloud_changes_waiting", long)),
    ]);
    let chats = chats(&backend);
    let timeline = shown(read(&chats, "agent-1", None, None));
    let changes = |sequence, place, seen_by| AgentChatItem::CloudChanges {
        sequence,
        place,
        branch: "codex/dure-1".into(),
        seen_by,
        address_warning: None,
    };
    assert_eq!(
        timeline.items[3..],
        [
            changes(
                7,
                AgentChatChangesPlace::Waiting,
                Some(AgentChatBranchSeenBy::Public),
            ),
            changes(8, AgentChatChangesPlace::OwnCommits, None),
        ]
    );

    // A phone from before the row does not hear of it.
    let request = HubRequest::AgentChatTimelineV1 {
        box_id: "this-laptop".into(),
        agent_id: "agent-1".into(),
        before: None,
        limit: None,
        person_views: None,
    };
    let permission = crate::permission::PhonePermission::always();
    let sent = answer_request(
        Some(&chats),
        |_| BoxRoute::Local,
        &request,
        &permission,
        PhoneTakes::default(),
    )
    .unwrap()
    .unwrap();
    let older = shown(read_timeline(&mut sent.as_slice()).unwrap());
    assert_eq!(older.items, timeline.items[..3]);
}

#[test]
fn cloud_address_warnings_cross_from_the_result_with_only_three_full_ids() {
    let commits = [
        "a".repeat(40),
        "b".repeat(64),
        "c".repeat(40),
        "d".repeat(40),
    ];
    let read = |warning| {
        let mut value = json!({"branch":"codex/test","commit":"f".repeat(40),"state":"here"});
        value["addressWarning"] = warning;
        let body = AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: "dure".into(),
            kind: "cloud_result".into(),
            value,
        };
        serde_json::to_value(cloud_changes(8, &body).unwrap()).unwrap()
    };
    let plain = json!({"kind":"cloud_changes","sequence":8,"place":"here","branch":"codex/test"});
    for repository in ["public", "internal", "unknown", "partners"] {
        let mut expected = plain.clone();
        expected["address_warning"] = json!({
            "repository": if repository == "partners" { "unknown" } else { repository },
            "count":5, "commits":commits[..3]
        });
        assert_eq!(
            read(json!({"repository":repository,"count":5,"commits":commits})),
            expected
        );
    }
    for warning in [
        Value::Null,
        json!({"repository":"private","count":5,"commits":commits}),
        json!({"repository":"public","count":-1,"commits":commits}),
        json!({"repository":"public","count":3,"commits":commits}),
        json!({"repository":"public","count":5,"commits":[commits[0],commits[1],commits[2],"bad"]}),
    ] {
        assert_eq!(read(warning), plain);
    }
}

/// A message its sender deleted (#5097) crosses to every phone as the
/// person's message without its words, where it stood: the turn it opened
/// still begins there. That it was deleted crosses as rows of their own, by
/// the message's ID, only to a phone that says so in the message's place:
/// one for each row that says it, the one in the message's place too.
#[test]
fn a_deleted_message_crosses_without_its_words() {
    let deleted = |sequence: i64, was: Option<&str>| {
        let mut value = json!({"clientMessageId": "first-1"});
        if let Some(was) = was {
            value[was] = json!(true);
        }
        let mut row = row(
            sequence,
            json!({"type": "provider_evidence", "namespace": "dure.delivery",
                "kind": "deleted", "value": value}),
        );
        row["item"]["clientMessageId"] = json!("first-1");
        row
    };
    let backend = backend_with_rows(
        vec![
            row(1, said("assistant", "An older answer")),
            // Where the message stood, where Dure had said that its delivery
            // could not be confirmed, and where the delete happened.
            deleted(2, Some("message")),
            deleted(3, Some("unconfirmed")),
            deleted(4, None),
        ],
        None,
    );
    let chats = chats(&backend);
    let timeline = shown(read(&chats, "agent-1", None, None));
    let message = AgentChatItem::Message {
        sequence: 2,
        role: AgentChatRole::User,
        text: String::new(),
        truncated: false,
        held: false,
        client_message_id: Some("first-1".into()),
        notice: None,
    };
    let says = |sequence, unconfirmed| AgentChatItem::MessageDeleted {
        sequence,
        client_message_id: "first-1".into(),
        unconfirmed,
    };
    assert_eq!(
        timeline.items[1..],
        [
            message.clone(),
            says(2, false),
            says(3, true),
            says(4, false)
        ]
    );

    // A phone from before the row gets the message alone, and draws nothing
    // for one without words.
    let request = HubRequest::AgentChatTimelineV1 {
        box_id: "this-laptop".into(),
        agent_id: "agent-1".into(),
        before: None,
        limit: None,
        person_views: None,
    };
    let permission = crate::permission::PhonePermission::always();
    let sent = answer_request(
        Some(&chats),
        |_| BoxRoute::Local,
        &request,
        &permission,
        PhoneTakes::default(),
    )
    .unwrap()
    .unwrap();
    let older = shown(read_timeline(&mut sent.as_slice()).unwrap());
    assert_eq!(older.items[1..], [message]);
}

/// What a Codex Chat's runtime runs at (#2718) stays on the desktop: the
/// hub, this one and one that predates the row, draws nothing for it,
/// leaves the messages around it whole, and counts it as no activity.
#[test]
fn a_chats_turn_settings_stay_on_the_desktop() {
    let settings = |phase: &str| {
        json!({"type": "provider_evidence", "namespace": "provider.codex",
            "kind": "turn_settings",
            "value": {"phase": phase, "model": "gpt-5.4", "effort": "high"}})
    };
    let timeline = shown(read(
        &chats(&backend_with_prompt_states(vec![
            row(7, settings("started")),
            row(8, said("assistant", "Done.")),
            row(9, settings("ran")),
        ])),
        "agent-1",
        None,
        None,
    ));
    assert_eq!(
        timeline.items[3..],
        [AgentChatItem::Message {
            sequence: 8,
            role: AgentChatRole::Agent,
            text: "Done.".to_string(),
            truncated: false,
            held: false,
            client_message_id: None,
            notice: None,
        }]
    );
    let mark = |kind: &str, created_at_ms: i64| crate::row_state::TimelineMark {
        kind: kind.into(),
        state: None,
        created_at_ms,
    };
    assert_eq!(
        crate::row_state::chat_activity_at(&[mark("message", 8), mark("provider_evidence", 9),]),
        Some(8)
    );
}

/// A compaction crosses as its own row, as the desktop chat draws it. It and
/// the person's messages name their prompt, so the phone draws a typed
/// `/compact` as that row across every page it holds. Evidence that does not
/// read as a summary stays on the desktop.
#[test]
fn a_compaction_crosses_as_its_summary_row_naming_its_prompt() {
    let summary = |value: Value| {
        json!({"type": "provider_evidence", "namespace": "provider.claude",
            "kind": "conversation_summary", "value": value})
    };
    let mut typed = of_prompt(
        8,
        "compact-c",
        summary(json!({"markdown": "Summary:\n1. Fix the menu",
            "trigger": "manual", "command": "/compact keep the tests"})),
    );
    typed["item"]["createdAtMs"] = json!(1_765_000_000_000_i64);
    let timeline = shown(read(
        &chats(&backend_with_prompt_states(vec![
            of_prompt(7, "compact-c", said("user", "/compact keep the tests")),
            typed,
            row(9, summary(json!({"markdown": "", "trigger": "auto"}))),
            row(10, summary(json!({"markdown": "Summary", "hook": true}))),
            row(11, summary(json!({"markdown": "Summary", "command": null}))),
            of_prompt(12, "steer-d", said("assistant", "Compacted.")),
        ])),
        "agent-1",
        None,
        None,
    ));
    assert_eq!(
        timeline.items[3..],
        [
            AgentChatItem::Message {
                sequence: 7,
                role: AgentChatRole::User,
                text: "/compact keep the tests".to_string(),
                truncated: false,
                held: false,
                client_message_id: Some("compact-c".to_string()),
                notice: None,
            },
            AgentChatItem::ConversationSummary {
                sequence: 8,
                text: "Summary:\n1. Fix the menu".to_string(),
                truncated: false,
                automatic: false,
                command: Some("/compact keep the tests".to_string()),
                client_message_id: Some("compact-c".to_string()),
                at_ms: Some(1_765_000_000_000),
            },
            AgentChatItem::ConversationSummary {
                sequence: 9,
                text: String::new(),
                truncated: false,
                automatic: true,
                command: None,
                client_message_id: None,
                at_ms: Some(1),
            },
            // The agent's own words name no prompt.
            AgentChatItem::Message {
                sequence: 12,
                role: AgentChatRole::Agent,
                text: "Compacted.".to_string(),
                truncated: false,
                held: false,
                client_message_id: None,
                notice: None,
            },
        ]
    );
    // The turn's earlier rows name their prompt too.
    assert!(matches!(
        &timeline.items[0],
        AgentChatItem::Message { client_message_id: Some(id), .. } if id == "message-a"
    ));
}

#[test]
fn an_older_page_is_read_before_the_named_item_on_the_current_epoch() {
    let backend = backend(false, |_, _| unreachable!());
    shown(read(&chats(&backend), "agent-1", Some(4), None));
    let read = backend.body_of("agent_conversation.read");
    assert_eq!(read["direction"], "before");
    assert_eq!(
        read["cursor"],
        json!({"epoch": "timeline-1", "sequence": 4})
    );
    assert_eq!(read["limit"], MAX_AGENT_CHAT_ITEMS);
}

/// A backend that decides where a message goes: `answer` answers
/// `agent_conversation.deliver_input`, its conversation keeps no queued copy
/// of an earlier press, and it takes no other write.
fn deciding(
    active: bool,
    answer: impl Fn(&Value) -> Result<Value, BackendFailure> + Send + Sync + 'static,
) -> Arc<Scripted> {
    Scripted::new(move |operation, body| match operation {
        "agent_conversation.inspect" => Ok(json!({"schemaVersion": 1, "binding": binding()})),
        "agent_conversation.read" => Ok(json!({"schemaVersion": 1, "read": page(active)})),
        "agent_conversation.inspect_input" => Ok(json!({"schemaVersion": 1, "input": null})),
        "agent_conversation.deliver_input" => answer(body),
        other => panic!("{other} was asked"),
    })
}

/// `deliver_input`'s answer that `body`'s message went as `delivery`, with
/// the record the conversation keeps of it: a turn effect or a queued input
/// in that state, for `turn`.
fn decided(body: &Value, delivery: &str, (kind, state): (&str, &str), turn: &str) -> Value {
    let text = |name: &str| body[name].as_str().expect("sent").to_string();
    let sent = intent(turn, &text("clientMessageId"), &text("input"));
    let mut receipt = match kind {
        "turn" => receipt(&sent, state),
        _ => queued(&sent),
    }["receipt"]
        .take();
    receipt["state"] = json!(state);
    json!({"schemaVersion": 1, "delivery": delivery, "input": {"kind": kind, "receipt": receipt}})
}

/// The backend decides where a message goes, and the phone hears where: one
/// request under the press's IDs, which names no runtime and is the person's.
/// The hub reads no page to choose for it, only whether an earlier press left
/// a queued copy under its own second ID.
#[test]
fn a_message_goes_where_the_backend_decides() {
    for (delivery, record, turn, heard) in [
        (
            "started",
            ("turn", "accepted"),
            "phone-turn-press-1",
            AgentChatDelivery::Started,
        ),
        (
            "steered",
            ("turn", "accepted"),
            "turn-a",
            AgentChatDelivery::Steered,
        ),
        (
            "queued",
            ("queued", "queued"),
            "phone-turn-press-1",
            AgentChatDelivery::Queued,
        ),
        (
            "relaunching",
            ("queued", "queued"),
            "phone-turn-press-1",
            AgentChatDelivery::Relaunching,
        ),
    ] {
        let backend = deciding(true, move |body| Ok(decided(body, delivery, record, turn)));
        let result = send(&chats(&backend), "press-1", "Run the tests\r\nplease");
        assert_eq!(
            result.state,
            AgentChatActionState::Done,
            "{delivery}: {result:?}"
        );
        assert_eq!(result.delivery, Some(heard), "{delivery}");
        assert_eq!(
            backend.operations(),
            [
                "agent_conversation.inspect",
                "agent_conversation.inspect_input",
                "agent_conversation.deliver_input"
            ]
        );
        assert_eq!(
            backend.body_of("agent_conversation.deliver_input"),
            json!({
                "schemaVersion": 1,
                "interactionSessionId": "interaction-1",
                "turnId": "phone-turn-press-1",
                "clientMessageId": "phone-message-press-1",
                "input": "Run the tests\nplease",
                "requestedAtMs": 1_700_000_000_000_i64,
            })
        );
        assert_eq!(
            backend.origins.lock().unwrap().last(),
            Some(&(
                "agent_conversation.deliver_input".to_string(),
                Some(AgentInputOriginV1::Person)
            ))
        );
    }
}

#[test]
fn chat_action_debug_hides_a_reply() {
    let action = ChatAction::AlertSend {
        text: "private reply".into(),
        interaction_session_id: "old",
    };
    assert!(!format!("{action:?}").contains("private reply"));
}

fn changed_chat_press(delivered: bool, queued_after_refusal: bool) -> HubAgentChatActionResult {
    let kept = Kept::default();
    if delivered {
        kept_turn(
            &kept,
            "phone-turn-press-1",
            "phone-message-press-1",
            "accepted",
        );
    }
    let backend = Scripted::new(move |operation, body| match operation {
        "agent_conversation.inspect" => {
            let mut now = binding();
            now["interactionSessionId"] = json!("replacement");
            Ok(json!({"schemaVersion":1,"binding":now}))
        }
        "agent_conversation.inspect_input" => {
            assert_eq!(body["interactionSessionId"], "interaction-1");
            // A busy provider can leave the input under its queued ID.
            // Inspection follows that record for the original message ID.
            if queued_after_refusal && body["clientMessageId"] == "phone-message-press-1" {
                let id = dure_app::refused_steer_queue_id("phone-message-press-1");
                let receipt = queued(&intent("phone-turn-press-1", &id, "hi"));
                return Ok(
                    json!({"schemaVersion":1,"input":{"kind":"queued","receipt":receipt["receipt"]}}),
                );
            }
            Ok(json!({"schemaVersion":1,"input":kept.input(&body["clientMessageId"])}))
        }
        other => panic!("{other} must not write"),
    });
    let request = json!({
        "kind": "agent_chat_alert_send_v1", "agent_id": "agent-1", "box_id": "this-laptop",
        "interaction_session_id": "interaction-1", "text": "hi", "action_id": "press-1"
    });
    acted(&chats(&backend), serde_json::from_value(request).unwrap())
}

#[test]
fn chat_checks_the_old_receipt_before_the_replacement() {
    assert_eq!(
        changed_chat_press(true, false).delivery,
        Some(AgentChatDelivery::Started)
    );
}

#[test]
fn an_alert_press_finds_the_queued_copy_after_a_conversation_change() {
    assert_eq!(
        changed_chat_press(false, true).delivery,
        Some(AgentChatDelivery::Queued)
    );
}

#[test]
fn a_new_press_can_tell_a_replacement_from_a_missing_agent() {
    let answer = changed_chat_press(false, false);
    assert_eq!(answer.state, AgentChatActionState::Refused);
    assert_eq!(
        serde_json::to_value(answer).unwrap()["code"],
        "conversation_changed"
    );
}

#[test]
fn answer_reply_checks_the_chat_before_delivery_and_keeps_the_press_on_retry() {
    let backend = deciding(true, |body| {
        Ok(decided(body, "steered", ("turn", "accepted"), "turn-a"))
    });
    let press = |session| {
        let wire = json!({"kind":"agent_chat_alert_send_v1","agent_id":"agent-1","box_id":"this-laptop",
            "interaction_session_id":session,"text":"hi","action_id":"press-1"});
        serde_json::from_value(wire).unwrap()
    };
    let send = |session| acted(&chats(&backend), press(session));
    assert_eq!(send("replaced").state, AgentChatActionState::Refused);
    assert!(
        backend
            .bodies_of("agent_conversation.deliver_input")
            .is_empty()
    );
    for _ in 0..2 {
        let sent = send("interaction-1");
        assert_eq!(sent.state, AgentChatActionState::Done);
        assert_eq!(sent.delivery, Some(AgentChatDelivery::Steered));
    }
    let calls = backend.bodies_of("agent_conversation.deliver_input");
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], calls[1]);
    assert_eq!(calls[0]["clientMessageId"], "phone-message-press-1");
    assert_eq!(calls[0]["input"], "hi");
    assert_eq!(calls[0]["interactionSessionId"], "interaction-1");

    // After a lost receipt a restarted hub finds the accepted turn. The
    // fixture panics on any second start or steer.
    let restarted = retried(false, |kept| {
        kept_turn(
            kept,
            "phone-turn-press-1",
            "phone-message-press-1",
            "accepted",
        );
    });
    let result = acted(&chats(&restarted), press("interaction-1"));
    assert_eq!(result.delivery, Some(AgentChatDelivery::Started));
}

/// A press whose answer was lost is sent again under the same IDs and text,
/// by this hub or by one started again since: the backend looks it up and
/// sends nothing twice. Until its provider confirms it, the phone is told so.
#[test]
fn a_press_sent_again_names_the_same_message() {
    let asked = Mutex::new(0);
    let backend = deciding(false, move |body| {
        let mut asked = asked.lock().unwrap();
        *asked += 1;
        Ok(match *asked {
            1 | 2 => decided(
                body,
                "unconfirmed",
                ("turn", "prepared"),
                "phone-turn-press-1",
            ),
            _ => decided(body, "started", ("turn", "accepted"), "phone-turn-press-1"),
        })
    });
    let first = send(&chats(&backend), "press-1", "hi");
    assert_eq!(first.state, AgentChatActionState::Unknown, "{first:?}");
    let restarted = chats(&backend);
    let again = send(&restarted, "press-1", "hi");
    assert_eq!(again.state, AgentChatActionState::Unknown, "{again:?}");
    let confirmed = send(&restarted, "press-1", "hi");
    assert_eq!(
        confirmed.delivery,
        Some(AgentChatDelivery::Started),
        "{confirmed:?}"
    );
    let bodies = backend.bodies_of("agent_conversation.deliver_input");
    assert_eq!(bodies.len(), 3);
    assert!(bodies.iter().all(|body| *body == bodies[0]), "{bodies:?}");
}

/// The person withdrew the queued message, so the agent never heard it: a
/// press sent again is not confirmed, as today, and nothing is sent again.
#[test]
fn a_press_whose_queued_message_was_withdrawn_is_not_confirmed() {
    let backend = deciding(true, |body| {
        Ok(decided(
            body,
            "withdrawn",
            ("queued", "canceled"),
            "phone-turn-press-1",
        ))
    });
    let result = send(&chats(&backend), "press-1", "hi");
    assert_eq!(result.state, AgentChatActionState::Unknown, "{result:?}");
    assert_eq!(
        backend.bodies_of("agent_conversation.deliver_input").len(),
        1
    );
}

/// An approval that waits is the person's to answer: a message to the agent
/// goes to the backend, and the approval still waits.
#[test]
fn a_message_leaves_a_waiting_approval_alone() {
    let backend = deciding(true, |body| {
        Ok(decided(body, "steered", ("turn", "accepted"), "turn-a"))
    });
    let chats = chats(&backend);
    let result = send(&chats, "press-1", "use the other folder");
    assert_eq!(
        result.delivery,
        Some(AgentChatDelivery::Steered),
        "{result:?}"
    );
    let waiting = shown(read(&chats, "agent-1", None, None)).pending;
    assert!(
        matches!(waiting[0].kind, AgentChatPendingKind::Permission { .. }),
        "{waiting:?}"
    );
    let asked = backend.operations();
    assert!(
        !asked
            .iter()
            .any(|operation| operation == "agent_conversation.answer_pending")
    );
}

/// The provider refused the turn the message started: the phone hears its
/// reason, as it does today.
#[test]
fn a_turn_the_backend_says_was_refused_is_refused_with_the_providers_reason() {
    let backend = deciding(false, |body| {
        Ok(decided(
            body,
            "refused",
            ("turn", "failed"),
            "phone-turn-press-1",
        ))
    });
    let result = send(&chats(&backend), "press-1", "hi");
    assert_eq!(result.code, Some(AgentChatRefusal::Rejected), "{result:?}");
    assert_eq!(result.detail.as_deref(), Some("usage_limit: Try later"));
}

/// Only an answer about this message confirms it: not one about another ID,
/// conversation or text, nor a word this hub does not know. The second ID a
/// steer its provider refused queues the message under is its own.
#[test]
fn only_an_answer_about_this_message_confirms_it() {
    /// A case's name, how it changes the answer, and what the phone hears.
    type Case = (&'static str, fn(&mut Value), AgentChatActionState);
    let cases: [Case; 5] = [
        (
            "its second ID",
            |answer| {
                answer["input"]["receipt"]["intent"]["clientMessageId"] =
                    json!("phone-message-press-1-queued");
            },
            AgentChatActionState::Done,
        ),
        (
            "another ID",
            |answer| {
                answer["input"]["receipt"]["intent"]["clientMessageId"] =
                    json!("phone-message-press-2");
            },
            AgentChatActionState::Unknown,
        ),
        (
            "another conversation",
            |answer| {
                answer["input"]["receipt"]["intent"]["interactionSessionId"] =
                    json!("interaction-2");
            },
            AgentChatActionState::Unknown,
        ),
        (
            "other text",
            |answer| {
                answer["input"]["receipt"]["intent"]["input"] = json!("bye");
            },
            AgentChatActionState::Unknown,
        ),
        (
            "an unknown word",
            |answer| answer["delivery"] = json!("teleported"),
            AgentChatActionState::Unknown,
        ),
    ];
    for (case, change, state) in cases {
        let backend = deciding(true, move |body| {
            let mut answer = decided(body, "queued", ("queued", "queued"), "phone-turn-press-1");
            change(&mut answer);
            Ok(answer)
        });
        let result = send(&chats(&backend), "press-1", "hi");
        assert_eq!(result.state, state, "{case}: {result:?}");
    }
}

/// An app that does not know `deliver_input`, or a backend that does not
/// declare it, sends nothing, and the message goes by today's rule. Any other
/// refusal is the answer.
#[test]
fn a_message_takes_todays_rule_only_where_deliver_input_was_not_sent() {
    for code in NOT_SENT {
        let backend = Scripted::new(move |operation, body| match operation {
            "agent_conversation.inspect" => Ok(json!({"schemaVersion": 1, "binding": binding()})),
            "agent_conversation.read" => Ok(json!({"schemaVersion": 1, "read": page(false)})),
            "agent_conversation.inspect_input" => Ok(json!({"schemaVersion": 1, "input": null})),
            "agent_conversation.deliver_input" => Err(failure(code)),
            "agent_conversation.start_turn" => Ok(receipt(body, "accepted")),
            other => panic!("unexpected {other}"),
        });
        let result = send(&chats(&backend), "press-1", "hi");
        assert_eq!(
            result.delivery,
            Some(AgentChatDelivery::Started),
            "{code}: {result:?}"
        );
        assert_eq!(
            backend.body_of("agent_conversation.start_turn")["clientMessageId"],
            "phone-message-press-1"
        );
    }
    // Refused, nothing was sent; otherwise it may have been.
    let refused = Some(AgentChatActionState::Refused);
    for (code, state, refusal) in [
        (
            "agent_conversation_runtime_unavailable",
            refused,
            Some(AgentChatRefusal::RuntimeUnavailable),
        ),
        // The agent or its conversation was removed.
        (
            "agent_conversation_not_found",
            refused,
            Some(AgentChatRefusal::AgentNotFound),
        ),
        // The press's ID names other text.
        (
            "agent_conversation_conflict",
            refused,
            Some(AgentChatRefusal::Rejected),
        ),
        (
            SCREEN_UNREACHABLE,
            refused,
            Some(AgentChatRefusal::Unavailable),
        ),
        (
            "agent_conversation_store_failed",
            Some(AgentChatActionState::Unknown),
            None,
        ),
        (
            "backend_transport_unavailable",
            Some(AgentChatActionState::Unknown),
            None,
        ),
    ] {
        let backend = deciding(false, move |_| Err(failure(code)));
        let result = send(&chats(&backend), "press-1", "hi");
        assert_eq!(Some(result.state), state, "{code}: {result:?}");
        assert_eq!(result.code, refusal, "{code}");
    }
}

#[test]
fn a_message_starts_a_turn_when_none_runs() {
    let backend = backend(false, |operation, body| match operation {
        "agent_conversation.start_turn" => Ok(receipt(body, "accepted")),
        other => panic!("unexpected {other}"),
    });
    let result = send(&chats(&backend), "press-1", "Run the tests\r\nplease");
    assert_eq!(result.state, AgentChatActionState::Done, "{result:?}");
    assert_eq!(result.delivery, Some(AgentChatDelivery::Started));
    let start = backend.body_of("agent_conversation.start_turn");
    assert_eq!(start["turnId"], "phone-turn-press-1");
    assert_eq!(start["clientMessageId"], "phone-message-press-1");
    assert_eq!(start["input"], "Run the tests\nplease");
    assert_eq!(
        start["runtime"],
        json!({"runtimeGeneration": "runtime-1", "providerEpoch": "provider-1"})
    );
    // It first looks for what an earlier press of it did: its queued copy,
    // then its first write.
    let inspected: Vec<Value> = backend
        .bodies_of("agent_conversation.inspect_input")
        .iter()
        .map(|body| body["clientMessageId"].clone())
        .collect();
    assert_eq!(inspected, ["phone-queued-press-1", "phone-message-press-1"]);
}

/// A send asks the backend several times. They share the phone's one wait: a
/// slow answer leaves less for the next, and nothing is sent once it is over.
#[test]
fn everything_one_request_asks_shares_one_deadline() {
    let backend = backend(false, |operation, _| {
        panic!("{operation} was sent too late")
    });
    let slow = Arc::new(Slow {
        each: Duration::from_millis(120),
        given: Mutex::default(),
        backend: Arc::clone(&backend),
    });
    let chats = BackendAgentChats {
        backend: slow.clone(),
        deadline: Duration::from_millis(300),
        ..chats(&backend)
    };
    let result = send(&chats, "press-1", "Run the tests");
    assert_ne!(result.state, AgentChatActionState::Done, "{result:?}");
    let given = slow.given.lock().unwrap();
    assert!(given.len() > 1, "one answer took the whole wait");
    assert!(given[0] <= Duration::from_millis(300));
    assert!(
        given
            .windows(2)
            .all(|pair| pair[1] + slow.each <= pair[0] + Duration::from_millis(5)),
        "{given:?}"
    );
}

/// The scripted backend, each answer after a while.
struct Slow {
    each: Duration,
    /// How long each request was given.
    given: Mutex<Vec<Duration>>,
    backend: Arc<Scripted>,
}

impl ChatBackend for Slow {
    fn request(
        &self,
        profile_id: &str,
        operation: &str,
        body: Value,
        within: Duration,
        hint: Option<ChatHint>,
        _: crate::permission::Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        self.given.lock().unwrap().push(within);
        if body["limit"] == 128 {
            std::thread::sleep(within);
            return Err(BackendFailure::deadline_exceeded());
        }
        std::thread::sleep(self.each);
        self.backend.request(
            profile_id,
            operation,
            body,
            within,
            hint,
            crate::permission::Asks::Reads,
        )
    }

    fn subscribe(
        &self,
        profile_id: &str,
        body: Value,
        within: Duration,
    ) -> Result<ChatChanges, BackendFailure> {
        self.backend.subscribe(profile_id, body, within)
    }
}

/// A phone's message is the person's own, and every write of it says so:
/// a new turn, a steer, and the queue its provider sends it to. Nothing else
/// the hub asks is marked (#2239).
#[test]
fn only_a_phones_message_is_marked_as_the_persons() {
    let idle = backend(false, |operation, body| match operation {
        "agent_conversation.start_turn" => Ok(receipt(body, "accepted")),
        other => panic!("unexpected {other}"),
    });
    send(&chats(&idle), "press-1", "hello");
    let busy = backend(true, |operation, body| match operation {
        "agent_conversation.steer_turn" => Err(failure("agent_conversation_steer_unsupported")),
        "agent_conversation.enqueue_turn" => Ok(queued(body)),
        other => panic!("unexpected {other}"),
    });
    send(&chats(&busy), "press-1", "after this, run lint");
    let acting = backend(true, |operation, body| match operation {
        "agent_conversation.interrupt_turn" => Ok(json!({"schemaVersion": 1, "receipt": {}})),
        "agent_conversation.answer_pending" => answered(body),
        other => panic!("unexpected {other}"),
    });
    let acting_chats = chats(&acting);
    interrupt(&acting_chats, "stop-1", "turn-a");
    let permission = AgentChatAnswer::Permission {
        allow: false,
        shown: None,
    };
    answer(&acting_chats, "request-1", permission);
    read(&acting_chats, "agent-1", None, None);

    let writes = [
        "agent_conversation.deliver_input",
        "agent_conversation.start_turn",
        "agent_conversation.steer_turn",
        "agent_conversation.enqueue_turn",
    ];
    let mut marked = Vec::new();
    for backend in [&idle, &busy, &acting] {
        for (operation, origin) in backend.origins.lock().unwrap().iter() {
            let write = writes.contains(&operation.as_str());
            assert_eq!(
                *origin,
                write.then_some(AgentInputOriginV1::Person),
                "{operation}"
            );
            if write {
                marked.push(operation.clone());
            }
        }
    }
    // Each send asks `deliver_input` first, which these backends predate.
    let [deliver, start, steer, enqueue] = writes;
    assert_eq!(marked, [deliver, start, deliver, steer, enqueue]);
    let asked = acting.operations();
    for action in [
        "agent_conversation.interrupt_turn",
        "agent_conversation.answer_pending",
    ] {
        assert!(
            asked.iter().any(|operation| operation == action),
            "{asked:?}"
        );
    }
}

#[test]
fn a_message_steers_the_running_turn() {
    let backend = backend(true, |operation, body| match operation {
        "agent_conversation.steer_turn" => Ok(receipt(body, "accepted")),
        other => panic!("unexpected {other}"),
    });
    let result = send(&chats(&backend), "press-1", "also update the docs");
    assert_eq!(
        result.delivery,
        Some(AgentChatDelivery::Steered),
        "{result:?}"
    );
    assert_eq!(
        backend.body_of("agent_conversation.steer_turn")["turnId"],
        "turn-a"
    );
}

/// The desktop composer's fallback: a provider without steering queues. The
/// backend refuses that steer before it records anything.
#[test]
fn a_message_waits_behind_a_turn_the_provider_cannot_steer() {
    let backend = backend(true, |operation, body| match operation {
        "agent_conversation.steer_turn" => Err(failure("agent_conversation_steer_unsupported")),
        "agent_conversation.enqueue_turn" => Ok(queued(body)),
        other => panic!("unexpected {other}"),
    });
    let result = send(&chats(&backend), "press-1", "after this, run lint");
    assert_eq!(
        result.delivery,
        Some(AgentChatDelivery::Queued),
        "{result:?}"
    );
    let queued = backend.body_of("agent_conversation.enqueue_turn");
    assert_eq!(queued["turnId"], "phone-queued-turn-press-1");
    assert_eq!(queued["clientMessageId"], "phone-queued-press-1");
}

/// A backend before v0.2.122 recorded a steer to a provider without a
/// mid-turn channel and then refused it, as a provider that refuses a steer
/// itself still does. The queue takes no ID that already has a turn effect,
/// so the message waits there under IDs of its own (#1814).
#[test]
fn a_steer_recorded_before_it_was_refused_waits_in_the_queue_under_ids_of_its_own() {
    let kept = Kept::default();
    let backend = conversation(true, kept.clone(), move |operation, body| match operation {
        "agent_conversation.steer_turn" => {
            let mut refused = receipt(body, "failed");
            refused["receipt"]["providerReceipt"] = json!({
                "errorCode": "steer_unsupported",
                "errorDetail": "this provider cannot accept mid-turn input",
            });
            kept.keep("turn", &refused);
            Err(failure("agent_conversation_steer_unsupported"))
        }
        "agent_conversation.enqueue_turn" => Ok(queued(body)),
        other => panic!("unexpected {other}"),
    });
    let result = send(&chats(&backend), "press-1", "after this, run lint");
    assert_eq!(result.state, AgentChatActionState::Done, "{result:?}");
    assert_eq!(result.delivery, Some(AgentChatDelivery::Queued));
    let queued = backend.body_of("agent_conversation.enqueue_turn");
    assert_eq!(queued["turnId"], "phone-queued-turn-press-1");
    assert_eq!(queued["clientMessageId"], "phone-queued-press-1");
    assert_eq!(queued["input"], "after this, run lint");
    assert_eq!(
        backend.body_of("agent_conversation.steer_turn")["clientMessageId"],
        "phone-message-press-1"
    );
}

/// The provider behind the chat ended. The message waits in the
/// conversation's queue, which makes the backend relaunch the provider on the
/// same conversation and then start it, whether or not a turn was showing.
#[test]
fn a_message_to_an_agent_whose_provider_ended_waits_for_its_relaunch() {
    for active in [false, true] {
        let backend = backend(active, |operation, body| match operation {
            "agent_conversation.start_turn" | "agent_conversation.steer_turn" => {
                Err(failure("agent_conversation_runtime_unavailable"))
            }
            "agent_conversation.enqueue_turn" => Ok(queued(body)),
            other => panic!("unexpected {other}"),
        });
        let result = send(&chats(&backend), "press-1", "are you still there?");
        assert_eq!(result.state, AgentChatActionState::Done, "{result:?}");
        assert_eq!(result.delivery, Some(AgentChatDelivery::Relaunching));
        let queued = backend.body_of("agent_conversation.enqueue_turn");
        assert_eq!(queued["turnId"], "phone-queued-turn-press-1");
        assert_eq!(queued["clientMessageId"], "phone-queued-press-1");
        assert_eq!(queued["input"], "are you still there?");
        assert_eq!(
            queued["runtime"],
            json!({"runtimeGeneration": "runtime-1", "providerEpoch": "provider-1"})
        );
        assert_eq!(
            backend.operations().last().map(String::as_str),
            Some("agent_conversation.enqueue_turn")
        );
    }
}

/// Queuing it can fail too; that is reported like any other write.
#[test]
fn a_message_the_queue_refuses_after_the_provider_ended_is_refused() {
    let backend = backend(false, |operation, _| match operation {
        "agent_conversation.start_turn" => Err(failure("agent_conversation_runtime_unavailable")),
        "agent_conversation.enqueue_turn" => Err(failure("agent_conversation_not_found")),
        other => panic!("unexpected {other}"),
    });
    let result = send(&chats(&backend), "press-1", "hi");
    assert_eq!(result.state, AgentChatActionState::Refused, "{result:?}");
    assert_eq!(result.code, Some(AgentChatRefusal::AgentNotFound));
}

/// A turn effect the conversation keeps, as a start or steer of `input` under
/// these IDs left it.
fn kept_turn(kept: &Kept, turn_id: &str, client_message_id: &str, state: &str) {
    kept.keep(
        "turn",
        &receipt(&intent(turn_id, client_message_id, "hi"), state),
    );
}

/// A backend whose conversation already keeps what `keep` puts there, and
/// that takes no write but a queued copy.
fn retried(active: bool, keep: impl FnOnce(&Kept)) -> Arc<Scripted> {
    let kept = Kept::default();
    keep(&kept);
    conversation(active, kept, |operation, body| match operation {
        "agent_conversation.enqueue_turn" => Ok(queued(body)),
        other => panic!("{other} was sent again"),
    })
}

/// A retry after a lost answer finds the message instead of sending another.
#[test]
fn a_retried_press_reports_the_message_it_already_sent() {
    let backend = retried(false, |kept| {
        kept_turn(
            kept,
            "phone-turn-press-1",
            "phone-message-press-1",
            "accepted",
        );
    });
    let result = send(&chats(&backend), "press-1", "hi");
    assert_eq!(
        result.delivery,
        Some(AgentChatDelivery::Started),
        "{result:?}"
    );
    assert_eq!(
        backend.operations(),
        [
            "agent_conversation.inspect",
            "agent_conversation.inspect_input",
            "agent_conversation.deliver_input",
            "agent_conversation.inspect_input"
        ]
    );
}

/// A press whose message went into the queue finds its queued copy there,
/// beside the steer the provider refused. It looks before it asks
/// `deliver_input`, which does not look under the phone's second ID, so a
/// press made before an update is not delivered again after it.
#[test]
fn a_retried_press_reports_its_queued_copy() {
    let backend = retried(true, |kept| {
        kept_turn(kept, "turn-a", "phone-message-press-1", "failed");
        kept.keep(
            "queued",
            &queued(&intent(
                "phone-queued-turn-press-1",
                "phone-queued-press-1",
                "hi",
            )),
        );
    });
    let result = send(&chats(&backend), "press-1", "hi");
    assert_eq!(result.state, AgentChatActionState::Done, "{result:?}");
    assert_eq!(result.delivery, Some(AgentChatDelivery::Queued));
    assert_eq!(
        backend.body_of("agent_conversation.inspect_input")["clientMessageId"],
        "phone-queued-press-1"
    );
    let asked = backend.operations();
    for write in [
        "agent_conversation.deliver_input",
        "agent_conversation.enqueue_turn",
    ] {
        assert!(
            !asked.iter().any(|operation| operation == write),
            "{asked:?}"
        );
    }
}

/// The press ended before its message reached the queue: the steer the
/// provider refused is all the conversation keeps, so the retry queues it.
#[test]
fn a_retried_press_whose_steer_was_refused_queues_it() {
    let backend = retried(true, |kept| {
        kept_turn(kept, "turn-a", "phone-message-press-1", "failed");
    });
    let result = send(&chats(&backend), "press-1", "hi");
    assert_eq!(result.state, AgentChatActionState::Done, "{result:?}");
    assert_eq!(result.delivery, Some(AgentChatDelivery::Queued));
    let queued = backend.body_of("agent_conversation.enqueue_turn");
    assert_eq!(queued["clientMessageId"], "phone-queued-press-1");
    assert_eq!(queued["input"], "hi");
}

/// A provider that steers can still refuse one steer, for example when the
/// turn is just ending. The conversation keeps that steer as failed, and the
/// message waits in the queue as `dure send`'s and the desktop's would.
#[test]
fn a_steer_its_provider_refused_waits_in_the_queue() {
    let kept = Kept::default();
    let backend = conversation(true, kept.clone(), move |operation, body| match operation {
        "agent_conversation.steer_turn" => {
            let mut refused = receipt(body, "failed");
            refused["receipt"]["providerReceipt"] =
                json!({"errorCode": "turn_not_running", "errorDetail": "the turn already ended"});
            kept.keep("turn", &refused);
            Err(failure("agent_conversation_provider_failed"))
        }
        "agent_conversation.enqueue_turn" => Ok(queued(body)),
        other => panic!("unexpected {other}"),
    });
    let result = send(&chats(&backend), "press-1", "also update the docs");
    assert_eq!(result.state, AgentChatActionState::Done, "{result:?}");
    assert_eq!(result.delivery, Some(AgentChatDelivery::Queued));
    assert_eq!(
        backend.body_of("agent_conversation.enqueue_turn")["clientMessageId"],
        "phone-queued-press-1"
    );
}

/// The page showed a turn that ended before the steer reached it, or showed
/// none and a turn started first. The conversation took nothing, so the
/// message starts the next turn from the queue.
#[test]
fn a_message_whose_turn_changed_under_it_waits_in_the_queue() {
    for active in [true, false] {
        let backend = backend(active, |operation, body| match operation {
            "agent_conversation.steer_turn" | "agent_conversation.start_turn" => {
                Err(failure("agent_conversation_conflict"))
            }
            "agent_conversation.enqueue_turn" => Ok(queued(body)),
            other => panic!("unexpected {other}"),
        });
        let result = send(&chats(&backend), "press-1", "hi");
        assert_eq!(result.state, AgentChatActionState::Done, "{result:?}");
        assert_eq!(result.delivery, Some(AgentChatDelivery::Queued));
        assert_eq!(
            backend.body_of("agent_conversation.enqueue_turn")["clientMessageId"],
            "phone-queued-press-1"
        );
    }
}

/// After a write that may have been recorded, a record that cannot be read
/// leaves the message unconfirmed, and nothing is queued.
#[test]
fn a_refused_write_whose_record_cannot_be_read_is_unknown() {
    let reads = Mutex::new(0);
    let backend = Scripted::new(move |operation, _| match operation {
        "agent_conversation.inspect" => Ok(json!({"schemaVersion": 1, "binding": binding()})),
        "agent_conversation.read" => Ok(json!({"schemaVersion": 1, "read": page(true)})),
        "agent_conversation.inspect_input" => {
            let mut reads = reads.lock().unwrap();
            *reads += 1;
            if *reads > 2 {
                Err(failure("backend_transport_unavailable"))
            } else {
                Ok(json!({"schemaVersion": 1, "input": null}))
            }
        }
        "agent_conversation.steer_turn" => Err(failure("agent_conversation_conflict")),
        "agent_conversation.deliver_input" => Err(failure("backend_transport_capability_missing")),
        other => panic!("unexpected {other}"),
    });
    let result = send(&chats(&backend), "press-1", "hi");
    assert_eq!(result.state, AgentChatActionState::Unknown, "{result:?}");
}

#[test]
fn a_turn_the_provider_failed_is_refused_with_its_reason() {
    let backend = backend(false, |_, body| Ok(receipt(body, "failed")));
    let result = send(&chats(&backend), "press-1", "hi");
    assert_eq!(result.code, Some(AgentChatRefusal::Rejected));
    assert_eq!(result.detail.as_deref(), Some("usage_limit: Try later"));
}

/// A write whose answer was lost may have happened: say so rather than
/// inviting a second send.
#[test]
fn a_write_the_transport_lost_is_unknown() {
    let backend = backend(false, |_, _| Err(failure("backend_transport_unavailable")));
    let result = send(&chats(&backend), "press-1", "hi");
    assert_eq!(result.state, AgentChatActionState::Unknown);
}

/// No screen was there to ask, so nothing was done: the phone may send the same
/// press again, and is never told that it might have gone through.
#[test]
fn a_write_no_screen_was_asked_for_is_refused_as_unavailable() {
    let backend = backend(false, |_, _| Err(BackendFailure::screen_unreachable()));
    let result = send(&chats(&backend), "press-1", "hi");
    assert_eq!(result.state, AgentChatActionState::Refused);
    assert_eq!(result.code, Some(AgentChatRefusal::Unavailable));
}

#[test]
fn an_unusable_message_or_press_is_refused_before_the_backend_hears_of_it() {
    let backend = backend(false, |_, _| unreachable!());
    let chats = chats(&backend);
    let long = "x".repeat(4096);
    for (action, text) in [
        ("press-1", "   "),
        ("press-1", "bell\u{7}"),
        ("bad press", "hi"),
        ("press-1", long.as_str()),
    ] {
        let result = send(&chats, action, text);
        assert_eq!(
            result.code,
            Some(AgentChatRefusal::InvalidRequest),
            "{action} {text:?}"
        );
    }
    assert!(backend.operations().is_empty());
}

#[test]
fn an_interrupt_names_the_turn_it_saw() {
    let backend = backend(true, |operation, _| match operation {
        "agent_conversation.interrupt_turn" => Ok(json!({"schemaVersion": 1, "receipt": {}})),
        other => panic!("unexpected {other}"),
    });
    let chats = chats(&backend);
    let moved = interrupt(&chats, "stop-1", "turn-old");
    assert_eq!(moved.code, Some(AgentChatRefusal::TurnChanged));
    assert!(
        !backend
            .operations()
            .contains(&"agent_conversation.interrupt_turn".to_string())
    );
    let stopped = interrupt(&chats, "stop-1", "turn-a");
    assert_eq!(stopped.state, AgentChatActionState::Done, "{stopped:?}");
    let body = backend.body_of("agent_conversation.interrupt_turn");
    assert_eq!(body["turnId"], "turn-a");
    assert_eq!(body["clientMessageId"], "message-a");
    assert_eq!(body["interruptRequestId"], "phone-interrupt-stop-1");
}

#[test]
fn nothing_to_interrupt_when_no_turn_runs() {
    let backend = backend(false, |_, _| unreachable!());
    let result = interrupt(&chats(&backend), "stop-1", "turn-a");
    assert_eq!(result.code, Some(AgentChatRefusal::NotRunning));
}

fn answered(body: &Value) -> Result<Value, BackendFailure> {
    Ok(json!({"schemaVersion": 1, "receipt": {
        "intent": body,
        "request": permission(),
        "state": "succeeded",
        "providerReceipt": null,
        "newlyPrepared": true,
        "updatedAtMs": 2,
    }}))
}

/// Read the negotiated card and answer it through the same entry point as dispatch.
fn file_approval(diff: &'static str, visible: bool, proof: bool) {
    let backend = Scripted::new(move |operation, body| {
        let mut binding = binding();
        binding["providerId"] = json!("codex");
        match operation {
            "agent_conversation.inspect" => Ok(json!({"schemaVersion":1, "binding":binding})),
            "agent_conversation.read" => {
                let mut read = page(true);
                read["page"]["binding"] = binding;
                read["page"]["pendingRequests"][0]["request"]["payload"] = json!({
                    "presentation":{"whole":true,"files":[{"path":"a","change":"update"}]},
                    "input":{"changes":[{"path":"a","kind":{"type":"update"},"diff":diff}]},
                    "providerRequest":{"method":"item/fileChange/requestApproval"}
                });
                Ok(json!({"schemaVersion":1, "read":read}))
            }
            "agent_conversation.answer_pending" => answered(body),
            other => panic!("unexpected {other}"),
        }
    });
    let chats = chats(&backend);
    let serve = |request| {
        answer_request(
            Some(&chats),
            |_| BoxRoute::Local,
            &request,
            &crate::permission::PhonePermission::always(),
            PhoneTakes {
                chat_diffs: true,
                cloud_changes: true,
                ..PhoneTakes::default()
            },
        )
        .unwrap()
        .unwrap()
    };
    let timeline = serve(HubRequest::AgentChatTimelineV1 {
        box_id: "this-laptop".into(),
        agent_id: "agent-1".into(),
        before: None,
        limit: None,
        person_views: Some(true),
    });
    let card = &shown(read_timeline(&mut timeline.as_slice()).unwrap()).pending[0];
    let AgentChatPendingKind::Permission {
        files,
        whole_with_files,
        whole,
        summary,
        ..
    } = &card.kind
    else {
        panic!("expected a file approval")
    };
    assert_eq!(files[0].diff.as_deref(), visible.then_some(diff));
    assert!(!whole);
    assert_eq!(*whole_with_files, visible);
    assert_eq!(
        summary
            .as_deref()
            .is_some_and(|s| s.contains("\"changes\"")),
        !visible
    );
    let frame = serve(HubRequest::AgentChatAnswerV1 {
        box_id: "this-laptop".into(),
        agent_id: "agent-1".into(),
        action_id: "answer-1".into(),
        request_id: card.request_id.clone(),
        answer: AgentChatAnswer::Permission {
            allow: true,
            shown: Some(AllowShown {
                scope: "once".into(),
                files: true,
                diffs: proof,
                partial: false,
                rule: None,
            }),
        },
    });
    let result = read_action(&mut frame.as_slice()).unwrap();
    let writes = backend.bodies_of("agent_conversation.answer_pending");
    if visible && proof {
        assert_eq!(result.state, AgentChatActionState::Done);
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0]["answer"], json!({"decision":"allow"}));
    } else {
        assert_eq!(
            result.reason,
            Some(AgentChatRefusalReason::AnswerOnComputer)
        );
        assert!(writes.is_empty());
    }
}

#[test]
fn chat_diffs_can_be_allowed_after_a_blank_context_line() {
    file_approval("@@ -1,2 +1,2 @@\n \n-old\n+new\n", true, true);
}

#[test]
fn chat_diffs_refuse_a_paths_only_proof_for_a_tabbed_change() {
    file_approval("@@ -1 +1 @@\n-old\n+\tnew\n", true, false);
}

#[test]
fn chat_diffs_refuse_allow_even_with_a_proof_when_the_diff_was_withheld() {
    file_approval("@@ -1 +1 @@\n-old\n+new \n", false, true);
}

#[test]
fn a_separate_request_for_alert_answers() {
    let backend = backend(true, |_, _| unreachable!());
    let chats = chats(&backend);
    // Only a phone that answers alerts is told which conversation it reads.
    for (chat_alerts, named) in [(false, None), (true, Some("interaction-1"))] {
        let frame = answer_request(
            Some(&chats),
            |_| BoxRoute::Local,
            &HubRequest::AgentChatTimelineV1 {
                box_id: "this-laptop".into(),
                agent_id: "agent-1".into(),
                before: None,
                limit: Some(1),
                person_views: Some(false),
            },
            &crate::permission::PhonePermission::always(),
            PhoneTakes {
                chat_alerts,
                ..PhoneTakes::default()
            },
        )
        .unwrap()
        .unwrap();
        let page = shown(read_timeline(&mut frame.as_slice()).unwrap());
        assert_eq!(page.interaction_session_id.as_deref(), named);
    }
    let answer = serde_json::from_value(json!({"kind":"agent_chat_alert_answer_v1",
        "box_id":"this-laptop","agent_id":"agent-1","action_id":"answer-1",
        "interaction_session_id":"interaction-2","request_id":"request-1",
        "answer":{"kind":"permission","allow":false}}))
    .unwrap();
    assert_eq!(
        acted(&chats, answer).code,
        Some(AgentChatRefusal::RequestNotFound)
    );
    assert!(
        backend
            .bodies_of("agent_conversation.answer_pending")
            .is_empty()
    );
}

#[test]
fn a_permission_is_answered_the_way_the_desktop_card_answers_it() {
    let backend = backend(true, |operation, body| match operation {
        "agent_conversation.answer_pending" => answered(body),
        other => panic!("unexpected {other}"),
    });
    let result = answer(
        &chats(&backend),
        "request-1",
        AgentChatAnswer::Permission {
            allow: false,
            shown: None,
        },
    );
    assert_eq!(result.state, AgentChatActionState::Done, "{result:?}");
    let body = backend.body_of("agent_conversation.answer_pending");
    assert_eq!(body["answer"], json!({"decision": "deny"}));
    assert_eq!(body["requestId"], "request-1");
    assert_eq!(body["clientMessageId"], "message-a");
    assert_eq!(body["idempotencyKey"], "phone-answer-answer-1");
}

/// The computer takes Allow only from a phone that showed the whole request:
/// one that predates it showed only the tool's name, and reads why.
#[test]
fn a_permission_is_allowed_only_as_the_phone_showed_it() {
    let backend = backend(true, |operation, body| match operation {
        "agent_conversation.answer_pending" => answered(body),
        other => panic!("unexpected {other}"),
    });
    let chats = chats(&backend);
    let allow = |shown: Option<AllowShown>| {
        answer(
            &chats,
            "request-1",
            AgentChatAnswer::Permission { allow: true, shown },
        )
    };
    for shown in [
        None,
        Some(AllowShown {
            scope: "turn".to_string(),
            partial: false,
            rule: None,
            files: false,
            diffs: false,
        }),
    ] {
        let refused = allow(shown);
        assert_eq!(
            refused.code,
            Some(AgentChatRefusal::Rejected),
            "{refused:?}"
        );
        assert_eq!(
            refused.detail.as_deref(),
            Some("Answer this on the computer.")
        );
        assert_eq!(
            refused.reason,
            Some(AgentChatRefusalReason::AnswerOnComputer)
        );
    }
    assert!(
        !backend
            .operations()
            .iter()
            .any(|operation| operation == "agent_conversation.answer_pending")
    );
    let allowed = allow(Some(AllowShown {
        scope: "once".to_string(),
        partial: false,
        rule: None,
        files: false,
        diffs: false,
    }));
    assert_eq!(allowed.state, AgentChatActionState::Done, "{allowed:?}");
    assert_eq!(
        backend.body_of("agent_conversation.answer_pending")["answer"],
        json!({"decision": "allow"})
    );
}

#[test]
fn a_question_is_answered_by_question_id() {
    let backend = backend(true, |operation, body| match operation {
        "agent_conversation.answer_pending" => answered(body),
        other => panic!("unexpected {other}"),
    });
    let chats = chats(&backend);
    let partial = answer(
        &chats,
        "request-2",
        AgentChatAnswer::Question {
            answers: BTreeMap::new(),
        },
    );
    assert_eq!(partial.code, Some(AgentChatRefusal::InvalidRequest));
    let wrong_kind = answer(
        &chats,
        "request-2",
        AgentChatAnswer::Permission {
            allow: true,
            shown: None,
        },
    );
    assert_eq!(wrong_kind.code, Some(AgentChatRefusal::InvalidRequest));
    let answers = BTreeMap::from([("Which database?".to_string(), "SQLite".to_string())]);
    let result = answer(&chats, "request-2", AgentChatAnswer::Question { answers });
    assert_eq!(result.state, AgentChatActionState::Done, "{result:?}");
    assert_eq!(
        backend.body_of("agent_conversation.answer_pending")["answer"],
        json!({"answers": {"Which database?": "SQLite"}})
    );
}

#[test]
fn a_connector_is_reconnected_or_declined_from_the_phone() {
    let asks_to_reconnect = || {
        let mut page = page(true);
        page["page"]["pendingRequests"][1]["request"]["payload"] = json!({
            "presentation": {"description": "Reconnect GitHub on ChatGPT."},
            "reconnect": {"connector": "GitHub", "url": "https://chatgpt.com/apps/github/connector_1"},
        });
        page
    };
    let backend = Scripted::new(move |operation, body| match operation {
        "agent_conversation.inspect" => Ok(json!({"schemaVersion": 1, "binding": binding()})),
        "agent_conversation.read" => Ok(json!({"schemaVersion": 1, "read": asks_to_reconnect()})),
        "agent_conversation.answer_pending" => answered(body),
        other => panic!("unexpected {other}"),
    });
    let chats = chats(&backend);
    let timeline = shown(read(&chats, "agent-1", None, None));
    assert_eq!(
        timeline.pending[1].kind,
        AgentChatPendingKind::Reconnect {
            connector: "GitHub".to_string(),
            message: Some("Reconnect GitHub on ChatGPT.".to_string()),
            url: "https://chatgpt.com/apps/github/connector_1".to_string(),
        }
    );
    for (reconnected, decision) in [(true, "allow"), (false, "deny")] {
        let result = answer(
            &chats,
            "request-2",
            AgentChatAnswer::Reconnect { reconnected },
        );
        assert_eq!(result.state, AgentChatActionState::Done, "{result:?}");
        let sent = backend.bodies_of("agent_conversation.answer_pending");
        assert_eq!(
            sent.last().unwrap()["answer"],
            json!({"decision": decision})
        );
    }
    // It allows no other request.
    let permission = answer(
        &chats,
        "request-1",
        AgentChatAnswer::Reconnect { reconnected: true },
    );
    assert_eq!(permission.code, Some(AgentChatRefusal::InvalidRequest));
}

#[test]
fn a_request_no_longer_pending_is_not_found() {
    let backend = backend(true, |_, _| unreachable!());
    let result = answer(
        &chats(&backend),
        "request-gone",
        AgentChatAnswer::Permission {
            allow: true,
            shown: None,
        },
    );
    assert_eq!(result.code, Some(AgentChatRefusal::RequestNotFound));
}

/// Set when the watch let its subscription go.
struct Released(Arc<AtomicBool>);

impl Drop for Released {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Give `backend` one subscription, fed by the returned sender.
fn subscribed(backend: &Scripted) -> (Sender<Value>, Arc<AtomicBool>) {
    let (events, receiver) = channel();
    let released = Arc::new(AtomicBool::new(false));
    *backend.subscription.lock().unwrap() =
        Some(ChatChanges::new(receiver, Released(Arc::clone(&released))));
    (events, released)
}

fn changed() -> Value {
    json!({"kind": "event", "event": {"topic": "agent_conversation.changed"}})
}

/// The phone end of a watch: what reached it, until it leaves after `stays`
/// frames.
struct Phone {
    received: Vec<u8>,
    stays: usize,
}

impl Phone {
    fn staying() -> Self {
        Self {
            received: Vec::new(),
            stays: usize::MAX,
        }
    }

    fn signals(&self) -> Vec<WatchSignal> {
        let mut reader = self.received.as_slice();
        let mut signals = Vec::new();
        while !reader.is_empty() {
            signals.push(read_watch_event(&mut reader).expect("a frame").signal);
        }
        signals
    }
}

impl Write for Phone {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        if self.stays == 0 {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        self.stays -= 1;
        self.received.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

const PACE: WatchPace = WatchPace {
    coalesce: Duration::from_millis(200),
    quiet: Duration::from_secs(30),
};

/// Serve `agent-1`'s watch on this desktop's box to `phone`.
fn watch(backend: &Arc<Scripted>, phone: &mut Phone, pace: WatchPace) {
    serve_watch(
        phone,
        None,
        Some(&chats(backend)),
        BoxRoute::Local,
        "agent-1",
        pace,
        None,
    );
}

#[test]
fn a_watch_subscribes_to_the_agents_conversation_and_says_it_is_watching() {
    let backend = backend(false, |_, _| unreachable!());
    let (events, released) = subscribed(&backend);
    drop(events);
    let mut phone = Phone::staying();
    watch(&backend, &mut phone, PACE);
    assert_eq!(phone.signals(), [WatchSignal::Watching]);
    assert_eq!(
        backend.body_of("agent_conversation.subscribe"),
        json!({
            "schemaVersion": 1,
            "interactionSessionId": "interaction-1",
            "direction": "tail",
            "cursor": null,
            "limit": 1,
        })
    );
    assert_eq!(backend.calls.lock().unwrap()[1].0, "local");
    assert!(released.load(Ordering::Acquire));
}

/// A quiet watch says so, and a phone that left is noticed on the next write,
/// which lets the subscription go.
#[test]
fn a_quiet_watch_says_so_and_lets_go_when_the_phone_leaves() {
    let backend = backend(false, |_, _| unreachable!());
    let (_events, released) = subscribed(&backend);
    let mut phone = Phone {
        received: Vec::new(),
        stays: 3,
    };
    let pace = WatchPace {
        coalesce: Duration::from_millis(200),
        quiet: Duration::from_millis(5),
    };
    watch(&backend, &mut phone, pace);
    assert_eq!(
        phone.signals(),
        [
            WatchSignal::Watching,
            WatchSignal::Quiet,
            WatchSignal::Quiet,
        ]
    );
    assert!(released.load(Ordering::Acquire));
}

/// The transport's terminal error ends the subscription, and the stream with
/// it: the phone keeps asking on its interval and watches again later.
#[test]
fn a_watch_ends_with_its_subscription() {
    let backend = backend(false, |_, _| unreachable!());
    let (events, _released) = subscribed(&backend);
    events
        .send(json!({"kind": "error", "error": {"code": "backend_unavailable"}}))
        .unwrap();
    let mut phone = Phone::staying();
    watch(&backend, &mut phone, PACE);
    assert_eq!(phone.signals(), [WatchSignal::Watching]);
}

#[test]
fn a_watch_that_cannot_open_is_refused_with_its_reason() {
    let refused = |chats: Option<&BackendAgentChats>, route: BoxRoute, agent_id: &str| {
        let mut phone = Phone::staying();
        serve_watch(
            &mut phone,
            None,
            chats.map(|chats| chats as &dyn AgentChatSink),
            route,
            agent_id,
            PACE,
            None,
        );
        let mut reader = phone.received.as_slice();
        let event = read_watch_event(&mut reader).expect("a frame");
        assert!(reader.is_empty(), "the refusal is the only frame");
        assert_eq!(event.signal, WatchSignal::Refused);
        event.code.expect("a reason")
    };
    let backend = backend(false, |_, _| unreachable!());
    let chats = chats(&backend);
    assert_eq!(
        refused(Some(&chats), BoxRoute::Remote, "agent-1"),
        AgentChatRefusal::RemoteUnsupported
    );
    assert_eq!(
        refused(Some(&chats), BoxRoute::Unknown, "agent-1"),
        AgentChatRefusal::AgentNotFound
    );
    assert_eq!(
        refused(None, BoxRoute::Local, "agent-1"),
        AgentChatRefusal::Unavailable
    );
    assert_eq!(
        refused(Some(&chats), BoxRoute::Local, "agent-unlisted"),
        AgentChatRefusal::AgentNotFound
    );
    assert!(
        !backend
            .operations()
            .contains(&"agent_conversation.subscribe".to_string())
    );
    // The backend refused the subscription itself.
    assert_eq!(
        refused(Some(&chats), BoxRoute::Local, "agent-1"),
        AgentChatRefusal::Unavailable
    );
}

/// The hub serves a watch on a paired phone's TLS stream like any other
/// request — the greeting, the ack, then the signals — and closes it when the
/// subscription ends.
#[test]
fn a_paired_phone_watches_over_tls() {
    use crate::test_hub::{BOX_ID, TestHub};
    use std::io::Read as _;

    let backend = backend(false, |_, _| unreachable!());
    let (events, released) = subscribed(&backend);
    let hub = TestHub::start(|services| services.serving_agent_chats(Arc::new(chats(&backend))));
    let mut tls = hub.ask(HubRequest::AgentChatWatchV1 {
        box_id: BOX_ID.to_string(),
        agent_id: "agent-1".to_string(),
    });

    assert_eq!(
        read_watch_event(&mut tls).unwrap().signal,
        WatchSignal::Watching
    );
    events.send(changed()).unwrap();
    assert_eq!(
        read_watch_event(&mut tls).unwrap().signal,
        WatchSignal::Changed
    );

    drop(events);
    let mut rest = Vec::new();
    let _ = tls.read_to_end(&mut rest);
    assert!(
        rest.is_empty(),
        "nothing follows the end of the subscription"
    );
    assert!(released.load(Ordering::Acquire));
}

/// A removed phone sends no message, stops no turn and answers nothing, neither yes nor
/// no, also where it was removed while its request was looked into.
#[test]
fn a_removed_phone_writes_nothing_to_a_chat() {
    let backend = backend(true, |operation, _| match operation {
        "agent_conversation.inspect_input" => Ok(json!({"schemaVersion": 1, "input": null})),
        written => panic!("{written} for a phone that was removed"),
    });
    let chats = chats(&backend);
    PAIRED.set(crate::permission::PhonePermission::given_while(|| false));
    let answers = [true, false].map(|allow| {
        let shown = Some(AllowShown {
            scope: "once".to_string(),
            partial: false,
            rule: None,
            files: false,
            diffs: false,
        });
        answer(
            &chats,
            "request-1",
            AgentChatAnswer::Permission { allow, shown },
        )
    });
    let others = [
        send(&chats, "send-1", "go on"),
        interrupt(&chats, "stop-1", "turn-a"),
    ];
    for result in answers.iter().chain(&others) {
        assert_ne!(result.state, AgentChatActionState::Done, "{result:?}");
    }
    assert!(!backend.operations().is_empty(), "each was looked into");
}

#[test]
fn background_timeline_reads_leave_phone_eligible_for_answer_alert() {
    use crate::test_hub::{BOX_ID, TestHub};
    use dure_hub_protocol::{frame, hello};

    let store = Arc::new(crate::notice::NoticeStore::default());
    let backend = backend(true, |operation, _| match operation {
        "agent_conversation.read" => Ok(json!({
            "schemaVersion": 1,
            "read": { "kind": "page", "page": page(false) }
        })),
        other => panic!("unexpected {other}"),
    });
    let hub = TestHub::start({
        let store = Arc::clone(&store);
        let backend = Arc::clone(&backend);
        move |services| {
            services
                .keeping_notices(store)
                .serving_agent_chats(Arc::new(chats(&backend)))
        }
    });
    let finished_at_ms = 0;

    // Home (waiting: limit 1, failed: limit 60), alert words (limit 8), and
    // paging older history all leave the phone eligible for a finished-answer alert.
    for (label, before, limit, person_views) in [
        ("home waiting read", None, Some(1), Some(false)),
        ("home failed read", None, Some(60), Some(false)),
        ("alert words read", None, Some(8), Some(false)),
        ("older history page", Some(10), Some(60), Some(true)),
    ] {
        let mut tls = hub.ask(HubRequest::AgentChatTimelineV1 {
            box_id: BOX_ID.to_string(),
            agent_id: "agent-1".to_string(),
            before,
            limit,
            person_views,
        });
        assert_eq!(
            read_timeline(&mut tls).unwrap().outcome,
            AgentChatTimelineOutcome::Timeline,
            "{label}"
        );
        assert!(
            store
                .activity()
                .quiet_devices("agent-1", finished_at_ms)
                .is_empty(),
            "{label} must not silence an answer alert"
        );
    }

    // An open Chat newest-page read with person_views=true takes the phone out.
    let mut tls = hub.ask(HubRequest::AgentChatTimelineV1 {
        box_id: BOX_ID.to_string(),
        agent_id: "agent-1".to_string(),
        before: None,
        limit: Some(60),
        person_views: Some(true),
    });
    assert_eq!(
        read_timeline(&mut tls).unwrap().outcome,
        AgentChatTimelineOutcome::Timeline
    );
    assert_eq!(
        store.activity().quiet_devices("agent-1", finished_at_ms),
        vec![hub.phone_id()]
    );

    // An older phone omits `person_views` on the wire and keeps today's rule.
    let older_store = Arc::new(crate::notice::NoticeStore::default());
    let older_hub = TestHub::start({
        let store = Arc::clone(&older_store);
        move |services| {
            services
                .keeping_notices(store)
                .serving_agent_chats(Arc::new(chats(&backend)))
        }
    });
    let older_greeting = frame::encode(
        &json!({
            "hub_hello_version": hello::HUB_HELLO_VERSION,
            "token": older_hub.token(),
            "request": {
                "kind": "agent_chat_timeline_v1",
                "box_id": BOX_ID,
                "agent_id": "agent-1",
                "limit": 60,
            }
        }),
        frame::MAX_HELLO_BYTES,
    )
    .unwrap();
    let mut tls = older_hub.send(&older_greeting);
    hello::read_ack(&mut tls).unwrap();
    assert_eq!(
        read_timeline(&mut tls).unwrap().outcome,
        AgentChatTimelineOutcome::Timeline
    );
    assert_eq!(
        older_store
            .activity()
            .quiet_devices("agent-1", finished_at_ms),
        vec![older_hub.phone_id()]
    );
}

#[test]
fn phone_context_repeats_no_load_on_conversation_changes() {
    use crate::agent_context::LoadChanges;
    use dure_hub_protocol::agent_context::{AgentLoad, LoadUpdate, LongLine};
    let load = AgentLoad {
        can_compact: true,
        can_handover: true,
        hand_off: None,
        handover: None,
        line: Some(LongLine {
            episode: "c:1".into(),
            held_up_seconds: 3000,
        }),
    };
    let mut seen = LoadChanges::default();
    assert_eq!(seen.update(None), LoadUpdate::Same);
    assert_eq!(
        seen.update(Some(load.clone())),
        LoadUpdate::Changed(Some(load.clone()))
    );
    assert_eq!(seen.update(Some(load)), LoadUpdate::Same);
    assert_eq!(seen.update(None), LoadUpdate::Changed(None));
    assert_eq!(seen.update(None), LoadUpdate::Same);
}

#[test]
fn private_message_is_definitely_refused_with_the_sentence_alone() {
    let mut error = failure("cloud_task_private");
    error.message = "Change it, or send it again as it is.".into();
    error.private_kinds = Some(vec!["email".into()]);
    let backend = deciding(false, move |body| {
        if body["turnId"] == "phone-turn-press-1" {
            Err(error.clone())
        } else {
            Ok(decided(
                body,
                "started",
                ("turn", "accepted"),
                "phone-turn-press-2",
            ))
        }
    });
    let chats = chats(&backend);
    let text = "madeupmarker@fictionalmail.dev";
    let mut answer = serde_json::to_value(send(&chats, "press-1", text)).unwrap();
    assert_eq!(answer["private_kinds"], json!(["email"]));
    answer.as_object_mut().unwrap().remove("private_kinds");
    let older: HubAgentChatActionResult = serde_json::from_value(answer.clone()).unwrap();
    assert_eq!(older.private_kinds, None);
    assert_eq!(
        send(&chats, "press-2", text).delivery,
        Some(AgentChatDelivery::Started)
    );
    assert_eq!(answer["code"], "rejected");
    assert_eq!(answer["detail"], "Change it, or send it again as it is.");
}

#[test]
fn a_message_held_up_by_unreadable_project_rules_was_not_sent() {
    let backend = deciding(false, |_| Err(failure("project_redaction_unreadable")));
    let answer = send(&chats(&backend), "press-1", "Go on");
    assert_eq!(answer.state, AgentChatActionState::Refused);
    assert_eq!(answer.code, Some(AgentChatRefusal::Unavailable));
}
