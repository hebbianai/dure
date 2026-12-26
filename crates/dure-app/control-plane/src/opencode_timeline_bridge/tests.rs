use std::sync::Mutex as StdMutex;

use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;
use crate::hmux_session_inspection::AgentBusyReason;
use crate::timeline_bridge_test_support::{
    conversation_fixture, newest_page, replace_runtime_during_a_turn, session_starts,
    told_activity, told_failure, turn_boundaries, turn_ends,
};

pub(crate) const SESSION: &str = "ses_history";

/// An OpenCode server that pages its session's messages newest first, at
/// most `page_size` messages per page, and records each request it answered.
pub(crate) struct FakeOpenCode {
    messages: Arc<StdMutex<Vec<SerializedMessage>>>,
    requests: Arc<StdMutex<Vec<String>>>,
    /// The session's `type` in `/session/status`; `idle` until a test sets it.
    status: Arc<StdMutex<&'static str>>,
    refuse: Arc<AtomicBool>,
    hold_lookup: Arc<AtomicBool>,
    pub(crate) read_clock: Arc<tokio::sync::Barrier>,
    port: u16,
    server: tokio::task::JoinHandle<()>,
}

impl FakeOpenCode {
    async fn start(messages: Vec<Value>, page_size: usize) -> Self {
        Self::serve(messages, page_size, None).await
    }

    async fn serve(
        messages: Vec<Value>,
        page_size: usize,
        cwd: Option<std::path::PathBuf>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let messages = Arc::new(StdMutex::new(serialized(messages)));
        let requests = Arc::new(StdMutex::new(Vec::new()));
        let status = Arc::new(StdMutex::new("idle"));
        let refuse = Arc::new(AtomicBool::new(false));
        let read_clock = Arc::new(tokio::sync::Barrier::new(2));
        let hold_lookup = Arc::new(AtomicBool::new(false));
        let server = tokio::spawn({
            let hold_lookup = hold_lookup.clone();
            let read_clock = read_clock.clone();
            let refuse = refuse.clone();
            let messages = Arc::clone(&messages);
            let requests = Arc::clone(&requests);
            let status = Arc::clone(&status);
            async move {
                let mut events = None;
                let mut held_prompt = None;
                let mut refused = false;
                let mut held_lookup = None;
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut head = Vec::new();
                    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                        let mut buffer = [0; 1024];
                        let size = socket.read(&mut buffer).await.unwrap();
                        assert_ne!(size, 0);
                        head.extend_from_slice(&buffer[..size]);
                    }
                    let head = String::from_utf8(head).unwrap();
                    let target = head.split(' ').nth(1).unwrap().to_owned();
                    let (code, headers, body) = if target == "/global/health" {
                        (
                            200,
                            String::new(),
                            json!({"healthy":true,"version":"fixture"}).to_string(),
                        )
                    } else if target == format!("/session/{SESSION}") {
                        (
                            200,
                            String::new(),
                            json!({"id":SESSION,"directory":cwd}).to_string(),
                        )
                    } else if target == "/event" {
                        socket
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                            )
                            .await
                            .unwrap();
                        assert!(events.replace(socket).is_none());
                        continue;
                    } else if target.ends_with("/prompt_async") {
                        if refused {
                            socket
                                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                                .await
                                .unwrap();
                            continue;
                        }
                        if refuse.load(Ordering::SeqCst) {
                            refused = true;
                            crate::timeline_bridge_test_support::advance_seconds(31).await;
                            let _ = socket
                                .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
                                .await;
                            continue;
                        }
                        messages
                            .lock()
                            .unwrap()
                            .extend(serialized(sent_by_dure(turn(1, false))));
                        if cwd.is_none() {
                            socket
                                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                                .await
                                .unwrap();
                        } else {
                            assert!(held_prompt.replace(socket).is_none());
                        }
                        let (user, _) = dure_turn();
                        for id in [&user, "msg_answer0001"] {
                            let frame = format!("data: {}\n\n", changed(id));
                            events
                                .as_mut()
                                .unwrap()
                                .write_all(frame.as_bytes())
                                .await
                                .unwrap();
                        }
                        continue;
                    } else if refused
                        && target.contains("/message/")
                        && hold_lookup.load(Ordering::SeqCst)
                    {
                        assert!(held_lookup.replace(socket).is_none());
                        continue;
                    } else if target.ends_with("/message/msg_answer0001")
                        && events.is_some()
                        && !requests.lock().unwrap().contains(&target)
                    {
                        // Let the prompt and the event read expire together.
                        if cwd.is_none() {
                            read_clock.wait().await;
                        }
                        crate::timeline_bridge_test_support::advance_seconds(31).await;
                        read_clock.wait().await;
                        if let Some(mut prompt) = held_prompt.take() {
                            let _ = prompt
                                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                                .await;
                        }
                        answer(&target, &messages.lock().unwrap(), page_size)
                    } else if target == "/session/status" {
                        let status = *status.lock().unwrap();
                        (
                            200,
                            String::new(),
                            json!({SESSION: {"type": status}}).to_string(),
                        )
                    } else {
                        answer(&target, &messages.lock().unwrap(), page_size)
                    };
                    requests.lock().unwrap().push(target);
                    // A client that stops reading an oversized answer closes
                    // the connection before the whole body is written.
                    let _ = socket.write_all(format!("HTTP/1.1 {code} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}", body.len()).as_bytes()).await;
                }
            }
        });
        Self {
            messages,
            requests,
            status,
            refuse,
            hold_lookup,
            read_clock,
            port,
            server,
        }
    }

    pub(crate) fn hold_lookup(&self) {
        self.refuse_late();
        self.hold_lookup.store(true, Ordering::SeqCst);
    }

    pub(crate) fn refuse_late(&self) {
        self.refuse.store(true, Ordering::SeqCst);
    }

    fn push(&self, messages: Vec<Value>) {
        self.messages.lock().unwrap().extend(serialized(messages));
    }

    /// The message pages requested since the last call, as `limit` and
    /// `before` query strings.
    fn take_message_requests(&self) -> Vec<String> {
        std::mem::take(&mut *self.requests.lock().unwrap())
            .into_iter()
            .filter_map(|target| {
                target
                    .strip_prefix(&format!("/session/{SESSION}/message?"))
                    .map(str::to_owned)
            })
            .collect()
    }
}

#[tokio::test]
async fn a_late_last_event_read_needs_no_more_opencode_events() {
    let (_root, service, binding) = conversation_fixture("opencode", SESSION).await;
    let server = FakeOpenCode::start(Vec::new(), 100).await;
    let bridge = Arc::new(bridge(&server, &binding, &service).await);
    let handler = bridge.spawn(bridge.client.events().await.unwrap());
    let (_, context) = dure_turn();
    let intent = AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: context.turn_id,
        client_message_id: context.client_message_id,
        input: "Prompt".into(),
        requested_at_ms: now_ms().unwrap(),
    };
    service
        .start_turn(bridge.as_ref(), &intent, None)
        .await
        .unwrap();
    // Advance only while the provider read is pending, between SQLite calls.
    tokio::time::timeout(std::time::Duration::from_secs(36), async {
        server.read_clock.wait().await;
        server.read_clock.wait().await;
    })
    .await
    .unwrap();
    let page = crate::timeline_bridge_test_support::wait_for_turn_end(&service, &binding).await;
    assert_eq!(
        crate::timeline_bridge_test_support::assistant_answers(&page),
        ["Answer 1"]
    );
    assert_eq!(turn_ends(&page), ["TurnCompleted"]);
    assert_eq!(
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|path| path.ends_with("/message/msg_answer0001"))
            .count(),
        2
    );
    assert!(bridge.is_connected());
    handler.abort();
}

/// OpenCode accepts the prompt, but its HTTP answer and the last event read are late.
pub(crate) async fn slow_opencode(endpoint: &Path, cwd: &Path) -> FakeOpenCode {
    let server = FakeOpenCode::serve(Vec::new(), 100, Some(cwd.to_owned())).await;
    let driver = tokio::net::UnixListener::bind(endpoint).unwrap();
    let receipt = serde_json::to_vec(&crate::opencode_connection_driver::OpenCodeEndpoint {
        version: 1,
        port: server.port,
        password: "fixture-only".into(),
    })
    .unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = driver.accept().await.unwrap();
        stream.write_all(&receipt).await.unwrap();
    });
    server
}

