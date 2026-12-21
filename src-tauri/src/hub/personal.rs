//! The windows' way to the person's personal workspace (#2651), on this
//! computer's backend or on a server's. This computer's takes the `team.*`
//! operations as they are: it is the workspace's host, and nobody else is in
//! it, so there is nothing for this app to check or sign, and a window reads
//! the answers as the backend gave them. What goes to a server and comes
//! back is checked ([`server_workspace`](super::server_workspace)). Only a
//! full window of the app's own asks.

use std::collections::{HashMap, VecDeque};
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
    // What this window asks is checked, whether it asks or not.
    backend.check(operation, &body)?;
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

/// How many of a place's latest pages are kept for a window behind the
/// others: one further behind reads again.
const TOLD: usize = 16;

/// The windows' watches, by where they meet. A watch waits at the backend
/// until something happens, and a connection to a backend serves one
/// request at a time: a window's watch beside another's would connect anew,
/// which over SSH is a sign-in every few seconds for each window. So the
/// backend is asked one watch at a time for all of them.
///
/// Every window watches as the same person on the same device, so a cursor
/// the backend sealed for one opens for any of them. A window asking from
/// where a watch is being asked waits for its answer; one asking from where
/// a watch was answered lately is told that answer at once; any other is
/// told at once to read again and go on from where the others are. No
/// window waits on a held watch it did not ask for, and none is told a gap
/// only for being out of step.
#[derive(Default)]
pub struct HeldWatches(Mutex<HashMap<String, Place>>);

/// What the windows' watches of one place have come to.
#[derive(Default)]
struct Place {
    /// The watch being asked.
    asking: Option<Held>,
    /// The latest pages, oldest first, by the cursor each was asked from.
    told: VecDeque<(String, Value)>,
    /// Where the latest page goes on from.
    head: Option<String>,
}

/// One watch being asked, and its answer once it came.
type Held = Arc<Asked>;

struct Asked {
    /// What it is asked with, and the cursor in it.
    body: Value,
    from: Option<String>,
    answer: OnceCell<Result<Value, TeamError>>,
}

/// What a window asking from a cursor is given.
enum Next {
    /// This, at once.
    Told(Value),
    /// The answer of the watch being asked.
    Join(Held),
    /// A watch of its own, which the others then join.
    Ask,
}

impl Place {
    fn next_for(&self, from: Option<&str>) -> Next {
        if let Some(asking) = self
            .asking
            .as_ref()
            .filter(|asking| asking.from.as_deref() == from)
        {
            return Next::Join(Arc::clone(asking));
        }
        if let Some((_, page)) = self
            .told
            .iter()
            .find(|(asked, _)| Some(asked.as_str()) == from)
        {
            return Next::Told(page.clone());
        }
        match (&self.asking, &self.head) {
            (Some(asking), _) => match &asking.from {
                Some(cursor) => Next::Told(gap_from(cursor)),
                // One that starts is answered at once.
                None => Next::Join(Arc::clone(asking)),
            },
            (None, Some(head)) if Some(head.as_str()) != from => Next::Told(gap_from(head)),
            (None, _) => Next::Ask,
        }
    }

    /// Keeps a page `asked` answered, and where it goes on from.
    fn keep(&mut self, asked: &Asked, answer: &Result<Value, TeamError>, latest: bool) {
        let Some(next) = answer.as_ref().ok().and_then(page_cursor) else {
            return;
        };
        if latest {
            self.head = Some(next.to_owned());
        }
        if let (Some(from), Ok(page)) = (&asked.from, answer) {
            self.told.retain(|(told, _)| told != from);
            self.told.push_back((from.clone(), page.clone()));
            if self.told.len() > TOLD {
                self.told.pop_front();
            }
        }
    }
}

