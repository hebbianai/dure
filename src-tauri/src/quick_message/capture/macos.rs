//! macOS: the box's picture. The window in front under the box, or the
//! box's display, taken by the system's own tool as the app's other captures
//! are (`screen_capture.rs`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use objc2::msg_send;
use objc2::runtime::AnyObject;
use tauri::{Manager, Monitor, Runtime, WebviewWindow};

use super::{
    fit, in_front, may_try, not_taken, out_of_the_way, CaptureTarget, Display, QuickPicture,
    NOT_TAKEN,
};
use crate::screen_capture::{read_png, window_number, RemoveOnDrop};

mod system;

use system::{allowed, screencapture, under};

#[cfg(not(test))]
pub(in crate::quick_message) use system::owner as window_owner;

/// How long the system gets to draw the display again without the box
/// before the picture of the display is taken.
const BOX_OUT_OF_THE_WAY: Duration = Duration::from_millis(80);

/// The system has asked the person for its permission since the app
/// started, or would have, had it not asked them before.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Has the system ask the person for its permission, which it does at most
/// once. Whether it said, before that, that the app may take pictures.
pub(super) fn ask() -> bool {
    ASKED.store(true, Ordering::Relaxed);
    system::ask()
}

/// Opens the system's settings where the person allows the picture.
pub(super) fn settings() -> Result<(), String> {
    system::open_settings()
}

fn box_number<R: Runtime>(window: &WebviewWindow<R>) -> Result<u32, String> {
    u32::try_from(window_number(window)?).map_err(|_| "window_not_ordered_in".to_owned())
}

/// Every display, or none where the system does not say.
fn displays<R: Runtime>(window: &WebviewWindow<R>) -> Vec<Display> {
    let known = window.available_monitors().unwrap_or_default();
    known.iter().map(in_points).collect()
}

/// A display as `screencapture -R` and the list of windows have it, in points
/// from the top left of the main one.
fn in_points(monitor: &Monitor) -> Display {
    let scale = monitor.scale_factor();
    let at = monitor.position().to_logical::<f64>(scale);
    let size = monitor.size().to_logical::<f64>(scale);
    Display {
        x: at.x,
        y: at.y,
        width: size.width,
        height: size.height,
    }
}

pub(super) fn target<R: Runtime>(window: &WebviewWindow<R>) -> Result<CaptureTarget, String> {
    let windows = under(box_number(window)?);
    Ok(match in_front(&windows, &displays(window)) {
        Some(front) => CaptureTarget::window(&front.app),
        None => CaptureTarget::Screen,
    })
}

/// Where the tool writes this picture: the app's own cache folder, as the
/// other captures do (a tool writing to the shared temporary folder can be
/// refused), under a name no other picture of this run has.
fn scratch<R: Runtime>(window: &WebviewWindow<R>) -> Result<PathBuf, String> {
    static TAKEN: AtomicU64 = AtomicU64::new(0);
    let dir = window
        .app_handle()
        .path()
        .app_cache_dir()
        .map_err(|error| format!("cache_dir_failed: {error}"))?;
    std::fs::create_dir_all(&dir).map_err(|error| format!("cache_dir_create_failed: {error}"))?;
    Ok(dir.join(format!(
        "quick-message-picture-{}-{}.png",
        std::process::id(),
        TAKEN.fetch_add(1, Ordering::Relaxed)
    )))
}

/// Sets how see-through the box's window is, on the main thread, and waits
/// until it is set.
fn set_alpha<R: Runtime>(window: &WebviewWindow<R>, alpha: f64) -> Result<(), String> {
    let (set, done) = mpsc::channel();
    let on_main = window.clone();
    window
        .run_on_main_thread(move || {
            let set_now = on_main.ns_window().is_ok_and(|ptr| {
                if ptr.is_null() {
                    return false;
                }
                // SAFETY: the box's own `NSWindow`, alive on its main thread.
                unsafe {
                    let () = msg_send![ptr.cast::<AnyObject>(), setAlphaValue: alpha];
                }
                true
            });
            let _ = set.send(set_now);
        })
        .map_err(|error| format!("main_thread_failed: {error}"))?;
    match done.recv_timeout(Duration::from_secs(2)) {
        Ok(true) => Ok(()),
        _ => Err("ns_window_failed".to_owned()),
    }
}

/// The box's display as `screencapture -R` reads it, and its long edge in
/// points.
fn display<R: Runtime>(window: &WebviewWindow<R>) -> Result<(String, f64), String> {
    let monitor = window
        .current_monitor()
        .map_err(|error| format!("monitor_failed: {error}"))?
        .ok_or_else(|| "monitor_missing".to_owned())?;
    let it = in_points(&monitor);
    let rect = format!(
        "{},{},{},{}",
        it.x.round(),
        it.y.round(),
        it.width.round(),
        it.height.round()
    );
    Ok((rect, it.width.max(it.height)))
}

pub(super) fn take<R: Runtime>(window: &WebviewWindow<R>) -> Result<QuickPicture, String> {
    let windows = under(box_number(window)?);
    let front = in_front(&windows, &displays(window));
    // The tool is another program: it needs the permission for this app's
    // own windows as for any other's, and for a display, which shows them.
    let said = allowed();
    may_try(said, ASKED.load(Ordering::Relaxed), front.is_some())?;
    let path = scratch(window)?;
    // Gone on every way out from here, a partial file included.
    let _cleanup = RemoveOnDrop(&path);
    let (of, points) = match front {
        // The window alone, without its shadow (`-o`): the box over it is
        // not in a window's own picture.
        Some(front) => {
            let what = ["-o".to_owned(), "-l".to_owned(), front.id.to_string()];
            if !screencapture(&what, &path)? {
                return Err(not_taken(said).to_owned());
            }
            let of = CaptureTarget::window(&front.app);
            (of, front.width.max(front.height))
        }
        // The display shows the box too: it is see-through for that
        // instant, and keeps its place and the keys.
        None => {
            let (rect, points) = display(window)?;
            // Back whatever happened: a change the main thread was too busy
            // to make in time is still on its way, and this one follows it.
            let taken = out_of_the_way(
                || set_alpha(window, 0.0),
                || {
                    std::thread::sleep(BOX_OUT_OF_THE_WAY);
                    screencapture(&["-R".to_owned(), rect], &path)
                },
                || set_alpha(window, 1.0),
            )?;
            if !taken {
                return Err(NOT_TAKEN.to_owned());
            }
            (CaptureTarget::Screen, points)
        }
    };
    let png = read_png(&path, |width, height| fit(width, height, points))?;
    Ok(QuickPicture {
        png_b64: png.png_b64,
        width: png.width,
        height: png.height,
        of,
    })
}