impl Drop for FakeOpenCode {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// A message's id and its JSON, serialized once, since some are larger than
/// the client reads of one record.
struct SerializedMessage {
    id: String,
    json: String,
}

fn serialized(messages: Vec<Value>) -> Vec<SerializedMessage> {
    messages
        .into_iter()
        .map(|message| SerializedMessage {
            id: message["info"]["id"].as_str().unwrap().to_owned(),
            json: message.to_string(),
        })
        .collect()
}

fn answer(target: &str, messages: &[SerializedMessage], page_size: usize) -> (u16, String, String) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    match path {
        "/permission" | "/question" => (200, String::new(), "[]".into()),
        _ if path == format!("/session/{SESSION}/message") => {
            let mut limit = None;
            let mut end = messages.len();
            for pair in query.split('&') {
                match pair.split_once('=') {
                    Some(("limit", value)) => limit = Some(value.parse::<usize>().unwrap()),
                    Some(("before", value)) => {
                        end = value.strip_prefix("before-").unwrap().parse().unwrap();
                    }
                    _ => {}
                }
            }
            let start = end.saturating_sub(limit.unwrap().min(page_size));
            let headers = if start > 0 {
                format!("X-Next-Cursor: before-{start}\r\n")
            } else {
                String::new()
            };
            let page = messages[start..end]
                .iter()
                .map(|message| message.json.as_str())
                .collect::<Vec<_>>();
            (200, headers, format!("[{}]", page.join(",")))
        }
        _ => match path
            .strip_prefix(&format!("/session/{SESSION}/message/"))
            .and_then(|id| messages.iter().find(|message| message.id == id))
        {
            Some(message) => (200, String::new(), message.json.clone()),
            None => (404, String::new(), "null".into()),
        },
    }
}

/// The user message and the assistant's answer of one imported turn. The
/// answer of an `oversized` turn is over the bound of one record, which the
/// client keeps of one message.
fn turn(index: usize, oversized: bool) -> Vec<Value> {
    if oversized {
        turn_reading(index, &[KEPT_FILE_BYTES; 65])
    } else {
        turn_answered(index, format!("Answer {index}"))
    }
}

/// The size of an encoded file the session client keeps whole in an
/// attachment: with its scheme, the URL is just under one mebibyte.
const KEPT_FILE_BYTES: usize = 1024 * 1024 - 64;

/// A turn whose answer reads files with OpenCode's `read` tool before it
/// answers. The tool part keeps each file whole, encoded, in an attachment,
/// one per size in `files`.
fn turn_reading(index: usize, files: &[usize]) -> Vec<Value> {
    let mut turn = turn_answered(index, format!("Answer {index}"));
    let answer = turn[1]["info"]["id"].clone();
    let attachments = files
        .iter()
        .map(|bytes| json!({"type": "file", "mime": "application/pdf", "url": format!("data:application/pdf;base64,{}", "A".repeat(*bytes))}))
        .collect::<Vec<_>>();
    let read = json!({
        "id": format!("prt_read{index:04}"), "sessionID": SESSION, "messageID": answer, "type": "tool", "tool": "read", "callID": format!("call_read{index:04}"),
        "state": {"status": "completed", "input": {"filePath": "large.pdf"}, "output": "PDF read successfully", "attachments": attachments},
    });
    turn[1]["parts"].as_array_mut().unwrap().insert(0, read);
    turn
}

/// When the user message of turn `index` was created; its answer follows a
/// millisecond later.
fn created_at(index: usize) -> i64 {
    1_000 + 10 * i64::try_from(index).unwrap()
}

fn turn_answered(index: usize, text: String) -> Vec<Value> {
    let user = format!("msg_user{index:04}");
    let answer = format!("msg_answer{index:04}");
    let created = created_at(index);
    vec![
        json!({
            "info": {"id": user, "sessionID": SESSION, "role": "user", "time": {"created": created}},
            "parts": [{"id": format!("prt_user{index:04}"), "sessionID": SESSION, "messageID": user, "type": "text", "text": format!("Prompt {index}")}],
        }),
        json!({
            "info": {"id": answer, "sessionID": SESSION, "role": "assistant", "parentID": user, "finish": "stop", "time": {"created": created + 1, "completed": created + 2}},
            "parts": [{"id": format!("prt_answer{index:04}"), "sessionID": SESSION, "messageID": answer, "type": "text", "text": text}],
        }),
    ]
}

fn turns(range: std::ops::Range<usize>) -> Vec<Value> {
    range.flat_map(|index| turn(index, false)).collect()
}

/// An OpenCode that takes a request and says nothing gets longer when it was
/// already running than when it was just started (#2512). The clock jumps
/// ahead once it has the request, so nothing before that runs out of time.
#[tokio::test]
async fn a_running_opencode_gets_longer_to_answer() {
    let (temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let settings = ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None);
    for (running, waits) in [(false, 30), (true, 90)] {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let receipt = serde_json::to_vec(&crate::opencode_connection_driver::OpenCodeEndpoint {
            version: 1,
            port: server.local_addr().unwrap().port(),
            password: "fixture-only".into(),
        })
        .unwrap();
        let endpoint = temporary.path().join(format!("silent-{running}.sock"));
        let driver = tokio::net::UnixListener::bind(&endpoint).unwrap();
        let opencode = tokio::spawn(async move {
            let (mut stream, _) = driver.accept().await.unwrap();
            stream.write_all(&receipt).await.unwrap();
            drop(stream);
            let (mut socket, _) = server.accept().await.unwrap();
            let mut request = [0; 1024];
            assert_ne!(socket.read(&mut request).await.unwrap(), 0);
            tokio::time::pause();
            while matches!(socket.read(&mut request).await, Ok(size) if size > 0) {}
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
        opencode.await.unwrap();
        tokio::time::resume();
    }
}

/// A bridge attached to the fake server, as `attach` builds one.
async fn bridge(
    server: &FakeOpenCode,
    binding: &AgentInteractionBindingV1,
    service: &Arc<AgentConversationService<crate::SqliteDomainStore>>,
) -> OpenCodeTimelineBridge<crate::SqliteDomainStore> {
    OpenCodeTimelineBridge {
        binding: binding.clone(),
        session: SessionId::parse(SESSION).unwrap(),
        client: OpenCodeSessionClient::new(
            server.port,
            "fixture-only".into(),
            Path::new("/fixture"),
        )
        .unwrap(),
        settings: ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None),
        service: Arc::clone(service),
        journal: ProviderTimelineJournal::new(Arc::clone(service), binding)
            .await
            .unwrap(),
        projection: Mutex::new(Projection::default()),
        start_checks: Default::default(),
        stop: Default::default(),
        places: std::sync::Mutex::default(),
        connected: AtomicBool::new(true),
        accepting: AtomicBool::new(true),
    }
}

/// The timeline's prompts, answers and history boundaries, in order.
async fn conversation(
    service: &Arc<AgentConversationService<crate::SqliteDomainStore>>,
    binding: &AgentInteractionBindingV1,
) -> Vec<String> {
    let journal = ProviderTimelineJournal::new(Arc::clone(service), binding)
        .await
        .unwrap();
    let mut rows = journal.existing_rows().await.unwrap().rows;
    rows.sort_by_key(|row| row.cursor.sequence);
    rows.iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::HistoryBoundary { reason, .. } => {
                Some(format!("boundary:{reason}"))
            }
            AgentTimelineItemBodyV1::Message { markdown, .. } if markdown.len() <= 64 => {
                Some(markdown.clone())
            }
            AgentTimelineItemBodyV1::Message { .. } => Some("clipped answer".into()),
            AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. }
                if kind == dure_app::AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1 =>
            {
                Some(format!(
                    "summarized {}: {}",
                    value["trigger"].as_str().unwrap_or("-"),
                    value["markdown"].as_str().unwrap()
                ))
            }
            _ => None,
        })
        .collect()
}

