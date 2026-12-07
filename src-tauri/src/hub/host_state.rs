//! Where this app's phone connection lives (#1246, design v2 4.1–4.3).
//!
//! The host task decides it and is the only writer, through
//! [`HostStateCell::publish`]. Until that task lands, nothing writes and the
//! state stays in-app with no notice: the app hosts the hub as every release
//! has, and everything routed by this state behaves as before.
//!
//! Settings → Mobile reads the state with [`hub_host_state`] and [`EVENT`],
//! and sends a notice's action to the task's entry point ([`hub_host_act`]).
//! Pairing, the device list and revoking take the route as an argument, from
//! whoever runs them. Alerts read [`HostStateCell::current`] themselves,
//! because they are sent outside the task.

use super::backend_hub::{BackendHub, PhoneHubRequests};
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, PoisonError};
use tauri::{Emitter as _, Manager as _};

/// The change event the Settings page listens to.
pub const EVENT: &str = "hub://host-state";

/// Who serves the phones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HubRoute {
    /// This app hosts the hub itself.
    #[default]
    InApp,
    /// The app is handing its phone connection to the backend.
    Moving,
    /// Handed over: the Dure backend hosts the hub.
    Backend,
}

/// Why phones cannot connect, as the Settings page says it. Each cause has
/// one action ([`HubHostAction`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "cause", rename_all = "snake_case")]
pub enum HubNotice {
    /// The backend's home was copied or restored from another computer.
    Copied,
    /// The backend cannot read its home.
    Broken { reason: String },
    /// Handed over, but the running backend does not host phone connections.
    BackendUnsupported,
    /// The handover failed and the in-app hub serves again.
    HandoverFailed { reason: String },
}

