//! What a phone's question about a server's messages comes to on its way there.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use dure_team::host::feature::{CONVERSATIONS_ASK, MESSAGES_REPLACE};

use super::super::backend_hub::BackendHubError;
use super::*;

/// How a scripted server answers an operation and its body.
type Answers = dyn Fn(&str, &Value) -> Result<Value, BackendHubError> + Send + Sync;

/// A server, as this app's connection to it answers: by `answers`, for each
/// operation. It keeps what it was asked.
struct Scripted {
    asked: Mutex<Vec<(&'static str, Value)>>,
    answers: Box<Answers>,
}

impl PhoneHubRequests for Scripted {
    async fn request(
        &self,
        operation: &'static str,
        body: Value,
    ) -> Result<Value, BackendHubError> {
        let answer = (self.answers)(operation, &body);
        self.asked.lock().unwrap().push((operation, body));
        answer
    }
}

fn status(person: Option<&str>, features: &[&str]) -> Value {
    let mut personal = json!({ "on": false, "features": features });
    if let Some(person) = person {
        personal["organizationId"] = json!("org-1");
        personal["person"] = json!(person);
    }
    json!({ "schemaVersion": 1, "personal": personal })
}

fn keeping() -> Value {
    status(Some("p-person"), &NEEDED)
}

fn listed() -> Value {
    json!({ "schemaVersion": 1, "answer": {
        "answer": "recent", "with": { "organizationId": "org-1", "kinds": ["dm"], "items": [] },
    } })
}

fn server(
    answers: impl Fn(&str, &Value) -> Result<Value, BackendHubError> + Send + Sync + 'static,
) -> Server<Scripted> {
    Server {
        profile: "ssh-build".to_owned(),
        requests: Scripted {
            asked: Mutex::default(),
            answers: Box::new(answers),
        },
    }
}

fn sent_to(server: &Server<Scripted>) -> Vec<(&'static str, Value)> {
    std::mem::take(&mut server.requests.asked.lock().unwrap())
}

fn list() -> Value {
    json!({ "schemaVersion": 1, "query": { "read": "recent", "kinds": ["dm"], "limit": 50 } })
}

fn open() -> Value {
    json!({ "schemaVersion": 1, "agentId": "agent-1" })
}

#[test]
fn a_phone_opens_the_first_conversation_and_then_reads_the_server() {
    let opened = AtomicBool::new(false);
    let server = server(move |operation, body| match operation {
        "team.status" if !opened.load(Ordering::SeqCst) => Ok(status(None, &NEEDED)),
        "team.personal_open" => {
            assert_eq!(body, &open());
            opened.store(true, Ordering::SeqCst);
            Ok(json!({
                "schemaVersion": 1, "conversation": "cnv-1", "principal": "prn-agent",
                "extra": "server text"
            }))
        }
        "team.status" => Ok(keeping()),
        "team.personal_query" => Ok(listed()),
        _ => panic!("unexpected {operation}"),
    });
    tauri::async_runtime::block_on(async {
        let answer = server.ask(PersonalOperation::Open, open()).await.unwrap();
        assert_eq!(
            answer,
            json!({ "schemaVersion": 1, "conversation": "cnv-1", "principal": "prn-agent" })
        );
        let recent = server.ask(PersonalOperation::Query, list()).await.unwrap();
        assert_eq!(recent["answer"]["answer"], "recent");
    });
    let operations: Vec<_> = sent_to(&server).into_iter().map(|(name, _)| name).collect();
    assert_eq!(
        operations,
        [
            "team.status",
            "team.personal_open",
            "team.status",
            "team.personal_query"
        ]
    );
}

#[test]
fn commands_and_watches_leave_an_empty_server_alone() {
    let server = server(|_, _| Ok(status(None, &NEEDED)));
    let post = json!({ "schemaVersion": 1, "command": {
        "do": "post", "conversation": "cnv-1", "body": "Hello", "clientId": "c-1"
    } });
    tauri::async_runtime::block_on(async {
        let command = server.ask(PersonalOperation::Command, post).await;
        assert_eq!(command.unwrap_err().code, not_served().code);
        assert_eq!(
            server.beginning().await.unwrap_err().code,
            not_served().code
        );
    });
    assert_eq!(
        sent_to(&server),
        vec![("team.status", json!({ "schemaVersion": 1 })); 2]
    );
}

#[test]
fn opening_still_requires_a_server_that_can_keep_messages() {
    let mut unavailable = status(None, &NEEDED);
    unavailable["personal"]["unavailable"] = json!("storage");
    for (said, expected) in [
        (status(None, &NEEDED[..1]), not_served()),
        (status(None, &NEEDED[1..]), not_served()),
        (unavailable, unreachable()),
    ] {
        let server = server(move |_, _| Ok(said.clone()));
        let answer = tauri::async_runtime::block_on(server.ask(PersonalOperation::Open, open()));
        assert_eq!(answer.unwrap_err().code, expected.code);
        assert_eq!(
            sent_to(&server),
            [("team.status", json!({ "schemaVersion": 1 }))]
        );
    }
}

#[test]
fn a_malformed_first_open_stops_at_the_app() {
    let server = server(|_, _| Ok(status(None, &NEEDED)));
    let malformed = json!({ "agentId": "agent-1", "managers": [] });
    let answer = tauri::async_runtime::block_on(server.ask(PersonalOperation::Open, malformed));
    assert_eq!(answer.unwrap_err().code, "team_request_invalid");
    assert_eq!(
        sent_to(&server),
        [("team.status", json!({ "schemaVersion": 1 }))]
    );
}

#[test]
fn the_server_checks_the_agent_before_opening() {
    let server = server(|operation, _| match operation {
        "team.status" => Ok(status(None, &NEEDED)),
        "team.personal_open" => Err(BackendHubError::failed("team_agent_unknown", "")),
        _ => panic!("unexpected {operation}"),
    });
    let answer = tauri::async_runtime::block_on(server.ask(PersonalOperation::Open, open()));
    assert_eq!(answer.unwrap_err().code, "team_agent_unknown");
    assert_eq!(
        sent_to(&server),
        [
            ("team.status", json!({ "schemaVersion": 1 })),
            ("team.personal_open", open()),
        ]
    );
}

#[test]
fn losing_permission_after_status_stops_the_first_open_at_the_transport() {
    // As in ProfileBackend::permitted_by, the transport checks the same phone
    // again just before handing each request to the server.
    let checks = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&checks);
    let permission = PhonePermission::told_by(move || counted.fetch_add(1, Ordering::SeqCst) == 0);
    let server = server(move |operation, _| {
        if !permission.holds() {
            return Err(BackendHubError::failed("backend_transport_not_wanted", ""));
        }
        assert_eq!(operation, "team.status");
        Ok(status(None, &NEEDED))
    });
    let answer = tauri::async_runtime::block_on(server.ask(PersonalOperation::Open, open()));
    assert_eq!(answer.unwrap_err().code, unreachable().code);
    assert_eq!(checks.load(Ordering::SeqCst), 2);
}

