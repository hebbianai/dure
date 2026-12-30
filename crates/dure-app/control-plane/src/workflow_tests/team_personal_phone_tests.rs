//! What this backend's agents say to the person, as the person's phones read
//! and answer it (#2824).

use super::team_personal_files_tests::{PLAN, direct_with, upload};
use super::team_personal_tests::{add, command, latest, notes, post, query};
use super::*;
use crate::phone_hub::test_support::{Phone, held, offers_personal, personal_phones};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::personal::{
    self, HubPersonalWatchEvent, PersonalAnswerValue, PersonalAnswers, PersonalCommand,
    PersonalFailure, PersonalOutcome, PersonalQuery,
};
use dure_hub_protocol::watch::{Change, Changes as _};
use dure_phone_hub::agent_chat::BackendFailure;
use dure_phone_hub::host::THIS_BOX_ID;
use dure_phone_hub::permission::{Asks, PhonePermission};
use dure_phone_hub::personal::{PersonalBackend, answer_command, answer_query};
use dure_team::ask::{AskField, AskOption, AskResponse, Question};
use dure_team::host::{Command, Query};
use dure_team::id::{AttachmentId, ResourceId};
use sha2::{Digest, Sha256};

const AGENT: &str = "agent-login";
const SOON: Duration = Duration::from_secs(10);

/// The backend, hosting, with one agent in a conversation with its person.
struct Backend {
    _root: TempDir,
    state: Arc<ServiceState>,
    phones: Arc<dyn PersonalBackend>,
    conversation: ResourceId,
}

async fn backend() -> Backend {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let hosted = state.phone_hub.host(Arc::downgrade(&state)).await;
    hosted.unwrap();
    known_agent(&state, AGENT, "project-one").await;
    let conversation = notes(&state).await;
    add(&state, AGENT, &conversation).await;
    Backend {
        phones: Arc::new(personal_phones(&state).await),
        _root: root,
        state,
        conversation,
    }
}

impl Backend {
    /// The person's file in their conversation: its id, and the message that
    /// carries it.
    async fn sent_file(&self, name: &str, bytes: &[u8]) -> (AttachmentId, u64) {
        let conversation = &self.conversation;
        let file = upload(&self.state, None, Some(conversation), name, bytes).await;
        let mut said = post(conversation, "the file", &format!("c-{name}"));
        if let Command::Post { attachments, .. } = &mut said {
            attachments.push(file.clone());
        }
        let posted = command(&self.state, None, &said).await.unwrap();
        (file, posted["reply"]["seq"].as_u64().unwrap())
    }

    /// What a phone is answered: one that writes while `permission` holds, or
    /// one that only reads.
    async fn ask(
        &self,
        operation: &'static str,
        body: Value,
        permission: Option<PhonePermission>,
    ) -> Result<Value, BackendFailure> {
        let phones = Arc::clone(&self.phones);
        let asking = move || {
            let asks = permission.as_ref().map_or(Asks::Reads, Asks::Writes);
            phones.request(operation, body, SOON, asks)
        };
        tokio::task::spawn_blocking(asking).await.unwrap()
    }

    async fn read(&self) -> Result<Value, BackendFailure> {
        self.read_in(&self.conversation).await
    }

    async fn read_in(&self, conversation: &ResourceId) -> Result<Value, BackendFailure> {
        let query = json!({ "schemaVersion": 1, "query": latest(conversation) });
        self.ask("team.personal_query", query, None).await
    }

    async fn write(
        &self,
        command: &Command,
        permission: PhonePermission,
    ) -> Result<Value, BackendFailure> {
        let command = json!({ "schemaVersion": 1, "command": command });
        self.ask("team.personal_command", command, Some(permission))
            .await
    }

    /// The agent's message: its number.
    async fn agent_says(&self, text: &str, id: &str) -> u64 {
        let said = command(
            &self.state,
            Some(AGENT),
            &post(&self.conversation, text, id),
        )
        .await;
        let reply = &said.unwrap()["reply"];
        assert_eq!(reply["reply"], "posted");
        reply["seq"].as_u64().expect("its number")
    }

