//! The windows' way to the person's personal workspace (#2651), on this
//! computer's backend or on a server's. This computer's takes the `team.*`
//! operations as they are: it is the workspace's host, and nobody else is in
//! it, so there is nothing for this app to check or sign, and a window reads
//! the answers as the backend gave them. What goes to a server and comes
//! back is checked ([`server_workspace`](super::server_workspace)). Only a
//! full window of the app's own asks.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Deserialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter as _, Manager as _, Webview};
use tokio::sync::OnceCell;

use super::backend_hub::BackendHub;
use super::commands::HubState;
use super::server_workspace::Backend;
use crate::team::commands::{caller, TeamError};

/// What every window hears after a window turned the workspace on or off:
/// the backend's word on it, as `team.status` gives it.
const EVENT: &str = "hub://personal-switch";

/// One of the backend's operations on the personal workspace.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PersonalOperation {
    Status,
    Switch,
    Query,
    Command,
    Watch,
    Agents,
    /// The person's conversation with one agent, for them to write first.
    Open,
    /// A step of sending a file there, in parts.
    Upload,
    /// A part of a file that a message there carries.
    File,
}

impl PersonalOperation {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Status => "team.status",
            Self::Switch => "team.personal_switch",
            Self::Query => "team.personal_query",
            Self::Command => "team.personal_command",
            Self::Watch => "team.personal_watch",
            Self::Agents => "team.personal_agents",
            Self::Open => "team.personal_open",
            Self::Upload => "team.personal_upload",
            Self::File => "team.personal_file",
        }
    }
}

/// Sends `body` to the `operation` of `backend` and gives back its answer: a
/// refusal of the workspace's rules is an answer too. Windows that watch
/// the same backend at once are given one answer ([`HeldWatches`]).
///
/// A window names the backend with every request, this computer's as well. One
/// it forgot to name is refused: taken for this computer's, where every
/// operation is allowed, it would do what was never checked.
#[tauri::command]
pub async fn hub_personal(
    app: AppHandle,
    webview: Webview,
    backend: Backend,
    operation: PersonalOperation,
    body: Value,
) -> Result<Value, TeamError> {
    caller(&webview)?;
    let Some(place) = place(&backend, operation, &body) else {
        return ask(&app, &backend, operation, &body).await;
    };
    let (app, backend) = (&app, &backend);
    let asked = move |body: Value| async move { ask(app, backend, operation, &body).await };
    let hub = app.state::<HubState>();
    hub.watches.join(place, body, asked).await
}

/// What `backend` answers `operation`. A switch turned tells every window.
async fn ask(
    app: &AppHandle,
    backend: &Backend,
    operation: PersonalOperation,
    body: &Value,
) -> Result<Value, TeamError> {
    if !backend.is_this_computer() {
        return backend.ask_server(app, operation, body).await;
    }
    if !body.is_object() {
        return Err(TeamError::not_allowed());
    }
    let turning_off = operation == PersonalOperation::Switch && body["on"] == false;
    let hub = BackendHub::local(app).map_err(|_| TeamError::unreachable())?;
    let answer = hub
        .team(operation.name(), body.clone())
        .await
        .map_err(|error| failed(error.wire_code(), turning_off))?;
    if operation == PersonalOperation::Switch {
        if let Err(error) = app.emit(EVENT, &answer["personal"]) {
            eprintln!("[hub] Could not tell the windows about the personal workspace: {error}");
        }
    }
    Ok(answer)
}

/// Where windows' watches meet: the backend, the person, and what they ask
/// for but from where. `None` for any other operation, which goes on its own.
fn place(backend: &Backend, operation: PersonalOperation, body: &Value) -> Option<String> {
    if operation != PersonalOperation::Watch {
        return None;
    }
    let mut asked = body.clone();
    if let Some(fields) = asked.as_object_mut() {
        fields.remove("cursor");
    }
    Some(backend.asking(&asked))
}

/// The watches windows ask for, while they are being asked. A watch waits
/// at the backend until something happens, and a connection to a backend
/// serves one request at a time: a window's watch beside another's would
/// connect anew, which over SSH is a sign-in every few seconds for each
/// window. A window that asks for a watch of the same backend while one is
/// being asked waits for its answer instead. Every window watches as the same
/// person on the same device, so a cursor the backend sealed for one opens
/// for any of them.
#[derive(Default)]
pub struct HeldWatches(Mutex<HashMap<String, Held>>);

