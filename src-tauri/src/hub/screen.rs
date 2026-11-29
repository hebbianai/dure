//! The screen's side of every round trip: hand the phone's question to the
//! main window and wait for its answer.
//!
//! Only the screen can answer. The change list comes from the webview that
//! holds the table from session id to worktree, a launch runs the screen's
//! spawn saga, and so on. So this side only delivers and waits.
//!
//! # Why only the main window
//!
//! Each `useHub*` hook answers in the main window alone (`isMainWindow`), so
//! that a write such as a launch happens once per press. With that window
//! closed nobody answers, even while another window is open, and the phone
//! should hear so at once rather than after the deadline (#888).
//!
//! What differs from kind to kind is only what [`RoundTrip`] holds: the
//! namespace, the event the screen listens to, the deadline and what to say
//! when the screen did not answer. Copying this delivery per kind would put
//! "no screen heard it, so answer at once" in several places, and a copy that
//! forgot it would show on no screen: the phone would only wait.

use super::agent_setting::{AgentSettingRequest, AgentSettingSink};
use super::file_diff::{FileDiffRequest, FileDiffSink};
use super::git_status::{GitStatusRequest, GitStatusSink};
use super::roundtrip::{PendingRoundTrips, RoundTrip};
use super::session_account::{SessionAccountRequest, SessionAccountSink};
use super::session_file::{SessionFileRequest, SessionFileSink};
use super::start_agent::{StartAgentRequest, StartAgentSink};
use dure_hub_protocol::agent_setting::HubAgentSettingResult;
use dure_hub_protocol::session_account::HubSessionAccountResult;
use dure_hub_protocol::session_file::SessionFileResult;
use dure_hub_protocol::start_agent::HubStartAgentResult;
use dure_hub_protocol::{HubFileDiffResult, HubGitStatusResult};
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, Emitter as _, Manager as _, Runtime};

/// The one window whose hooks answer the hub. `tauri.conf.json` gives it no
/// label, so this is Tauri's default.
const MAIN_WINDOW: &str = "main";

/// The screen's side of one kind of round trip.
pub(super) struct ScreenRoundTrip<T, R: Runtime = tauri::Wry> {
    app: AppHandle<R>,
    pending: Arc<PendingRoundTrips<T>>,
}

/// What goes to the screen: the question, the name its answer comes back
/// under, and how long the hub listens for that answer.
///
/// The name is given by the side that holds the waiting table. If phones
/// named their questions, two phones sending the same name would get each
/// other's answers.
#[derive(Clone, Serialize)]
struct Dispatch<'a, Q> {
    request_id: &'a str,
    /// A screen that watches slow work stops watching inside this and says
    /// the work is still running, rather than leaving the hub to say nothing
    /// came back.
    answer_within_ms: u64,
    #[serde(flatten)]
    request: Q,
}

/// The screen's side of one kind, answering from `pending`.
pub(super) fn round_trip<T: RoundTrip, R: Runtime>(
    app: &AppHandle<R>,
    pending: &Arc<PendingRoundTrips<T>>,
) -> Arc<ScreenRoundTrip<T, R>> {
    Arc::new(ScreenRoundTrip {
        app: app.clone(),
        pending: Arc::clone(pending),
    })
}

impl<T: RoundTrip, R: Runtime> ScreenRoundTrip<T, R> {
    /// Ask the main window, or say at once that nobody can answer.
    ///
    /// An emit succeeds with no window listening, so it alone cannot tell the
    /// phone that Dure's window is closed; the window has to be looked up.
    fn ask<Q: Serialize + Clone>(&self, request: Q) -> T {
        let answer_within_ms = u64::try_from(T::DEADLINE.as_millis()).unwrap_or(u64::MAX);
        self.pending.ask(|request_id| {
            let dispatch = Dispatch {
                request_id,
                answer_within_ms,
                request,
            };
            self.app.get_webview_window(MAIN_WINDOW).is_some()
                && self.app.emit_to(MAIN_WINDOW, T::EVENT, dispatch).is_ok()
        })
    }
}

impl GitStatusSink for ScreenRoundTrip<HubGitStatusResult> {
    fn deliver(&self, request: GitStatusRequest) -> HubGitStatusResult {
        self.ask(request)
    }
}