/// The server says first that it keeps what its agents say, and the phone's
/// question goes there then, as a window's would.
#[test]
fn a_server_that_keeps_messages_is_asked_the_phones_question() {
    let server = server(|operation, _| match operation {
        "team.status" => Ok(keeping()),
        _ => Ok(listed()),
    });
    let answer = tauri::async_runtime::block_on(server.ask(PersonalOperation::Query, list()));
    assert_eq!(answer.expect("an answer")["answer"]["answer"], "recent");
    let asked = sent_to(&server);
    let operations: Vec<_> = asked.iter().map(|(operation, _)| *operation).collect();
    assert_eq!(operations, ["team.status", "team.personal_query"]);
    assert_eq!(asked[1].1["query"], list()["query"]);
}

#[test]
fn a_server_without_search_is_only_asked_for_its_status() {
    let server = server(|operation, _| {
        assert_eq!(operation, "team.status");
        Ok(keeping())
    });
    let search = json!({
        "schemaVersion": 1,
        "query": { "read": "search", "text": "timeout", "kinds": ["dm"], "limit": 50 }
    });
    let answer = tauri::async_runtime::block_on(server.ask(PersonalOperation::Query, search));
    assert_eq!(
        answer.unwrap(),
        json!({ "schemaVersion": 1, "refused": { "reason": "unsupported" } })
    );
    assert_eq!(
        sent_to(&server),
        [("team.status", json!({ "schemaVersion": 1 }))]
    );
}

/// Of what the phone reads of a message, a server is told what it lists and
/// this app knows. A name that either doesn't know never stops the question.
#[test]
fn a_server_is_told_what_a_phone_reads_only_where_it_and_the_app_know_it() {
    const LATER: &str = "messages.later.v1";
    let newer = [NEEDED[0], NEEDED[1], MESSAGES_REPLACE, LATER];
    let known = json!([MESSAGES_REPLACE]);
    for (features, reads, told) in [
        (&NEEDED[..], json!([MESSAGES_REPLACE]), None),
        (&newer[..], json!([MESSAGES_REPLACE]), Some(&known)),
        (&newer[..], json!([LATER, MESSAGES_REPLACE]), Some(&known)),
        (&newer[..], json!([LATER]), None),
    ] {
        let keeping = status(Some("p-person"), features);
        let server = server(move |operation, _| match operation {
            "team.status" => Ok(keeping.clone()),
            _ => Ok(listed()),
        });
        let mut asked = list();
        asked["reads"] = reads;
        let answer = tauri::async_runtime::block_on(server.ask(PersonalOperation::Query, asked));
        assert_eq!(answer.expect("an answer")["answer"]["answer"], "recent");
        assert_eq!(sent_to(&server)[1].1.get("reads"), told);
    }
}