    /// The agent's question in its direct conversation `direct` with the
    /// person, answered with `response`: its number.
    async fn agent_asks(
        &self,
        direct: &ResourceId,
        text: &str,
        id: &str,
        response: AskResponse,
    ) -> u64 {
        let mut asking = post(direct, text, id);
        if let Command::Post { ask, .. } = &mut asking {
            *ask = Some(Box::new(Question {
                response: Some(response),
                ..Question::default()
            }));
        }
        let said = command(&self.state, Some(AGENT), &asking).await;
        let reply = &said.unwrap()["reply"];
        assert_eq!(reply["reply"], "posted", "{reply}");
        reply["seq"].as_u64().expect("its number")
    }

    /// What the hub answers a phone's command, as the person.
    async fn through_hub(&self, command: PersonalCommand) -> Value {
        let phones = Arc::clone(&self.phones);
        let answered = tokio::task::spawn_blocking(move || {
            answer_command(Ok(&*phones), Ok(command), &PhonePermission::always())
        });
        let PersonalOutcome::Result(result) = answered.await.unwrap().outcome else {
            panic!("no answer");
        };
        result
    }

    fn read_through(&self, seq: u64) -> Command {
        Command::MarkRead {
            conversation: self.conversation.clone(),
            seq,
        }
    }
}

/// A or B, as the vectors' answers choose.
fn choice() -> AskResponse {
    let option = |id: &str, label: &str| AskOption {
        id: id.into(),
        label: label.into(),
        description_markdown: None,
    };
    AskResponse::Select {
        options: vec![option("o1", "A"), option("o2", "B")],
        min_selections: 1,
        max_selections: 1,
    }
}

/// The branch, as the vectors' answers fill it in.
fn form() -> AskResponse {
    AskResponse::Fields {
        fields: vec![AskField {
            id: "branch".into(),
            label: "Which branch?".into(),
            value: None,
        }],
    }
}

/// Two answers to one question, as a double tap or two phones send them:
/// the same one again posts once, and another is told the question was
/// answered, through the hub. The question keeps the first answer.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_second_answer_to_a_question_hears_that_it_was_answered() {
    let backend = backend().await;
    let direct = direct_with(&backend.state, AGENT).await;
    let asked = backend
        .agent_asks(&direct, "A or B?", "c-ask-1", choice())
        .await;
    let answer = |id: &str, option: &str| PersonalCommand::Post {
        conversation: direct.as_str().to_owned(),
        body: String::new(),
        client_id: id.into(),
        read_through: None,
        attachments: Vec::new(),
        answers: Some(PersonalAnswers {
            seq: asked,
            value: Some(PersonalAnswerValue::Select {
                option_ids: vec![option.into()],
            }),
        }),
    };
    let first = backend.through_hub(answer("c-phone-1", "o2")).await;
    assert_eq!(first["reply"]["reply"], "posted", "{first}");
    let settled_by = first["reply"]["seq"].as_u64().expect("its number");
    let again = backend.through_hub(answer("c-phone-1", "o2")).await;
    assert_eq!(again["reply"]["seq"].as_u64(), Some(settled_by), "{again}");
    let other = backend.through_hub(answer("c-phone-2", "o1")).await;
    let settled = json!({ "refused": "invalid_answer", "why": "settled" });
    assert_eq!(other["refused"], settled, "{other}");

    let read = backend.read_in(&direct).await.unwrap();
    let messages = read["answer"]["with"]["messages"].as_array().unwrap();
    let question = messages.iter().find(|it| it["seq"] == asked).unwrap();
    assert_eq!(question["ask"]["state"], "answered", "{question}");
    assert_eq!(question["ask"]["settledBy"], settled_by, "{question}");
    let answers = messages.iter().filter(|it| it.get("answers").is_some());
    assert_eq!(answers.count(), 1, "{read}");
}

