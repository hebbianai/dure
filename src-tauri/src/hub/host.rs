//! The desktop app behind the task that owns its phone connection (#1246,
//! design v2 4.1–4.4).
//!
//! What to do is decided in `dure_phone_hub::app_host`: where the hub lives,
//! when it moves, when the app attaches. Here is only how this app does it:
//! the hub it hosts itself, its backend, its data directory and its windows.

use super::backend_hub::{BackendHub, BackendHubError, BackendHubStatus};
use super::commands::HubState;
use super::linked::LinkedRoundTrips;
use super::phones::DEFAULT_RELAY_ENDPOINT;
use crate::dure_backend_coordinator::{DureBackendCoordinator, ManagedBackendCoordinatorHandle};
use dure_phone_hub::app_host::app_data::AppData;
use dure_phone_hub::app_host::task::{AppEffects, HandOverError, HostTask, OnEnd};
use dure_phone_hub::app_host::{self, Action, AppFacts, HostState, ScreenAddress};
use dure_phone_hub::screen_link::screen::{self, Address, Answers, Attachment};
use dure_phone_hub::terminal_width::{self, Snapshot};
use std::future::Future;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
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
        // it worked (`each_time_ready`).
        let _ = self.backend.wait_for_startup().await;
    }

    fn facts(&self) -> AppFacts {
        AppFacts {
            channel: self.channel.clone(),
            stable: self.channel == crate::app_channel::STABLE_CHANNEL,
            handed_over: self.app_data.handed_over(),
            in_app_on: super::autostart::load(self.app_data.directory()).is_some(),
            in_app_server_id: self.app_data.server_id(),
        }
    }

    async fn backend(&self) -> app_host::BackendHub {
        if self.backend.wait_for_startup().await.is_err() {
            return app_host::BackendHub::NoAnswer;
        }
        heard(self.hub.status().await)
    }

    async fn start_in_app(&self) {
        let started = self.blocking(super::commands::resume_in_app).await;
        if let Err(error) = started {
            eprintln!("[hub] Could not resume the phone hub: {error}");
        }
    }

    async fn stop_in_app(&self) {
        let stopped = self
            .blocking(|app| {
                super::commands::stop_in_app(app);
                Ok(())
            })
            .await;
        if let Err(error) = stopped {
            eprintln!("[hub] Could not stop the phone hub: {error}");
        }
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
        ended: OnEnd,
    ) -> Result<Arc<Attachment>, String> {
        let (screen, channel) = (screen.clone(), self.channel.clone());
        self.blocking(move |app| attach(app, screen, &channel, ended))
            .await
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
    }
}

/// What the local backend's answer to `phone_hub.status` says about its hub.
fn heard(status: Result<BackendHubStatus, BackendHubError>) -> app_host::BackendHub {
    match status {
        Ok(status) => app_host::BackendHub::Status(status.hub),
        Err(BackendHubError::Unsupported) => app_host::BackendHub::Undeclared,
        Err(BackendHubError::NotHosted) => app_host::BackendHub::NotYet,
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
fn answer_lost(error: &BackendHubError) -> bool {
    match error {
        BackendHubError::Unsupported | BackendHubError::NotHosted => true,
        BackendHubError::Failed { code, .. } => {
            code == super::backend_hub::ANSWER_INVALID || !code.starts_with("phone_hub_")
        }
    }
}

/// Attach this app as the screen of the backend's hub.
fn attach(
    app: &AppHandle,
    address: ScreenAddress,
    channel: &str,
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
            widths: {
                let app = app.clone();
                Box::new(move |widths| {
                    let shown = app.state::<HubState>().screen.widths_are(number, widths);
                    show_widths(&app, shown);
                })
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
    state
        .screen
        .attached(&attachment, &state.layout, &state.launch);
    Ok(attachment)
}

/// This app as the screen of one attachment: its main window answers the
/// hub's round trips, and shows the phones' terminal widths.
struct Screen {
    round_trips: LinkedRoundTrips,
    widths: Box<dyn Fn(Snapshot) + Send + Sync>,
}

impl Answers for Screen {
    fn serves(&self) -> Vec<String> {
        self.round_trips.serves().map(str::to_string).collect()
    }

    fn answer(&self, serves: &str, stream: UnixStream) {
        self.round_trips.answer(serves, stream);
    }

    fn terminal_widths(&self, snapshot: Snapshot) {
        (self.widths)(snapshot);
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
    use dure_phone_hub::roundtrip::RoundTrip as _;
    use dure_phone_hub::screen_link::wire::{self, RoundTripRequest};
    use dure_phone_hub::screen_link::ScreenKind as _;
    use serde_json::json;
    use std::io::Write as _;

    fn failed(code: &str) -> BackendHubError {
        BackendHubError::Failed {
            code: code.into(),
            message: code.into(),
        }
    }

    /// A backend that has the hub and cannot say is asked again. One nobody
    /// reaches says nothing, and an app whose phones are still its own goes on
    /// serving them.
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

    /// The hub asks the main window's round trips through this screen, each by
    /// the name it serves. With no main window one is answered at once.
    #[test]
    fn the_hub_asks_the_main_window_through_the_screen() {
        let app = tauri::test::mock_app();
        let round_trips = LinkedRoundTrips::of(app.handle(), &HubState::default());
        let kinds: Vec<String> = round_trips.serves().map(str::to_string).collect();
        let screen = Screen {
            round_trips,
            widths: Box::new(|_| {}),
        };

        assert_eq!(screen.serves(), kinds);
        let (mut hub, stream) = UnixStream::pair().unwrap();
        let question = RoundTripRequest {
            answer_within_ms: 3_000,
            request: json!({}),
        };
        hub.write_all(&frame::encode(&question, wire::MAX_REQUEST_BYTES).unwrap())
            .unwrap();
        screen.answer(HubGitStatusResult::PREFIX, stream);
        assert_eq!(
            HubGitStatusResult::read_answer(&mut hub),
            Some(HubGitStatusResult::undeliverable())
        );
    }

    /// Only the hub's own refusal has a reason to show the person, and waits for
    /// them. Anything else is tried again by itself.
    #[test]
    fn only_the_hubs_own_refusal_waits_for_the_person() {
        for refused in ["phone_hub_storage_failed", "phone_hub_identity_broken"] {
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
