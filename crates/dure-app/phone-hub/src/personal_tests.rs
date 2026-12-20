//! What a phone asks of its computer's agents' messages, through the real
//! listener, and what of it reaches the backend.

use super::*;
use crate::test_hub::{BOX_ID, TestHub};
use dure_hub_protocol::catalog;
use dure_hub_protocol::frame;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::personal::{
    HubPersonal, MAX_PERSONAL_ANSWER_BYTES, PersonalOutcome, read_answer, read_watch_event,
};
use dure_hub_protocol::watch::WatchSignal;
use std::io::{Read as _, Write as _};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};

/// The backend: it keeps what it was asked and answers with `says`.
struct Backend {
    asked: Mutex<Vec<(String, Value, bool)>>,
    says: Result<Value, BackendFailure>,
    changes: Mutex<Option<Receiver<Value>>>,
}

impl Backend {
    fn saying(says: Result<Value, BackendFailure>) -> Arc<Self> {
        Arc::new(Self {
            asked: Mutex::default(),
            says,
            changes: Mutex::default(),
        })
    }

    /// One whose conversations change as the sender says.
    fn changing() -> (SyncSender<Value>, Arc<Self>) {
        let (sender, receiver) = sync_channel(8);
        let backend = Self::saying(Ok(Value::Null));
        *backend.changes.lock().unwrap() = Some(receiver);
        (sender, backend)
    }

    /// The operation, its body and whether it writes, of each request since
    /// the last look.
    fn asked(&self) -> Vec<(String, Value, bool)> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

fn failure(code: &str) -> BackendFailure {
    BackendFailure {
        code: code.into(),
        message: "a sentence the phone never sees".into(),
    }
}

impl PersonalBackend for Backend {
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
        changes
            .map(|changes| ChatChanges::new(changes, ()))
            .ok_or_else(|| failure("team_not_hosted"))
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
    let timeline = json!({ "read": "timeline", "conversation": "cnv-1", "range": { "before": 9 }, "limit": 20 });
    let post = json!({
        "do": "post", "conversation": "cnv-1", "body": "B, please.", "clientId": "c-1", "readThrough": 9,
    });
    let read = json!({ "do": "mark_read", "conversation": "cnv-1", "seq": 9 });
    let cases = [
        (
            query(BOX_ID),
            json!({ "read": "direct", "limit": 50 }),
            "team.personal_direct",
            json!({ "schemaVersion": 1, "limit": 50 }),
        ),
        (
            query(BOX_ID),
            json!({ "read": "direct", "limit": 50, "after": after }),
            "team.personal_direct",
            json!({ "schemaVersion": 1, "limit": 50, "after": after }),
        ),
        (
            query(BOX_ID),
            timeline.clone(),
            "team.personal_query",
            json!({ "schemaVersion": 1, "query": timeline }),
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
    ];
    for (request, document, operation, body) in cases {
        let writes = matches!(request, HubRequest::PersonalCommandV1 { .. });
        let answer = answered(&hub, request, &document);
        assert_eq!(answer, HubPersonalAnswer::result(said.clone()));
        let asked = (operation.into(), body, writes);
        assert_eq!(backend.asked(), [asked], "{document}");
    }
}

/// What a phone may not ask reaches nobody: not what the wire refuses, not a
/// command sent as a question, not a box that isn't this one.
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
    assert_eq!(elsewhere, invalid);
    assert_eq!(backend.asked(), []);
}

/// An agent on a server is told apart from a question nobody understands.
#[test]
fn a_server_s_agents_are_not_served_yet() {
    let backend = Backend::saying(Ok(Value::Null));
    let refused = HubPersonalAnswer::failed(PersonalFailure::RemoteUnsupported);
    let list = PersonalQuery::Direct {
        after: None,
        limit: 50,
    };
    let read = PersonalCommand::MarkRead {
        conversation: "cnv-1".into(),
        seq: 9,
    };
    let always = PhonePermission::always();
    let remote = BoxRoute::Remote;
    assert_eq!(answer_query(&*backend, remote, Ok(list)), refused);
    let answer = answer_command(&*backend, remote, Ok(read), &always);
    assert_eq!(answer, refused);
    assert_eq!(backend.asked(), []);
    let mut told = Vec::new();
    serve_watch(&mut told, &*backend, remote, WATCH_PACE);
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

/// The catalog says where the messages are kept. A hub that keeps none says
/// nothing of them, and answers each kind as one that predates it.
#[test]
fn a_hub_without_the_messages_answers_as_an_older_one() {
    let offered = |hub: &TestHub| {
        catalog::read(&mut hub.ask(HubRequest::Catalog))
            .unwrap()
            .personal
    };
    let kept = serving(&Backend::saying(Ok(Value::Null)));
    assert_eq!(offered(&kept), Some(HubPersonal::SERVED));

    let without = TestHub::start(|services| services);
    assert_eq!(offered(&without), None);
    let box_id = BOX_ID.to_string();
    for request in [
        query(BOX_ID),
        command(BOX_ID),
        HubRequest::PersonalWatchV1 { box_id },
    ] {
        let mut rest = Vec::new();
        let _ = without.ask(request.clone()).read_to_end(&mut rest);
        assert!(rest.is_empty(), "{request:?}");
    }
}

/// A watch says that something was said and ends with what it follows. One that
/// can't follow says why.
#[test]
fn a_watch_tells_of_each_change_and_never_of_its_words() {
    let watch = || HubRequest::PersonalWatchV1 {
        box_id: BOX_ID.into(),
    };
    let (says, backend) = Backend::changing();
    let hub = serving(&backend);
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