impl HeldWatches {
    /// What a window asking the watch at `place` with `body` is given: see
    /// [`HeldWatches`]. `ask` asks the backend, with the body the watch was
    /// begun with, whoever asks it. One that stops waiting stops nobody
    /// else's: the next that waits asks itself.
    async fn join<F, Asking>(&self, place: String, body: Value, ask: F) -> Result<Value, TeamError>
    where
        F: FnOnce(Value) -> Asking,
        Asking: Future<Output = Result<Value, TeamError>>,
    {
        let from = body
            .get("cursor")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let held = {
            let mut places = self.places();
            let here = places.entry(place.clone()).or_default();
            match here.next_for(from.as_deref()) {
                Next::Told(answer) => return Ok(answer),
                Next::Join(held) => held,
                Next::Ask => {
                    let held = Arc::new(Asked {
                        body,
                        from: from.clone(),
                        answer: OnceCell::new(),
                    });
                    here.asking = Some(Arc::clone(&held));
                    held
                }
            }
        };
        let (watches, place, asked) = (self, place.as_str(), &held);
        let answer = held
            .answer
            .get_or_init(|| async move {
                let mut done = Done {
                    watches,
                    place,
                    held: asked,
                };
                let answer = ask(asked.body.clone()).await;
                done.answered(&answer);
                answer
            })
            .await
            .clone();
        // Only a window that starts joins a watch from elsewhere.
        if held.from == from {
            answer
        } else {
            answer.map(as_gap)
        }
    }

    fn places(&self) -> MutexGuard<'_, HashMap<String, Place>> {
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

impl Done<'_> {
    /// Takes it out of those being asked, and keeps the page it came to.
    fn answered(&mut self, answer: &Result<Value, TeamError>) {
        let mut places = self.watches.places();
        let Some(here) = places.get_mut(self.place) else {
            return;
        };
        // One that took over still ends where the watches are, unless
        // another began since.
        let latest = here.asking.is_none() || here.end(self.held);
        here.keep(self.held, answer, latest);
    }
}

impl Drop for Done<'_> {
    fn drop(&mut self) {
        if let Some(here) = self.watches.places().get_mut(self.place) {
            here.end(self.held);
        }
    }
}

impl Place {
    /// Ends `held` as the watch being asked; whether it was.
    fn end(&mut self, held: &Held) -> bool {
        let latest = self
            .asking
            .as_ref()
            .is_some_and(|asking| Arc::ptr_eq(asking, held));
        if latest {
            self.asking = None;
        }
        latest
    }
}

/// Where a watch's page goes on from; `None` for what is no page.
fn page_cursor(answer: &Value) -> Option<&str> {
    (answer.pointer("/answer/answer")? == "watched")
        .then(|| answer.pointer("/answer/with/cursor")?.as_str())
        .flatten()
}

/// A page that tells a window to read again and go on from `cursor`, as a
/// watch that starts is told.
fn gap_from(cursor: &str) -> Value {
    serde_json::json!({ "schemaVersion": 1, "answer": { "answer": "watched", "with": {
        "gap": true, "events": [], "cursor": cursor, "more": false } } })
}

