//! The system-wide shortcut that shows the quick message box.

use std::ffi::OsStr;
use std::sync::mpsc;

use tauri::plugin::TauriPlugin;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_global_shortcut::{
    Code, GlobalShortcut, GlobalShortcutExt, Modifiers, Shortcut, ShortcutEvent, ShortcutState,
};

use super::{lock, press, QuickMessage, QuickMessageShortcut};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Wanted {
    Off,
    Unsupported,
    Hold(Shortcut),
}

/// What a full window's setting asks for. Text that is no shortcut is refused
/// wherever the app runs.
pub(super) fn wanted(accelerator: Option<&str>, holds_none: bool) -> Result<Wanted, String> {
    let Some(text) = accelerator else {
        return Ok(Wanted::Off);
    };
    let shortcut = text
        .parse::<Shortcut>()
        .map_err(|error| format!("quick_message_shortcut_invalid: {error}"))?;
    // Held system-wide, a bare key or Shift with a key would be taken from
    // every app the person types in.
    let apart = Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER | Modifiers::META;
    if !shortcut.mods.intersects(apart) {
        return Err(format!(
            "quick_message_shortcut_invalid: {text} needs Control, Alt or Command"
        ));
    }
    if media_key(shortcut.key) {
        return Err(format!(
            "quick_message_shortcut_invalid: {text} holds a media key"
        ));
    }
    Ok(if holds_none {
        Wanted::Unsupported
    } else {
        Wanted::Hold(shortcut)
    })
}

/// A media key is no shortcut here. macOS holds the others through the
/// system's own hot keys, which ask the person for nothing; it can hear a
/// media key only by tapping every event of the session, and that needs the
/// Accessibility permission. So the app never asks for one, wherever it runs.
fn media_key(key: Code) -> bool {
    matches!(
        key,
        Code::MediaPlay
            | Code::MediaPause
            | Code::MediaPlayPause
            | Code::MediaStop
            | Code::MediaTrackNext
            | Code::MediaTrackPrevious
            | Code::MediaFastForward
            | Code::MediaRewind
    )
}

/// Whether this is a Wayland session, where no app may hold a system-wide
/// shortcut: `wayland_display` and `session_type` are `WAYLAND_DISPLAY` and
/// `XDG_SESSION_TYPE`.
fn wayland_session(wayland_display: Option<&OsStr>, session_type: Option<&OsStr>) -> bool {
    wayland_display.is_some_and(|display| !display.is_empty())
        || session_type.is_some_and(|kind| kind.eq_ignore_ascii_case("wayland"))
}

/// Whether a Linux session can hold no system-wide shortcut: a Wayland
/// session, or one with no X display (`display` is `DISPLAY`), where the
/// listener ends at once and every shortcut would read as held.
fn linux_session_holds_none(
    wayland_display: Option<&OsStr>,
    session_type: Option<&OsStr>,
    display: Option<&OsStr>,
) -> bool {
    wayland_session(wayland_display, session_type) || display.is_none_or(OsStr::is_empty)
}

pub(super) fn this_session_holds_none() -> bool {
    cfg!(all(unix, not(target_os = "macos")))
        && linux_session_holds_none(
            std::env::var_os("WAYLAND_DISPLAY").as_deref(),
            std::env::var_os("XDG_SESSION_TYPE").as_deref(),
            std::env::var_os("DISPLAY").as_deref(),
        )
}

/// What the system said to holding a shortcut: any refusal of the shortcut is
/// `Taken`, and only a failure of the app itself is an error.
pub(super) fn held_or_taken(
    registered: Result<(), tauri_plugin_global_shortcut::Error>,
) -> Result<QuickMessageShortcut, String> {
    match registered {
        Ok(()) => Ok(QuickMessageShortcut::Registered),
        Err(tauri_plugin_global_shortcut::Error::GlobalHotkey(_)) => {
            Ok(QuickMessageShortcut::Taken)
        }
        Err(error) => Err(shortcut_unavailable(error)),
    }
}

/// The system's shortcuts, started at the first one held: until someone turns
/// the shortcut on, nothing listens for keys (on Linux the listener wakes
/// every 50 ms). It starts on the main thread, where macOS and Windows deliver
/// the presses.
pub(super) fn shortcuts<R: Runtime>(app: &AppHandle<R>) -> Result<&GlobalShortcut<R>, String> {
    if app.try_state::<GlobalShortcut<R>>().is_none() {
        let (sent, started) = mpsc::channel();
        let handle = app.clone();
        app.run_on_main_thread(move || {
            let result = match handle.try_state::<GlobalShortcut<R>>() {
                Some(_) => Ok(()),
                None => handle.plugin(shortcut_plugin::<R>()),
            };
            let _ = sent.send(result.map_err(shortcut_unavailable));
        })
        .map_err(shortcut_unavailable)?;
        started.recv().map_err(shortcut_unavailable)??;
    }
    Ok(app.global_shortcut())
}

