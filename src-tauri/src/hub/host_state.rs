//! Where this app's phone connection lives, as the app's windows see it (#1246,
//! design v2 4.1–4.3).
//!
//! The host task decides it and is the only writer, through
//! [`HostStateCell::publish`] (`host.rs`). Settings → Mobile reads it with
//! [`hub_host_state`] and [`EVENT`], and sends a notice's action back to the
//! task with [`hub_host_act`].
//!
//! Pairing, the device list and revoking run inside the task and are given the
//! route. Alerts read [`HostStateCell::current`] themselves, because they are
//! sent outside it.

use dure_phone_hub::app_host::{Action, HostState};
use std::sync::{Mutex, PoisonError};
use tauri::{Emitter as _, Manager as _};

/// The change event the Settings page listens to.
pub const EVENT: &str = "hub://host-state";

/// The published state.
#[derive(Default)]
pub struct HostStateCell(Mutex<HostState>);

impl HostStateCell {
    pub fn current(&self) -> HostState {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replace the state and tell the screen.
    pub(super) fn publish(&self, app: &tauri::AppHandle, next: HostState) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = next.clone();
        if let Err(error) = app.emit(EVENT, next) {
            eprintln!("[hub] Could not tell the screen where the phone connection lives: {error}");
        }
    }
}

#[tauri::command]
pub fn hub_host_state(app: tauri::AppHandle) -> HostState {
    app.state::<super::commands::HubState>().host.current()
}

/// Do what a notice offers. What follows comes as a new host state.
#[tauri::command]
pub async fn hub_host_act(app: tauri::AppHandle, action: Action) -> Result<(), String> {
    super::host::task(&app)?.act(action).await
}
