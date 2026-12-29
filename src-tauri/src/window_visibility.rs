//! Live workspace window visibility leases held in memory by the desktop app.
//!
//! Each workspace window reports which Space it currently shows and which
//! Spaces it has mounted so other windows and managed session services know
//! what is live on screen. These leases are ephemeral (7-second TTL, never
//! needed across restarts) and previously rewrote `localStorage` every two
//! seconds per window, inflating WebKit's SQLite WAL on macOS (#5271). Keeping
//! them in native RAM eliminates every heartbeat disk write and drops a closed
//! or crashed window's lease immediately.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, Runtime, State, Webview};

use crate::full_window::{shows_own_page, OpenedWindowRole, OpenedWindows};

pub(crate) const WINDOW_VISIBILITY_LEASE_CHANGED_EVENT: &str =
    "dure://window-visibility-lease/changed";

const MAX_WINDOWS: usize = 128;
const MAX_MOUNTED_DESKTOPS: usize = 256;
const IDENTITY_LIMIT: usize = 512;
/// Emit a change notification even on an unchanged presentation when the gap
/// between heartbeats approaches or exceeds the 7s lease TTL (e.g. after sleep
/// or a renderer stall) so peer windows immediately re-sync the recovered lease.
const STALE_HEARTBEAT_NOTIFY_MS: u64 = 5_000;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WindowVisibilityLease {
    pub(crate) schema_version: u8,
    pub(crate) window_label: String,
    pub(crate) desktop_id: String,
    pub(crate) visible: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) mounted_desktop_ids: Option<Vec<String>>,
    pub(crate) updated_at_ms: u64,
}

impl WindowVisibilityLease {
    fn same_presentation(&self, other: &Self) -> bool {
        self.desktop_id == other.desktop_id
            && self.visible == other.visible
            && self.mounted_desktop_ids == other.mounted_desktop_ids
    }
}

fn valid_identity(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= IDENTITY_LIMIT
}

fn is_workspace_role(role: OpenedWindowRole) -> bool {
    matches!(
        role,
        OpenedWindowRole::Main | OpenedWindowRole::Desktop | OpenedWindowRole::Popout
    )
}

fn caller_is_workspace_window<R: Runtime>(webview: &Webview<R>) -> bool {
    shows_own_page(webview)
        && webview
            .app_handle()
            .try_state::<OpenedWindows>()
            .and_then(|windows| windows.role(webview.label()))
            .is_some_and(is_workspace_role)
}

fn validate_lease(lease: &WindowVisibilityLease, caller_label: &str) -> Result<(), &'static str> {
    if lease.schema_version != 1 {
        return Err("window_visibility_lease_invalid_schema");
    }
    if lease.window_label != caller_label || !valid_identity(&lease.window_label) {
        return Err("window_visibility_lease_invalid_window");
    }
    if !valid_identity(&lease.desktop_id) {
        return Err("window_visibility_lease_invalid_desktop");
    }
    if let Some(mounted) = &lease.mounted_desktop_ids {
        if mounted.len() > MAX_MOUNTED_DESKTOPS || !mounted.iter().all(|id| valid_identity(id)) {
            return Err("window_visibility_lease_invalid_mounted");
        }
    }
    Ok(())
}

struct StoredLease {
    lease: WindowVisibilityLease,
    received_at: Instant,
}

#[derive(Default)]
pub(crate) struct WindowVisibilityLeases(Mutex<HashMap<String, StoredLease>>);

impl WindowVisibilityLeases {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, StoredLease>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Stores `lease` for `caller_label`. Returns `Ok(true)` when presentation
    /// fields changed (new window, Space switch, visibility change, or mounted
    /// Space set changed) or after a stale heartbeat gap, and `Ok(false)` for
    /// a routine unchanged heartbeat refresh.
    fn set(&self, caller_label: &str, lease: WindowVisibilityLease) -> Result<bool, &'static str> {
        self.set_at(caller_label, lease, Instant::now())
    }

    fn set_at(
        &self,
        caller_label: &str,
        lease: WindowVisibilityLease,
        now: Instant,
    ) -> Result<bool, &'static str> {
        validate_lease(&lease, caller_label)?;
        let mut leases = self.lock();
        if !leases.contains_key(&lease.window_label) && leases.len() >= MAX_WINDOWS {
            return Err("window_visibility_leases_full");
        }
        let stale_gap = Duration::from_millis(STALE_HEARTBEAT_NOTIFY_MS);
        let changed = leases.get(&lease.window_label).is_none_or(|previous| {
            !previous.lease.same_presentation(&lease)
                || lease.updated_at_ms < previous.lease.updated_at_ms
                || lease
                    .updated_at_ms
                    .saturating_sub(previous.lease.updated_at_ms)
                    >= STALE_HEARTBEAT_NOTIFY_MS
                || now.saturating_duration_since(previous.received_at) >= stale_gap
        });
        leases.insert(
            lease.window_label.clone(),
            StoredLease {
                lease,
                received_at: now,
            },
        );
        Ok(changed)
    }

    fn remove(&self, label: &str) -> bool {
        self.lock().remove(label).is_some()
    }

    fn list(&self) -> Vec<WindowVisibilityLease> {
        self.lock()
            .values()
            .map(|stored| stored.lease.clone())
            .collect()
    }
}

fn emit_changed<R: Runtime>(app: &AppHandle<R>) {
    let _ = app.emit(WINDOW_VISIBILITY_LEASE_CHANGED_EVENT, ());
}

