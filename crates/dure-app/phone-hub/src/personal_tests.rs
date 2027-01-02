//! What a phone asks of its computer's agents' messages, through the real
//! path, and what of it reaches the backend.

use super::*;
use crate::test_hub::{BOX_ID, TestHub};
use dure_hub_protocol::catalog;
use dure_hub_protocol::frame;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::personal::{
    HubPersonal, MAX_PERSONAL_ANSWER_BYTES, PersonalKind, PersonalOutcome, read_answer,
    read_watch_event,
};
use dure_hub_protocol::watch::WatchSignal;
use std::io::{ErrorKind, Read as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The backend: it keeps what it was asked and answers with `says`.
struct Backend {
    asked: Mutex<Vec<(String, Value, bool)>>,
    says: Result<Value, BackendFailure>,
    changes: Mutex<Option<ChatChanges>>,
    has_any: AtomicBool,
}

impl Backend {
    fn saying(says: Result<Value, BackendFailure>) -> Arc<Self> {
        Arc::new(Self {
            asked: Mutex::default(),
            says,
            changes: Mutex::default(),
            has_any: AtomicBool::new(true),
        })
    }

    /// One whose conversations change as `changes` tell.
    fn changing(changes: ChatChanges) -> Arc<Self> {
        let backend = Self::saying(Ok(Value::Null));
        *backend.changes.lock().unwrap() = Some(changes);
        backend
    }

    /// The operation, its body and whether it writes, of each request since
    /// the last look.
    fn asked(&self) -> Vec<(String, Value, bool)> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

fn failure(code: &str) -> BackendFailure {
    BackendFailure {
        private_kinds: None,
        code: code.into(),
        message: "a sentence the phone never sees".into(),
    }
}

impl PersonalBackend for Backend {
    fn supports_search(&self) -> bool {
        true
    }

    fn has_any(&self) -> bool {
        self.has_any.load(Ordering::SeqCst)
    }

    fn request(
        &self,
        operation: &str,
        body: Value,
        _: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        let writes = matches!(asks, Asks::Writes(_));
        let asked = (operation.into(), body, writes);
        self.asked.lock().unwrap().push(asked);
        self.says.clone()
    }

    fn changes(&self, _: Duration) -> Result<ChatChanges, BackendFailure> {
        let changes = self.changes.lock().unwrap().take();
        changes.ok_or_else(|| failure("team_not_hosted"))
    }
}

fn vector() -> Value {
    let vector = include_str!("../../../dure-hub-protocol/testdata/personal-v1.json");
    serde_json::from_str(vector).unwrap()
}

fn serving(backend: &Arc<Backend>) -> TestHub {
    let backend = Arc::clone(backend);
    TestHub::start(move |services| services.serving_personal(backend))
}

#[test]
fn personal_pages_relay_optional_and_unknown_receipt_fields_unchanged() {
    for with in [
        json!({ "messages": [], "more": false }),
        json!({ "messages": [{ "seq": 1 }], "more": false,
            "receipts": [{ "seq": 1, "status": "newer-state", "future": true }],
            "futurePageField": { "value": 7 } }),
    ] {
        let said = json!({ "schemaVersion": 1, "answer": { "answer": "messages", "with": with } });
        let backend = Backend::saying(Ok(said.clone()));
        let hub = serving(&backend);
        let timeline =
            json!({ "read": "timeline", "conversation": "cnv-1", "range": "latest", "limit": 20 });
        assert_eq!(
            answered(&hub, query(BOX_ID), &timeline),
            HubPersonalAnswer::result(said)
        );
    }
}

fn watch() -> HubRequest {
    HubRequest::PersonalWatchV1 {
        box_id: BOX_ID.into(),
    }
}

/// What the hub answers `document`, sent after the greeting of `request`.
fn answered(hub: &TestHub, request: HubRequest, document: &Value) -> HubPersonalAnswer {
    let mut phone = hub.ask(request);
    let framed = frame::encode(document, MAX_PERSONAL_ANSWER_BYTES).unwrap();
    phone.write_all(&framed).unwrap();
    phone.flush().unwrap();
    read_answer(&mut phone).expect("an answer")
}

fn query(box_id: &str) -> HubRequest {
    HubRequest::PersonalQueryV1 {
        box_id: box_id.into(),
    }
}

fn command(box_id: &str) -> HubRequest {
    HubRequest::PersonalCommandV1 {
        box_id: box_id.into(),
    }
}

/// Each question and command reaches this box's backend as the operation the
/// desktop asks too, a command as a write, and the backend's document comes
/// back as it was.
#[test]
fn a_question_and_a_command_reach_the_backend_as_its_own_operations() {
    let said = json!({ "schemaVersion": 1, "refused": { "refused": "not_found" } });
    let backend = Backend::saying(Ok(said.clone()));
    let hub = serving(&backend);
    let after = json!({ "atMs": 5, "conversation": "cnv-1" });
    let list = json!({ "read": "recent", "kinds": ["dm"], "limit": 50, "after": after });
    let search = json!({ "read": "search", "text": "pool timeout", "kinds": ["dm"], "limit": 50 });
    let timeline = json!({ "read": "timeline", "conversation": "cnv-1", "range": { "before": 9 }, "limit": 20 });
    let post = json!({
        "do": "post", "conversation": "cnv-1", "body": "B, please.", "clientId": "c-1", "readThrough": 9,
    });
    let read = json!({ "do": "mark_read", "conversation": "cnv-1", "seq": 9 });
    let file = json!({ "conversation": "cnv-1", "seq": 9, "attachment": "att-1", "offset": 7, "limit": 5 });
    let begin = json!({
        "conversation": "cnv-1", "name": "plan.txt", "clientId": "c-1-f0", "bytes": 9, "sha256": "0f",
    });
    let part = json!({ "upload": "0f1e", "offset": 7, "data": "AAAA" });
    let named = json!({ "upload": "0f1e" });
    // As the phone names the step, or as the backend does.
    let step = |name: &str, of: &Value| {
        let mut document = of.clone();
        document["do"] = name.into();
        if !name.starts_with("upload_") {
            document["schemaVersion"] = 1.into();
        }
        document
    };
    let with = |name: &str, value: Value| {
        let mut document = file.clone();
        document[name] = value;
        document
    };
    let cases = [
        (
            query(BOX_ID),
            search.clone(),
            "team.personal_query",
            json!({ "schemaVersion": 1, "query": search }),
        ),
        (
            query(BOX_ID),
            list.clone(),
            "team.personal_query",
            json!({ "schemaVersion": 1, "query": list }),
        ),
        (
            query(BOX_ID),
            {
                let mut naming = timeline.clone();
                naming["reads"] = json!(["messages.replace.v1"]);
                naming
            },
            "team.personal_query",
            json!({
                "schemaVersion": 1, "query": timeline, "reads": ["messages.replace.v1"],
            }),
        ),
        (
            query(BOX_ID),
            timeline.clone(),
            "team.personal_query",
            json!({ "schemaVersion": 1, "query": timeline }),
        ),
        (
            query(BOX_ID),
            with("read", "file".into()),
            "team.personal_file",
            with("schemaVersion", 1.into()),
        ),
        (
            command(BOX_ID),
            json!({ "do": "open", "agentId": "agent-login" }),
            "team.personal_open",
            json!({ "schemaVersion": 1, "agentId": "agent-login" }),
        ),
        (
            command(BOX_ID),
            post.clone(),
            "team.personal_command",
            json!({ "schemaVersion": 1, "command": post }),
        ),
        (
            command(BOX_ID),
            read.clone(),
            "team.personal_command",
            json!({ "schemaVersion": 1, "command": read }),
        ),
        (
            command(BOX_ID),
            step("upload_begin", &begin),
            "team.personal_upload",
            step("begin", &begin),
        ),
        (
            command(BOX_ID),
            step("upload_part", &part),
            "team.personal_upload",
            step("part", &part),
        ),
        (
            command(BOX_ID),
            step("upload_end", &named),
            "team.personal_upload",
            step("end", &named),
        ),
        (
            command(BOX_ID),
            step("upload_cancel", &named),
            "team.personal_upload",
            step("cancel", &named),
        ),
    ];
    for (request, document, operation, body) in cases {
        let writes = matches!(request, HubRequest::PersonalCommandV1 { .. });
        let answer = answered(&hub, request, &document);
        assert_eq!(answer, HubPersonalAnswer::result(said.clone()));
        let asked = (operation.into(), body, writes);
        assert_eq!(backend.asked(), [asked], "{document}");
    }
}

/// A backend that keeps one file and gives it in pieces, as the real one does.
struct Keeps {
    file: Vec<u8>,
    /// What each request asked for: from where, and how much.
    asked: Mutex<Vec<(u64, u64)>>,
}

const PIECE: usize = 128 * 1024;

fn piece_of(file: &[u8], offset: u64, limit: usize) -> Value {
    let rest = &file[usize::try_from(offset).unwrap().min(file.len())..];
    let bytes = &rest[..rest.len().min(limit).min(PIECE)];
    json!({
        "schemaVersion": 1,
        "file": { "id": "att-1", "name": "plan.pdf", "bytes": file.len() },
        "data": STANDARD.encode(bytes),
        "more": bytes.len() < rest.len(),
    })
}

impl PersonalBackend for Keeps {
    fn has_any(&self) -> bool {
        true
    }

    fn request(
        &self,
        operation: &str,
        body: Value,
        _: Duration,
        _: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        assert_eq!(operation, "team.personal_file");
        let [offset, limit] = ["offset", "limit"].map(|name| body[name].as_u64().unwrap());
        self.asked.lock().unwrap().push((offset, limit));
        let limit = usize::try_from(limit).unwrap();
        Ok(piece_of(&self.file, offset, limit))
    }

    fn changes(&self, _: Duration) -> Result<ChatChanges, BackendFailure> {
        Err(failure("team_not_hosted"))
    }
}

/// One answer brings many of the backend's pieces, and never more than
/// [`MAX_FILE_PART_BYTES`], whatever a phone asks for. The answers together are
/// the file.
#[test]
fn a_file_comes_in_few_answers_of_many_pieces() {
    let most = MAX_FILE_PART_BYTES as usize;
    let file: Vec<u8> = (0..2 * most + 5).map(|at| (at % 251) as u8).collect();
    let backend = Arc::new(Keeps {
        file: file.clone(),
        asked: Mutex::default(),
    });
    let hub = {
        let backend = Arc::clone(&backend);
        TestHub::start(move |services| services.serving_personal(backend))
    };
    let mut came: Vec<u8> = Vec::new();
    for (bytes, more) in [(most, true), (most, true), (5, false)] {
        let part = json!({
            "read": "file", "conversation": "cnv-1", "seq": 9, "attachment": "att-1",
            "offset": came.len(), "limit": u32::MAX,
        });
        let PersonalOutcome::Result(answer) = answered(&hub, query(BOX_ID), &part).outcome else {
            panic!("no answer from {}", came.len());
        };
        let data = STANDARD.decode(answer["data"].as_str().unwrap()).unwrap();
        assert_eq!((data.len(), &answer["more"]), (bytes, &json!(more)));
        assert_eq!(answer["file"]["name"], "plan.pdf");
        came.extend(data);
    }
    assert!(came == file, "the answers are not the file");
    let asked = backend.asked.lock().unwrap();
    assert_eq!(asked.len(), 2 * most / PIECE + 1);
    assert!(asked.iter().all(|(_, limit)| *limit <= most as u64));
}

/// Where a piece is missing, refused or none of that file, the answer ends with
/// the bytes before it and says that more follow.
#[test]
fn a_file_ends_where_the_next_piece_does_not_follow() {
    let file = vec![7; 4 * PIECE];
    let changed = |name: &str, value: Value| {
        let mut piece = piece_of(&file, 2 * PIECE as u64, PIECE);
        piece[name] = value;
        Ok(piece)
    };
    let too_much = STANDARD.encode(vec![7; 3 * PIECE]);
    for third in [
        Err(failure("backend_request_deadline_exceeded")),
        Ok(json!({ "schemaVersion": 1, "refused": { "refused": "not_found" } })),
        changed("file", json!({ "id": "att-2" })),
        changed("data", "not base64".into()),
        changed("data", "".into()),
        changed("data", too_much.into()),
    ] {
        let mut asked = Vec::new();
        let answer = joined(0, 4 * PIECE as u32, |offset, limit| {
            asked.push(offset);
            match asked.len() {
                3 => third.clone(),
                _ => Ok(piece_of(&file, offset, limit)),
            }
        })
        .unwrap();
        let data = STANDARD.decode(answer["data"].as_str().unwrap()).unwrap();
        assert_eq!(data.len(), 2 * PIECE, "{third:?}");
        assert_eq!(answer["more"], true, "{third:?}");
        assert_eq!(asked, [0, PIECE as u64, 2 * PIECE as u64], "{third:?}");
    }
}

/// A refusal of the file is the phone's answer as the backend wrote it.
#[test]
fn a_refused_file_is_answered_with_the_refusal() {
    let refusal =
        json!({ "schemaVersion": 1, "refused": { "refused": "not_found" }, "more": true });
    let mut asked = 0;
    let answer = joined(0, 9, |_, _| {
        asked += 1;
        Ok(refusal.clone())
    });
    assert_eq!((answer.unwrap(), asked), (refusal, 1));
    let failed = joined(0, 9, |_, _| Err(failure("team_not_hosted")));
    assert_eq!(failed.unwrap_err().code, "team_not_hosted");
}

/// What a phone may not ask reaches nobody: not what the wire refuses, not a
/// command sent as a question, not a box that isn't this one, which no app is
/// there to ask for.
#[test]
fn what_a_phone_may_not_ask_never_reaches_the_backend() {
    let backend = Backend::saying(Ok(Value::Null));
    let hub = serving(&backend);
    let vector = vector();
    let invalid = HubPersonalAnswer::failed(PersonalFailure::InvalidRequest);
    let each = |name: &str| vector[name].as_array().unwrap().clone();
    let questions = [each("refused_queries"), each("commands")].concat();
    for document in questions {
        let answer = answered(&hub, query(BOX_ID), &document);
        assert_eq!(answer, invalid, "{document}");
    }
    let commands = [each("refused_commands"), each("queries")].concat();
    for document in commands {
        let answer = answered(&hub, command(BOX_ID), &document);
        assert_eq!(answer, invalid, "{document}");
    }
    let elsewhere = answered(&hub, query("elsewhere"), &vector["queries"][0]);
    assert_eq!(
        elsewhere,
        HubPersonalAnswer::failed(PersonalFailure::RemoteUnsupported)
    );
    assert_eq!(backend.asked(), []);
}

/// A box whose messages nobody serves is told apart from a question nobody
/// understands.
#[test]
fn a_box_whose_messages_are_not_served_says_so() {
    let refused = HubPersonalAnswer::failed(PersonalFailure::RemoteUnsupported);
    let list = PersonalQuery::Recent {
        kinds: vec![PersonalKind::Dm],
        limit: 50,
        after: None,
    };
    let read = PersonalCommand::MarkRead {
        conversation: "cnv-1".into(),
        seq: 9,
    };
    let always = PhonePermission::always();
    let none = || Err(PersonalFailure::RemoteUnsupported);
    assert_eq!(answer_query(none(), Ok(list)), refused);
    assert_eq!(answer_command(none(), Ok(read), &always), refused);
    let mut told = Vec::new();
    serve_watch(&mut told, None, none(), WATCH_PACE);
    assert_eq!(
        read_watch_event(&mut told.as_slice()).unwrap(),
        HubPersonalWatchEvent::refused(PersonalFailure::RemoteUnsupported)
    );
}

/// A phone words each failure itself, and gets the backend's sentence never.
#[test]
fn a_failure_of_the_backend_is_told_by_its_reason() {
    for (code, reason) in [
        ("team_request_invalid", PersonalFailure::InvalidRequest),
        ("team_agent_unknown", PersonalFailure::AgentUnknown),
        ("remote_unsupported", PersonalFailure::RemoteUnsupported),
        ("team_not_hosted", PersonalFailure::Unavailable),
        (
            "backend_request_deadline_exceeded",
            PersonalFailure::Unavailable,
        ),
    ] {
        let hub = serving(&Backend::saying(Err(failure(code))));
        let open = json!({ "do": "open", "agentId": "agent-login" });
        let answer = answered(&hub, command(BOX_ID), &open);
        assert_eq!(answer.outcome, PersonalOutcome::Failed(reason), "{code}");
    }
}

/// What the hub's catalog says of the messages.
fn offered(hub: &TestHub) -> Option<HubPersonal> {
    let catalog = catalog::read(&mut hub.ask(HubRequest::Catalog));
    catalog.unwrap().personal
}

/// This fixture installs the personal backend without the control plane's
/// screen link. Its catalog should make the same offer from the start.
#[test]
fn messages_are_offered_before_and_after_the_first_conversation() {
    let backend = Backend::saying(Ok(Value::Null));
    let hub = serving(&backend);
    backend.has_any.store(false, Ordering::SeqCst);
    assert_eq!(offered(&hub), Some(HubPersonal::SERVED));
    assert!(!backend.has_any());
    backend.has_any.store(true, Ordering::SeqCst);
    assert_eq!(offered(&hub), Some(HubPersonal::SERVED));
    assert_eq!(backend.asked(), [], "a catalog asks for no message");
}

#[test]
fn only_open_can_start_the_first_conversation() {
    let opened = json!({ "schemaVersion": 1, "conversation": "cnv-0b", "principal": "prn-1" });
    let backend = Backend::saying(Ok(opened.clone()));
    backend.has_any.store(false, Ordering::SeqCst);
    let hub = serving(&backend);
    for document in vector()["commands"].as_array().unwrap() {
        if document["do"] != "open" {
            assert_eq!(
                answered(&hub, command(BOX_ID), document),
                HubPersonalAnswer::failed(PersonalFailure::RemoteUnsupported),
                "{document}"
            );
        }
    }
    assert_eq!(backend.asked(), []);
    let open = json!({ "do": "open", "agentId": "agent-login" });
    assert_eq!(
        answered(&hub, command("elsewhere"), &open),
        HubPersonalAnswer::failed(PersonalFailure::RemoteUnsupported)
    );
    assert_eq!(
        answered(&hub, command(BOX_ID), &open),
        HubPersonalAnswer::result(opened)
    );
    assert_eq!(
        backend.asked(),
        [(
            "team.personal_open".into(),
            json!({ "schemaVersion": 1, "agentId": "agent-login" }),
            true
        )]
    );
}

#[test]
fn a_bad_open_stops_at_the_hub_and_an_unknown_agent_is_refused_by_the_backend() {
    let backend = Backend::saying(Err(failure("team_agent_unknown")));
    backend.has_any.store(false, Ordering::SeqCst);
    let hub = serving(&backend);
    let bad = json!({ "do": "open", "agentId": "agent-login", "managers": [] });
    assert!(matches!(
        answered(&hub, command(BOX_ID), &bad).outcome,
        PersonalOutcome::Failed(_)
    ));
    assert_eq!(backend.asked(), []);
    let unknown = json!({ "do": "open", "agentId": "unknown" });
    assert_eq!(
        answered(&hub, command(BOX_ID), &unknown).outcome,
        PersonalOutcome::Failed(PersonalFailure::AgentUnknown)
    );
    assert!(!backend.has_any());
}

/// A question would make the backend a place to keep messages in, so one that
/// keeps none yet is not asked.
#[test]
fn a_backend_that_keeps_nothing_yet_is_not_asked() {
    let backend = Backend::saying(Ok(Value::Null));
    let hub = serving(&backend);
    backend.has_any.store(false, Ordering::SeqCst);
    let none = PersonalFailure::RemoteUnsupported;
    for document in vector()["queries"].as_array().unwrap() {
        let answer = answered(&hub, query(BOX_ID), document);
        assert_eq!(answer, HubPersonalAnswer::failed(none));
    }
    let mut phone = hub.ask(watch());
    assert_eq!(
        read_watch_event(&mut phone),
        Ok(HubPersonalWatchEvent::refused(none))
    );
    assert!(read_watch_event(&mut phone).is_err());
    assert!(!backend.has_any());
    assert_eq!(backend.asked(), []);
}

/// A hub that keeps no messages says nothing of them, and answers each kind as
/// one that predates it.
#[test]
fn a_hub_without_the_messages_answers_as_an_older_one() {
    let without = TestHub::start(|services| services);
    assert_eq!(offered(&without), None);
    let box_id = BOX_ID.to_string();
    for request in [
        query(BOX_ID),
        command(BOX_ID),
        HubRequest::PersonalWatchV1 { box_id },
    ] {
        let mut rest = Vec::new();
        let ended = without.ask(request.clone()).read_to_end(&mut rest);
        assert!(rest.is_empty(), "{request:?}");
        let kind = ended.err().map(|error| error.kind());
        let open = matches!(kind, Some(ErrorKind::WouldBlock | ErrorKind::TimedOut));
        assert!(!open, "{request:?}: the hub kept the connection");
    }
}

/// A watch says that something was said and ends with what it follows. One that
/// can't follow says why.
#[test]
fn a_watch_tells_of_each_change_and_never_of_its_words() {
    let (says, changes) = sync_channel(8);
    let hub = serving(&Backend::changing(ChatChanges::new(changes, ())));
    let mut phone = hub.ask(watch());
    let mut next = || read_watch_event(&mut phone).map(|event| event.signal);
    assert_eq!(next(), Ok(WatchSignal::Watching));
    says.send(json!({ "kind": "event", "text": "Which one?" }))
        .unwrap();
    assert_eq!(next(), Ok(WatchSignal::Changed));
    drop(says);
    assert!(next().is_err(), "it ended");

    let hub = serving(&Backend::saying(Ok(Value::Null)));
    assert_eq!(
        read_watch_event(&mut hub.ask(watch())),
        Ok(HubPersonalWatchEvent::refused(PersonalFailure::Unavailable))
    );
}

/// Whoever stops the hub waits for every thread that serves a phone. A watch
/// with nothing to tell sleeps for seconds, and is let go at once all the same.
#[test]
fn a_quiet_watch_is_let_go_as_the_hub_stops() {
    /// A subscription: the changes end once it is let go.
    struct Follows {
        _says: SyncSender<Value>,
    }
    let (says, changes) = sync_channel(1);
    let changes = ChatChanges::new(changes, Follows { _says: says });
    let hub = serving(&Backend::changing(changes));
    let mut phone = hub.ask(watch());
    let first = read_watch_event(&mut phone).unwrap();
    assert_eq!(first.signal, WatchSignal::Watching);

    let connections = hub.connections();
    connections.close_all();
    let until = Instant::now() + WatchPace::QUIET / 2;
    while connections.len() > 0 {
        assert!(Instant::now() < until, "its thread sleeps on");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A backend that takes an upload's pieces, until it answers one with `stops`.
struct Takes {
    pieces: Mutex<Vec<(u64, Vec<u8>)>>,
    stops: Option<(usize, Result<Value, BackendFailure>)>,
}

impl Takes {
    /// What a phone is answered to a part of `bytes` from `offset`, and the
    /// pieces that came.
    fn part(
        stops: Option<(usize, Result<Value, BackendFailure>)>,
        offset: u64,
        data: String,
    ) -> (PersonalOutcome, Vec<(u64, Vec<u8>)>) {
        let backend = Self {
            pieces: Mutex::default(),
            stops,
        };
        let part = PersonalCommand::UploadPart {
            upload: "0f1e".into(),
            offset,
            data,
        };
        let permission = PhonePermission::always();
        let answer = answer_command(Ok(&backend), Ok(part), &permission);
        (answer.outcome, backend.pieces.into_inner().unwrap())
    }
}

impl PersonalBackend for Takes {
    fn has_any(&self) -> bool {
        true
    }

    fn request(
        &self,
        operation: &str,
        body: Value,
        _: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        assert_eq!(operation, "team.personal_upload");
        assert!(matches!(asks, Asks::Writes(_)));
        let (offset, bytes) = (body["offset"].as_u64().unwrap(), bytes_of(&body).unwrap());
        let received = offset + bytes.len() as u64;
        let mut pieces = self.pieces.lock().unwrap();
        pieces.push((offset, bytes));
        match &self.stops {
            Some((at, answer)) if *at == pieces.len() => answer.clone(),
            _ => Ok(json!({ "schemaVersion": 1, "received": received })),
        }
    }

    fn changes(&self, _: Duration) -> Result<ChatChanges, BackendFailure> {
        Err(failure("team_not_hosted"))
    }
}

/// A phone's long part reaches the backend whole and in order, as many bytes at
/// a time as it takes. The phone hears how many came in all.
#[test]
fn a_long_part_reaches_the_backend_in_its_pieces() {
    let long: Vec<u8> = (0..8 * PIECE + 5).map(|at| (at % 251) as u8).collect();
    let from = 3 * 1024 * 1024;
    let (answer, pieces) = Takes::part(None, from, STANDARD.encode(&long));
    let there = from + long.len() as u64;
    let said = json!({ "schemaVersion": 1, "received": there });
    assert_eq!(answer, PersonalOutcome::Result(said));
    let places: Vec<u64> = pieces.iter().map(|(at, _)| at - from).collect();
    assert_eq!(
        places,
        (0..9).map(|at| at * PIECE as u64).collect::<Vec<_>>()
    );
    assert_eq!(
        pieces
            .into_iter()
            .flat_map(|(_, piece)| piece)
            .collect::<Vec<_>>(),
        long
    );
}

/// The first piece that is not taken ends the part, and the phone hears why as
/// the backend said it. An upload the backend no longer knows has a name of its
/// own, since the phone begins that one again.
#[test]
fn a_part_ends_with_the_piece_that_is_not_taken() {
    let long = || STANDARD.encode(vec![7; 8 * PIECE]);
    let refused = json!({ "schemaVersion": 1, "refused": { "refused": "denied" } });
    for (stop, told) in [
        (Ok(refused.clone()), PersonalOutcome::Result(refused)),
        (
            Err(failure("team_upload_lost")),
            PersonalOutcome::Failed(PersonalFailure::UploadLost),
        ),
        (
            Err(failure("team_upload_busy")),
            PersonalOutcome::Failed(PersonalFailure::Unavailable),
        ),
    ] {
        let (answer, pieces) = Takes::part(Some((3, stop)), 0, long());
        assert_eq!((answer, pieces.len()), (told, 3));
    }
    let (answer, pieces) = Takes::part(None, 0, "not base64".into());
    let invalid = PersonalOutcome::Failed(PersonalFailure::InvalidRequest);
    assert_eq!((answer, pieces.len()), (invalid, 0));
}

#[test]
fn a_private_work_post_returns_only_the_kinds_to_the_phone() {
    let mut error = failure("cloud_task_private");
    error.private_kinds = Some(vec!["email".into()]);
    let backend = Backend::saying(Err(error));
    let hub = serving(&backend);
    let post = json!({"do":"post","conversation":"cnv-1","body":"madeupmarker@fictionalmail.dev","clientId":"c-1","readThrough":9});
    let result = answered(&hub, command(BOX_ID), &post);
    assert_eq!(
        result.outcome,
        PersonalOutcome::Failed(PersonalFailure::InvalidRequest)
    );
    let raw = serde_json::to_value(result).unwrap();
    assert_eq!(raw["private_kinds"], json!(["email"]));
    assert!(!raw.to_string().contains("madeupmarker"));
}