impl HubNotice {
    /// The one action that answers this notice.
    fn action(&self) -> HubHostAction {
        match self {
            Self::Copied => HubHostAction::TurnOnHere,
            Self::Broken { .. } => HubHostAction::StartOver,
            Self::BackendUnsupported => HubHostAction::UseThisAppsBackend,
            Self::HandoverFailed { .. } => HubHostAction::TryAgain,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubHostState {
    pub route: HubRoute,
    pub notice: Option<HubNotice>,
}

/// The published state.
#[derive(Default)]
pub struct HostStateCell(Mutex<HubHostState>);

impl HostStateCell {
    pub fn current(&self) -> HubHostState {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replace the state, and tell the screen when it changed.
    pub fn publish(&self, app: &tauri::AppHandle, next: HubHostState) {
        if !self.replace(next.clone()) {
            return;
        }
        if let Err(error) = app.emit(EVENT, next) {
            eprintln!("[hub] Could not tell the screen where the phone connection lives: {error}");
        }
    }

    /// Whether `next` differs from what was published.
    fn replace(&self, next: HubHostState) -> bool {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if *state == next {
            return false;
        }
        *state = next;
        true
    }
}

#[tauri::command]
pub fn hub_host_state(app: tauri::AppHandle) -> HubHostState {
    app.state::<super::commands::HubState>().host.current()
}

/// The one action of a Settings notice.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HubHostAction {
    /// A copied home: make it this computer's.
    TurnOnHere,
    /// A broken home: set it aside and start with a new identity.
    StartOver,
    /// A backend without phone connections: activate this app's own.
    UseThisAppsBackend,
    /// A failed handover: hand over again.
    TryAgain,
}

/// Runs a notice's action through the host task's entry point ([`act`]).
/// What follows comes as a new host state.
#[tauri::command]
pub async fn hub_host_act(app: tauri::AppHandle, action: HubHostAction) -> Result<(), String> {
    let hub = app.state::<super::commands::HubState>();
    if let Some(next) = act(&BackendHub::local(&app)?, &hub.host, action).await? {
        hub.host.publish(&app, next);
    }
    Ok(())
}

const UNAVAILABLE: &str = "hub_host_action_unavailable: this build cannot do that yet";

/// The host task's entry point for a notice's action (design 4.1): the
/// action runs, then the task decides again, one message at a time with
/// everything else that decides who hosts.
///
/// PR 6 moves this into its task. There the task also activates this app's
/// backend ([`HubHostAction::UseThisAppsBackend`]) and hands over again
/// ([`HubHostAction::TryAgain`]), and its decision reads `phone_hub.status`
/// to pick the row of the design's table. Until then this stands in for the
/// task: it runs the two actions that need only the backend, and decides
/// that the notice it answered is gone.
///
/// An action answers only the notice on screen. A second press, or one on a
/// notice that has since gone, runs nothing: turning a hosted home on again
/// would restart its relay link and drop every phone, and starting over a
/// home that is no longer broken is refused.
///
/// Returns the state to publish, when there is a new one.
async fn act<R: PhoneHubRequests>(
    backend: &BackendHub<R>,
    host: &HostStateCell,
    action: HubHostAction,
) -> Result<Option<HubHostState>, String> {
    let current = host.current();
    if current.notice.as_ref().map(HubNotice::action) != Some(action) {
        return Ok(None);
    }
    let done = match action {
        HubHostAction::TurnOnHere => backend
            .enable(super::phones::DEFAULT_RELAY_ENDPOINT, None)
            .await
            .map(drop),
        HubHostAction::StartOver => backend.start_over().await.map(drop),
        HubHostAction::UseThisAppsBackend | HubHostAction::TryAgain => {
            return Err(UNAVAILABLE.to_string())
        }
    };
    done.map_err(|error| error.to_string())?;
    Ok(Some(decide_after_action(current)))
}

/// The decision after a notice's action succeeded. The stand-in knows only
/// that the action answered its notice.
fn decide_after_action(current: HubHostState) -> HubHostState {
    HubHostState {
        notice: None,
        ..current
    }
}

#[cfg(test)]
mod tests {
    use super::super::backend_hub::script::{status, ScriptedBackend};
    use super::super::backend_hub::BackendHubError;
    use super::*;
    use serde_json::json;

    fn showing(notice: HubNotice) -> HostStateCell {
        let cell = HostStateCell::default();
        cell.replace(HubHostState {
            route: HubRoute::InApp,
            notice: Some(notice),
        });
        cell
    }

    fn broken() -> HubNotice {
        HubNotice::Broken {
            reason: "unreadable".into(),
        }
    }

    fn relay_off() -> serde_json::Value {
        status(
            json!({ "running": false, "registered": false, "endpoint": null, "server_id": null, "detail": null }),
        )
    }

    #[tokio::test]
    async fn an_action_runs_once_for_its_notice_and_the_notice_goes() {
        let script = ScriptedBackend::default()
            .then("phone_hub.enable", Ok(relay_off()))
            .then("phone_hub.start_over", Ok(relay_off()));
        let backend = BackendHub::new(&script, "stable".to_string());

        let copied = showing(HubNotice::Copied);
        let next = act(&backend, &copied, HubHostAction::TurnOnHere)
            .await
            .unwrap();
        assert_eq!(next, Some(HubHostState::default()));
        let enable = script.asked.lock().unwrap()[0].1.clone();
        assert_eq!(
            enable["relayEndpoint"],
            super::super::phones::DEFAULT_RELAY_ENDPOINT
        );
        assert_eq!(enable["ownerChannel"], "stable");

        let next = act(&backend, &showing(broken()), HubHostAction::StartOver)
            .await
            .unwrap();
        assert_eq!(next.and_then(|state| state.notice), None);
        assert_eq!(
            script.operations(),
            ["phone_hub.enable", "phone_hub.start_over"]
        );
    }

    #[tokio::test]
    async fn a_press_without_its_notice_runs_nothing() {
        // Nothing is scripted: any request would fail the test.
        let script = ScriptedBackend::default();
        let backend = BackendHub::new(&script, "stable".to_string());
        for (cell, action) in [
            (HostStateCell::default(), HubHostAction::TurnOnHere),
            (HostStateCell::default(), HubHostAction::StartOver),
            (showing(HubNotice::Copied), HubHostAction::StartOver),
            (showing(broken()), HubHostAction::TurnOnHere),
        ] {
            assert_eq!(act(&backend, &cell, action).await, Ok(None), "{action:?}");
        }
        assert!(script.operations().is_empty());
    }

    #[tokio::test]
    async fn a_failed_action_keeps_its_notice() {
        let script = ScriptedBackend::default().then(
            "phone_hub.enable",
            Err(BackendHubError::Failed {
                code: "phone_hub_storage_failed".into(),
                message: "phone_hub_storage_failed: disk full".into(),
            }),
        );
        let backend = BackendHub::new(&script, "stable".to_string());
        let copied = showing(HubNotice::Copied);
        assert_eq!(
            act(&backend, &copied, HubHostAction::TurnOnHere).await,
            Err("phone_hub_storage_failed: disk full".to_string())
        );
        assert_eq!(copied.current().notice, Some(HubNotice::Copied));
    }

    #[tokio::test]
    async fn the_actions_that_need_the_host_task_wait_for_it() {
        let script = ScriptedBackend::default();
        let backend = BackendHub::new(&script, "stable".to_string());
        let unsupported = showing(HubNotice::BackendUnsupported);
        let failed = showing(HubNotice::HandoverFailed {
            reason: "timed out".into(),
        });
        assert_eq!(
            act(&backend, &unsupported, HubHostAction::UseThisAppsBackend).await,
            Err(UNAVAILABLE.to_string())
        );
        assert_eq!(
            act(&backend, &failed, HubHostAction::TryAgain).await,
            Err(UNAVAILABLE.to_string())
        );
        assert!(script.operations().is_empty());
    }

    #[test]
    fn the_page_reads_the_state_as_its_typescript_reads_it() {
        assert_eq!(
            serde_json::to_value(HubHostState::default()).unwrap(),
            json!({ "route": "in_app", "notice": null })
        );
        let state = HubHostState {
            route: HubRoute::Backend,
            notice: Some(HubNotice::Broken {
                reason: "unreadable".into(),
            }),
        };
        assert_eq!(
            serde_json::to_value(state).unwrap(),
            json!({ "route": "backend", "notice": { "cause": "broken", "reason": "unreadable" } })
        );
        assert_eq!(
            serde_json::to_value(HubNotice::BackendUnsupported).unwrap(),
            json!({ "cause": "backend_unsupported" })
        );
        for (wire, action) in [
            ("turn_on_here", HubHostAction::TurnOnHere),
            ("start_over", HubHostAction::StartOver),
            ("use_this_apps_backend", HubHostAction::UseThisAppsBackend),
            ("try_again", HubHostAction::TryAgain),
        ] {
            assert_eq!(
                serde_json::from_value::<HubHostAction>(json!(wire)).unwrap(),
                action
            );
        }
    }

    #[test]
    fn a_state_is_announced_only_when_it_changes() {
        let cell = HostStateCell::default();
        assert!(!cell.replace(HubHostState::default()));
        let moving = HubHostState {
            route: HubRoute::Moving,
            notice: None,
        };
        assert!(cell.replace(moving.clone()));
        assert!(!cell.replace(moving.clone()));
        assert_eq!(cell.current(), moving);
    }
}