/// One watch being asked, and its answer once it came.
type Held = Arc<Asked>;

struct Asked {
    /// What it is asked with: the cursor it goes on from.
    body: Value,
    answer: OnceCell<Result<Value, TeamError>>,
}

impl HeldWatches {
    /// What the watch at `place` answers: the one being asked there, or one
    /// `ask` asks with `body`. Whoever asks it asks with the body it was
    /// begun with. A window whose cursor is not that one is told the answer
    /// as a gap ([`as_gap`]): it reads again and goes on from where the
    /// others do. One that stops waiting stops nobody else's: the next that
    /// waits asks itself.
    async fn join<F, Asking>(&self, place: String, body: Value, ask: F) -> Result<Value, TeamError>
    where
        F: FnOnce(Value) -> Asking,
        Asking: Future<Output = Result<Value, TeamError>>,
    {
        let held = Arc::clone(self.held().entry(place.clone()).or_insert_with(|| {
            Arc::new(Asked {
                body: body.clone(),
                answer: OnceCell::new(),
            })
        }));
        let (watches, place, asked) = (self, place.as_str(), &held);
        let answer = held
            .answer
            .get_or_init(|| async move {
                let _done = Done {
                    watches,
                    place,
                    held: asked,
                };
                ask(asked.body.clone()).await
            })
            .await
            .clone();
        if held.body.get("cursor") == body.get("cursor") {
            answer
        } else {
            answer.map(as_gap)
        }
    }

    fn held(&self) -> MutexGuard<'_, HashMap<String, Held>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A watch being asked: answered or given up, it is no longer there to
/// join, unless another took its place already.
struct Done<'a> {
    watches: &'a HeldWatches,
    place: &'a str,
    held: &'a Held,
}

impl Drop for Done<'_> {
    fn drop(&mut self) {
        let mut held = self.watches.held();
        if held
            .get(self.place)
            .is_some_and(|asked| Arc::ptr_eq(asked, self.held))
        {
            held.remove(self.place);
        }
    }
}

/// A watch's page told as a gap: the window it is for reads again whatever
/// it shows. A refusal is no page and stays as it is.
fn as_gap(mut answer: Value) -> Value {
    if let Some(page) = answer
        .pointer_mut("/answer/with")
        .and_then(Value::as_object_mut)
    {
        page.insert("gap".to_owned(), Value::Bool(true));
    }
    answer
}