/// A phone replies in words to the older of two agent messages: the backend
/// keeps the sequence reference, desktop reads it back, and retrying with the
/// same `client_id` posts once without a duplicate (#4837).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_replies_to_an_earlier_message_and_retries_without_duplicate() {
    let backend = backend().await;
    let direct = direct_with(&backend.state, AGENT).await;
    let first_msg = command(
        &backend.state,
        Some(AGENT),
        &post(
            &direct,
            "First update: database migration is ready.",
            "c-agent-1",
        ),
    )
    .await
    .unwrap();
    let first_seq = first_msg["reply"]["seq"].as_u64().expect("first seq");
    let second_msg = command(
        &backend.state,
        Some(AGENT),
        &post(&direct, "Second update: lint passed.", "c-agent-2"),
    )
    .await
    .unwrap();
    let second_seq = second_msg["reply"]["seq"].as_u64().expect("second seq");
    let reply = PersonalCommand::Post {
        conversation: direct.as_str().to_owned(),
        body: "Ship that one.".into(),
        client_id: "c-phone-reply-1".into(),
        read_through: Some(second_seq),
        attachments: Vec::new(),
        answers: Some(PersonalAnswers {
            seq: first_seq,
            value: None,
        }),
    };
    let first = backend.through_hub(reply.clone()).await;
    assert_eq!(first["reply"]["reply"], "posted", "{first}");
    let seq = first["reply"]["seq"].as_u64().expect("its number");
    // A lost response retried with the same client_id posts once.
    let again = backend.through_hub(reply).await;
    assert_eq!(again["reply"]["seq"].as_u64(), Some(seq), "{again}");

    let desktop = query(&backend.state, None, &latest(&direct)).await.unwrap();
    let messages = desktop["answer"]["with"]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 3, "{desktop}");
    assert_eq!(messages[2]["body"], "Ship that one.");
    assert_eq!(messages[2]["answers"], json!({ "seq": first_seq }));
}

