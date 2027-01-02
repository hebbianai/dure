//! The desktop app behind the task that owns its phone connection (#1246,
//! design v2 4.1–4.4).
//!
//! What to do is decided in `dure_phone_hub::app_host`: when an earlier
//! version's identity moves to the backend, and when the app attaches as the
//! screen of the backend's hub. Here is only how this app does it: its backend,
//! its data directory and its windows. The app hosts no hub of its own.

use super::backend_hub::{BackendHub, BackendHubError, BackendHubStatus};
use super::commands::HubState;
use super::desktop_host::TransportBackend;
use super::linked::LinkedRoundTrips;
use super::phones::DEFAULT_RELAY_ENDPOINT;
use super::screen_answers::ScreenAnswers;
use super::server_messages::AppServers;
use crate::dure_backend_coordinator::{DureBackendCoordinator, ManagedBackendCoordinatorHandle};
use dure_phone_hub::app_host::app_data::AppData;
use dure_phone_hub::app_host::task::{AppEffects, HandOverError, HostTask, OnEnd};
use dure_phone_hub::app_host::{self, Action, AppFacts, HostState, ScreenAddress};
use dure_phone_hub::host::ListedBox;
use dure_phone_hub::screen_link::LinkStream;
use dure_phone_hub::screen_link::screen::{self, Address, Answers, Attachment};
use dure_phone_hub::terminal_width::{self, Snapshot};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter as _, Manager as _};

/// Start the task that owns this app's phone connection. Everything that asks
/// something of it goes through [`task`].
pub fn start(app: &AppHandle) -> Result<(), String> {
    let backend = app.state::<DureBackendCoordinator>().handle();
    let (task, work) = HostTask::new(Desktop {
        hub: BackendHub::local(app)?,
        app_data: AppData::new(super::commands::hub_root(app)?),
        channel: crate::app_instance::current()?.channel().name.clone(),
        backend: backend.clone(),
        app: app.clone(),
    });
    app.state::<HubState>()
        .task
        .set(task.clone())
        .map_err(|_| "The phone connection was already started".to_string())?;
    tauri::async_runtime::spawn(work);
    super::commands::take_back_left_open(app);
    tauri::async_runtime::spawn(super::host_account::tell_proven(app.clone()));
    tauri::async_runtime::spawn(async move {
        backend.each_time_ready(|| task.decide()).await;
    });
    Ok(())
}

/// The task, for a command.
pub(super) fn task(app: &AppHandle) -> Result<HostTask, String> {
    app.state::<HubState>()
        .task
        .get()
        .cloned()
        .ok_or_else(|| "The phone connection is not ready yet".to_string())
}

struct Desktop {
    app: AppHandle,
    backend: ManagedBackendCoordinatorHandle,
    hub: BackendHub,
    app_data: AppData,
    channel: String,
}

impl Desktop {
    /// Run `work` where it may wait, with this app.
    fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&AppHandle) -> Result<T, String> + Send + 'static,
    ) -> impl Future<Output = Result<T, String>> + Send {
        let app = self.app.clone();
        let running = tauri::async_runtime::spawn_blocking(move || work(&app));
        async move { running.await.map_err(|error| error.to_string())? }
    }
}

impl AppEffects for Desktop {
    type Attachment = Arc<Attachment>;

    async fn startup_settled(&self) {
        // One that failed is tried again by the coordinator, which says so when
        // it worked (`each_time_ready`). The task answers nobody meanwhile, so
        // it goes on after the first attempt.
        let _ = self.backend.wait_for_first_start_attempt().await;
    }

    fn facts(&self) -> AppFacts {
        AppFacts {
            channel: self.channel.clone(),
            stable: self.channel == crate::app_channel::STABLE_CHANNEL,
            handed_over: self.app_data.handed_over(),
            in_app_on: super::autostart::load(self.app_data.directory()).is_some(),
        }
    }

    async fn backend(&self) -> app_host::BackendHub {
        if self.backend.wait_for_first_start_attempt().await.is_err() {
            return app_host::BackendHub::NoAnswer;
        }
        heard(super::team_switch::status(&self.app, &self.hub).await)
    }

