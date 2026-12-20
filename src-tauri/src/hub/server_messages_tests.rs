//! What a phone's question about a server's messages comes to on its way there.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use super::super::backend_hub::BackendHubError;
use super::*;

/// A server, as this app's connection to it answers: by `answers`, for each
/// operation. It keeps what it was asked.
struct Scripted {
    asked: Mutex<Vec<(&'static str, Value)>>,
    answers: Box<dyn Fn(&str, &Value) -> Result<Value, BackendHubError> + Send + Sync>,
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
    let server = server(|_, _| Ok(keeping()));
    let delete = json!({ "command": { "do": "delete", "conversation": "cnv-1", "seq": 1 } });
    let answer = tauri::async_runtime::block_on(server.ask(PersonalOperation::Command, delete));
    assert_eq!(answer.unwrap_err().code, "team_request_invalid");
    assert_eq!(sent_to(&server).len(), 1, "only its status");
    assert!(super::asked("team.personal_upload").is_err());

    let away = server(|_, _| Err(BackendHubError::failed("backend_transport_unreachable", "")));
    let answer = tauri::async_runtime::block_on(away.ask(PersonalOperation::Query, list()));
    assert_eq!(answer.unwrap_err().code, unreachable().code);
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