/// A phone reads what the desktop reads, and answers as the person. The same
/// answer sent again is kept once, and a phone that was removed writes nothing.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_reads_and_answers_as_the_person() {
    let backend = backend().await;
    backend.agent_says("Which one, A or B?", "c-agent-1").await;
    let answer = post(&backend.conversation, "B, please.", "c-phone-1");
    for _ in 0..2 {
        let kept = backend.write(&answer, PhonePermission::always()).await;
        assert_eq!(kept.unwrap()["reply"]["reply"], "posted");
    }
    let late = post(&backend.conversation, "A, then.", "c-phone-2");
    let removed = PhonePermission::told_by(|| false);
    let refused = backend.write(&late, removed).await.unwrap_err();
    assert_eq!(refused.code, "phone_not_paired");

    let read = backend.read().await.unwrap();
    let desktop = query(&backend.state, None, &latest(&backend.conversation)).await;
    assert_eq!(read, desktop.unwrap());
    let messages = read["answer"]["with"]["messages"].as_array().unwrap();
    let said: Vec<_> = messages.iter().map(|message| &message["body"]).collect();
    assert_eq!(said, ["Which one, A or B?", "B, please."], "{read}");
    let status = json!({ "schemaVersion": 1 });
    let status = crate::phone_hub::personal_ops::dispatch(&backend.state, "team.status", &status);
    let personal = status.await.unwrap()["personal"].clone();
    assert_eq!(messages[1]["author"], personal["person"], "{read}");
    // A phone is offered the messages where the status says they are kept and listed.
    let features = personal["features"].as_array().unwrap();
    let kept = ["kept_notices.v1", "conversations.recent.v1"]
        .iter()
        .all(|name| features.contains(&json!(name)));
    assert_eq!(offers_personal(), kept, "{features:?}");
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn phone_hub_search_finds_an_older_direct_reply_and_excludes_channels() {
    let backend = backend().await;
    assert!(backend.phones.supports_search());
    let direct = direct_with(&backend.state, AGENT).await;
    backend.agent_says("pool timeout", "c-channel").await;
    for (text, id) in [("Fix the pool timeout", "c-old"), ("Done", "c-new")] {
        let sent = command(&backend.state, Some(AGENT), &post(&direct, text, id))
            .await
            .unwrap();
        assert_eq!(sent["reply"]["reply"], "posted");
    }
    let phones = backend.phones;
    let answer = tokio::task::spawn_blocking(move || {
        let query =
            json!({ "read": "search", "text": "POOL timeout", "kinds": ["dm"], "limit": 50 });
        answer_query(Ok(&*phones), Ok(serde_json::from_value(query).unwrap()))
    })
    .await
    .unwrap();
    let PersonalOutcome::Result(result) = answer.outcome else {
        panic!("search failed");
    };
    let hits = result["answer"]["with"]["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["conversation"], json!(direct));
    assert_eq!(hits[0]["body"], "Fix the pool timeout");
    assert_eq!(hits[0]["seq"], 1);
}

/// The phone's second frame, after its greeting on the real relay.
pub(super) async fn personal_request(phone: &Phone, document: Value) -> PersonalOutcome {
    use std::io::Write as _;

    let phone = phone.clone();
    tokio::task::spawn_blocking(move || {
        let box_id = THIS_BOX_ID.into();
        let request = if document.get("read").is_some() {
            HubRequest::PersonalQueryV1 { box_id }
        } else {
            HubRequest::PersonalCommandV1 { box_id }
        };
        let mut stream = phone.connect(request);
        let frame =
            dure_hub_protocol::frame::encode(&document, personal::MAX_PERSONAL_ANSWER_BYTES)
                .unwrap();
        stream.write_all(&frame).unwrap();
        stream.flush().unwrap();
        personal::read_answer(&mut stream).unwrap().outcome
    })
    .await
    .unwrap()
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn two_phones_open_one_first_conversation_and_send_the_first_message() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (state, phone) = super::phone_hub_chat_tests::hosted(state).await;
    let other = Phone::pair_named(&state.phone_hub, "other").await;
    known_agent(&state, AGENT, "project-one").await;
    let phones = personal_phones(&state).await;
    let empty = || {
        assert!(!phones.has_any());
        assert!(!state.home.join("team").join("personal").exists());
    };
    let recent = json!({ "read": "recent", "kinds": ["dm"], "limit": 50 });
    let none = PersonalFailure::RemoteUnsupported;
    for _ in 0..2 {
        assert!(phone.catalog().await.personal.is_some());
        assert_eq!(
            personal_request(&phone, recent.clone()).await,
            PersonalOutcome::Failed(none)
        );
        let watch = HubRequest::PersonalWatchV1 {
            box_id: THIS_BOX_ID.into(),
        };
        assert_eq!(
            phone.ask::<HubPersonalWatchEvent>(watch).await,
            HubPersonalWatchEvent::refused(none)
        );
        empty();
    }
    let open = json!({ "do": "open", "agentId": AGENT });
    state.phone_hub.permit_nothing(true).await;
    assert_eq!(
        personal_request(&phone, open.clone()).await,
        PersonalOutcome::Failed(PersonalFailure::Unavailable)
    );
    state.phone_hub.permit_nothing(false).await;
    empty();
    let bad = personal_request(&phone, json!({ "do": "open" })).await;
    assert!(matches!(bad, PersonalOutcome::Failed(_)));
    let unknown = personal_request(&phone, json!({ "do": "open", "agentId": "unknown" })).await;
    assert_eq!(
        unknown,
        PersonalOutcome::Failed(PersonalFailure::AgentUnknown)
    );
    empty();

    let (first, second) = tokio::join!(
        personal_request(&phone, open.clone()),
        personal_request(&other, open.clone())
    );
    let result = |outcome| match outcome {
        PersonalOutcome::Result(value) => value,
        why => panic!("{why:?}"),
    };
    let opened = result(first);
    assert_eq!(result(second), opened);
    assert_eq!(result(personal_request(&phone, open).await), opened);
    assert!(phones.has_any());
    assert_eq!(
        crate::team::TeamHome::personal_in(&state.home)
            .kept()
            .unwrap()
            .len(),
        1
    );
    let conversation = opened["conversation"].as_str().unwrap();
    let all = query(
        &state,
        None,
        &Query::Conversations {
            after: None,
            limit: 10,
        },
    )
    .await
    .unwrap();
    let items = all["answer"]["with"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["conversation"]["id"], conversation);
    // The phone has to open the composer before this conversation is listed.
    let before = result(personal_request(&phone, recent.clone()).await);
    assert_eq!(before["answer"]["with"]["items"], json!([]));

    let send = async |command| result(personal_request(&phone, command).await);
    let begun = send(json!({
        "do": "upload_begin", "conversation": conversation, "name": "plan.png",
        "clientId": "c-first-f0", "bytes": PLAN.len(), "sha256": format!("{:x}", Sha256::digest(PLAN)),
    })).await;
    let upload = &begun["upload"];
    let part = send(json!({ "do": "upload_part", "upload": upload, "offset": 0, "data": STANDARD.encode(PLAN) })).await;
    assert_eq!(part["received"], PLAN.len());
    let end = send(json!({ "do": "upload_end", "upload": upload })).await;
    let file = end["reply"]["attachment"].as_str().unwrap();
    let posted = send(json!({
        "do": "post", "conversation": conversation, "body": "Read this.", "clientId": "c-first", "attachments": [file],
    })).await;
    assert_eq!(posted["reply"]["reply"], "posted", "{posted}");
    let after = result(personal_request(&other, recent).await);
    let items = after["answer"]["with"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["conversation"], conversation);
    assert_eq!(items[0]["newest"]["text"], "Read this.");
    assert_eq!(items[0]["newest"]["files"], 1);
    state.phone_hub.shutdown().await;
}

/// Looking for messages makes no place for them.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn looking_for_messages_makes_no_place_for_them() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let hosted = state.phone_hub.host(Arc::downgrade(&state)).await;
    hosted.unwrap();
    let phones = personal_phones(&state).await;
    for _ in 0..2 {
        assert!(!phones.has_any());
    }
    notes(&state).await;
    assert!(phones.has_any());
}