async fn history_complete(
    service: &Arc<AgentConversationService<crate::SqliteDomainStore>>,
    binding: &AgentInteractionBindingV1,
) -> bool {
    service
        .binding(&binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap()
        .history_complete
}

fn prompts_and_answers(range: std::ops::Range<usize>) -> Vec<String> {
    range
        .flat_map(|index| [format!("Prompt {index}"), format!("Answer {index}")])
        .collect()
}

/// The output of each completed `read` tool row in the timeline, in order.
async fn reads(
    service: &Arc<AgentConversationService<crate::SqliteDomainStore>>,
    binding: &AgentInteractionBindingV1,
) -> Vec<Value> {
    let journal = ProviderTimelineJournal::new(Arc::clone(service), binding)
        .await
        .unwrap();
    let mut rows = journal.existing_rows().await.unwrap().rows;
    rows.sort_by_key(|row| row.cursor.sequence);
    rows.into_iter()
        .filter_map(|row| match row.item.body {
            AgentTimelineItemBodyV1::Tool {
                name,
                state: AgentTimelineToolStateV1::Completed,
                output,
                ..
            } if name == "read" => output,
            _ => None,
        })
        .collect()
}

/// The event that says message `id` changed.
fn changed(id: &str) -> Value {
    json!({"type": "message.updated", "properties": {"info": {"id": id, "sessionID": SESSION}}})
}

fn small_window(messages: usize) -> HistoryWindowBounds {
    HistoryWindowBounds {
        messages,
        bytes: HistoryWindowBounds::ATTACH.bytes,
    }
}

/// OpenCode is busy when its idle drain would refuse: a session OpenCode
/// reports busy, or a turn Dure runs. A request the turn waits on names why;
/// one left after it holds nothing back, and without a turn of Dure's a
/// status it can't read says nothing (#2662).
#[tokio::test]
async fn activity_is_busy_when_the_idle_drain_would_refuse() {
    let server = FakeOpenCode::start(Vec::new(), 10).await;
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let bridge = bridge(&server, &binding, &service).await;
    let busy = || async {
        bridge
            .activity()
            .await
            .map(|activity| activity.busy_reason())
    };

    assert_eq!(busy().await, Some(None));
    *server.status.lock().unwrap() = "busy";
    assert_eq!(busy().await, Some(Some(AgentBusyReason::Working)));
    bridge.projection.lock().await.pending.insert(
        "request-waiting".into(),
        (PendingKind::Permission, json!({})),
    );
    assert_eq!(busy().await, Some(Some(AgentBusyReason::AttentionRequired)));
    *server.status.lock().unwrap() = "idle";
    assert_eq!(busy().await, Some(None), "a request left after its turn");
    *server.status.lock().unwrap() = "unreadable";
    assert_eq!(busy().await, None);
    // A turn Dure runs is busy whatever OpenCode's status says, as the drain.
    bridge.projection.lock().await.turns.running = Some(projection::RunningTurn {
        context: TurnContext {
            turn_id: AgentTurnIdV1::new("turn-running").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("client-running").unwrap(),
        },
        started_at_ms: None,
    });
    assert_eq!(busy().await, Some(Some(AgentBusyReason::AttentionRequired)));
    assert!(!bridge.begin_idle_drain().await, "the drain agrees");
}

#[tokio::test]
async fn a_long_session_opens_with_its_newest_messages_behind_a_history_boundary() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let server = FakeOpenCode::start(turns(0..12), 4).await;
    let bridge = bridge(&server, &binding, &service).await;

    // The window's bound falls inside the second page, which it keeps whole
    // but for its oldest message: a message created at the same time may sit
    // on the next page, so the history before the window holds it.
    bridge.hydrate_within(small_window(6)).await.unwrap();

    let mut expected = vec![
        "boundary:provider_transcript_window".to_owned(),
        "Answer 8".to_owned(),
    ];
    expected.extend(prompts_and_answers(9..12));
    assert_eq!(conversation(&service, &binding).await, expected);
    assert_eq!(
        window_place(&service, &binding).await,
        Some(created_at(8) + 1),
        "placed where the window's oldest message was created"
    );
    assert_eq!(
        server.take_message_requests(),
        ["limit=100", "limit=100&before=before-20"],
        "a window stops paging once it holds its bound"
    );
    assert!(!history_complete(&service, &binding).await);
}

#[tokio::test]
async fn a_session_read_to_its_start_opens_without_a_boundary() {
    for (count, page_size) in [(0, 100), (5, 100), (5, 4)] {
        let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
        let server = FakeOpenCode::start(turns(0..count), page_size).await;
        let bridge = bridge(&server, &binding, &service).await;

        bridge.hydrate().await.unwrap();

        assert_eq!(
            conversation(&service, &binding).await,
            prompts_and_answers(0..count)
        );
        // The moved Terminal conversation is whole, so automatic turns and
        // recovery admit it.
        assert!(
            history_complete(&service, &binding).await,
            "{count} messages"
        );
    }
}

#[tokio::test]
async fn a_reattach_pages_back_only_to_the_messages_the_timeline_holds() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let server = FakeOpenCode::start(turns(0..3), 4).await;
    bridge(&server, &binding, &service)
        .await
        .hydrate()
        .await
        .unwrap();
    server.take_message_requests();
    // The Terminal continues the conversation while Chat is away.
    server.push(turns(3..5));

    bridge(&server, &binding, &service)
        .await
        .hydrate()
        .await
        .unwrap();

    assert_eq!(
        conversation(&service, &binding).await,
        prompts_and_answers(0..5),
        "each message once, in order, without a boundary"
    );
    assert_eq!(
        server.take_message_requests(),
        ["limit=100", "limit=100&before=before-6"],
        "the second page reaches held messages, so the oldest page is not read"
    );
}

/// An OpenCode Chat agent whose session ended inside a turn reads waiting,
/// not error, as soon as its relaunched runtime is up: the relaunch's session
/// start follows the turn its replacement closed. Before, OpenCode started a
/// conversation's session once, and the relaunch replayed that row, so the
/// agent read error until its next turn. A repeated start from the same
/// runtime adds no row.
#[tokio::test]
async fn a_relaunch_reads_waiting_once_opencode_is_up_after_the_turn_it_closed() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let server = FakeOpenCode::start(turns(0..2), 4).await;
    bridge(&server, &binding, &service)
        .await
        .hydrate()
        .await
        .unwrap();
    let replacement =
        replace_runtime_during_a_turn(&service, &binding, "opencode-relaunched").await;
    let page = newest_page(&service, &replacement).await;
    assert!(told_failure(&page).is_some(), "until OpenCode is back up");

    bridge(&server, &replacement, &service)
        .await
        .hydrate()
        .await
        .unwrap();

    let page = newest_page(&service, &replacement).await;
    assert_eq!(
        told_activity(&page),
        json!({"activity": "waiting", "attention": "none"})
    );
    assert_eq!(
        turn_ends(&page).last().map(String::as_str),
        Some("TurnFailed runtime_replaced")
    );
    assert_eq!(session_starts(&page), 2);
    bridge(&server, &replacement, &service)
        .await
        .hydrate()
        .await
        .unwrap();
    assert_eq!(
        session_starts(&newest_page(&service, &replacement).await),
        2,
        "the same runtime starts its session once"
    );
}

/// Before, a Chat that came back from a Terminal past its window showed
/// "Part of the provider history is unavailable." between the messages it
/// held and the newest ones, and the Terminal's messages in between could not
/// be read in Chat. Now the gap is placed from right after the newest held
/// message to where the window opens, so "Show earlier history" pages them in:
/// each message once, in order, joining both ends exactly.
#[tokio::test]
async fn show_earlier_history_pages_the_terminal_messages_a_reattach_skips() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let server = FakeOpenCode::start(turns(0..2), 4).await;
    bridge(&server, &binding, &service)
        .await
        .hydrate()
        .await
        .unwrap();
    // The Terminal continues the conversation past Chat's window.
    server.push(turns(2..12));

    let reattached = bridge(&server, &binding, &service).await;
    reattached.hydrate_within(small_window(6)).await.unwrap();

    let mut expected = prompts_and_answers(0..2);
    expected.push("boundary:provider_transcript_gap".into());
    expected.push("Answer 8".into());
    expected.extend(prompts_and_answers(9..12));
    assert_eq!(conversation(&service, &binding).await, expected);
    let (held_end, resumed_at) = gap_range(&service, &binding).await.unwrap();
    assert_eq!(
        (held_end, resumed_at),
        (created_at(1) + 2, created_at(8) + 1),
        "from right after the newest held message, Answer 1, to the window"
    );
    let mut skipped = labels(2..8);
    skipped.push("Prompt 8".into());
    assert_eq!(
        history_between(&reattached, &binding, resumed_at, held_end)
            .await
            .concat(),
        skipped
    );
    assert!(!history_complete(&service, &binding).await);
}