/// A server that keeps messages is asked for a targeted reply only when it
/// lists `conversations.ask.v1`: an older server would otherwise ignore
/// `answers` and store a plain message (#4837).
#[test]
fn a_targeted_reply_stops_at_the_app_when_the_server_is_too_old() {
    let reply = json!({
        "schemaVersion": 1,
        "command": {
            "do": "post",
            "conversation": "cnv-1",
            "body": "Yes, that one.",
            "clientId": "c-reply-1",
            "answers": { "seq": 2 }
        }
    });
    let older = server(|_, _| Ok(keeping()));
    let refused =
        tauri::async_runtime::block_on(older.ask(PersonalOperation::Command, reply.clone()));
    assert_eq!(refused.unwrap_err().code, "team_request_invalid");
    assert_eq!(sent_to(&older).len(), 1, "only its status");

    let supports = status(Some("p-person"), &[NEEDED[0], NEEDED[1], CONVERSATIONS_ASK]);
    let posted = json!({ "schemaVersion": 1, "reply": { "reply": "posted", "seq": 3 } });
    let newer = server(move |operation, _| match operation {
        "team.status" => Ok(supports.clone()),
        "team.personal_command" => Ok(posted.clone()),
        _ => panic!("unexpected {operation}"),
    });
    let answer =
        tauri::async_runtime::block_on(newer.ask(PersonalOperation::Command, reply)).unwrap();
    assert_eq!(answer["reply"]["reply"], "posted");
    let asked = sent_to(&newer);
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].0, "team.personal_command");
    assert_eq!(asked[1].1["command"]["answers"], json!({ "seq": 2 }));
}

/// Asking would make it a place to keep messages in, or a release from before
/// them would refuse it: it has none to show, and is asked nothing more.
#[test]
fn a_server_that_keeps_none_is_asked_nothing_more() {
    for said in [
        status(None, &NEEDED),
        status(Some("p-person"), &["kept_notices.v1"]),
    ] {
        let server = server(move |_, _| Ok(said.clone()));
        let answer = tauri::async_runtime::block_on(server.ask(PersonalOperation::Query, list()));
        assert_eq!(answer.unwrap_err().code, not_served().code);
        assert_eq!(sent_to(&server).len(), 1, "only its status");
    }
    let older = server(|_, _| {
        Err(BackendHubError::failed(
            "backend_transport_operation_unsupported",
            "",
        ))
    });
    let answer = tauri::async_runtime::block_on(older.ask(PersonalOperation::Query, list()));
    assert_eq!(answer.unwrap_err().code, not_served().code);
}

/// What a window may not send there isn't sent for a phone either, and one that
/// can't be reached says so.
#[test]
fn a_phone_sends_a_server_no_more_than_a_window_does() {
    let keeps = server(|_, _| Ok(keeping()));
    let delete = json!({ "command": { "do": "delete", "conversation": "cnv-1", "seq": 1 } });
    let answer = tauri::async_runtime::block_on(keeps.ask(PersonalOperation::Command, delete));
    assert_eq!(answer.unwrap_err().code, "team_request_invalid");
    assert_eq!(sent_to(&keeps).len(), 1, "only its status");
    assert!(super::asked("team.personal_upload").is_err());

    let away = server(|_, _| Err(BackendHubError::failed("backend_transport_unreachable", "")));
    let answer = tauri::async_runtime::block_on(away.ask(PersonalOperation::Query, list()));
    assert_eq!(answer.unwrap_err().code, unreachable().code);
}

/// What a window of this app sends a server for `body`, by the operations it
/// was sent: nothing when the window may not send it.
fn windows_send(operation: PersonalOperation, body: &Value) -> Vec<(&'static str, Value)> {
    let window = server(|_, _| Ok(listed()));
    let person: PrincipalId = serde_json::from_value(json!("p-person")).unwrap();
    let backend = Backend::server("ssh-build", Some(person));
    let _ = tauri::async_runtime::block_on(backend.ask(&window.requests, operation, body, now));
    sent_to(&window)
}