/// Why the backend did not answer, as a window says it. Off and storage are
/// the person's to see; a backend from before an operation needs an update;
/// anything else, such as a backend that is just starting to host, is tried
/// again. Turned off and not saved, it is off all the same until the backend
/// reads what was kept before.
pub(super) fn failed(code: &str, turning_off: bool) -> TeamError {
    match code {
        "team_personal_off" => TeamError::hosting("personal_off"),
        "team_storage_failed" | "team_personal_unavailable" => TeamError::hosting("storage"),
        "team_switch_not_kept" if turning_off => TeamError::hosting("personal_switch_off"),
        "team_switch_not_kept" => TeamError::hosting("switch"),
        "team_agent_unknown" => TeamError::hosting("agent_unknown"),
        "team_upload_busy" => TeamError::hosting("upload_busy"),
        "team_upload_lost" => TeamError::hosting("upload_lost"),
        "team_operation_unknown"
        | "team_request_invalid"
        | "backend_transport_operation_unsupported"
        | "backend_transport_capability_missing"
        | "backend_transport_profile_capability_missing" => TeamError::hosting("update"),
        _ => TeamError::unreachable(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::json;

    use super::*;

    /// Each operation reaches the backend under its own name, and each name
    /// is one the transport lets a window send, asking for `team.v1`.
    #[test]
    fn each_operation_is_one_a_window_may_send() {
        let operations = [
            PersonalOperation::Status,
            PersonalOperation::Switch,
            PersonalOperation::Query,
            PersonalOperation::Command,
            PersonalOperation::Watch,
            PersonalOperation::Agents,
            PersonalOperation::Open,
            PersonalOperation::Upload,
            PersonalOperation::File,
        ];
        for operation in operations {
            let name = operation.name();
            assert_eq!(
                crate::dure_backend_transport::operation_capability(name),
                Some("team.v1"),
                "{name}"
            );
        }
        let read: PersonalOperation = serde_json::from_value(serde_json::json!("watch")).unwrap();
        assert_eq!(read, PersonalOperation::Watch);
    }

    /// The person reads why in their words: off, storage and an older
    /// backend by their own reasons, anything else as unreachable.
    #[test]
    fn a_failure_is_told_by_its_reason() {
        let because = |code: &str| failed(code, false).because;
        assert_eq!(because("team_personal_off"), Some("personal_off"));
        assert_eq!(because("team_personal_unavailable"), Some("storage"));
        assert_eq!(because("team_operation_unknown"), Some("update"));
        assert_eq!(
            because("backend_transport_capability_missing"),
            Some("update")
        );
        assert_eq!(
            failed("team_switch_not_kept", true).because,
            Some("personal_switch_off")
        );
        assert_eq!(because("team_switch_not_kept"), Some("switch"));
        assert_eq!(because("team_agent_unknown"), Some("agent_unknown"));
        assert_eq!(because("team_upload_busy"), Some("upload_busy"));
        assert_eq!(because("team_upload_lost"), Some("upload_lost"));
        assert_eq!(failed("team_not_hosted", false), TeamError::unreachable());
    }

    /// Only a watch is shared, and windows meet at it whatever their
    /// cursors: the same backend, person and limit.
    #[test]
    fn windows_meet_at_a_watch_of_one_backend_whatever_their_cursors() {
        let backend = |backend: Value| serde_json::from_value::<Backend>(backend).unwrap();
        let mine = backend(json!({ "profile": "ssh-build", "person": "prn-me" }));
        let watch = |body: Value| place(&mine, PersonalOperation::Watch, &body);
        let shared = watch(from("c-1"));
        assert!(shared.is_some());
        assert_eq!(watch(from("c-2")), shared);
        assert_eq!(watch(json!({ "limit": 100 })), shared);
        assert_ne!(watch(json!({ "cursor": "c-1", "limit": 50 })), shared);
        let theirs = backend(json!({ "profile": "ssh-other", "person": "prn-me" }));
        assert_ne!(
            place(&theirs, PersonalOperation::Watch, &from("c-1")),
            shared
        );
        for operation in [
            PersonalOperation::Query,
            PersonalOperation::Command,
            PersonalOperation::Status,
        ] {
            assert_eq!(place(&mine, operation, &from("c-1")), None, "{operation:?}");
        }
    }

    /// A watch's answer, from `cursor` on, as a backend gives one.
    fn watched(cursor: &str) -> Value {
        json!({ "schemaVersion": 1, "answer": { "answer": "watched", "with": {
            "gap": false, "events": [{ "seq": 1 }], "cursor": cursor, "more": false } } })
    }

    /// What a window asks the watch for, from `cursor` on.
    fn from(cursor: &str) -> Value {
        json!({ "cursor": cursor, "limit": 100 })
    }

    /// Windows that ask for the same watch while it is being asked wait for
    /// its one answer: the backend holds one request, not one per window.
    #[tokio::test]
    async fn windows_that_ask_the_same_watch_at_once_share_one_request() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        let (answer, answered) = tokio::sync::oneshot::channel();
        let first = watches.join("server a".into(), from("c-1"), |_| async {
            asked.fetch_add(1, Ordering::SeqCst);
            answered.await.expect("the test answers");
            Ok(watched("c-2"))
        });
        let second = watches.join("server a".into(), from("c-1"), |_| async {
            asked.fetch_add(1, Ordering::SeqCst);
            Ok(watched("never"))
        });
        let (first, second, ()) = tokio::join!(first, second, async {
            tokio::task::yield_now().await;
            answer.send(()).expect("the first asks");
        });
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(first, Ok(watched("c-2")));
        assert_eq!(second, first);
        assert_eq!(
            watches
                .join("server a".into(), from("c-2"), |_| async {
                    Err(TeamError::unreachable())
                })
                .await,
            Err(TeamError::unreachable()),
            "once answered it is asked anew, and a failure comes back as it is"
        );
    }

    /// A window whose cursor is not the one the watch is asked from joins it
    /// all the same, and is told its answer as a gap: it reads again, as a
    /// watch that starts does, and goes on from where the others do.
    #[tokio::test]
    async fn one_from_another_cursor_joins_and_is_told_a_gap() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        let (answer, answered) = tokio::sync::oneshot::channel();
        let counted = &asked;
        let first = watches.join("server a".into(), from("c-5"), |body| async move {
            assert_eq!(body, from("c-5"));
            counted.fetch_add(1, Ordering::SeqCst);
            answered.await.expect("the test answers");
            Ok(watched("c-6"))
        });
        let late = watches.join("server a".into(), json!({ "limit": 100 }), |_| async {
            asked.fetch_add(1, Ordering::SeqCst);
            Ok(watched("never"))
        });
        let (first, late, ()) = tokio::join!(first, late, async {
            tokio::task::yield_now().await;
            answer.send(()).expect("the first asks");
        });
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(first, Ok(watched("c-6")));
        let mut gap = watched("c-6");
        gap["answer"]["with"]["gap"] = json!(true);
        assert_eq!(late, Ok(gap));
    }

    /// A refusal or a failure is no page: it is told to everyone as it is.
    #[test]
    fn only_a_page_is_told_as_a_gap() {
        let refused = json!({ "schemaVersion": 1, "refused": { "reason": "personal_off" } });
        assert_eq!(as_gap(refused.clone()), refused);
        let mut gap = watched("c-1");
        gap["answer"]["with"]["gap"] = json!(true);
        assert_eq!(as_gap(watched("c-1")), gap);
        assert_eq!(as_gap(gap.clone()), gap);
    }

    /// A watch asked once the same one was answered is asked anew, and one
    /// of another backend or person is asked beside it.
    #[tokio::test]
    async fn a_watch_asked_after_the_answer_or_elsewhere_is_asked_anew() {
        let watches = HeldWatches::default();
        let answer = |cursor: &'static str| move |_| async move { Ok(watched(cursor)) };
        assert_eq!(
            watches
                .join("server a".into(), from("c-1"), answer("c-2"))
                .await,
            Ok(watched("c-2"))
        );
        assert_eq!(
            watches
                .join("server a".into(), from("c-2"), answer("c-3"))
                .await,
            Ok(watched("c-3"))
        );
        let (answer_a, answered_a) = tokio::sync::oneshot::channel();
        let a = watches.join("server a".into(), from("c-3"), |_| async {
            answered_a.await.expect("the test answers");
            Ok(watched("a"))
        });
        let (a, b) = tokio::join!(a, async {
            let b = watches
                .join("server b".into(), from("c-3"), answer("b"))
                .await;
            answer_a.send(()).expect("a asks");
            b
        });
        assert_eq!(a, Ok(watched("a")));
        assert_eq!(b, Ok(watched("b")), "b is answered while a still waits");
    }

    /// A window that waited for another's watch asks it itself once that
    /// window stops waiting, from where that watch was asked, and is told
    /// a gap when that is not its own cursor.
    #[tokio::test]
    async fn one_that_waited_asks_itself_when_the_first_stops_waiting() {
        let watches = HeldWatches::default();
        let mut first =
            Box::pin(watches.join("server a".into(), from("c-5"), |_| std::future::pending()));
        let mut second =
            Box::pin(
                watches.join("server a".into(), from("c-4"), |body| async move {
                    assert_eq!(body, from("c-5"), "asked from where the watch was");
                    Ok(watched("c-6"))
                }),
            );
        tokio::select! {
            biased;
            _ = &mut first => unreachable!("the first is never answered"),
            _ = &mut second => unreachable!("the second waits for the first"),
            () = tokio::task::yield_now() => {}
        }
        drop(first);
        assert_eq!(second.await, Ok(as_gap(watched("c-6"))));
        assert_eq!(
            watches
                .join("server a".into(), from("c-6"), |_| async {
                    Ok(watched("c-7"))
                })
                .await,
            Ok(watched("c-7")),
            "nothing of either is left to join"
        );
    }
}