/// Whoever turns the hub on or off holds it while its phones are let go. A
/// phone's request is answered meanwhile, so neither waits for the other.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_is_answered_while_the_hub_is_held() {
    let backend = backend().await;
    let _held = held(&backend.state.phone_hub).await;
    backend.read().await.expect("answered");
    let answer = post(&backend.conversation, "B, please.", "c-phone-1");
    let kept = backend.write(&answer, PhonePermission::always()).await;
    assert_eq!(kept.unwrap()["reply"]["reply"], "posted");
}

/// A phone's watch tells of a message, and of one read on the computer, which
/// the list counts. It ends with the workspace.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_phones_watch_tells_what_was_said_and_read() {
    let backend = backend().await;
    let phones = Arc::clone(&backend.phones);
    let watching = tokio::task::spawn_blocking(move || phones.changes(SOON));
    let mut changes = Some(watching.await.unwrap().expect("a watch"));
    let mut next = async |wait: Duration| {
        let watched = changes.take().expect("the watch");
        let waiting = tokio::task::spawn_blocking(move || (watched.next(wait), watched));
        let (change, watched) = waiting.await.unwrap();
        changes = Some(watched);
        change
    };
    assert_eq!(next(Duration::from_millis(200)).await, Change::Silent);

    backend.agent_says("Which one, A or B?", "c-agent-1").await;
    assert_eq!(next(SOON).await, Change::Changed);
    assert_eq!(next(Duration::from_millis(200)).await, Change::Silent);

    let read = Command::MarkRead {
        conversation: backend.conversation.clone(),
        seq: 1,
    };
    command(&backend.state, None, &read).await.unwrap();
    assert_eq!(next(SOON).await, Change::Changed);

    // At once, and not as late as the watch would look again by itself.
    backend.state.phone_hub.shutdown().await;
    assert_eq!(next(Duration::from_secs(3)).await, Change::Ended);
}

/// The phone push of an agent's message a desktop was told of waits for a
/// desktop to read it: read there, it is not sent. Read on a phone, or read
/// nowhere, as when the desktop lost its connection, it goes once the wait is
/// over (#2968).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn only_a_desktops_read_holds_back_the_phones_push() {
    let backend = backend().await;
    let notices = &backend.state.phone_hub.notices;
    notices.hold_phones_for(Duration::from_secs(2));

    // Read even before its push begins to wait, as a desktop showing the
    // conversation may.
    let first = backend.agent_says("Which one, A or B?", "c-agent-1").await;
    let read = command(&backend.state, None, &backend.read_through(first)).await;
    assert_eq!(read.unwrap()["reply"]["reply"], "done");
    let unread = notices.hold_a_push(&backend.conversation, first);
    assert!(!unread.await, "read on the desktop");

    let second = backend.agent_says("Still there?", "c-agent-2").await;
    let unread = notices.hold_a_push(&backend.conversation, second);
    let before = command(&backend.state, None, &backend.read_through(first)).await;
    assert_eq!(before.unwrap()["reply"]["reply"], "done");
    let read = backend.read_through(second);
    let on_phone = backend.write(&read, PhonePermission::always()).await;
    assert_eq!(on_phone.unwrap()["reply"]["reply"], "done");
    assert!(
        unread.await,
        "read on a phone, and up to the one before on the desktop"
    );

    let third = backend.agent_says("Hello?", "c-agent-3").await;
    let unread = notices.hold_a_push(&backend.conversation, third);
    assert!(unread.await, "read nowhere");
}