pub(crate) fn drop_window_lease<R: Runtime>(app: &AppHandle<R>, label: &str) {
    if let Some(leases) = app.try_state::<WindowVisibilityLeases>() {
        if leases.remove(label) {
            emit_changed(app);
        }
    }
}

#[tauri::command]
pub(crate) fn window_visibility_lease_set<R: Runtime>(
    webview: Webview<R>,
    leases: State<'_, WindowVisibilityLeases>,
    lease: WindowVisibilityLease,
) -> Result<(), &'static str> {
    if !caller_is_workspace_window(&webview) {
        return Err("window_visibility_lease_workspace_window_required");
    }
    let changed = leases.set(webview.label(), lease)?;
    if changed {
        emit_changed(webview.app_handle());
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn window_visibility_lease_remove<R: Runtime>(
    webview: Webview<R>,
    leases: State<'_, WindowVisibilityLeases>,
) -> Result<(), &'static str> {
    if !caller_is_workspace_window(&webview) {
        return Err("window_visibility_lease_workspace_window_required");
    }
    if leases.remove(webview.label()) {
        emit_changed(webview.app_handle());
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn window_visibility_leases_list<R: Runtime>(
    webview: Webview<R>,
    leases: State<'_, WindowVisibilityLeases>,
) -> Result<Vec<WindowVisibilityLease>, &'static str> {
    if !shows_own_page(&webview) {
        return Err("window_visibility_lease_own_page_required");
    }
    Ok(leases.list())
}

pub(crate) fn configure<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder
        .manage(WindowVisibilityLeases::default())
        .plugin(
            tauri::plugin::Builder::<R>::new("window-visibility-leases")
                .on_page_load(|webview, payload| {
                    if payload.event() == tauri::webview::PageLoadEvent::Started {
                        drop_window_lease(webview.app_handle(), webview.label());
                    }
                })
                .build(),
        )
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                drop_window_lease(window.app_handle(), window.label());
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lease(label: &str, desktop_id: &str, updated_at_ms: u64) -> WindowVisibilityLease {
        WindowVisibilityLease {
            schema_version: 1,
            window_label: label.to_string(),
            desktop_id: desktop_id.to_string(),
            visible: true,
            mounted_desktop_ids: Some(vec![desktop_id.to_string()]),
            updated_at_ms,
        }
    }

    #[test]
    fn suppresses_change_notifications_on_unchanged_heartbeats() {
        let leases = WindowVisibilityLeases::default();
        assert_eq!(leases.set("main", lease("main", "desk-1", 1_000)), Ok(true));
        assert_eq!(
            leases.set("main", lease("main", "desk-1", 3_000)),
            Ok(false)
        );
        assert_eq!(
            leases.set("main", lease("main", "desk-1", 5_000)),
            Ok(false)
        );
        // After a sleep/stall gap >= STALE_HEARTBEAT_NOTIFY_MS, notify peers even
        // when presentation fields are unchanged so expired views recover immediately.
        assert_eq!(
            leases.set("main", lease("main", "desk-1", 11_000)),
            Ok(true)
        );
        // Also notify when monotonic arrival time exceeds the stale gap even if
        // client-supplied updated_at_ms delta was smaller (e.g. delayed IPC).
        let t0 = Instant::now();
        let delayed = WindowVisibilityLeases::default();
        assert_eq!(
            delayed.set_at("main", lease("main", "desk-1", 1_000), t0),
            Ok(true)
        );
        assert_eq!(
            delayed.set_at(
                "main",
                lease("main", "desk-1", 4_000),
                t0 + Duration::from_millis(STALE_HEARTBEAT_NOTIFY_MS),
            ),
            Ok(true)
        );
        assert_eq!(
            leases.set("main", lease("main", "desk-2", 13_000)),
            Ok(true)
        );
        assert_eq!(leases.list().len(), 1);
        assert_eq!(leases.list()[0].updated_at_ms, 13_000);
        assert!(leases.remove("main"));
        assert!(!leases.remove("main"));
        assert!(leases.list().is_empty());
    }

    #[test]
    fn rejects_spoofed_window_label_and_non_workspace_roles() {
        let leases = WindowVisibilityLeases::default();
        assert!(leases
            .set("main", lease("win-popout-desk-1", "desk-1", 1_000))
            .is_err());
        assert!(is_workspace_role(OpenedWindowRole::Main));
        assert!(is_workspace_role(OpenedWindowRole::Desktop));
        assert!(is_workspace_role(OpenedWindowRole::Popout));
        assert!(!is_workspace_role(OpenedWindowRole::Diff));
        assert!(!is_workspace_role(OpenedWindowRole::SessionWindow));
        assert!(!is_workspace_role(OpenedWindowRole::SourceControl));
        assert!(!is_workspace_role(OpenedWindowRole::Presentation));
    }

    #[test]
    fn rejects_invalid_schema_and_oversized_mounted_list() {
        let leases = WindowVisibilityLeases::default();
        let mut bad_schema = lease("main", "desk-1", 1_000);
        bad_schema.schema_version = 2;
        assert!(leases.set("main", bad_schema).is_err());

        let mut oversized = lease("main", "desk-1", 1_000);
        oversized.mounted_desktop_ids = Some(vec!["d".to_string(); MAX_MOUNTED_DESKTOPS + 1]);
        assert!(leases.set("main", oversized).is_err());
    }
}