/// A window whose oldest message was created in the millisecond of the newest
/// held message stays whole behind a gap at no place: the gap's pages start
/// after that millisecond, so a message the window gave them would show
/// nowhere.
#[tokio::test]
async fn a_gap_never_takes_a_message_created_with_the_newest_held_one() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let server = FakeOpenCode::start(turns(0..2), 1).await;
    bridge(&server, &binding, &service)
        .await
        .hydrate()
        .await
        .unwrap();
    let mut terminal = turns(2..4);
    // The Terminal's first prompt shares Answer 1's millisecond.
    terminal[0]["info"]["time"]["created"] = json!(created_at(1) + 1);
    server.push(terminal);

    bridge(&server, &binding, &service)
        .await
        .hydrate_within(small_window(4))
        .await
        .unwrap();

    let mut expected = prompts_and_answers(0..2);
    expected.push("boundary:provider_history_truncated".into());
    expected.extend(prompts_and_answers(2..4));
    assert_eq!(conversation(&service, &binding).await, expected);
}

/// A timeline whose newest row naming a provider record names no message
/// cannot tell where the messages it holds end, so the gap stays at no
/// place, as before, and the window keeps every message it read: nothing is
/// ever paged twice. That is a timeline stored before a turn's lifecycle rows
/// named their message, and one whose newest held message ended without a
/// lifecycle row, so that an older message's row would name a place before it.
#[tokio::test]
async fn a_reattach_after_rows_that_name_no_newest_message_keeps_the_gap_unplaced() {
    for stored_before_named_lifecycles in [true, false] {
        let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
        let mut held = turns(0..2);
        if !stored_before_named_lifecycles {
            // Answer 1 ends in a way that completes no turn.
            held[3]["info"]["finish"] = json!("unknown");
        }
        let server = FakeOpenCode::start(held.clone(), 4).await;
        let seeding = bridge(&server, &binding, &service).await;
        if stored_before_named_lifecycles {
            let mut turns = Turns::default();
            let mut items = Vec::new();
            for message in &held {
                items.extend(message_items(message, &mut turns).unwrap());
            }
            for item in &mut items {
                if matches!(item.body, AgentTimelineItemBodyV1::Lifecycle { .. }) {
                    item.provider_message_id = None;
                }
            }
            seeding.journal.append_once(items).await.unwrap();
        } else {
            seeding.hydrate().await.unwrap();
            // The move to a Terminal closes the turn its runtime left open.
            let rows = newest_page(&service, &binding).await.rows;
            let context = rows
                .iter()
                .rev()
                .find_map(|row| TurnContext::of_row(&row.item));
            let closed = AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                detail: Some(AgentTurnFailureReasonV1::RuntimeReplaced.as_token().into()),
            };
            let closed = item("closed", context.as_ref(), None, closed, created_at(2)).unwrap();
            seeding.journal.append_once(vec![closed]).await.unwrap();
        }
        server.push(turns(2..12));

        bridge(&server, &binding, &service)
            .await
            .hydrate_within(small_window(6))
            .await
            .unwrap();

        let mut expected = prompts_and_answers(0..2);
        expected.push("boundary:provider_history_truncated".into());
        expected.extend(prompts_and_answers(8..12));
        assert_eq!(
            conversation(&service, &binding).await,
            expected,
            "stored before named lifecycles: {stored_before_named_lifecycles}"
        );
    }
}

#[tokio::test]
async fn a_message_too_large_to_read_is_left_out_behind_a_boundary() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let mut messages = turns(0..1);
    messages.extend(turn(1, true));
    messages.extend(turns(2..5));
    let server = FakeOpenCode::start(messages, 100).await;
    let bridge = bridge(&server, &binding, &service).await;

    // Before, the whole history's newest page was over the response bound,
    // so the attach failed and Chat could not open.
    bridge.hydrate().await.unwrap();

    let mut expected = prompts_and_answers(0..1);
    expected.push("Prompt 1".into());
    expected.push("boundary:provider_history_truncated".into());
    expected.extend(prompts_and_answers(2..5));
    assert_eq!(conversation(&service, &binding).await, expected);
    let requests = server.take_message_requests();
    assert_eq!(
        requests[..4],
        [
            "limit=100",
            "limit=10",
            "limit=1",
            "limit=100&before=before-9"
        ],
        "a page over the response bound is read again in smaller pages"
    );
    assert_eq!(
        requests[requests.len() - 3..],
        [
            "limit=1&before=before-4",
            "limit=1&before=before-3",
            "limit=100&before=before-2"
        ],
        "the oversized answer alone is skipped, and the history before it read"
    );
}

#[tokio::test]
async fn a_newest_message_too_large_to_read_still_fails_the_attach() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let mut messages = turns(0..2);
    messages.extend(turn(2, true));
    let server = FakeOpenCode::start(messages, 100).await;
    let bridge = bridge(&server, &binding, &service).await;

    // The live path and an active turn's completion depend on that message.
    let error = bridge.hydrate().await.unwrap_err();

    assert_eq!(
        (error.code.as_str(), error.detail.as_str()),
        ("opencode_session_unavailable", "Limit")
    );
    assert!(conversation(&service, &binding).await.is_empty());
}

/// An answer larger than an answer of several messages, as OpenCode keeps a
/// message whose `read` tool attached large images or PDFs.
fn large_answer(index: usize) -> Vec<Value> {
    turn_reading(index, &[KEPT_FILE_BYTES; 9])
}

#[tokio::test]
async fn a_message_larger_than_a_page_opens_in_chat_as_one_record() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let mut messages = turns(0..1);
    messages.extend(large_answer(1));
    messages.extend(turns(2..4));
    let server = FakeOpenCode::start(messages, 100).await;
    let bridge = bridge(&server, &binding, &service).await;

    // Before, that message was over the client's bound even alone, so a
    // boundary row stood in its place.
    bridge.hydrate().await.unwrap();

    assert_eq!(
        conversation(&service, &binding).await,
        prompts_and_answers(0..4)
    );
    assert_eq!(reads(&service, &binding).await, ["PDF read successfully"]);
    assert!(history_complete(&service, &binding).await);
}

#[tokio::test]
async fn a_live_message_larger_than_a_page_keeps_chat_connected() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let server = FakeOpenCode::start(turns(0..2), 100).await;
    let bridge = bridge(&server, &binding, &service).await;
    bridge.hydrate().await.unwrap();

    // Before, reading the changed message failed, which ended the live
    // event loop, so Chat disconnected in the middle of the turn.
    server.push(large_answer(2));
    bridge.handle_event(&changed("msg_user0002")).await.unwrap();
    bridge
        .handle_event(&changed("msg_answer0002"))
        .await
        .unwrap();

    assert_eq!(
        conversation(&service, &binding).await,
        prompts_and_answers(0..3)
    );
    // A reattach while that message is the newest reads it again.
    bridge.hydrate().await.unwrap();
    assert_eq!(
        conversation(&service, &binding).await,
        prompts_and_answers(0..3)
    );
    assert_eq!(reads(&service, &binding).await, ["PDF read successfully"]);
}

#[tokio::test]
async fn a_live_message_that_read_a_file_over_the_record_bound_keeps_chat_connected() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let server = FakeOpenCode::start(turns(0..2), 100).await;
    let bridge = bridge(&server, &binding, &service).await;
    bridge.hydrate().await.unwrap();

    // The model reads a PDF over 48 MB, whose encoding is over the bound of
    // one record. Before, the message could not be read, which ended the
    // live event loop, so Chat disconnected in the middle of the turn.
    server.push(turn_reading(2, &[64 * 1024 * 1024]));
    bridge.handle_event(&changed("msg_user0002")).await.unwrap();
    bridge
        .handle_event(&changed("msg_answer0002"))
        .await
        .unwrap();

    assert_eq!(
        conversation(&service, &binding).await,
        prompts_and_answers(0..3)
    );
    assert_eq!(reads(&service, &binding).await, ["PDF read successfully"]);
    // Before, a reattach while that message was the newest failed, so Chat
    // could not open again.
    bridge.hydrate().await.unwrap();
    assert_eq!(
        conversation(&service, &binding).await,
        prompts_and_answers(0..3)
    );
    assert!(history_complete(&service, &binding).await);
}

#[tokio::test]
async fn each_page_is_asked_for_at_the_size_its_messages_fit() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    // Small older turns, then ten turns whose answers are 1 MiB each.
    let mut messages = turns(0..30);
    messages.extend((30..40).flat_map(|index| turn_answered(index, "A".repeat(1024 * 1024))));
    let server = FakeOpenCode::start(messages, 100).await;
    let bridge = bridge(&server, &binding, &service).await;

    bridge.hydrate().await.unwrap();

    let mut expected = prompts_and_answers(0..30);
    expected
        .extend((30..40).flat_map(|index| [format!("Prompt {index}"), "clipped answer".into()]));
    assert_eq!(conversation(&service, &binding).await, expected);
    assert_eq!(
        server.take_message_requests(),
        [
            "limit=100",
            "limit=10",
            "limit=10&before=before-70",
            "limit=10&before=before-60",
            "limit=100&before=before-50",
        ],
        "large messages are not first asked for at a size they cannot be read at, \
         and small ones are read in full pages again"
    );
}