/// What the app sends a server for a phone's `body`, past the status that says
/// whether it keeps messages, which a window asks too.
fn phones_send(operation: PersonalOperation, body: &Value) -> Vec<(&'static str, Value)> {
    let phone = server(|operation, _| match operation {
        "team.status" => Ok(keeping()),
        _ => Ok(listed()),
    });
    let mut asked = body.clone();
    asked["schemaVersion"] = json!(1);
    let _ = tauri::async_runtime::block_on(phone.ask(operation, asked));
    let sent = sent_to(&phone).into_iter();
    sent.filter(|(operation, _)| *operation != "team.status")
        .collect()
}

/// Whatever a phone asks, a server is sent for it only what a window of this
/// app would send it, word for word, and nothing a window may not (#3203). A
/// window asks through the same `Backend::ask`: this pins what the phone's way
/// adds around it, the status first and the question less its `schemaVersion`.
#[test]
fn a_server_is_sent_for_a_phone_only_what_a_window_would_send_it() {
    let query = |query: Value| (PersonalOperation::Query, json!({ "query": query }));
    let command = |command: Value| (PersonalOperation::Command, json!({ "command": command }));
    let cases = [
        query(list()["query"].clone()),
        query(
            json!({ "read": "timeline", "conversation": "cnv-1", "range": { "after": 7 }, "limit": 500 }),
        ),
        query(json!({ "read": "recent", "kinds": ["dm"], "limit": 50, "everyone": true })),
        query(json!({ "read": "search", "text": "key", "limit": 50 })),
        query(json!({ "read": "audit", "after": 0, "limit": 50 })),
        (
            PersonalOperation::Query,
            json!({ "query": list()["query"], "also": 1 }),
        ),
        command(json!({ "do": "mark_read", "conversation": "cnv-1", "seq": 8 })),
        command(
            json!({ "do": "post", "conversation": "cnv-1", "body": "Go ahead.", "clientId": "c-1" }),
        ),
        command(json!({ "do": "delete", "conversation": "cnv-1", "seq": 1 })),
        command(json!({ "do": "edit", "conversation": "cnv-1", "seq": 1, "body": "No." })),
        command(json!({ "do": "open_dm", "with": "prn-agent", "via": "cnv-1" })),
        command(
            json!({ "do": "create_channel", "name": "ops", "visibility": "private", "clientId": "c-2" }),
        ),
        (PersonalOperation::Open, json!({ "agentId": "agent-1" })),
        (
            PersonalOperation::Open,
            json!({ "agentId": "agent-1", "managers": [] }),
        ),
    ];
    let mut refused = 0;
    for (operation, body) in &cases {
        let window = windows_send(*operation, body);
        refused += usize::from(window.is_empty());
        assert_eq!(
            phones_send(*operation, body),
            window,
            "{} {body}",
            operation.name()
        );
    }
    assert!(refused > 0 && refused < cases.len(), "{refused} refused");
    // No other operation is asked of a server for a phone at all.
    for operation in [
        "team.personal_upload",
        "team.personal_file",
        "team.personal_watch",
        "team.personal_switch",
        "team.personal_agents",
        "team.status",
        "team.no_such",
    ] {
        let refusal = super::asked(operation).err().map(|failure| failure.code);
        assert_eq!(refusal, Some(not_served().code), "{operation}");
    }
}

/// A watch begins where the server is now, and tells of each page with anything
/// in it, until nobody listens.
#[test]
fn a_watch_follows_the_server_until_nobody_listens() {
    let looks = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&looks);
    let server = server(move |operation, body| {
        if operation == "team.status" {
            return Ok(keeping());
        }
        let look = counted.fetch_add(1, Ordering::SeqCst);
        let events = if look == 2 {
            json!([{ "event": "members" }])
        } else {
            json!([])
        };
        assert_eq!(body.get("cursor").is_some(), look > 0, "{body}");
        let watched = json!({
            "gap": look == 0, "events": events, "cursor": format!("k{look}"), "more": false,
        });
        Ok(json!({ "schemaVersion": 1, "answer": { "answer": "watched", "with": watched } }))
    });
    let from = tauri::async_runtime::block_on(server.beginning()).expect("it begins");
    assert_eq!(from, Cursor::new("k0".to_owned()).unwrap());
    let told = AtomicUsize::new(0);
    tauri::async_runtime::block_on(server.follow(from, || {
        told.fetch_add(1, Ordering::SeqCst);
        false
    }));
    assert_eq!(told.load(Ordering::SeqCst), 1);
    assert_eq!(looks.load(Ordering::SeqCst), 3);
}
