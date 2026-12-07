//! Where this app's phone connection lives (#1246, design v2 4.1–4.3).
//!
//! The host task decides it and is the only writer, through
//! [`HostStateCell::publish`]. Until that task lands, nothing writes and the
//! state stays in-app with no notice: the app hosts the hub as every release
//! has, and everything routed by this state behaves as before.
//!
//! Settings → Mobile reads the state with [`hub_host_state`] and [`EVENT`].
//! Pairing, the device list and revoking take the route as an argument, from
//! whoever runs them. Alerts read [`HostStateCell::current`] themselves,
//! because they are sent outside the task.

use super::backend_hub::BackendHub;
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

/// Runs a notice's action. What follows comes as a new host state.
#[tauri::command]
pub async fn hub_host_act(app: tauri::AppHandle, action: HubHostAction) -> Result<(), String> {
    let backend = || BackendHub::local(&app);
    match action {
        HubHostAction::TurnOnHere => backend()?
            .enable(super::phones::DEFAULT_RELAY_ENDPOINT, None)
            .await
            .map(drop)
            .map_err(|error| error.to_string()),
        HubHostAction::StartOver => backend()?
            .start_over()
            .await
            .map(drop)
            .map_err(|error| error.to_string()),
        // Activating a backend and handing over belong to the host task,
        // which decides again after each.
        HubHostAction::UseThisAppsBackend | HubHostAction::TryAgain => {
            Err("hub_host_action_unavailable: this build cannot do that yet".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