    async fn hand_over(&self) -> Result<(), HandOverError> {
        self.app_data
            .complete_identity()
            .map_err(|error| HandOverError::Refused(error.to_string()))?;
        let relay = super::autostart::load(self.app_data.directory())
            .and_then(|record| record.relay_endpoint)
            .unwrap_or_else(|| DEFAULT_RELAY_ENDPOINT.to_string());
        match self.hub.enable(&relay).await {
            Ok(_) => Ok(()),
            Err(error) if answer_lost(&error) => Err(HandOverError::Unknown),
            Err(error) => Err(HandOverError::Refused(error.to_string())),
        }
    }

    fn mark_handed_over(&self) {
        if let Err(error) = self.app_data.mark_handed_over() {
            eprintln!("[hub] Could not note that the phones moved to the backend: {error}");
        }
    }

    async fn attach(
        &self,
        screen: &ScreenAddress,
        features: &[String],
        ended: OnEnd,
    ) -> Result<Arc<Attachment>, String> {
        let (screen, channel) = (screen.clone(), self.channel.clone());
        let takes = takes_alert_rules(features);
        let attached = self
            .blocking(move |app| attach(app, screen, &channel, takes, ended))
            .await?;
        // The task attaches to each backend once, when its hub hosts.
        let hosts_again = super::team_commands::hosts_again(self.app.clone(), features.to_vec());
        tauri::async_runtime::spawn(hosts_again);
        Ok(attached)
    }

    async fn act(&self, action: Action) -> Result<(), String> {
        match action {
            Action::TurnOnHere => self
                .hub
                .enable(DEFAULT_RELAY_ENDPOINT)
                .await
                .map(drop)
                .map_err(|error| error.to_string()),
            Action::StartOver => self
                .hub
                .start_over()
                .await
                .map(drop)
                .map_err(|error| error.to_string()),
            Action::UseThisAppsBackend => {
                let channel = self.channel.clone();
                // As at start-up: without a profile it activates this app's own.
                self.blocking(move |_| {
                    crate::dure_cli_install::reconcile_backend_from_current_channel(&channel, None)
                        .map(drop)
                        .map_err(|error| error.message)
                })
                .await
            }
            // The task's own: it decides again.
            Action::TryAgain => Ok(()),
        }
    }

    fn publish(&self, state: HostState) {
        self.app.state::<HubState>().host.publish(&self.app, state);
        super::phone_servers::changed(&self.app);
    }
}

/// What the local backend's answer to `phone_hub.status` says about its hub.
fn heard(status: Result<BackendHubStatus, BackendHubError>) -> app_host::BackendHub {
    match status {
        Ok(status) => app_host::BackendHub::Status(status.hub),
        Err(BackendHubError::Unsupported) => app_host::BackendHub::Undeclared,
        Err(BackendHubError::NotHosted) => app_host::BackendHub::NotYet,
        Err(BackendHubError::CannotHost(why)) => app_host::BackendHub::CannotHost(why),
        // The hub's own code: a backend that has it answered.
        Err(BackendHubError::Failed { code, .. }) if code.starts_with("phone_hub_") => {
            app_host::BackendHub::NotYet
        }
        Err(BackendHubError::Failed { .. }) => app_host::BackendHub::NoAnswer,
    }
}

/// Whether the hub's own answer is missing. A move is then tried again; one the
/// hub refused waits for the person. Its status says who has the identity, after
/// either.
pub(super) fn answer_lost(error: &BackendHubError) -> bool {
    match error {
        BackendHubError::Unsupported
        | BackendHubError::NotHosted
        | BackendHubError::CannotHost(_) => true,
        BackendHubError::Failed { code, .. } => {
            // The hub's team switch also answers with its own refusals.
            code == super::backend_hub::ANSWER_INVALID
                || !(code.starts_with("phone_hub_") || code.starts_with("team_"))
        }
    }
}