/// What `read` leaves out of `document`, or reads as something else.
fn lost(document: &Value, read: &impl serde::Serialize) -> Vec<String> {
    let read = serde_json::to_value(read).unwrap();
    let fields = document.as_object().unwrap().iter();
    fields
        .filter(|(name, value)| read.get(*name) != Some(*value))
        .map(|(name, _)| name.clone())
        .collect()
}

/// Everything the wire lets a phone ask and do is an operation of this
/// backend's, and nothing a phone says in it is passed over: the core reads a
/// command without a word about a field it doesn't know.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn everything_a_phone_may_ask_is_answered_here() {
    let backend = backend().await;
    for seq in 1..=8 {
        let said = post(&backend.conversation, "noted", &format!("c-{seq}"));
        command(&backend.state, None, &said).await.unwrap();
    }
    let (plan, _) = backend.sent_file("plan.png", PLAN).await;
    // The questions the vectors' answers choose for and fill in, where the
    // agent asks: in its direct conversation with the person.
    let direct = direct_with(&backend.state, AGENT).await;
    let chosen = backend
        .agent_asks(&direct, "A or B?", "c-ask-1", choice())
        .await;
    let filled = backend
        .agent_asks(&direct, "Which branch?", "c-ask-2", form())
        .await;
    let vector = include_str!("../../../../dure-hub-protocol/testdata/personal-v1.json")
        .replace("cnv-0b", backend.conversation.as_str())
        .replace("att-0c", plan.as_str());
    let vector: Value = serde_json::from_str(&vector).unwrap();
    // The list and writing to an agent first come with #2651: the hub offers a
    // phone none of it before both are here. Reading through an answer follows
    // them, and the phone marks what it showed read by itself until then.
    let awaited = |document: &Value| {
        document.get("readThrough").is_some()
            || (!offers_personal() && (document["read"] == "recent" || document["do"] == "open"))
    };
    let now = |name: &str| -> Vec<Value> {
        let each = vector[name].as_array().unwrap().iter();
        each.filter(|document| !awaited(document))
            .cloned()
            .collect()
    };
    let (queries, commands) = (now("queries"), now("commands"));
    assert!(!queries.is_empty() && !commands.is_empty());
    // The ids this backend gave: the upload coming in, and the file it became.
    let (mut upload, mut file) = (Value::Null, Value::Null);
    for (mut document, writes) in [(queries, false), (commands, true)]
        .into_iter()
        .flat_map(|(documents, writes)| documents.into_iter().map(move |it| (it, writes)))
    {
        if document.get("upload").is_some() {
            document["upload"] = upload.clone();
        }
        if document.get("attachments").is_some() {
            document["attachments"] = json!([file]);
        }
        if document.get("answers").is_some() {
            document["conversation"] = json!(direct);
            let kind = document.pointer("/answers/value/kind");
            let seq = if kind == Some(&json!("fields")) {
                filled
            } else {
                chosen
            };
            document["answers"]["seq"] = json!(seq);
        }
        let sends = document["do"].as_str().unwrap_or_default();
        if writes && sends != "open" && !sends.starts_with("upload_") {
            let read: Command = serde_json::from_value(document.clone()).unwrap();
            assert_eq!(lost(&document, &read), [""; 0], "{document}");
        } else if !writes && document["read"] != "file" {
            let read: Query = serde_json::from_value(document.clone()).unwrap();
            // The hub hands `reads` over beside the question, not in it.
            let beside: Vec<_> = document.get("reads").map(|_| "reads").into_iter().collect();
            assert_eq!(lost(&document, &read), beside, "{document}");
        }
        let (phones, asked) = (Arc::clone(&backend.phones), document.clone());
        let answered = tokio::task::spawn_blocking(move || {
            if writes {
                let command = serde_json::from_value(asked).unwrap();
                answer_command(Ok(&*phones), Ok(command), &PhonePermission::always())
            } else {
                let query = serde_json::from_value(asked).unwrap();
                answer_query(Ok(&*phones), Ok(query))
            }
        });
        let PersonalOutcome::Result(result) = answered.await.unwrap().outcome else {
            panic!("no answer to {document}");
        };
        let refused = ["refused", "refusedAtHome"].map(|name| result.get(name));
        assert_eq!(refused, [None, None], "{document}");
        if let Some(begun) = result.get("upload") {
            upload = begun.clone();
        }
        if let Some(kept) = result["reply"].get("attachment") {
            file = kept.clone();
        }
    }
}

