//! What macOS itself says and does for the box's picture: the windows on
//! screen under the box, its permission to see other apps' windows, and its
//! own `screencapture` tool. Nothing here knows of the app's windows.

use std::ffi::c_void;
use std::path::Path;
use std::process::Command;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};

use super::super::Listed;

/// `kCGWindowListOptionOnScreenOnly`.
const ON_SCREEN_ONLY: u32 = 1 << 0;
/// `kCGWindowListOptionOnScreenBelowWindow`.
const ON_SCREEN_BELOW_WINDOW: u32 = 1 << 2;
/// `kCGWindowListOptionIncludingWindow`.
#[cfg(not(test))]
const INCLUDING_WINDOW: u32 = 1 << 3;
/// `kCGWindowListExcludeDesktopElements`.
const EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;

/// Laid out as a `CGRect`.
#[repr(C)]
#[derive(Default)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

type WindowInfo = NSDictionary<NSString, AnyObject>;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    /// A new `CFArray` (the caller's to release) of one dictionary a window,
    /// or null.
    fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> *mut c_void;
    fn CGRectMakeWithDictionaryRepresentation(dict: &AnyObject, rect: &mut Rect) -> bool;
    static kCGWindowNumber: &'static NSString;
    static kCGWindowOwnerPID: &'static NSString;
    static kCGWindowOwnerName: &'static NSString;
    static kCGWindowLayer: &'static NSString;
    static kCGWindowAlpha: &'static NSString;
    static kCGWindowBounds: &'static NSString;
}

fn number(info: &WindowInfo, key: &NSString) -> Option<Retained<NSNumber>> {
    info.objectForKey(key)?.downcast::<NSNumber>().ok()
}

fn listed(info: &WindowInfo) -> Option<Listed> {
    // SAFETY: the keys are the system's own constants, alive for the whole
    // run, and the frame is read into a struct laid out as a `CGRect`.
    unsafe {
        let mut frame = Rect::default();
        let bounds = info.objectForKey(kCGWindowBounds)?;
        if !CGRectMakeWithDictionaryRepresentation(&bounds, &mut frame) {
            return None;
        }
        Some(Listed {
            id: u32::try_from(number(info, kCGWindowNumber)?.longLongValue()).ok()?,
            pid: number(info, kCGWindowOwnerPID)?.longLongValue(),
            layer: number(info, kCGWindowLayer)?.longLongValue(),
            alpha: number(info, kCGWindowAlpha).map_or(1.0, |alpha| alpha.doubleValue()),
            x: frame.x,
            y: frame.y,
            width: frame.width,
            height: frame.height,
            app: info
                .objectForKey(kCGWindowOwnerName)
                .and_then(|name| name.downcast::<NSString>().ok())
                .map(|name| name.to_string())
                .unwrap_or_default(),
        })
    }
}

/// The system's list of windows as it hands it over, one dictionary a
/// window, from the front to the back.
fn copied(option: u32, relative_to: u32) -> Vec<Retained<WindowInfo>> {
    // SAFETY: the system hands over one reference to a new array, or null.
    // A `CFArray` of `CFDictionary` is an `NSArray` of `NSDictionary`.
    let windows: Option<Retained<NSArray<WindowInfo>>> =
        unsafe { Retained::from_raw(CGWindowListCopyWindowInfo(option, relative_to).cast()) };
    windows.map(|windows| windows.to_vec()).unwrap_or_default()
}

/// The windows on screen under the window `above`, from the front to the
/// back. The system gives their owners, layers and frames to any app, with
/// or without its permission to see what they show.
pub(super) fn under(above: u32) -> Vec<Listed> {
    let option = ON_SCREEN_ONLY | ON_SCREEN_BELOW_WINDOW | EXCLUDE_DESKTOP_ELEMENTS;
    copied(option, above)
        .iter()
        .filter_map(|info| listed(info))
        .collect()
}

/// The process that owns the window `window`, whichever app's it is. The
/// box asks when something outside it is pressed (`panel`).
#[cfg(not(test))]
pub(in crate::quick_message) fn owner(window: u32) -> Option<i64> {
    copied(INCLUDING_WINDOW, window).iter().find_map(|info| {
        // SAFETY: the key is the system's own constant, alive for the whole
        // run.
        let pid = number(info, unsafe { kCGWindowOwnerPID })?;
        Some(pid.longLongValue())
    })
}

/// Whether the system lets this app see other apps' windows, asking nobody.
/// It keeps the answer it gave this run of the app the first time: after
/// the person allows or forbids the app, it says the old one until the app
/// starts again (macOS 15, 26 and 27).
pub(super) fn allowed() -> bool {
    // SAFETY: a plain query of the system's.
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// Has the system ask the person, which it does at most once: it shows its
/// own window, which sends them to its settings, and answers at once
/// without waiting for them. Whether this app may see other apps' windows,
/// by the same old answer as [`allowed`].
pub(super) fn ask() -> bool {
    // SAFETY: a plain call; the prompt is the system's own.
    unsafe { CGRequestScreenCaptureAccess() }
}

/// Opens the system's settings on its list of the apps that may record the
/// screen.
pub(super) fn open_settings() -> Result<(), String> {
    let status = Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")
        .status()
        .map_err(|error| format!("settings_open_failed: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("settings_open_failed".to_owned())
    }
}

/// Runs the system's tool, silent (`-x`), with `what` to take, into `path`.
/// Whether it wrote a picture. Of a window (`-l`) it writes none without
/// the permission, and says so no other way. Of a display (`-R`) macOS 15
/// writes one all the same, with every window left out; macOS 26 and 27
/// write none. For an app the system has never asked, a first try makes it
/// ask the person.
pub(super) fn screencapture(what: &[String], path: &Path) -> Result<bool, String> {
    let status = Command::new("/usr/sbin/screencapture")
        .arg("-x")
        .args(what)
        .arg(path)
        .status()
        .map_err(|error| format!("screencapture_spawn_failed: {error}"))?;
    Ok(status.success() && path.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The system's own calls, made as the app makes them, over whatever
    /// this machine shows: nothing at all where the test runs with no
    /// screen. They ask nobody and show nothing.
    #[test]
    fn every_window_the_system_lists_is_read() {
        let all = copied(ON_SCREEN_ONLY, 0);
        let read: Vec<Listed> = all.iter().filter_map(|info| listed(info)).collect();
        assert_eq!(read.len(), all.len());
        for window in &read {
            assert!(window.id > 0, "{window:?}");
            assert!(window.width >= 0.0 && window.height >= 0.0, "{window:?}");
        }
        // Under the one in front: never that window itself.
        if let Some(front) = read.first() {
            assert!(under(front.id).iter().all(|window| window.id != front.id));
        }
        let _ = allowed();
    }
}