impl StartAgentSink for ScreenRoundTrip<HubStartAgentResult> {
    fn deliver(&self, request: StartAgentRequest) -> HubStartAgentResult {
        self.ask(request)
    }
}

impl FileDiffSink for ScreenRoundTrip<HubFileDiffResult> {
    fn deliver(&self, request: FileDiffRequest) -> HubFileDiffResult {
        self.ask(request)
    }
}

impl SessionFileSink for ScreenRoundTrip<SessionFileResult> {
    fn deliver(&self, request: SessionFileRequest) -> SessionFileResult {
        self.ask(request)
    }
}

impl SessionAccountSink for ScreenRoundTrip<HubSessionAccountResult> {
    fn deliver(&self, request: SessionAccountRequest) -> HubSessionAccountResult {
        self.ask(request)
    }
}

impl AgentSettingSink for ScreenRoundTrip<HubAgentSettingResult> {
    fn deliver(&self, request: AgentSettingRequest) -> HubAgentSettingResult {
        self.ask(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Debug;
    use std::time::{Duration, Instant};
    use tauri::Listener as _;

    /// With no main window, a question gets this kind's `undeliverable` at
    /// once, and the seat is not left waiting for an answer.
    fn answers_at_once_without_a_main_window<T: RoundTrip + PartialEq + Debug>() {
        let app = tauri::test::mock_app();
        let pending = Arc::new(PendingRoundTrips::<T>::default());
        let started = Instant::now();

        let answer = round_trip(app.handle(), &pending).ask(serde_json::json!({}));

        assert_eq!(answer, T::undeliverable(), "{}", T::PREFIX);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{} waited {:?}",
            T::PREFIX,
            started.elapsed()
        );
    }

    /// The phone hears "Dure isn't open on the computer" at once, for every
    /// kind, instead of a transport timeout after the deadline.
    #[test]
    fn every_kind_answers_at_once_when_no_main_window_is_open() {
        answers_at_once_without_a_main_window::<HubGitStatusResult>();
        answers_at_once_without_a_main_window::<HubFileDiffResult>();
        answers_at_once_without_a_main_window::<SessionFileResult>();
        answers_at_once_without_a_main_window::<HubStartAgentResult>();
        answers_at_once_without_a_main_window::<HubSessionAccountResult>();
        answers_at_once_without_a_main_window::<HubAgentSettingResult>();
    }

    /// The main window gets the question with the trip's name and the kind's
    /// deadline, and its answer reaches the phone.
    #[test]
    fn the_main_window_hears_the_question_and_its_deadline() {
        let app = tauri::test::mock_app();
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .expect("mock main window");
        let pending = Arc::new(PendingRoundTrips::<HubAgentSettingResult>::default());
        let answering = Arc::clone(&pending);
        window.listen(HubAgentSettingResult::EVENT, move |event| {
            let dispatch: serde_json::Value =
                serde_json::from_str(event.payload()).expect("dispatch is JSON");
            assert_eq!(dispatch["answer_within_ms"], 8_000);
            assert_eq!(dispatch["agent_id"], "agent-1");
            let request_id = dispatch["request_id"].as_str().expect("named");
            assert!(answering.settle(request_id, HubAgentSettingResult::applied()));
        });

        let answer =
            round_trip(app.handle(), &pending).ask(serde_json::json!({ "agent_id": "agent-1" }));

        assert_eq!(answer, HubAgentSettingResult::applied());
    }

    /// Another window does not stand in for the main one: its hooks do not
    /// answer, so waiting on it would leave the phone waiting for nothing.
    #[test]
    fn another_window_alone_does_not_count_as_the_screen() {
        let app = tauri::test::mock_app();
        tauri::WebviewWindowBuilder::new(&app, "win-1-1", Default::default())
            .build()
            .expect("mock secondary window");
        let pending = Arc::new(PendingRoundTrips::<HubAgentSettingResult>::default());

        let answer = round_trip(app.handle(), &pending).ask(serde_json::json!({}));

        assert_eq!(answer, HubAgentSettingResult::undeliverable());
    }
}