/// This backend gives a file in pieces. A phone gets them joined, and where it
/// names another message or file, the backend's refusal.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_phone_reads_a_file_whole_in_one_answer() {
    let backend = backend().await;
    let bytes: Vec<u8> = (0..200 * 1024).map(|at: u32| (at % 251) as u8).collect();
    let (file, seq) = backend.sent_file("plan.bin", &bytes).await;
    let ask = async |seq: u64, offset: usize| {
        let phones = Arc::clone(&backend.phones);
        let query = PersonalQuery::File {
            conversation: backend.conversation.as_str().to_string(),
            seq,
            attachment: file.as_str().to_string(),
            offset: offset as u64,
            limit: u32::MAX,
        };
        let asking = move || answer_query(Ok(&*phones), Ok(query));
        let answered = tokio::task::spawn_blocking(asking).await.unwrap();
        let PersonalOutcome::Result(answer) = answered.outcome else {
            panic!("{answered:?}");
        };
        answer
    };
    for offset in [0, 150 * 1024] {
        let answer = ask(seq, offset).await;
        let data = STANDARD.decode(answer["data"].as_str().unwrap()).unwrap();
        assert!(
            data == bytes[offset..],
            "from {offset}: {} bytes",
            data.len()
        );
        assert_eq!(answer["more"], false);
        assert_eq!(answer["file"]["name"], "plan.bin");
    }
    let elsewhere = ask(seq + 1, 0).await;
    assert!(elsewhere.get("refused").is_some(), "{elsewhere}");
    assert!(elsewhere.get("data").is_none(), "{elsewhere}");
}

/// A phone sends a file in long parts. The answer to one is lost, and it sends
/// that part again: the file is whole, and an answer carries it.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_phone_sends_a_file_though_an_answer_is_lost() {
    let backend = backend().await;
    let bytes: Vec<u8> = (0..1300 * 1024).map(|at: u32| (at % 251) as u8).collect();
    let conversation = backend.conversation.as_str().to_string();
    let send = async |command: PersonalCommand| {
        let phones = Arc::clone(&backend.phones);
        let sending = move || answer_command(Ok(&*phones), Ok(command), &PhonePermission::always());
        let answered = tokio::task::spawn_blocking(sending).await.unwrap();
        let PersonalOutcome::Result(answer) = answered.outcome else {
            panic!("{answered:?}");
        };
        answer
    };
    let begun = send(PersonalCommand::UploadBegin {
        conversation: conversation.clone(),
        name: "plan.bin".into(),
        client_id: "c-big-f0".into(),
        bytes: bytes.len() as u64,
        sha256: Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    });
    let upload = begun.await["upload"].as_str().unwrap().to_string();
    let part = |offset: usize, to: usize| PersonalCommand::UploadPart {
        upload: upload.clone(),
        offset: offset as u64,
        data: STANDARD.encode(&bytes[offset..to]),
    };
    const LONG: usize = 1024 * 1024;
    for (offset, to) in [(0, LONG), (0, LONG), (LONG, bytes.len())] {
        assert_eq!(send(part(offset, to)).await["received"], to);
    }
    let ended = send(PersonalCommand::UploadEnd {
        upload: upload.clone(),
    })
    .await;
    let file = ended["reply"]["attachment"].as_str().unwrap().to_string();
    let posted = send(PersonalCommand::Post {
        conversation,
        body: "Here is the plan.".into(),
        client_id: "c-big".into(),
        read_through: None,
        attachments: vec![file],
        answers: None,
    });
    assert_eq!(posted.await["reply"]["reply"], "posted");
}
