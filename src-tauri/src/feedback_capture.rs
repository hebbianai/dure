//! Screen capture and environment info for the in-app feedback dialog.
//!
//! `feedback_capture_main_window` screenshots the app's own window (not the
//! design-mode browser window `design_mode.rs` opens) so a bug report can carry
//! a picture of what the user was looking at. `feedback_environment` reports the
//! OS and CPU architecture the feedback envelope's wire contract requires.

use tauri::{AppHandle, Runtime};

use crate::screen_capture::CapturedPng;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackEnvironment {
    pub os: String,
    pub arch: String,
}

/// Screenshots the app window and returns it as a base64 PNG.
///
/// The dialog shows different UI for `screen_recording_permission` (grant
/// missing) versus any other failure, so that string must stay stable.
#[tauri::command]
pub async fn feedback_capture_main_window<R: Runtime>(
    app: AppHandle<R>,
) -> Result<CapturedPng, String> {
    capture_main_window(app)
}

#[cfg(target_os = "macos")]
fn capture_main_window<R: Runtime>(app: AppHandle<R>) -> Result<CapturedPng, String> {
    use tauri::Manager;

    use crate::screen_capture::{read_png, window_number, RemoveOnDrop};

    const MAIN_WINDOW_LABEL: &str = "main"; // tauri.conf.json declares no window label, so this is Tauri's default.

    let window = app
        .get_webview_window(MAIN_WINDOW_LABEL)
        .ok_or_else(|| "window_missing".to_string())?;
    let window_number = window_number(&window)?;

    // Same app-owned cache dir design_mode.rs uses, for the same reason: a
    // subprocess writing to a shared TMPDIR can fail ("cannot write file to
    // intended destination").
    let dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| format!("cache_dir_failed: {e}"))?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("cache_dir_create_failed: {e}"))?;
    let path = dir.join("feedback-capture.png");
    // Deletes `path` on every exit from this point on — success, the
    // permission-denied early return, or any failure inside `read_png` —
    // including a partial file `screencapture` wrote before failing. A guard
    // tied to the whole function's scope means a future added branch cannot
    // reopen this gap by forgetting a second `remove_file` call the way the
    // single end-of-function one did. The fixed capture filename is
    // overwritten by the next report regardless, so a rare deletion failure
    // is a transient leak, not a durable one.
    let _cleanup = RemoveOnDrop(&path);

    // Capture the window itself, never the screen region (`-R`) — a region
    // capture photographs whatever else is at those coordinates.
    let status = std::process::Command::new("/usr/sbin/screencapture")
        .args(["-x", "-o", "-l"])
        .arg(window_number.to_string())
        .arg(&path)
        .status()
        .map_err(|e| format!("screencapture_spawn_failed: {e}"))?;
    if !status.success() || !path.exists() {
        // A missing Screen Recording grant looks exactly like this:
        // screencapture exits non-zero instead of reporting a structured
        // permission error.
        return Err("screen_recording_permission".to_string());
    }

    read_png(&path, fit)
}

/// Long edge bound (physical px) a capture must not exceed. The PNG travels
/// inside a JSON body with a 4 MB attachment cap, so a full-resolution Retina
/// window capture needs shrinking before it fits.
#[cfg(target_os = "macos")]
const MAX_LONG_EDGE_PX: i64 = 1800;

/// The long edge to shrink a capture of this size to: `MAX_LONG_EDGE_PX` when
/// its long edge exceeds that, none when the capture already fits.
#[cfg(target_os = "macos")]
fn fit(width: i64, height: i64) -> Option<i64> {
    (width.max(height) > MAX_LONG_EDGE_PX).then_some(MAX_LONG_EDGE_PX)
}

#[cfg(not(target_os = "macos"))]
fn capture_main_window<R: Runtime>(_app: AppHandle<R>) -> Result<CapturedPng, String> {
    Err("unsupported_platform".to_string())
}

/// Reports the OS name/version and CPU architecture for the feedback envelope.
#[tauri::command]
pub fn feedback_environment() -> FeedbackEnvironment {
    FeedbackEnvironment {
        os: sysinfo::System::long_os_version().unwrap_or_else(|_| "unknown".to_string()),
        arch: std::env::consts::ARCH.to_string(),
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn downscales_only_when_the_capture_exceeds_the_long_edge_bound() {
        assert_eq!(super::fit(3024, 1890), Some(1800));
        assert_eq!(super::fit(1440, 900), None);
        // Portrait capture: the long edge is the height, not the width.
        assert_eq!(super::fit(1200, 2400), Some(1800));
        // Exactly at the bound does not count as exceeding it.
        assert_eq!(super::fit(1800, 1200), None);
    }
}