/// A watch's page told as a gap, with nothing of what it holds: the window
/// it is for reads again from where it goes on. A refusal is no page and
/// stays as it is.
fn as_gap(answer: Value) -> Value {
    match page_cursor(&answer) {
        Some(cursor) => gap_from(cursor),
        None => answer,
    }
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
    use std::time::Duration;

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

    /// What a window that starts asks the watch for.
    fn starting() -> Value {
        json!({ "limit": 100 })
    }

    /// Asks the watch at "server a" from `body`, answered with `answer` at
    /// once, and counts what reached the backend in `asked`.
    async fn ask_at(
        watches: &HeldWatches,
        asked: &AtomicUsize,
        body: Value,
        answer: Value,
    ) -> Result<Value, TeamError> {
        watches
            .join("server a".into(), body, |_| async move {
                asked.fetch_add(1, Ordering::SeqCst);
                Ok(answer)
            })
            .await
    }

    /// Windows that ask from one cursor while its watch is being asked wait
    /// for its one answer: the backend holds one request, not one per window.
    #[tokio::test]
    async fn windows_that_ask_from_one_cursor_at_once_share_one_request() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        let (answer, answered) = tokio::sync::oneshot::channel();
        let counted = &asked;
        let first = watches.join("server a".into(), from("c-1"), |_| async move {
            counted.fetch_add(1, Ordering::SeqCst);
            answered.await.expect("the test answers");
            Ok(watched("c-2"))
        });
        let second = ask_at(&watches, &asked, from("c-1"), watched("never"));
        let (first, second, ()) = tokio::join!(first, second, async {
            tokio::task::yield_now().await;
            answer.send(()).expect("the first asks");
        });
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(first, Ok(watched("c-2")));
        assert_eq!(second, first);
        let failed = watches
            .join("server a".into(), from("c-2"), |_| async {
                Err(TeamError::unreachable())
            })
            .await;
        assert_eq!(
            failed,
            Err(TeamError::unreachable()),
            "where the answer goes on is asked anew, and a failure comes back as it is"
        );
    }

    /// A window behind the others is told at once the pages they were told,
    /// one after the other, and is never told a gap for it.
    #[tokio::test]
    async fn a_window_behind_is_told_the_pages_the_others_were_at_once() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        ask_at(&watches, &asked, from("c-1"), watched("c-2"))
            .await
            .unwrap();
        ask_at(&watches, &asked, from("c-2"), watched("c-3"))
            .await
            .unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        let behind = ask_at(&watches, &asked, from("c-1"), watched("never")).await;
        assert_eq!(behind, Ok(watched("c-2")));
        let next = ask_at(&watches, &asked, from("c-2"), watched("never")).await;
        assert_eq!(next, Ok(watched("c-3")));
        assert_eq!(asked.load(Ordering::SeqCst), 2, "nothing more was asked");
    }

    /// A window that starts, or asks from a cursor nobody here was given, is
    /// told at once to read again and go on from where the others are: it
    /// never waits on a watch held for others.
    #[tokio::test]
    async fn one_that_starts_or_is_lost_reads_again_from_where_the_others_are_at_once() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        ask_at(&watches, &asked, from("c-1"), watched("c-2"))
            .await
            .unwrap();
        for body in [starting(), from("c-lost")] {
            let told = ask_at(&watches, &asked, body, watched("never")).await;
            assert_eq!(told, Ok(gap_from("c-2")));
        }
        let (answer, answered) = tokio::sync::oneshot::channel();
        let counted = &asked;
        let held = watches.join("server a".into(), from("c-2"), |_| async move {
            counted.fetch_add(1, Ordering::SeqCst);
            answered.await.expect("the test answers");
            Ok(watched("c-3"))
        });
        let (held, starts) = tokio::join!(held, async {
            tokio::task::yield_now().await;
            let starts = ask_at(&watches, &asked, starting(), watched("never")).await;
            answer.send(()).expect("the watch is held");
            starts
        });
        assert_eq!(starts, Ok(gap_from("c-2")), "told while the watch is held");
        assert_eq!(held, Ok(watched("c-3")));
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    /// Windows that start together share the first watch, which is answered
    /// at once; one with a cursor joins it too, and is told it as a gap.
    #[tokio::test]
    async fn windows_that_start_together_share_the_first_watch() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        let (answer, answered) = tokio::sync::oneshot::channel();
        let counted = &asked;
        let first = watches.join("server a".into(), starting(), |body| async move {
            assert_eq!(body, starting());
            counted.fetch_add(1, Ordering::SeqCst);
            answered.await.expect("the test answers");
            Ok(watched("c-1"))
        });
        let (first, second, cursored, ()) = tokio::join!(
            first,
            ask_at(&watches, &asked, starting(), watched("never")),
            ask_at(&watches, &asked, from("c-9"), watched("never")),
            async {
                tokio::task::yield_now().await;
                answer.send(()).expect("the first asks");
            },
        );
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(first, Ok(watched("c-1")));
        assert_eq!(second, first);
        assert_eq!(
            cursored,
            Ok(gap_from("c-1")),
            "a gap holds nothing of the page"
        );
    }

    /// A refusal or a failure is no page: it is told to everyone as it is,
    /// and is not kept for a window behind.
    #[tokio::test]
    async fn only_a_page_is_told_as_a_gap_or_kept() {
        let refused = json!({ "schemaVersion": 1, "refused": { "reason": "personal_off" } });
        assert_eq!(as_gap(refused.clone()), refused);
        assert_eq!(as_gap(watched("c-1")), gap_from("c-1"));
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        let told = ask_at(&watches, &asked, from("c-1"), refused.clone()).await;
        assert_eq!(told, Ok(refused));
        let again = ask_at(&watches, &asked, from("c-1"), watched("c-2")).await;
        assert_eq!(again, Ok(watched("c-2")));
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    /// Only the latest pages are kept: a window further behind reads again.
    #[tokio::test]
    async fn a_window_too_far_behind_reads_again() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        for page in 0..=TOLD {
            let (asked_from, next) = (format!("c-{page}"), format!("c-{}", page + 1));
            ask_at(&watches, &asked, from(&asked_from), watched(&next))
                .await
                .unwrap();
        }
        let head = format!("c-{}", TOLD + 1);
        let oldest = ask_at(&watches, &asked, from("c-0"), watched("never")).await;
        assert_eq!(oldest, Ok(gap_from(&head)));
        let kept = ask_at(&watches, &asked, from("c-1"), watched("never")).await;
        assert_eq!(kept, Ok(watched("c-2")));
    }

    /// The watch of another backend or person is asked beside one held.
    #[tokio::test]
    async fn a_watch_elsewhere_is_asked_beside_one_held() {
        let watches = HeldWatches::default();
        let (answer_a, answered_a) = tokio::sync::oneshot::channel();
        let a = watches.join("server a".into(), from("c-1"), |_| async {
            answered_a.await.expect("the test answers");
            Ok(watched("a"))
        });
        let b = async {
            let b = watches
                .join("server b".into(), from("c-1"), |_| async {
                    Ok(watched("b"))
                })
                .await;
            answer_a.send(()).expect("a asks");
            b
        };
        let both = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(a, b) });
        let (a, b) = both.await.expect("b is answered while a waits");
        assert_eq!(a, Ok(watched("a")));
        assert_eq!(b, Ok(watched("b")));
    }

    /// A window that waited for another's watch asks it itself once that
    /// window stops waiting, with the body that watch was begun with.
    #[tokio::test]
    async fn one_that_waited_asks_itself_when_the_first_stops_waiting() {
        let watches = HeldWatches::default();
        let mut first =
            Box::pin(watches.join("server a".into(), starting(), |_| std::future::pending()));
        let mut second =
            Box::pin(
                watches.join("server a".into(), from("c-4"), |body| async move {
                    assert_eq!(body, starting(), "asked as the watch was begun");
                    Ok(watched("c-1"))
                }),
            );
        tokio::select! {
            biased;
            _ = &mut first => unreachable!("the first is never answered"),
            _ = &mut second => unreachable!("the second waits for the first"),
            () = tokio::task::yield_now() => {}
        }
        drop(first);
        assert_eq!(second.await, Ok(gap_from("c-1")));
        let asked = AtomicUsize::new(0);
        let next = ask_at(&watches, &asked, from("c-1"), watched("c-2")).await;
        assert_eq!(
            next,
            Ok(watched("c-2")),
            "nothing of either is left to join"
        );
    }

    /// A backend as a watch meets it: each answer seals a cursor of its own,
    /// one without a cursor is answered at once with a gap, and one with a
    /// cursor waits a while for what happens after it.
    #[derive(Default)]
    struct Host {
        log: Mutex<Log>,
        happened: tokio::sync::Notify,
        held: AtomicUsize,
        most_held: AtomicUsize,
        started: AtomicUsize,
    }

    #[derive(Default)]
    struct Log {
        seq: u64,
        sealed: u64,
        cursors: HashMap<String, u64>,
    }

    impl Log {
        fn page(&mut self, gap: bool, after: u64) -> Value {
            self.sealed += 1;
            let cursor = format!("sealed-{}", self.sealed);
            self.cursors.insert(cursor.clone(), self.seq);
            let events: Vec<u64> = (after + 1..=self.seq).collect();
            json!({ "schemaVersion": 1, "answer": { "answer": "watched", "with": {
                "gap": gap, "events": events, "cursor": cursor, "more": false } } })
        }
    }

    impl Host {
        const HOLD: Duration = Duration::from_millis(40);

        fn happen(&self) {
            self.log.lock().unwrap().seq += 1;
            self.happened.notify_waiters();
        }

        fn now(&self) -> u64 {
            self.log.lock().unwrap().seq
        }

        async fn watch(&self, body: Value) -> Result<Value, TeamError> {
            let held = self.held.fetch_add(1, Ordering::SeqCst) + 1;
            self.most_held.fetch_max(held, Ordering::SeqCst);
            let until = tokio::time::Instant::now() + Self::HOLD;
            let answer = loop {
                let happened = self.happened.notified();
                tokio::pin!(happened);
                happened.as_mut().enable();
                {
                    let mut log = self.log.lock().unwrap();
                    let cursor = body.get("cursor").and_then(Value::as_str);
                    let Some(after) = cursor.and_then(|cursor| log.cursors.get(cursor).copied())
                    else {
                        self.started.fetch_add(1, Ordering::SeqCst);
                        let now = log.seq;
                        break log.page(true, now);
                    };
                    if log.seq > after || tokio::time::Instant::now() >= until {
                        break log.page(false, after);
                    }
                }
                tokio::select! {
                    () = happened => {}
                    () = tokio::time::sleep_until(until) => {}
                }
            };
            self.held.fetch_sub(1, Ordering::SeqCst);
            Ok(answer)
        }
    }

    /// A window's watch as the app's client runs it: from the cursor of the
    /// last page, a gap read as reading everything again, `pace` between
    /// watches. What it has seen, and how many gaps it was told after its
    /// first.
    async fn window(
        watches: &HeldWatches,
        backend: &Host,
        pace: Duration,
        all: u64,
    ) -> (u64, usize) {
        let (mut cursor, mut seen, mut gaps) = (None::<String>, 0, 0);
        while seen < all {
            let body = match &cursor {
                Some(cursor) => from(cursor),
                None => starting(),
            };
            let answer = watches
                .join("server a".into(), body, |body| backend.watch(body))
                .await
                .expect("answered");
            let page = &answer["answer"]["with"];
            if page["gap"] == true {
                gaps += usize::from(cursor.is_some());
                seen = seen.max(backend.now());
            }
            for event in page["events"].as_array().expect("events") {
                seen = seen.max(event.as_u64().expect("a seq"));
            }
            cursor = Some(page["cursor"].as_str().expect("a cursor").to_owned());
            tokio::time::sleep(pace).await;
        }
        (seen, gaps)
    }

    /// Two windows that watch at their own pace while things happen, and a
    /// third that comes later, hold one watch at the backend at a time; each
    /// sees everything, none is told a gap after its first, and only the
    /// first window that started asked the backend from nothing.
    #[tokio::test]
    async fn windows_at_their_own_pace_hold_one_watch_and_see_everything() {
        const ALL: u64 = 40;
        let watches = HeldWatches::default();
        let backend = Host::default();
        let run = async {
            tokio::join!(
                window(&watches, &backend, Duration::ZERO, ALL),
                window(&watches, &backend, Duration::from_millis(6), ALL),
                async {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    window(&watches, &backend, Duration::from_millis(3), ALL).await
                },
                async {
                    for _ in 0..ALL {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        backend.happen();
                    }
                },
            )
        };
        let (a, b, late, ()) = tokio::time::timeout(Duration::from_secs(20), run)
            .await
            .expect("every window sees everything");
        assert_eq!([a, b, late], [(ALL, 0); 3]);
        assert_eq!(backend.most_held.load(Ordering::SeqCst), 1);
        assert_eq!(backend.started.load(Ordering::SeqCst), 1);
    }
}