/// Whether a hub that lists `features` takes the person's alert rules from
/// its screen: only one that raises alerts itself (#1246 S3 design 7.4).
fn takes_alert_rules(features: &[String]) -> bool {
    features.iter().any(|feature| feature == "alerts.v1")
}

/// Attach this app as the screen of the backend's hub.
fn attach(
    app: &AppHandle,
    address: ScreenAddress,
    channel: &str,
    takes_alert_rules: bool,
    ended: OnEnd,
) -> Result<Arc<Attachment>, String> {
    let state = app.state::<HubState>();
    let number = state.screen.attaching();
    let again = {
        let hub = BackendHub::local(app)?;
        // Only the threads of the link dial, outside the async runtime.
        move || {
            let status = tauri::async_runtime::block_on(hub.status()).ok()?;
            Some(status.hub.screen?.socket)
        }
    };
    let attachment = screen::attach(
        Arc::new(Address::new(address.socket, again)),
        channel,
        &address.generation,
        Arc::new(Screen {
            round_trips: LinkedRoundTrips::of(app, &state),
            reached: ScreenAnswers {
                layout: Arc::clone(&state.layout),
                chats: Arc::new(TransportBackend { app: app.clone() }),
                servers: Box::new(AppServers {
                    app: app.clone(),
                    layout: Arc::clone(&state.layout),
                }),
                widths: {
                    let app = app.clone();
                    Box::new(move |widths| {
                        let shown = app.state::<HubState>().screen.widths_are(number, widths);
                        show_widths(&app, shown);
                    })
                },
                key_answers: Box::new(crate::ssh::phone::AppKeyAnswers { app: app.clone() }),
                folder_answers: Box::new(crate::folder_trust::phone::AppFolderAnswers { app: app.clone() }),
            },
        }),
        {
            let app = app.clone();
            move |how| {
                show_widths(&app, app.state::<HubState>().screen.detached(number));
                ended(how);
            }
        },
    )
    .map_err(|error| format!("{error:?}"))?;
    let attachment = Arc::new(attachment);
    state.screen.attached(
        &attachment,
        &state.layout,
        &state.launch,
        &state.key_asks,
        &state.folder_questions,
        takes_alert_rules,
    );
    Ok(attachment)
}

/// This app as the screen of one attachment: what its main window answers, and
/// what it reaches over SSH.
struct Screen {
    round_trips: LinkedRoundTrips,
    reached: ScreenAnswers,
}

impl Answers for Screen {
    fn serves(&self) -> Vec<String> {
        let mut serves = self.reached.serves();
        serves.extend(self.round_trips.serves().map(str::to_string));
        serves
    }

    fn answer(&self, serves: &str, stream: LinkStream) {
        if self.round_trips.serves().any(|kind| kind == serves) {
            self.round_trips.answer(serves, stream);
        } else {
            self.reached.answer(serves, stream);
        }
    }

    fn remote_rows(&self, host_id: &str, within: Duration) -> Result<ListedBox, String> {
        self.reached.remote_rows(host_id, within)
    }

    fn terminal_widths(&self, snapshot: Snapshot) {
        self.reached.terminal_widths(snapshot);
    }
}

fn show_widths(app: &AppHandle, widths: Option<Snapshot>) {
    if let Some(widths) = widths {
        let _ = app.emit(terminal_width::EVENT, widths);
    }
}

#[cfg(test)]
mod tests {
    use super::super::backend_hub::script::status;
    use super::*;
    use dure_hub_protocol::{frame, HubGitStatusResult};
    use dure_phone_hub::agent_chat::{BackendFailure, ChatBackend, ChatChanges};
    use dure_phone_hub::roundtrip::RoundTrip as _;
    use dure_phone_hub::screen_link::server_messages::ServerMessages;
    use dure_phone_hub::screen_link::test_link;
    use dure_phone_hub::screen_link::wire::{
        self, RemoteAttachAnswer, RemoteAttachRequest, RoundTripRequest,
    };
    use dure_hub_protocol::ssh_key_ask::{HubSshKeyAnswerResult, SshKeyAnswer, SshKeyAnswerOutcome};
    use dure_phone_hub::screen_link::ScreenKind as _;
    use dure_phone_hub::ssh_key_asks::KeyAnswers;
    use serde_json::json;
    use std::io::Write as _;