#[tokio::test]
async fn live_changes_to_messages_behind_the_boundary_are_left_out() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let server = FakeOpenCode::start(turns(0..12), 4).await;
    let bridge = bridge(&server, &binding, &service).await;
    bridge.hydrate_within(small_window(6)).await.unwrap();

    // OpenCode changes an old message, for example when it prunes old tool
    // output, and the conversation continues.
    bridge
        .handle_event(&changed("msg_answer0002"))
        .await
        .unwrap();
    server.push(turns(12..13));
    bridge.handle_event(&changed("msg_user0012")).await.unwrap();
    bridge
        .handle_event(&changed("msg_answer0012"))
        .await
        .unwrap();

    let mut expected = vec![
        "boundary:provider_transcript_window".to_owned(),
        "Answer 8".to_owned(),
    ];
    expected.extend(prompts_and_answers(9..13));
    assert_eq!(conversation(&service, &binding).await, expected);
}

/// Where the boundary that opens the timeline's history is placed: the
/// cursor "Show earlier history" reads before.
async fn window_place(
    service: &Arc<AgentConversationService<crate::SqliteDomainStore>>,
    binding: &AgentInteractionBindingV1,
) -> Option<i64> {
    let journal = ProviderTimelineJournal::new(Arc::clone(service), binding)
        .await
        .unwrap();
    let rows = journal.existing_rows().await.unwrap().rows;
    rows.iter()
        .find_map(|row| row.item.body.transcript_history_start())
}

/// Where the gap a continued timeline skips is placed: where the held
/// messages end, and where the history it continues with opens.
async fn gap_range(
    service: &Arc<AgentConversationService<crate::SqliteDomainStore>>,
    binding: &AgentInteractionBindingV1,
) -> Option<(i64, i64)> {
    let journal = ProviderTimelineJournal::new(Arc::clone(service), binding)
        .await
        .unwrap();
    let rows = journal.existing_rows().await.unwrap().rows;
    rows.iter().find_map(|row| match &row.item.body {
        AgentTimelineItemBodyV1::HistoryBoundary {
            reason,
            requested_after_provider_sequence,
            dropped_through_provider_sequence,
        } if reason == PROVIDER_TRANSCRIPT_GAP_HISTORY_BOUNDARY_V1 => Some((
            *requested_after_provider_sequence,
            *dropped_through_provider_sequence,
        )),
        _ => None,
    })
}

/// A message's text as far as its index: "Prompt 3", "Answer 3".
fn label(text: &str) -> String {
    text.split(' ').take(2).collect::<Vec<_>>().join(" ")
}

/// The history before `place`, read through the bridge page by page as the
/// backend reads it for "Show earlier history", until the session's start:
/// each page's labels, oldest page first.
async fn earlier_history(
    bridge: &OpenCodeTimelineBridge<crate::SqliteDomainStore>,
    binding: &AgentInteractionBindingV1,
    place: i64,
) -> Vec<Vec<String>> {
    history_between(bridge, binding, place, 0).await
}

/// [`earlier_history`] down to `floor` rather than to the session's start, as
/// the backend reads a gap.
async fn history_between(
    bridge: &OpenCodeTimelineBridge<crate::SqliteDomainStore>,
    binding: &AgentInteractionBindingV1,
    place: i64,
    floor: i64,
) -> Vec<Vec<String>> {
    let floor = u64::try_from(floor).unwrap();
    let mut pages = Vec::new();
    let mut before = Some(u64::try_from(place).unwrap());
    while let Some(cursor) = before {
        let page = bridge.read_history(binding, cursor, floor).await.unwrap();
        assert_eq!(page["provider"], "opencode");
        assert_eq!(page["conversationId"], SESSION);
        before = page.get("olderCursor").and_then(Value::as_u64);
        assert!(
            before.is_none_or(|older| floor < older && older < cursor),
            "pages move back, never past the floor"
        );
        assert_eq!(
            page["historyComplete"],
            before.is_none(),
            "only the oldest page reaches the start or the floor"
        );
        pages.insert(
            0,
            page["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| label(entry["text"].as_str().unwrap()))
                .collect(),
        );
    }
    pages
}

fn labels(range: std::ops::Range<usize>) -> Vec<String> {
    range
        .flat_map(|index| [format!("Prompt {index}"), format!("Answer {index}")])
        .collect()
}

/// Before, a long OpenCode session opened behind "Part of the provider
/// history is unavailable." and nothing older could be read. Now its older
/// history pages back from the window's boundary: each message once, in
/// order, joining the window exactly, with the calls between its messages.
#[tokio::test]
async fn show_earlier_history_pages_back_from_the_window_to_the_sessions_start() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    // Answers long enough to be clipped, so that a backend page holds four.
    let mut messages = (0..12)
        .flat_map(|index| turn_answered(index, format!("Answer {index} {}", "a".repeat(150_000))))
        .collect::<Vec<_>>();
    messages[5]["parts"].as_array_mut().unwrap().push(json!({
        "id": "prt_tool0002", "sessionID": SESSION, "messageID": "msg_answer0002",
        "type": "tool", "callID": "call-2", "tool": "bash",
        "state": {"status": "completed", "input": {"command": "ls"}, "output": "files"},
    }));
    let server = FakeOpenCode::start(messages, 4).await;
    let bridge = bridge(&server, &binding, &service).await;
    bridge.hydrate_within(small_window(6)).await.unwrap();
    let place = window_place(&service, &binding).await.unwrap();
    server.take_message_requests();

    let pages = earlier_history(&bridge, &binding, place).await;

    let mut newest = labels(4..8);
    newest.push("Prompt 8".into());
    assert_eq!(pages, [labels(0..4), newest]);
    // The window goes on from there: Answer 8, then turns 9 to 11.
    let mut window = vec!["boundary:provider_transcript_window".to_owned()];
    for index in 8..12 {
        if index > 8 {
            window.push(format!("Prompt {index}"));
        }
        window.push("clipped answer".into());
    }
    assert_eq!(conversation(&service, &binding).await, window);
    assert_eq!(
        server.take_message_requests()[0],
        "limit=100&before=before-20",
        "the first page starts at the window's last page, not at the newest"
    );
    let page = bridge
        .read_history(&binding, u64::try_from(created_at(3)).unwrap(), 0)
        .await
        .unwrap();
    assert_eq!(
        page["tools"],
        json!([{"afterEntries": 6, "callId": "call-2", "name": "bash", "state": "completed", "input": {"command": "ls"}}]),
        "a call sits after the message it was made in"
    );
}

/// A message created in the millisecond of the message before it never ends
/// the window without it: the window opens at the oldest time it holds every
/// message of, and the history before it holds the rest.
#[tokio::test]
async fn a_window_never_ends_between_messages_created_at_once() {
    let mut messages = turns(0..5);
    // Turns 3 and 4 answer in the millisecond they were asked.
    for index in [3, 4] {
        messages[2 * index + 1]["info"]["time"]["created"] = json!(created_at(index));
    }
    // One message a page, so the window's pages split turn 3.
    let server = FakeOpenCode::start(messages, 1).await;

    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let seeded = bridge(&server, &binding, &service).await;
    seeded.hydrate_within(small_window(3)).await.unwrap();

    let mut expected = vec!["boundary:provider_transcript_window".to_owned()];
    expected.extend(prompts_and_answers(4..5));
    assert_eq!(conversation(&service, &binding).await, expected);
    let place = window_place(&service, &binding).await.unwrap();
    assert_eq!(place, created_at(4));
    assert_eq!(
        earlier_history(&seeded, &binding, place).await.concat(),
        labels(0..4)
    );

    // A window whose messages were all created at once has no such time:
    // it opens behind the boundary at no place, as before.
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    bridge(&server, &binding, &service)
        .await
        .hydrate_within(small_window(1))
        .await
        .unwrap();
    assert_eq!(
        conversation(&service, &binding).await,
        ["boundary:provider_history_truncated", "Answer 4"]
    );
}

