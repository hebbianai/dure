//! The round trips this desktop answers for a hub the backend hosts (#1246).
//!
//! A hub in the backend asks the desktop's screen over the screen link, one
//! stream per question (`dure_phone_hub::screen_link`). Each question goes to
//! the main window the way a question of the hub in this process does
//! (`screen.rs`), from the same waiting table, and the same `hub_*_result`
//! commands settle it. The only difference is the wait: the backend's hub
//! gives what is left of the phone's, and the main window is told that.

use super::commands::HubState;
use super::screen::{round_trip, ScreenRoundTrip};
use dure_phone_hub::roundtrip::PendingRoundTrips;
use dure_phone_hub::screen_link::screen::{answer_round_trip, refuse_older_session_file};
use dure_phone_hub::screen_link::wire::OLDER_SESSION_FILE;
use dure_phone_hub::screen_link::LinkStream;
use dure_phone_hub::screen_link::ScreenKind;
use std::sync::Arc;
use tauri::{AppHandle, Runtime};

/// One kind's answer to a question the screen link hands over.
type Answer = Box<dyn Fn(LinkStream) + Send + Sync>;

/// Every round trip this desktop answers over the screen link, by the name
/// the hub asks it by.
pub(super) struct LinkedRoundTrips(Vec<(&'static str, Answer)>);

impl LinkedRoundTrips {
    /// The kinds the screen answers, from its waiting tables in `state`:
    /// those it answers for the hub in this process too. And one only an
    /// older backend asks: an older phone's file, which no screen saves now.
    pub(super) fn of<R: Runtime>(app: &AppHandle<R>, state: &HubState) -> Self {
        Self(vec![
            linked(app, &state.pending_status),
            linked(app, &state.pending_launch),
            linked(app, &state.pending_diff),
            linked(app, &state.pending_account),
            linked(app, &state.pending_provider_move),
            linked(app, &state.pending_agent_setting),
            linked(app, &state.pending_agent_remove),
            (
                OLDER_SESSION_FILE,
                Box::new(|stream| refuse_older_session_file(stream, &older_backend())),
            ),
        ])
    }

    /// The names the screen tells the hub it answers.
    pub(super) fn serves(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.0.iter().map(|(serves, _)| *serves)
    }

    /// Answer the question of kind `serves` on `stream`. False when it is no
    /// round trip this desktop answers.
    pub(super) fn answer(&self, serves: &str, stream: LinkStream) -> bool {
        let Some((_, answer)) = self.0.iter().find(|(kind, _)| *kind == serves) else {
            return false;
        };
        answer(stream);
        true
    }
}

/// Why an older backend on this computer cannot take a picture an older
/// phone pastes, and what fixes it (#1779). That backend still asks this
/// screen to save it; the hub saves pastes itself since. Dure activates its
/// own backend as it starts, so reopening it updates the service.
fn older_backend() -> String {
    let computer = dure_phone_hub::host::this_box_label();
    format!(
        "The background service on {computer} runs an older version of Dure and can't \
         save pasted pictures. Quit and reopen Dure on {computer} to update it, then paste again"
    )
}

fn linked<T: ScreenKind + 'static, R: Runtime>(
    app: &AppHandle<R>,
    pending: &Arc<PendingRoundTrips<T>>,
) -> (&'static str, Answer) {
    let trip: Arc<ScreenRoundTrip<T, R>> = round_trip(app, pending);
    (
        T::PREFIX,
        Box::new(move |stream| {
            answer_round_trip::<T>(stream, |question, within, permission| {
                trip.ask(question, within, permission)
            });
        }),
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use dure_hub_protocol::agent_remove::HubAgentRemoveResult;
    use dure_hub_protocol::agent_setting::HubAgentSettingResult;
    use dure_hub_protocol::frame;
    use dure_hub_protocol::provider_move::HubProviderMoveResult;
    use dure_hub_protocol::session_account::HubSessionAccountResult;
    use dure_hub_protocol::start_agent::HubStartAgentResult;
    use dure_hub_protocol::{HubFileDiffResult, HubGitStatusResult};
    use dure_phone_hub::roundtrip::RoundTrip;
    use dure_phone_hub::screen_link::wire::RoundTripRequest;
    use std::io::Write as _;
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};
    use tauri::Listener as _;

    /// The hub's end of one question's stream: the question is written, and
    /// the answer comes back in the kind's codec.
    fn ask<T: ScreenKind>(
        answers: &LinkedRoundTrips,
        within_ms: u64,
        request: serde_json::Value,
    ) -> Option<T> {
        let (mut hub, screen) = UnixStream::pair().unwrap();
        let question = RoundTripRequest {
            answer_within_ms: within_ms,
            request,
        };
        hub.write_all(&frame::encode(&question, T::MAX_REQUEST_BYTES).unwrap())
            .unwrap();
        assert!(answers.answer(T::PREFIX, screen));
        T::read_answer(&mut hub)
    }

    /// The screen tells the hub it answers the five kinds the hub asks it,
    /// by the names the hub asks them by, and the one an older backend asks.
    #[test]
    fn the_screen_answers_every_kind_the_hub_asks_it() {
        let app = tauri::test::mock_app();
        let answers = LinkedRoundTrips::of(app.handle(), &HubState::default());
        let mut serves: Vec<_> = answers.serves().collect();
        serves.sort_unstable();
        let mut expected = vec![
            HubGitStatusResult::PREFIX,
            HubStartAgentResult::PREFIX,
            HubFileDiffResult::PREFIX,
            HubSessionAccountResult::PREFIX,
            HubProviderMoveResult::PREFIX,
            HubAgentSettingResult::PREFIX,
            HubAgentRemoveResult::PREFIX,
            OLDER_SESSION_FILE,
        ];
        expected.sort_unstable();
        assert_eq!(serves, expected);
        let (_, screen) = UnixStream::pair().unwrap();
        assert!(!answers.answer("remote-attach", screen));
    }

    /// A question from the backend's hub reaches the main window as one from
    /// this desktop's hub does, with the time that hub has left, and the
    /// answer goes back.
    #[test]
    fn the_main_window_hears_the_question_with_the_time_the_hub_has_left() {
        let app = tauri::test::mock_app();
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .expect("mock main window");
        let state = HubState::default();
        let pending = Arc::clone(&state.pending_agent_setting);
        window.listen(HubAgentSettingResult::EVENT, move |event| {
            let dispatch: serde_json::Value =
                serde_json::from_str(event.payload()).expect("dispatch is JSON");
            assert_eq!(dispatch["answer_within_ms"], 3_000);
            assert_eq!(dispatch["agent_id"], "agent-1");
            let request_id = dispatch["request_id"].as_str().expect("named");
            assert!(pending.settle(request_id, HubAgentSettingResult::applied()));
        });
        let answers = LinkedRoundTrips::of(app.handle(), &state);

        let answer = ask::<HubAgentSettingResult>(
            &answers,
            3_000,
            serde_json::json!({ "agent_id": "agent-1" }),
        );

        assert_eq!(answer, Some(HubAgentSettingResult::applied()));
    }

    /// An older backend still asks this screen to save an older phone's
    /// file: the file is read off whole, and the answer says the backend is
    /// the older version and how to update it.
    #[test]
    fn an_older_backends_file_is_refused_with_how_to_update_it() {
        use dure_hub_protocol::session_file::{SessionFileResult, MAX_RESULT_BYTES};
        use dure_phone_hub::screen_link::wire::MAX_OLDER_SESSION_FILE_BYTES;
        let app = tauri::test::mock_app();
        let answers = LinkedRoundTrips::of(app.handle(), &HubState::default());
        let (hub, screen) = UnixStream::pair().unwrap();
        let question = RoundTripRequest {
            answer_within_ms: 16_000,
            request: serde_json::json!({
                "session_id": "session-1",
                "file": { "fileName": "pasted.png", "dataB64": "A".repeat(4 * 1024 * 1024) },
            }),
        };
        let framed = frame::encode(&question, MAX_OLDER_SESSION_FILE_BYTES).unwrap();
        let sending = std::thread::spawn(move || {
            let mut hub = hub;
            hub.write_all(&framed).unwrap();
            hub
        });
        assert!(answers.answer(OLDER_SESSION_FILE, screen));
        let mut hub = sending.join().unwrap();
        let answer: SessionFileResult = frame::read(&mut hub, MAX_RESULT_BYTES).unwrap();
        let SessionFileResult::Refused { detail, code: None } = answer else {
            panic!("not refused: {answer:?}");
        };
        assert!(detail.contains("older version"), "{detail}");
        assert!(detail.contains("Quit and reopen Dure"), "{detail}");
    }

    /// With the main window closed, every kind is answered at once with its
    /// `undeliverable`, as the hub in this process answers it.
    #[test]
    fn with_no_main_window_every_kind_is_undeliverable_at_once() {
        let app = tauri::test::mock_app();
        let answers = LinkedRoundTrips::of(app.handle(), &HubState::default());
        let started = Instant::now();
        let json = serde_json::json!({});

        assert_eq!(
            ask::<HubGitStatusResult>(&answers, 16_000, json.clone()),
            Some(HubGitStatusResult::undeliverable())
        );
        assert_eq!(
            ask::<HubFileDiffResult>(&answers, 16_000, json.clone()),
            Some(HubFileDiffResult::undeliverable())
        );
        assert_eq!(
            ask::<HubStartAgentResult>(&answers, 16_000, json.clone()),
            Some(HubStartAgentResult::undeliverable())
        );
        assert_eq!(
            ask::<HubSessionAccountResult>(&answers, 16_000, json.clone()),
            Some(HubSessionAccountResult::undeliverable())
        );
        assert_eq!(
            ask::<HubProviderMoveResult>(&answers, 16_000, json.clone()),
            Some(HubProviderMoveResult::undeliverable())
        );
        assert_eq!(
            ask::<HubAgentSettingResult>(&answers, 8_000, json.clone()),
            Some(HubAgentSettingResult::undeliverable())
        );
        assert_eq!(
            ask::<HubAgentRemoveResult>(&answers, 8_000, json),
            Some(HubAgentRemoveResult::undeliverable())
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{:?}",
            started.elapsed()
        );
    }
}