    fn failed(code: &str) -> BackendHubError {
        BackendHubError::Failed {
            code: code.into(),
            message: code.into(),
        }
    }

    /// A backend that has the hub and cannot say is asked again. One nobody
    /// reaches says nothing, and is asked again too.
    #[test]
    fn a_status_that_failed_says_whether_a_backend_answered() {
        let relay = json!({ "running": false, "registered": false });
        let answered = serde_json::from_value(status(relay)).expect("a status");
        assert!(matches!(
            heard(Ok(answered)),
            app_host::BackendHub::Status(status) if status.home == app_host::Home::Hosted
        ));
        for (error, expected) in [
            (
                BackendHubError::Unsupported,
                app_host::BackendHub::Undeclared,
            ),
            (BackendHubError::NotHosted, app_host::BackendHub::NotYet),
            (
                failed("phone_hub_answer_invalid"),
                app_host::BackendHub::NotYet,
            ),
            (
                failed("phone_hub_storage_failed"),
                app_host::BackendHub::NotYet,
            ),
            (
                failed("backend_transport_unavailable"),
                app_host::BackendHub::NoAnswer,
            ),
            (
                failed("backend_transport_timeout"),
                app_host::BackendHub::NoAnswer,
            ),
        ] {
            assert_eq!(heard(Err(error.clone())), expected, "{error:?}");
        }
    }

    /// Declines each key a phone answers.
    struct DeclinesEveryKey;

    impl dure_phone_hub::folder_questions::FolderAnswers for DeclinesEveryKey {
        fn answer(
            &self,
            _: &dure_hub_protocol::folder_question::FolderAnswer,
            _: &dure_phone_hub::folder_questions::AnsweringPhone,
            _: &dure_phone_hub::permission::PhonePermission,
        ) -> dure_hub_protocol::folder_question::HubFolderAnswerResult {
            unreachable!("no folder is answered")
        }
    }

    impl KeyAnswers for DeclinesEveryKey {
        fn answer(
            &self,
            _: &SshKeyAnswer,
            _: &dure_phone_hub::permission::PhonePermission,
        ) -> HubSshKeyAnswerResult {
            HubSshKeyAnswerResult::new(SshKeyAnswerOutcome::Declined)
        }
    }

    /// No question reaches either half's other end here: there is no main window,
    /// and the app shows no server.
    struct NoBackend;

    impl ChatBackend for NoBackend {
        fn request(
            &self,
            _: &str,
            _: &str,
            _: serde_json::Value,
            _: Duration,
            _: Option<dure_phone_hub::agent_chat::ChatHint>,
            _: dure_phone_hub::permission::Asks<'_>,
        ) -> Result<serde_json::Value, BackendFailure> {
            Err(BackendFailure::deadline_exceeded())
        }

        fn subscribe(
            &self,
            _: &str,
            _: serde_json::Value,
            _: Duration,
        ) -> Result<ChatChanges, BackendFailure> {
            Err(BackendFailure::deadline_exceeded())
        }
    }

    impl ServerMessages for NoBackend {
        fn request(
            &self,
            _: &str,
            _: &str,
            _: serde_json::Value,
            _: Duration,
            _: dure_phone_hub::permission::Asks<'_>,
        ) -> Result<serde_json::Value, BackendFailure> {
            Err(BackendFailure::deadline_exceeded())
        }

        fn changes(&self, _: &str, _: Duration) -> Result<ChatChanges, BackendFailure> {
            Err(BackendFailure::deadline_exceeded())
        }
    }