fn shortcut_unavailable(error: impl std::fmt::Display) -> String {
    format!("quick_message_shortcut_unavailable: {error}")
}

/// The plugin. No capability grants a page its commands: only the quick
/// message commands hold a shortcut.
fn shortcut_plugin<R: Runtime>() -> TauriPlugin<R> {
    tauri_plugin_global_shortcut::Builder::new()
        .with_handler(shortcut_pressed::<R>)
        .build()
}

pub(super) fn let_go<R: Runtime>(app: &AppHandle<R>, shortcut: Shortcut) {
    if let Some(shortcuts) = app.try_state::<GlobalShortcut<R>>() {
        if let Err(error) = shortcuts.unregister(shortcut) {
            eprintln!("[quick-message] the system may still hold the old shortcut: {error}");
        }
    }
}

/// A key-down of the held shortcut toggles the box, off the thread that
/// heard it: building a window there could wait on that same thread.
fn shortcut_pressed<R: Runtime>(app: &AppHandle<R>, shortcut: &Shortcut, event: ShortcutEvent) {
    if event.state != ShortcutState::Pressed {
        return;
    }
    let Some(state) = app.try_state::<QuickMessage>() else {
        return;
    };
    if *lock(&state.held) != Some(*shortcut) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(error) = press(&app) {
            eprintln!("[quick-message] the shortcut press failed: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_asks_for_nothing_a_shortcut_or_what_the_session_cannot_hold() {
        let shortcut: Shortcut = "CommandOrControl+Shift+Space".parse().unwrap();
        assert_eq!(wanted(None, false), Ok(Wanted::Off));
        assert_eq!(wanted(None, true), Ok(Wanted::Off));
        assert_eq!(
            wanted(Some("CommandOrControl+Shift+Space"), false),
            Ok(Wanted::Hold(shortcut))
        );
        assert_eq!(
            wanted(Some("CommandOrControl+Shift+Space"), true),
            Ok(Wanted::Unsupported)
        );
        // A bare key, or Shift with one, is what people type.
        for text in [
            "",
            "Shift+Nope",
            "Shift+",
            "Space+Shift",
            "Control+A+B",
            "A",
            "Shift+A",
            "F5",
            // A media key, which macOS could hear only with the person's
            // Accessibility permission.
            "Control+MediaPlayPause",
            "Alt+MediaTrackNext",
            "CommandOrControl+MediaTrackPrevious",
            "Control+MediaPlay",
            "Control+MediaPause",
            "Control+MediaStop",
        ] {
            for wayland in [false, true] {
                let refused = wanted(Some(text), wayland).unwrap_err();
                assert!(
                    refused.starts_with("quick_message_shortcut_invalid: "),
                    "{text:?}: {refused}"
                );
            }
        }
    }

    #[test]
    fn a_wayland_session_is_known_by_either_variable() {
        let os = |value: &'static str| Some(OsStr::new(value));
        assert!(wayland_session(os("wayland-0"), None));
        assert!(wayland_session(os("wayland-1"), os("x11")));
        assert!(wayland_session(None, os("wayland")));
        assert!(wayland_session(os(""), os("Wayland")));
        assert!(!wayland_session(None, None));
        assert!(!wayland_session(os(""), os("x11")));
        assert!(!wayland_session(None, os("tty")));
    }

    #[test]
    fn a_linux_session_under_wayland_or_with_no_x_display_holds_none() {
        let os = |value: &'static str| Some(OsStr::new(value));
        assert!(!linux_session_holds_none(None, os("x11"), os(":0")));
        assert!(!linux_session_holds_none(None, None, os(":1")));
        assert!(linux_session_holds_none(os("wayland-0"), None, os(":0")));
        assert!(linux_session_holds_none(None, os("wayland"), os(":0")));
        // Neither variable says Wayland, and there is no X display to listen
        // on.
        assert!(linux_session_holds_none(None, None, None));
        assert!(linux_session_holds_none(None, os("tty"), os("")));
    }

    #[test]
    fn a_refusal_of_the_shortcut_is_taken_and_a_failure_of_the_app_is_an_error() {
        use tauri_plugin_global_shortcut::Error;

        assert_eq!(held_or_taken(Ok(())), Ok(QuickMessageShortcut::Registered));
        assert_eq!(
            held_or_taken(Err(Error::GlobalHotkey("HotKey already registered".into()))),
            Ok(QuickMessageShortcut::Taken)
        );
        let failed = held_or_taken(Err(Error::RecvError(mpsc::RecvError))).unwrap_err();
        assert!(
            failed.starts_with("quick_message_shortcut_unavailable: "),
            "{failed}"
        );
    }
}
