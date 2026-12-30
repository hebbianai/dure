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

use dure_phone_hub::permission::PhonePermission;
use dure_phone_hub::roundtrip::{Deliver, PendingRoundTrips, RoundTrip};
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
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
    /// Ask the main window, giving it `within` to answer and never more than
    /// the kind's deadline, or say at once that nobody can answer. A hub in
    /// this process gives the whole deadline; one the backend hosts gives
    /// what it has left (`linked.rs`).
    ///
    /// An emit succeeds with no window listening, so it alone cannot tell the
    /// phone that Dure's window is closed; the window has to be looked up.
    pub(super) fn ask<Q: Serialize + Clone>(
        &self,
        request: Q,
        within: Duration,
        permission: &PhonePermission,
    ) -> T {
        let _awake = crate::awake::for_request(&self.app);
        let within = within.min(T::DEADLINE);
        let answer_within_ms = u64::try_from(within.as_millis()).unwrap_or(u64::MAX);
        self.pending.ask(within, |request_id| {
            let dispatch = Dispatch {
                request_id,
                answer_within_ms,
                request,
            };
            // The window acts on it at once, so this is the last moment to ask.
            permission.holds()
                && self.app.get_webview_window(MAIN_WINDOW).is_some()
                && self.app.emit_to(MAIN_WINDOW, T::EVENT, dispatch).is_ok()
        })
    }
}

/// Every kind reaches the screen the same way; what differs is in `T`.
impl<Q: Serialize + Clone, T: RoundTrip + Send> Deliver<Q, T> for ScreenRoundTrip<T> {
    fn deliver(&self, request: Q, permission: &PhonePermission) -> T {
        self.ask(request, T::DEADLINE, permission)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use dure_hub_protocol::agent_remove::HubAgentRemoveResult;
    use dure_hub_protocol::agent_setting::HubAgentSettingResult;
    use dure_hub_protocol::provider_move::HubProviderMoveResult;
    use dure_hub_protocol::session_account::HubSessionAccountResult;
    use dure_hub_protocol::start_agent::HubStartAgentResult;
    use dure_hub_protocol::{HubFileDiffResult, HubGitStatusResult};
    use std::fmt::Debug;
    use std::time::{Duration, Instant};
    use tauri::Listener as _;

    /// With no main window, a question gets this kind's `undeliverable` at
    /// once, and the seat is not left waiting for an answer.
    fn answers_at_once_without_a_main_window<T: RoundTrip + PartialEq + Debug>() {
        let app = tauri::test::mock_app();
        let pending = Arc::new(PendingRoundTrips::<T>::default());
        let started = Instant::now();

        let answer = round_trip(app.handle(), &pending).ask(
            serde_json::json!({}),
            T::DEADLINE,
            &PhonePermission::always(),
        );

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
        answers_at_once_without_a_main_window::<HubStartAgentResult>();
        answers_at_once_without_a_main_window::<HubSessionAccountResult>();
        answers_at_once_without_a_main_window::<HubProviderMoveResult>();
        answers_at_once_without_a_main_window::<HubAgentSettingResult>();
        answers_at_once_without_a_main_window::<HubAgentRemoveResult>();
    }

    /// The main window acts on what it hears, so nothing of a removed phone reaches it.
    #[test]
    fn the_main_window_hears_nothing_from_a_removed_phone() {
        let app = tauri::test::mock_app();
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let (heard, hears) = std::sync::mpsc::channel();
        window.listen(HubGitStatusResult::EVENT, move |event| {
            let _ = heard.send(event.payload().to_string());
        });
        let pending = Arc::new(PendingRoundTrips::<HubGitStatusResult>::default());
        let removed = PhonePermission::told_by(|| false);

        let trip = round_trip(app.handle(), &pending);
        let answer = trip.ask(serde_json::json!({}), Duration::from_secs(2), &removed);

        assert_eq!(answer, HubGitStatusResult::undeliverable());
        assert!(hears.try_recv().is_err());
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

        let answer = round_trip(app.handle(), &pending).ask(
            serde_json::json!({ "agent_id": "agent-1" }),
            HubAgentSettingResult::DEADLINE,
            &PhonePermission::always(),
        );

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

        let answer = round_trip(app.handle(), &pending).ask(
            serde_json::json!({}),
            HubAgentSettingResult::DEADLINE,
            &PhonePermission::always(),
        );

        assert_eq!(answer, HubAgentSettingResult::undeliverable());
    }
}