/// A page of earlier history ends before the messages of a time it cannot
/// hold whole, so the next page shows them together.
#[tokio::test]
async fn a_page_never_ends_between_messages_created_at_once() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    // Long enough to be clipped: a backend page holds four of them.
    let long = |text: String| format!("{text} {}", "b".repeat(200_000));
    let mut messages = turns(0..1);
    for index in 1..4 {
        messages.extend(turn_answered(index, long(format!("Answer {index}"))));
    }
    messages.extend(turns(4..5));
    // Turn 1's long prompt and long answer were created at once, and turn
    // 2's prompt is long too: the newest page holds turn 1's answer beside
    // turns 2 and 3 only without its prompt.
    for index in [1, 2] {
        messages[2 * index]["parts"][0]["text"] = json!(long(format!("Prompt {index}")));
    }
    messages[3]["info"]["time"]["created"] = json!(created_at(1));
    let server = FakeOpenCode::start(messages, 100).await;
    let bridge = bridge(&server, &binding, &service).await;

    let pages = earlier_history(&bridge, &binding, created_at(4)).await;

    assert_eq!(pages, [labels(0..2), labels(2..4)]);
}

/// A bridge that has not read past a place, as after the control plane
/// restarted and Chat reattached, reads the same pages from the newest.
#[tokio::test]
async fn a_bridge_reads_a_place_it_has_not_read_past_from_the_newest() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let server = FakeOpenCode::start(turns(0..12), 4).await;
    let seeded = bridge(&server, &binding, &service).await;
    seeded.hydrate_within(small_window(6)).await.unwrap();
    let place = window_place(&service, &binding).await.unwrap();
    let expected = earlier_history(&seeded, &binding, place).await;
    server.take_message_requests();

    let reattached = bridge(&server, &binding, &service).await;
    let pages = earlier_history(&reattached, &binding, place).await;

    assert_eq!(pages, expected);
    let mut whole = labels(0..8);
    whole.push("Prompt 8".into());
    assert_eq!(pages.concat(), whole);
    assert_eq!(
        server.take_message_requests()[0],
        "limit=100",
        "it starts at the newest message"
    );
}

/// A window that reaches the messages the timeline holds keeps none of the
/// older messages its last page also holds: they come before the boundary
/// the timeline opened with, so appending them would show them after it.
/// Before, they were appended at the end whenever a reattach read a page
/// larger than the window's, as after its messages got smaller.
#[tokio::test]
async fn a_reattach_never_appends_messages_from_behind_the_boundary() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let seeding = FakeOpenCode::start(turns(0..12), 4).await;
    bridge(&seeding, &binding, &service)
        .await
        .hydrate_within(small_window(6))
        .await
        .unwrap();
    let before = conversation(&service, &binding).await;

    // The Terminal continues the conversation, and the reattach reads the
    // whole session in one page.
    let reattach = FakeOpenCode::start(turns(0..14), 100).await;
    bridge(&reattach, &binding, &service)
        .await
        .hydrate()
        .await
        .unwrap();

    let mut expected = before;
    expected.extend(prompts_and_answers(12..14));
    assert_eq!(conversation(&service, &binding).await, expected);
}

/// A read of a session whose messages are not in creation order is refused
/// rather than joined by a place that means nothing there.
#[tokio::test]
async fn history_out_of_creation_order_is_refused() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let mut messages = turns(0..4);
    messages[1]["info"]["time"]["created"] = json!(5_000);
    let server = FakeOpenCode::start(messages, 100).await;
    let bridge = bridge(&server, &binding, &service).await;

    let error = bridge
        .read_history(&binding, u64::try_from(created_at(3)).unwrap(), 0)
        .await
        .unwrap_err();

    assert_eq!(error.code, "opencode_protocol_invalid");
}

/// The message OpenCode records for the answer to turn `index`, ended on
/// `error` (`AssistantMessage.error` of OpenCode 1.18.29).
fn turn_ended_on(index: usize, error: Value) -> Vec<Value> {
    let mut turn = turn_answered(index, String::new());
    turn[1]["parts"] = json!([]);
    turn[1]["info"].as_object_mut().unwrap().remove("finish");
    turn[1]["info"]["error"] = error;
    turn
}

/// OpenCode 1.18.29's errors, as a request to a model that fails gives them.
fn api_error(status: u16) -> Value {
    json!({"name": "APIError", "data": {"message": "fixture refused the request", "statusCode": status, "isRetryable": false}})
}

fn aborted() -> Value {
    json!({"name": "MessageAbortedError", "data": {"message": "Aborted"}})
}

fn context_overflow() -> Value {
    json!({"name": "ContextOverflowError", "data": {"message": "This model's maximum context length is 8192 tokens."}})
}

fn session_error(error: Value) -> Value {
    json!({"type": "session.error", "properties": {"sessionID": SESSION, "error": error}})
}

/// The turn of a prompt Dure sent, and the ID of the user message OpenCode
/// keeps it under.
fn dure_turn() -> (String, TurnContext) {
    let context = TurnContext {
        turn_id: AgentTurnIdV1::new("turn-dure").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("client-dure").unwrap(),
    };
    (user_message_id(&context.client_message_id), context)
}

/// `turn`'s messages as those of the prompt Dure sent.
fn sent_by_dure(mut turn: Vec<Value>) -> Vec<Value> {
    let (user, _) = dure_turn();
    turn[0]["info"]["id"] = json!(user);
    turn[0]["parts"][0]["messageID"] = json!(user);
    turn[1]["info"]["parentID"] = json!(user);
    turn
}