    /// The hub asks for what `serves` names, and each question is answered by the
    /// half of the app that knows: its main window, or what it reaches over SSH.
    #[test]
    fn the_hub_is_answered_by_the_main_window_and_by_what_the_app_reaches() {
        let app = tauri::test::mock_app();
        let screen = Screen {
            round_trips: LinkedRoundTrips::of(app.handle(), &HubState::default()),
            reached: ScreenAnswers {
                layout: Arc::default(),
                chats: Arc::new(NoBackend),
                servers: Box::new(NoBackend),
                widths: Box::new(|_| {}),
                key_answers: Box::new(DeclinesEveryKey),
                folder_answers: Box::new(DeclinesEveryKey),
            },
        };
        let ask = |serves: &str, question: &[u8]| {
            assert!(
                screen.serves().iter().any(|kind| kind == serves),
                "{serves}"
            );
            let (mut hub, stream) = test_link::pair();
            hub.write_all(question).unwrap();
            screen.answer(serves, stream);
            hub
        };

        let question = RoundTripRequest {
            answer_within_ms: 3_000,
            request: json!({}),
        };
        let question = frame::encode(&question, wire::MAX_REQUEST_BYTES).unwrap();
        let mut answered = ask(HubGitStatusResult::PREFIX, &question);
        assert_eq!(
            HubGitStatusResult::read_answer(&mut answered),
            Some(HubGitStatusResult::undeliverable())
        );

        let question = RemoteAttachRequest {
            host_id: "gone".into(),
            writable: true,
            within_ms: 3_000,
        };
        let question = frame::encode(&question, wire::MAX_REQUEST_BYTES).unwrap();
        let mut answered = ask(wire::REMOTE_ATTACH, &question);
        let answer: RemoteAttachAnswer =
            frame::read(&mut answered, wire::MAX_REQUEST_BYTES).unwrap();
        assert_eq!(
            answer,
            RemoteAttachAnswer::Refused {
                detail: String::new(),
                code: None,
            }
        );
        assert!(screen
            .serves()
            .iter()
            .any(|kind| kind == wire::CHAT_REQUEST));
        assert!(screen.serves().iter().any(|kind| kind == wire::CHAT_WATCH));

        // A phone's key answer is answered in Rust, with no window.
        let question = wire::SshKeyAnswerRequest {
            answer: SshKeyAnswer {
                host_id: "host-1".into(),
                name: "db".into(),
                fingerprint: format!("SHA256:{}", "k".repeat(43)),
                since: "2026-12-15T03:01:00Z".into(),
                accept: false,
            },
            within_ms: 3_000,
        };
        let question = frame::encode(&question, wire::MAX_REQUEST_BYTES).unwrap();
        let mut answered = ask(wire::SSH_KEY_ANSWER, &question);
        let answer = dure_hub_protocol::ssh_key_ask::read(&mut answered).unwrap();
        assert_eq!(answer.outcome, SshKeyAnswerOutcome::Declined);
    }

    /// The app tells the person's alert rules only to a hub that lists
    /// `alerts.v1`.
    #[test]
    fn only_a_hub_that_lists_alerts_takes_the_alert_rules() {
        let features = |names: &[&str]| -> Vec<String> {
            names.iter().map(|name| (*name).to_string()).collect()
        };
        assert!(!takes_alert_rules(&features(&["host.v1", "screen.v1"])));
        assert!(!takes_alert_rules(&features(&[])));
        assert!(takes_alert_rules(&features(&[
            "host.v1",
            "screen.v1",
            "alerts.v1"
        ])));
    }

    /// Only the hub's own refusal has a reason to show the person, and waits for
    /// them. Anything else is tried again by itself.
    #[test]
    fn only_the_hubs_own_refusal_waits_for_the_person() {
        for refused in [
            "phone_hub_storage_failed",
            "phone_hub_identity_broken",
            "team_switch_not_kept",
            "team_link_not_offered",
        ] {
            assert!(!answer_lost(&failed(refused)), "{refused}");
        }
        for lost in [
            "backend_transport_timeout",
            "backend_transport_eof",
            "backend_request_worker_failed",
            "phone_hub_answer_invalid",
        ] {
            assert!(answer_lost(&failed(lost)), "{lost}");
        }
        assert!(answer_lost(&BackendHubError::NotHosted));
    }
}