/// A bridge whose conversation holds an answered turn and one Dure started,
/// which OpenCode runs.
async fn running_turn() -> (
    TempDir,
    Arc<AgentConversationService<crate::SqliteDomainStore>>,
    AgentInteractionBindingV1,
    FakeOpenCode,
    OpenCodeTimelineBridge<crate::SqliteDomainStore>,
) {
    let (temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let server = FakeOpenCode::start(turns(0..1), 100).await;
    let bridge = bridge(&server, &binding, &service).await;
    bridge.hydrate().await.unwrap();
    let (user, context) = dure_turn();
    {
        let mut projection = bridge.projection.lock().await;
        projection.turns.know(user.clone(), context.clone());
        projection.turns.running = Some(RunningTurn {
            context,
            started_at_ms: Some(created_at(1)),
        });
    }
    server.push(sent_by_dure(turn_answered(1, String::new()))[..1].to_vec());
    bridge.handle_event(&changed(&user)).await.unwrap();
    (temporary, service, binding, server, bridge)
}

/// The answer to turn `index` that its request outgrew the model's context
/// on: OpenCode ends the message without an error or a finish.
fn outgrown(index: usize) -> Vec<Value> {
    let mut turn = turn_ended_on(index, Value::Null);
    turn[1]["info"].as_object_mut().unwrap().remove("error");
    turn
}

/// A failed turn tells the person, with the reason OpenCode gives: the
/// conversation's outcome is an error that names the failed turn's row. The
/// session's error and then the message's record the same end. OpenCode
/// names no limit error of its own, so a provider's out-of-credits (402) and
/// rate-limit (429) statuses are the account's limits (#3246).
#[tokio::test]
async fn a_failed_turn_is_the_conversations_error() {
    for (error, reason) in [
        (api_error(400), "provider_error"),
        (api_error(401), "authentication_failed"),
        (api_error(402), "usage_limit"),
        (api_error(429), "rate_limit"),
        (
            json!({"name": "ProviderAuthError", "data": {"providerID": "fixture", "message": "No key"}}),
            "authentication_failed",
        ),
        (
            json!({"name": "UnknownError", "data": {"message": "Model not found: fixture/gone."}}),
            "provider_error",
        ),
    ] {
        let (_temporary, service, binding, server, bridge) = running_turn().await;

        bridge
            .handle_event(&session_error(error.clone()))
            .await
            .unwrap();

        let ended = [
            "TurnStarted".to_owned(),
            "TurnCompleted".into(),
            "TurnStarted".into(),
            format!("TurnFailed {reason}"),
        ];
        let page = newest_page(&service, &binding).await;
        assert_eq!(turn_boundaries(&page), ended, "{error}");
        let failed = told_failure(&page).expect("the outcome is the failed turn's error");
        assert_eq!(failed.item.body, page.rows.last().unwrap().item.body);
        assert_eq!(failed.item.turn_id.as_ref().unwrap().as_str(), "turn-dure");

        server.push(sent_by_dure(turn_ended_on(1, error))[1..].to_vec());
        bridge
            .handle_event(&changed("msg_answer0001"))
            .await
            .unwrap();
        let page = newest_page(&service, &binding).await;
        assert_eq!(turn_boundaries(&page), ended, "a turn ends once");
        assert!(bridge.projection.lock().await.turns.running.is_none());
    }
}

/// A turn someone stopped is canceled, not a failure to look at.
#[tokio::test]
async fn a_stopped_turn_is_canceled() {
    let (_temporary, service, binding, server, bridge) = running_turn().await;

    bridge
        .handle_event(&session_error(aborted()))
        .await
        .unwrap();
    server.push(sent_by_dure(turn_ended_on(1, aborted()))[1..].to_vec());
    bridge
        .handle_event(&changed("msg_answer0001"))
        .await
        .unwrap();

    let page = newest_page(&service, &binding).await;
    assert_eq!(
        turn_boundaries(&page),
        [
            "TurnStarted",
            "TurnCompleted",
            "TurnStarted",
            "TurnCanceled"
        ]
    );
    assert!(told_failure(&page).is_none());
    assert!(page.active_turn.is_none());
}

/// What OpenCode adds when it compacts the conversation during turn 1 and
/// goes on: a message that asks for the summary, the summary, its own prompt
/// to continue, and the answer.
fn compaction() -> [Value; 4] {
    let [asks, summary] = <[Value; 2]>::try_from(turn_answered(2, "Summary".into())).unwrap();
    let [prompt, answer] = <[Value; 2]>::try_from(turn_answered(3, "Answer".into())).unwrap();
    let mut messages = [asks, summary, prompt, answer];
    messages[0]["parts"] = json!([{
        "id": "prt_compaction", "sessionID": SESSION, "messageID": "msg_user0002",
        "type": "compaction", "auto": true, "overflow": true,
    }]);
    messages[1]["info"]["summary"] = json!(true);
    messages[2]["parts"][0]["synthetic"] = json!(true);
    messages
}

/// When a request outgrows the model's context, OpenCode compacts the
/// conversation and goes on with the prompt under messages of its own. They
/// belong to the turn the person started: it runs until the answer, ends
/// once, and nobody is told of a failure or a finish in between.
#[tokio::test]
async fn a_turn_goes_on_through_a_compaction() {
    let (_temporary, service, binding, server, bridge) = running_turn().await;
    let running = newest_page(&service, &binding).await.active_turn;
    bridge
        .handle_event(&session_error(context_overflow()))
        .await
        .unwrap();

    let steps = [sent_by_dure(outgrown(1))[1..].to_vec(), compaction().into()].concat();
    let (answer, going_on) = steps.split_last().unwrap();
    for message in going_on {
        server.push(vec![message.clone()]);
        let id = message["info"]["id"].as_str().unwrap();
        bridge.handle_event(&changed(id)).await.unwrap();

        let page = newest_page(&service, &binding).await;
        assert_eq!(page.active_turn, running, "{id}: the same turn still runs");
        assert_eq!(
            turn_ends(&page),
            ["TurnCompleted"],
            "{id}: only turn 0 ended"
        );
    }
    server.push(vec![answer.clone()]);
    bridge
        .handle_event(&changed("msg_answer0003"))
        .await
        .unwrap();

    let page = newest_page(&service, &binding).await;
    assert_eq!(turn_ends(&page), ["TurnCompleted", "TurnCompleted"]);
    assert!(page.active_turn.is_none());
    assert!(bridge.projection.lock().await.turns.running.is_none());
    assert_eq!(
        conversation(&service, &binding).await,
        ["Prompt 0", "Answer 0", "summarized auto: Summary", "Answer"],
        "OpenCode's own messages are no prompts of the person"
    );
}

/// The person can stop the turn while OpenCode goes on with it, and a
/// conversation too large to compact fails it.
#[tokio::test]
async fn a_turn_ends_on_what_opencode_goes_on_with() {
    for (error, end) in [
        (aborted(), "TurnCanceled"),
        (context_overflow(), "TurnFailed context_window_exceeded"),
    ] {
        let (_temporary, service, binding, server, bridge) = running_turn().await;
        let [asks, mut summary, ..] = compaction();
        summary["info"]["error"] = error.clone();
        server.push(vec![asks, summary]);
        bridge.handle_event(&changed("msg_user0002")).await.unwrap();
        bridge
            .handle_event(&session_error(error.clone()))
            .await
            .unwrap();
        bridge
            .handle_event(&changed("msg_answer0002"))
            .await
            .unwrap();

        let page = newest_page(&service, &binding).await;
        assert_eq!(turn_ends(&page), ["TurnCompleted", end], "{error}");
        assert!(bridge.projection.lock().await.turns.running.is_none());
    }
}

/// A backend that restarts anywhere in a turn OpenCode goes on with finds the
/// same turn. It sees the turn's end in the history or live, and takes the
/// next prompt.
#[tokio::test]
async fn a_reattach_finds_the_turn_opencode_goes_on_with() {
    let messages = [sent_by_dure(outgrown(1))[1..].to_vec(), compaction().into()].concat();
    let answered = messages.len() - 1;
    for (seen, read) in (0..answered).flat_map(|seen| [(seen, answered), (seen, messages.len())]) {
        let (_temporary, service, binding, server, before) = running_turn().await;
        for message in &messages[..seen] {
            server.push(vec![message.clone()]);
            let id = message["info"]["id"].as_str().unwrap();
            before.handle_event(&changed(id)).await.unwrap();
        }
        drop(before);
        server.push(messages[seen..read].to_vec());

        let reattached = bridge(&server, &binding, &service).await;
        reattached.hydrate().await.unwrap();
        if read == answered {
            let page = newest_page(&service, &binding).await;
            assert!(page.active_turn.is_some(), "{seen}: the turn still runs");
            assert_eq!(turn_ends(&page), ["TurnCompleted"], "{seen}");
            server.push(messages[answered..].to_vec());
            reattached
                .handle_event(&changed("msg_answer0003"))
                .await
                .unwrap();
        }

        let page = newest_page(&service, &binding).await;
        assert_eq!(turn_ends(&page), ["TurnCompleted"; 2], "{seen}, {read}");
        assert!(page.active_turn.is_none(), "{seen}, {read}");
        assert!(reattached.projection.lock().await.turns.running.is_none());
    }
}

/// OpenCode also compacts after a final answer that filled the model's
/// context. What it adds then is no part of the ended turn: read in one
/// window, page by page, or live, it never opens that turn again.
#[tokio::test]
async fn a_compaction_after_the_answer_leaves_the_ended_turn_alone() {
    let answer = sent_by_dure(turn_answered(1, "Answer 1".into()))[1..].to_vec();
    let messages = [answer, compaction().into()].concat();
    let mut timelines = Vec::new();
    for page_size in [100, 2, 0] {
        let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
        let first = [
            turns(0..1),
            sent_by_dure(turn_answered(1, String::new()))[..1].to_vec(),
        ];
        let server = FakeOpenCode::start(first.concat(), page_size.max(1)).await;
        let live = bridge(&server, &binding, &service).await;
        let (user, context) = dure_turn();
        {
            let mut projection = live.projection.lock().await;
            projection.turns.know(user, context.clone());
        }
        live.hydrate().await.unwrap();
        if page_size == 0 {
            live.projection.lock().await.turns.running = Some(RunningTurn {
                context,
                started_at_ms: Some(created_at(1)),
            });
            for message in &messages {
                server.push(vec![message.clone()]);
                let id = message["info"]["id"].as_str().unwrap();
                live.handle_event(&changed(id)).await.unwrap();
            }
        } else {
            server.push(messages.clone());
            bridge(&server, &binding, &service)
                .await
                .hydrate()
                .await
                .unwrap();
        }

        let page = newest_page(&service, &binding).await;
        assert!(page.active_turn.is_none(), "{page_size}");
        timelines.push((
            turn_boundaries(&page),
            conversation(&service, &binding).await,
        ));
    }
    assert_eq!(timelines[0].0[2..4], ["TurnStarted", "TurnCompleted"]);
    assert_eq!(timelines[0], timelines[1]);
    assert_eq!(timelines[0], timelines[2]);
}

/// After a stop during a compaction, OpenCode compacts under the next prompt.
/// The summary does not end that prompt's turn.
#[tokio::test]
async fn a_summary_under_the_next_prompt_does_not_end_its_turn() {
    let (_temporary, service, binding, server, bridge) = running_turn().await;
    let [_, summary, prompt, answer] = compaction();
    let mut summary = sent_by_dure(vec![prompt.clone(), summary])[1].clone();
    summary["info"]["time"] = json!({"created": created_at(1) + 1, "completed": created_at(1) + 2});
    for message in [summary, prompt] {
        server.push(vec![message.clone()]);
        let id = message["info"]["id"].as_str().unwrap();
        bridge.handle_event(&changed(id)).await.unwrap();
        let page = newest_page(&service, &binding).await;
        assert_eq!(turn_ends(&page), ["TurnCompleted"], "{id}");
        assert_eq!(page.active_turn.unwrap().turn_id.as_str(), "turn-dure");
    }
    server.push(vec![answer]);
    bridge
        .handle_event(&changed("msg_answer0003"))
        .await
        .unwrap();

    let page = newest_page(&service, &binding).await;
    assert_eq!(turn_ends(&page), ["TurnCompleted"; 2]);
    assert!(page.active_turn.is_none());
}

/// A compaction someone asked for in a Terminal ends with its summary.
#[tokio::test]
async fn an_imported_compaction_ends_with_its_summary() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let mut asked = compaction();
    asked[0]["parts"][0]["auto"] = json!(false);
    let server = FakeOpenCode::start(asked[..2].to_vec(), 100).await;

    bridge(&server, &binding, &service)
        .await
        .hydrate()
        .await
        .unwrap();

    let page = newest_page(&service, &binding).await;
    assert_eq!(turn_boundaries(&page), ["TurnStarted", "TurnCompleted"]);
    assert!(page.active_turn.is_none());
    assert_eq!(
        conversation(&service, &binding).await,
        ["summarized manual: Summary"]
    );
}

/// In a turn the person started in OpenCode itself, the prompt OpenCode
/// writes to go on after it compacted is not the person's either.
#[tokio::test]
async fn an_imported_turn_goes_on_without_opencodes_own_prompt() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let server = FakeOpenCode::start(
        [turn_answered(1, "Answer 1".into()), compaction().into()].concat(),
        100,
    )
    .await;

    bridge(&server, &binding, &service)
        .await
        .hydrate()
        .await
        .unwrap();

    assert_eq!(
        conversation(&service, &binding).await,
        ["Prompt 1", "Answer 1", "summarized auto: Summary", "Answer"]
    );
}

/// A turn OpenCode took from its own message is released too, when a restart
/// found it running.
#[tokio::test]
async fn a_reattach_releases_a_turn_opencode_started_itself() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let server = FakeOpenCode::start(turn(0, false)[..1].to_vec(), 100).await;
    bridge(&server, &binding, &service)
        .await
        .hydrate()
        .await
        .unwrap();

    let reattached = bridge(&server, &binding, &service).await;
    reattached.hydrate().await.unwrap();
    assert!(reattached.projection.lock().await.turns.running.is_some());
    reattached
        .handle_event(&session_error(api_error(400)))
        .await
        .unwrap();
    server.push(turn_ended_on(0, api_error(400))[1..].to_vec());
    reattached
        .handle_event(&changed("msg_answer0000"))
        .await
        .unwrap();

    let page = newest_page(&service, &binding).await;
    assert_eq!(turn_ends(&page), ["TurnFailed provider_error"], "once");
    assert!(reattached.projection.lock().await.turns.running.is_none());
}

/// Without automatic compaction the overflow is the turn's end: OpenCode
/// records it on the message. A later turn adds no second end.
#[tokio::test]
async fn a_turn_opencode_cannot_compact_for_is_the_conversations_error() {
    let (_temporary, service, binding, server, bridge) = running_turn().await;

    bridge
        .handle_event(&session_error(context_overflow()))
        .await
        .unwrap();
    server.push(sent_by_dure(turn_ended_on(1, context_overflow()))[1..].to_vec());
    bridge
        .handle_event(&changed("msg_answer0001"))
        .await
        .unwrap();

    let ended = ["TurnStarted", "TurnFailed context_window_exceeded"];
    let page = newest_page(&service, &binding).await;
    assert_eq!(turn_boundaries(&page)[2..], ended);
    assert!(told_failure(&page).is_some());

    server.push(turn_answered(2, String::new())[..1].to_vec());
    bridge.handle_event(&changed("msg_user0002")).await.unwrap();
    let page = newest_page(&service, &binding).await;
    assert_eq!(turn_boundaries(&page)[2..4], ended);
    assert_eq!(turn_boundaries(&page)[4..], ["TurnStarted"]);
}

/// A Terminal conversation that moved into Chat after a stopped and a failed
/// turn opens with the same ends.
#[tokio::test]
async fn history_keeps_how_each_turn_ended() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let history = [
        turn_ended_on(0, aborted()),
        turn_answered(1, "Answer 1".into()),
        turn_ended_on(2, api_error(401)),
    ]
    .concat();
    let server = FakeOpenCode::start(history, 100).await;

    bridge(&server, &binding, &service)
        .await
        .hydrate()
        .await
        .unwrap();

    let page = newest_page(&service, &binding).await;
    assert_eq!(
        turn_boundaries(&page),
        [
            "TurnStarted",
            "TurnCanceled",
            "TurnStarted",
            "TurnCompleted",
            "TurnStarted",
            "TurnFailed authentication_failed"
        ]
    );
    assert!(told_failure(&page).is_some());
}

/// A timeline written before a stopped turn was told apart from a failed one
/// holds its end as a failure without a reason. Reading the turn again adds
/// no second end after the rows that followed it.
#[tokio::test]
async fn a_stopped_turn_an_earlier_version_recorded_does_not_end_twice() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let stopped = turn_ended_on(0, aborted());
    let answered = turn_answered(1, "Answer 1".into());
    let mut turns = Turns::default();
    let mut held = message_items(&stopped[0], &mut turns).unwrap();
    held.push(
        item(
            "turn:msg_user0000:TurnFailed",
            TurnContext::of_row(&held[0]).as_ref(),
            Some("msg_answer0000"),
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                detail: None,
            },
            created_at(0) + 2,
        )
        .unwrap(),
    );
    for message in &answered {
        held.extend(message_items(message, &mut turns).unwrap());
    }
    let server = FakeOpenCode::start([stopped, answered].concat(), 100).await;
    bridge(&server, &binding, &service)
        .await
        .journal
        .append_once(held)
        .await
        .unwrap();

    bridge(&server, &binding, &service)
        .await
        .hydrate()
        .await
        .unwrap();

    assert_eq!(
        turn_boundaries(&newest_page(&service, &binding).await),
        ["TurnStarted", "TurnFailed", "TurnStarted", "TurnCompleted"]
    );
}

/// A compaction behind the window shows on the earlier page it is on as the
/// same summary, not as nothing.
#[tokio::test]
async fn an_earlier_page_shows_a_compaction_as_its_summary() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let mut messages = turns(0..2);
    let mut asked = compaction();
    asked[0]["parts"][0]["auto"] = json!(false);
    messages.extend(asked[..2].iter().cloned());
    messages.extend(turns(4..10));
    // Pages of four hold the compaction's request and its summary together.
    let server = FakeOpenCode::start(messages, 4).await;
    let bridge = bridge(&server, &binding, &service).await;
    bridge.hydrate_within(small_window(6)).await.unwrap();
    let place = window_place(&service, &binding).await.unwrap();
    let mut summaries = Vec::new();
    let mut before = Some(u64::try_from(place).unwrap());
    while let Some(cursor) = before {
        let page = bridge.read_history(&binding, cursor, 0).await.unwrap();
        before = page.get("olderCursor").and_then(Value::as_u64);
        summaries.extend(
            page["entries"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|entry| entry["origin"]["kind"] == "conversation_summary")
                .map(|entry| (entry["text"].clone(), entry["origin"]["trigger"].clone())),
        );
    }
    assert_eq!(summaries, [(json!("Summary"), json!("manual"))]);
}

/// A comment the person left on a file in OpenCode's app is sent as text
/// OpenCode marks `synthetic`, with the comment in its metadata. It stays the
/// person's.
#[tokio::test]
async fn a_comment_from_opencodes_app_stays_the_persons() {
    let (_temporary, service, binding) = conversation_fixture("opencode", SESSION).await;
    let mut messages = turns(0..1);
    messages[0]["parts"] = json!([{
        "id": "prt_comment", "sessionID": SESSION, "messageID": "msg_user0000", "type": "text",
        "synthetic": true,
        "text": "The user made the following comment regarding a.ts: rename it",
        "metadata": {"opencodeComment": {"path": "src/menu.ts", "comment": "rename it"}},
    }]);
    let server = FakeOpenCode::start(messages, 100).await;
    bridge(&server, &binding, &service)
        .await
        .hydrate()
        .await
        .unwrap();
    assert_eq!(
        conversation(&service, &binding).await,
        [
            "The user made the following comment regarding a.ts: rename it",
            "Answer 0"
        ]
    );
}
