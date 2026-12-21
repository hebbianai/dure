//! The quick message box (#3098): a small floating window that a system-wide
//! shortcut opens over whatever app is in front, in which the person writes to
//! an agent. A thin adapter: the page, and which shortcut to hold, are the
//! frontend's, and Rust keeps nothing on disk. Rust alone builds the box,
//! under [`QUICK_MESSAGE_LABEL`], and it is never a full window: it opens no
//! window and calls none of the full windows' commands.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use tauri::utils::config::{Config, WindowConfig};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, Runtime, Webview, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_global_shortcut::Shortcut;

use crate::full_window::FullWindows;

mod placement;
mod shortcut;

use placement::spot;
use shortcut::{held_or_taken, let_go, shortcuts, this_session_is_wayland, wanted, Wanted};

/// The box's window, whose page is `index.html?quickMessage=1`.
pub(crate) const QUICK_MESSAGE_LABEL: &str = "quick-message";
/// Told to the box each time it is shown or brought forward: its page then
/// asks a full window for fresh state.
const SHOWN_EVENT: &str = "quick-message:shown";
/// The box's size, in logical points.
const WIDTH: f64 = 640.0;
const FIRST_HEIGHT: f64 = 120.0;
const MIN_HEIGHT: f64 = 80.0;
const MAX_HEIGHT: f64 = 640.0;
/// The box's top sits this share of its monitor's height below the
/// monitor's top.
const TOP_SHARE: f64 = 0.22;

/// What became of the shortcut a full window asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum QuickMessageShortcut {
    /// None was asked for, and none is held.
    Off,
    Registered,
    /// The system refused it, most often because another app holds it. None
    /// is held, the one held before included.
    Taken,
    /// This session cannot hold a system-wide shortcut: Linux under Wayland.
    /// None is held.
    Unsupported,
}

/// What Rust knows of the box and its shortcut, for this run of the app only.
#[derive(Default)]
pub(crate) struct QuickMessage {
    /// Whether the box Rust built exists now. A window a page opened under the
    /// box's label is not the box.
    built: AtomicBool,
    /// The shortcut held now.
    held: Mutex<Option<Shortcut>>,
    /// One change to the box or its shortcut at a time, so a press and a new
    /// setting that come together never build two boxes.
    turn: Mutex<()>,
}

impl QuickMessage {
    /// The box, if Rust built it and it exists now.
    fn window<R: Runtime>(&self, app: &AppHandle<R>) -> Result<Option<WebviewWindow<R>>, String> {
        match app.get_webview_window(QUICK_MESSAGE_LABEL) {
            None => Ok(None),
            Some(window) if self.built.load(Ordering::SeqCst) => Ok(Some(window)),
            Some(_) => Err(
                "quick_message_unavailable: a page opened a window under the box's label"
                    .to_owned(),
            ),
        }
    }

    /// Records the box Rust has just built. One already destroyed stays out:
    /// Tauri lets a window go before its `Destroyed` listeners run.
    fn record<R: Runtime>(&self, app: &AppHandle<R>) {
        self.built.store(true, Ordering::SeqCst);
        if app.get_webview_window(QUICK_MESSAGE_LABEL).is_none() {
            self.built.store(false, Ordering::SeqCst);
        }
    }
}

/// Holds `accelerator` (Tauri's global-shortcut syntax, such as
/// `CommandOrControl+Shift+Space`) as the shortcut that opens the box, in
/// place of the one held before, or holds none for `None`. Only a full window
/// may ask: the app's alerting window says so at start and whenever the
/// setting changes.
#[tauri::command(async)]
pub(crate) fn quick_message_shortcut_set<R: Runtime>(
    window: WebviewWindow<R>,
    accelerator: Option<String>,
) -> Result<QuickMessageShortcut, String> {
    full_window_caller(&window)?;
    let app = window.app_handle();
    let wanted = wanted(accelerator.as_deref(), this_session_is_wayland())?;
    let state = app.state::<QuickMessage>();
    let _turn = lock(&state.turn);
    let previous = *lock(&state.held);
    let answer = match wanted {
        Wanted::Hold(shortcut) if previous == Some(shortcut) => QuickMessageShortcut::Registered,
        wanted => {
            // The record is free again before the system is asked: letting a
            // shortcut go waits for the main thread, where a press reads the
            // record, and neither may wait for the other.
            let previous = lock(&state.held).take();
            if let Some(previous) = previous {
                let_go(app, previous);
            }
            match wanted {
                Wanted::Off => QuickMessageShortcut::Off,
                Wanted::Unsupported => QuickMessageShortcut::Unsupported,
                Wanted::Hold(shortcut) => {
                    let answer = held_or_taken(shortcuts(app)?.register(shortcut))?;
                    if answer == QuickMessageShortcut::Registered {
                        *lock(&state.held) = Some(shortcut);
                    }
                    answer
                }
            }
        }
    };
    if answer == QuickMessageShortcut::Registered {
        // Built now, hidden, the first press shows it at once.
        if let Err(error) = state.window(app).and_then(|shown| match shown {
            Some(_) => Ok(()),
            None => build(app, &state).map(drop),
        }) {
            eprintln!("[quick-message] the box is built at the first press instead: {error}");
        }
    } else {
        put_away(app, &state);
    }
    Ok(answer)
}

/// Shows the box, as the menu bar's "Quick message…" asks. Only a full window
/// may ask.
#[tauri::command(async)]
pub(crate) fn quick_message_show<R: Runtime>(window: WebviewWindow<R>) -> Result<(), String> {
    full_window_caller(&window)?;
    let app = window.app_handle();
    let state = app.state::<QuickMessage>();
    let _turn = lock(&state.turn);
    let quick = state.window(app)?;
    let place = shown(quick.as_ref()) == Shown::Hidden;
    show(app, &state, quick, place)
}

/// Hides the box; it is never destroyed here. The box itself or a full window
/// may ask.
#[tauri::command]
pub(crate) fn quick_message_hide<R: Runtime>(window: WebviewWindow<R>) -> Result<(), String> {
    if !is_box(window.as_ref()) {
        full_window_caller(&window)?;
    }
    let app = window.app_handle();
    match app.state::<QuickMessage>().window(app)? {
        Some(quick) => quick.hide().map_err(unavailable),
        None => Ok(()),
    }
}

/// Sets the box's height in logical points, between 80 and 640, as its page
/// grows or shrinks. Its width and its top-left corner stay. Only the box
/// itself may ask.
#[tauri::command]
pub(crate) fn quick_message_resize<R: Runtime>(
    window: WebviewWindow<R>,
    height: f64,
) -> Result<(), String> {
    if !is_box(window.as_ref()) {
        return Err("quick_message_window_required".to_owned());
    }
    let height = clamped_height(height)?;
    let scale = window.scale_factor().map_err(unavailable)?;
    let width = window
        .inner_size()
        .map_err(unavailable)?
        .to_logical::<f64>(scale)
        .width;
    let corner = window.outer_position().map_err(unavailable)?;
    window
        .set_size(LogicalSize::new(width, height))
        .map_err(unavailable)?;
    // macOS keeps a window's bottom edge where it was when its size changes.
    window.set_position(corner).map_err(unavailable)
}

fn full_window_caller<R: Runtime>(window: &WebviewWindow<R>) -> Result<(), String> {
    crate::full_window::caller(window.as_ref())
        .map(drop)
        .ok_or_else(|| "full_window_required".to_owned())
}

/// Whether `webview` is the box Rust built, showing the app's own page.
fn is_box<R: Runtime>(webview: &Webview<R>) -> bool {
    webview.label() == QUICK_MESSAGE_LABEL
        && webview
            .try_state::<QuickMessage>()
            .is_some_and(|state| state.built.load(Ordering::SeqCst))
        && crate::full_window::shows_own_page(webview)
}

fn unavailable(error: impl std::fmt::Display) -> String {
    format!("quick_message_unavailable: {error}")
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The box's record, and the window events that keep the box from holding
/// the app open, for every app that registers the commands above.
pub(crate) fn configure<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder
        .manage(QuickMessage::default())
        .on_window_event(window_event)
}

/// The box never keeps the app open: a request to close it hides it while
/// another window is open, and it goes with the app's last other window, so
/// the app ends with that window as it does without the box.
fn window_event<R: Runtime>(window: &tauri::Window<R>, event: &WindowEvent) {
    let app = window.app_handle();
    let Some(state) = app.try_state::<QuickMessage>() else {
        return;
    };
    let quick = window.label() == QUICK_MESSAGE_LABEL;
    match event {
        WindowEvent::CloseRequested { api, .. } if quick && state.built.load(Ordering::SeqCst) => {
            if !alone(app.webview_windows().keys().map(String::as_str)) {
                api.prevent_close();
                if let Err(error) = window.hide() {
                    eprintln!("[quick-message] hiding the box failed: {error}");
                }
            }
        }
        WindowEvent::Destroyed if quick => state.built.store(false, Ordering::SeqCst),
        WindowEvent::Destroyed if alone(app.webview_windows().keys().map(String::as_str)) => {
            if let Some(quick) = app.get_webview_window(QUICK_MESSAGE_LABEL) {
                if let Err(error) = quick.destroy() {
                    eprintln!("[quick-message] the box outlived the app's windows: {error}");
                }
            }
        }
        _ => {}
    }
}

/// Whether the box is the only window of those open.
fn alone<'a>(labels: impl IntoIterator<Item = &'a str>) -> bool {
    let mut quick = false;
    for label in labels {
        if label != QUICK_MESSAGE_LABEL {
            return false;
        }
        quick = true;
    }
    quick
}

/// Whether the box is the only one of the app's windows on screen: a click on
/// the macOS Dock icon brings the app's window back then.
#[cfg(target_os = "macos")]
pub(crate) fn shows_alone<R: Runtime>(app: &AppHandle<R>) -> bool {
    shown_alone(
        app.webview_windows()
            .iter()
            .map(|(label, window)| (label.as_str(), window.is_visible().unwrap_or(false))),
    )
}

#[cfg(any(target_os = "macos", test))]
fn shown_alone<'a>(windows: impl IntoIterator<Item = (&'a str, bool)>) -> bool {
    alone(
        windows
            .into_iter()
            .filter_map(|(label, visible)| visible.then_some(label)),
    )
}

/// The app's page in the box.
fn page() -> WebviewUrl {
    WebviewUrl::App("index.html?quickMessage=1".into())
}

/// The box: small, hidden until shown, over every other window and on every
/// workspace, with nothing drawn around the page. It keeps the main window's
/// storage, so its page reads the same settings.
fn window_config(config: &Config) -> Result<WindowConfig, String> {
    let storage = crate::webview_storage::window_config(config, QUICK_MESSAGE_LABEL, page())
        .map_err(unavailable)?;
    Ok(WindowConfig {
        title: config.product_name.clone().unwrap_or_default(),
        width: WIDTH,
        height: FIRST_HEIGHT,
        resizable: false,
        maximizable: false,
        minimizable: false,
        transparent: true,
        decorations: false,
        shadow: false,
        always_on_top: true,
        skip_taskbar: true,
        visible_on_all_workspaces: true,
        visible: false,
        focus: false,
        // As in the main window, files dropped on the page reach the page.
        drag_drop_enabled: false,
        // A click on the box while another app is in front reaches its page.
        accept_first_mouse: true,
        ..storage
    })
}

fn build<R: Runtime>(app: &AppHandle<R>, state: &QuickMessage) -> Result<WebviewWindow<R>, String> {
    let config = window_config(app.config())?;
    let window = WebviewWindowBuilder::from_config(app, &config)
        .and_then(WebviewWindowBuilder::build)
        .map_err(unavailable)?;
    state.record(app);
    Ok(window)
}

/// Without a shortcut, a hidden box only holds memory: it goes, unless it
/// shows now.
fn put_away<R: Runtime>(app: &AppHandle<R>, state: &QuickMessage) {
    match state.window(app) {
        Ok(Some(quick)) if !quick.is_visible().unwrap_or(true) => {
            if let Err(error) = quick.destroy() {
                eprintln!("[quick-message] the hidden box stays: {error}");
            }
        }
        Ok(_) => {}
        Err(error) => eprintln!("[quick-message] {error}"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// Hidden, or not built yet.
    Hidden,
    Unfocused,
    Focused,
}

fn shown<R: Runtime>(window: Option<&WebviewWindow<R>>) -> Shown {
    match window {
        Some(window) if window.is_visible().unwrap_or(false) => {
            if window.is_focused().unwrap_or(false) {
                Shown::Focused
            } else {
                Shown::Unfocused
            }
        }
        _ => Shown::Hidden,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Press {
    Hide,
    Show {
        /// No full window is open to give the box's page what it shows, so
        /// `main` comes back first, as a click on the macOS Dock icon brings it.
        main_first: bool,
        /// Moved to the monitor with the pointer first: it was hidden. A box
        /// on screen stays where it is.
        place: bool,
    },
}

/// What a press of the shortcut does: it hides the box the person is writing
/// in, and otherwise shows it and brings it forward.
fn pressed(shown: Shown, full_window_open: bool) -> Press {
    match shown {
        Shown::Focused => Press::Hide,
        Shown::Hidden | Shown::Unfocused => Press::Show {
            main_first: !full_window_open,
            place: shown == Shown::Hidden,
        },
    }
}

fn press<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    let state = app.state::<QuickMessage>();
    let _turn = lock(&state.turn);
    let quick = state.window(app)?;
    let full_window_open = app
        .try_state::<FullWindows>()
        .is_some_and(|windows| windows.any_open().is_some());
    match pressed(shown(quick.as_ref()), full_window_open) {
        Press::Hide => quick.map_or(Ok(()), |quick| quick.hide().map_err(unavailable)),
        Press::Show { main_first, place } => {
            if main_first {
                bring_main_back(app)?;
            }
            show(app, &state, quick, place)
        }
    }
}

/// Brings `main` back the one way the app has, the macOS Reopen handler's,
/// on the main thread, where that handler runs.
fn bring_main_back<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    let (done, finished) = mpsc::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        crate::full_window::main_rebuilt_by(&handle, || {
            crate::durable_window_exit::reopen_main(&handle);
        });
        let _ = done.send(());
    })
    .map_err(unavailable)?;
    finished.recv().map_err(unavailable)
}

#[derive(Clone, Serialize)]
struct ShownPayload {}

/// Shows the box, building it first if it is not there, placed on the
/// monitor with the pointer when `place`, and tells its page.
fn show<R: Runtime>(
    app: &AppHandle<R>,
    state: &QuickMessage,
    quick: Option<WebviewWindow<R>>,
    place: bool,
) -> Result<(), String> {
    let quick = match quick {
        Some(quick) => quick,
        None => build(app, state)?,
    };
    if place {
        if let Some(spot) = spot(app) {
            if let Err(error) = quick.set_position(spot) {
                eprintln!("[quick-message] the box shows where it was: {error}");
            }
        }
    }
    quick.show().map_err(unavailable)?;
    if let Err(error) = quick.set_focus() {
        eprintln!("[quick-message] the box shows unfocused: {error}");
    }
    if let Err(error) = app.emit_to(QUICK_MESSAGE_LABEL, SHOWN_EVENT, ShownPayload {}) {
        eprintln!("[quick-message] the box's page was not told it shows: {error}");
    }
    Ok(())
}

fn clamped_height(height: f64) -> Result<f64, String> {
    if !height.is_finite() {
        return Err(format!("quick_message_height_invalid: {height}"));
    }
    Ok(height.clamp(MIN_HEIGHT, MAX_HEIGHT))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tauri::test::MockRuntime;

    use crate::full_window::test_support::{self, answer, create_window, invoke, window, MockApp};
    use crate::full_window::MAIN_WINDOW_LABEL;

    #[test]
    fn the_answer_is_one_of_four_words() {
        for (shortcut, word) in [
            (QuickMessageShortcut::Off, "off"),
            (QuickMessageShortcut::Registered, "registered"),
            (QuickMessageShortcut::Taken, "taken"),
            (QuickMessageShortcut::Unsupported, "unsupported"),
        ] {
            assert_eq!(serde_json::to_value(shortcut).unwrap(), json!(word));
        }
    }

    #[test]
    fn a_press_hides_the_box_being_written_in_and_shows_it_otherwise() {
        assert_eq!(pressed(Shown::Focused, true), Press::Hide);
        assert_eq!(
            pressed(Shown::Hidden, true),
            Press::Show {
                main_first: false,
                place: true,
            }
        );
        // On screen behind another app: brought forward where it is.
        assert_eq!(
            pressed(Shown::Unfocused, true),
            Press::Show {
                main_first: false,
                place: false,
            }
        );
    }

    #[test]
    fn with_no_full_window_open_a_press_brings_main_back_first() {
        assert_eq!(
            pressed(Shown::Hidden, false),
            Press::Show {
                main_first: true,
                place: true,
            }
        );
        assert_eq!(
            pressed(Shown::Unfocused, false),
            Press::Show {
                main_first: true,
                place: false,
            }
        );
        assert_eq!(pressed(Shown::Focused, false), Press::Hide);
    }

    #[test]
    fn a_height_is_kept_between_80_and_640_and_a_number_that_is_none_is_refused() {
        assert_eq!(clamped_height(300.0), Ok(300.0));
        assert_eq!(clamped_height(80.0), Ok(80.0));
        assert_eq!(clamped_height(640.0), Ok(640.0));
        assert_eq!(clamped_height(12.5), Ok(80.0));
        assert_eq!(clamped_height(-1.0), Ok(80.0));
        assert_eq!(clamped_height(1e9), Ok(640.0));
        for height in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let refused = clamped_height(height).unwrap_err();
            assert!(
                refused.starts_with("quick_message_height_invalid: "),
                "{refused}"
            );
        }
    }

    #[test]
    fn the_box_goes_when_it_is_the_last_window_and_hides_while_another_is_open() {
        assert!(alone([QUICK_MESSAGE_LABEL]));
        assert!(!alone([]));
        assert!(!alone([QUICK_MESSAGE_LABEL, MAIN_WINDOW_LABEL]));
        assert!(!alone(["win-popout-desk-a"]));
        assert!(!alone(["win-diff-agent-a", QUICK_MESSAGE_LABEL]));
    }

    #[test]
    fn the_dock_brings_main_back_while_the_box_alone_shows() {
        assert!(shown_alone([(QUICK_MESSAGE_LABEL, true)]));
        assert!(shown_alone([
            (QUICK_MESSAGE_LABEL, true),
            (MAIN_WINDOW_LABEL, false)
        ]));
        assert!(!shown_alone([
            (QUICK_MESSAGE_LABEL, true),
            (MAIN_WINDOW_LABEL, true)
        ]));
        assert!(!shown_alone([(QUICK_MESSAGE_LABEL, false)]));
        assert!(!shown_alone([]));
    }

    #[test]
    fn the_box_shows_the_apps_page_asking_for_the_box() {
        assert_eq!(page(), WebviewUrl::App("index.html?quickMessage=1".into()));
    }

    #[test]
    fn the_box_is_a_small_hidden_floating_window_with_the_main_windows_storage() {
        let mut config = Config {
            product_name: Some("Dure".into()),
            ..Config::default()
        };
        config.app.windows = vec![WindowConfig {
            label: MAIN_WINDOW_LABEL.into(),
            title: "Dure".into(),
            width: 1480.0,
            height: 940.0,
            min_width: Some(900.0),
            transparent: true,
            title_bar_style: tauri::TitleBarStyle::Overlay,
            data_store_identifier: Some([7; 16]),
            data_directory: Some("configured-directory".into()),
            ..Default::default()
        }];
        assert_eq!(
            window_config(&config).unwrap(),
            WindowConfig {
                label: QUICK_MESSAGE_LABEL.into(),
                url: page(),
                title: "Dure".into(),
                width: 640.0,
                height: 120.0,
                resizable: false,
                maximizable: false,
                minimizable: false,
                transparent: true,
                decorations: false,
                shadow: false,
                always_on_top: true,
                skip_taskbar: true,
                visible_on_all_workspaces: true,
                visible: false,
                focus: false,
                drag_drop_enabled: false,
                accept_first_mouse: true,
                data_store_identifier: Some([7; 16]),
                data_directory: Some("configured-directory".into()),
                ..WindowConfig::default()
            }
        );

        config.app.windows.clear();
        let refused = window_config(&config).unwrap_err();
        assert!(
            refused.starts_with("quick_message_unavailable: "),
            "{refused}"
        );
    }

    fn app() -> MockApp {
        test_support::app(configure(tauri::test::mock_builder().invoke_handler(
            tauri::generate_handler![
                quick_message_shortcut_set,
                quick_message_show,
                quick_message_hide,
                quick_message_resize,
            ],
        )))
    }

    /// The box as Rust builds it.
    fn quick_box(app: &MockApp) -> WebviewWindow<MockRuntime> {
        build(app.handle(), &app.state::<QuickMessage>()).unwrap()
    }

    #[test]
    fn only_a_full_window_sets_the_shortcut_or_shows_the_box() {
        let app = app();
        let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
        create_window(&main, "win-9-9").unwrap();
        let mut others = vec![app.get_webview_window("win-9-9").unwrap(), quick_box(&app)];
        for label in [
            "win-popout-desk-a",
            "win-session-agent-a",
            "win-presentation",
            "desktop-hmux-qa-run-a",
            "dure-design-browser",
        ] {
            others.push(window(&app, label));
        }
        for page in &others {
            for (command, body) in [
                ("quick_message_shortcut_set", json!({ "accelerator": null })),
                (
                    "quick_message_shortcut_set",
                    json!({ "accelerator": "CommandOrControl+Shift+Space" }),
                ),
                ("quick_message_show", json!({})),
            ] {
                assert_eq!(
                    invoke(page, command, body),
                    Err("\"full_window_required\"".to_owned()),
                    "{command} from {}",
                    page.label()
                );
            }
        }

        assert_eq!(
            answer(
                &main,
                "quick_message_shortcut_set",
                json!({ "accelerator": null })
            ),
            Ok(json!("off"))
        );
        let invalid = invoke(
            &main,
            "quick_message_shortcut_set",
            json!({ "accelerator": "Shift+Nope" }),
        )
        .unwrap_err();
        assert!(
            invalid.contains("quick_message_shortcut_invalid"),
            "{invalid}"
        );
    }

    #[test]
    fn only_the_box_itself_sets_its_height() {
        let app = app();
        let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
        let quick = quick_box(&app);
        for page in [&main, &window(&app, "win-popout-desk-a")] {
            assert_eq!(
                invoke(page, "quick_message_resize", json!({ "height": 200.0 })),
                Err("\"quick_message_window_required\"".to_owned()),
                "{}",
                page.label()
            );
        }
        assert_eq!(
            invoke(&quick, "quick_message_resize", json!({ "height": 200.0 })),
            Ok(())
        );
        // JSON has no NaN or infinity: such a number arrives as null.
        assert!(invoke(&quick, "quick_message_resize", json!({ "height": null })).is_err());
    }

    #[test]
    fn the_box_itself_or_a_full_window_hides_it() {
        let app = app();
        let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
        // Nothing to hide yet.
        assert_eq!(invoke(&main, "quick_message_hide", json!({})), Ok(()));
        let quick = quick_box(&app);
        assert_eq!(invoke(&quick, "quick_message_hide", json!({})), Ok(()));
        assert_eq!(invoke(&main, "quick_message_hide", json!({})), Ok(()));
        let popout = window(&app, "win-popout-desk-a");
        assert_eq!(
            invoke(&popout, "quick_message_hide", json!({})),
            Err("\"full_window_required\"".to_owned())
        );
    }

    #[test]
    fn the_box_runs_the_apps_page_and_nothing_a_full_window_has() {
        let app = app();
        let quick = quick_box(&app);
        assert_eq!(quick.url().unwrap().query(), Some("quickMessage=1"));
        assert!(crate::full_window::caller(quick.as_ref()).is_none());
        let windows = app.state::<FullWindows>();
        assert!(!windows.admits(QUICK_MESSAGE_LABEL));
        assert_eq!(windows.any_open().as_deref(), Some(MAIN_WINDOW_LABEL));

        let refused = create_window(&quick, "win-1-1").unwrap_err();
        assert!(refused.contains("not allowed"), "{refused}");
        for command in [
            "plugin:clipboard-manager|read_text",
            "plugin:team|workspaces",
            "plugin:global-shortcut|register",
            "plugin:window-focus-qa|report_window",
        ] {
            let refused = invoke(&quick, command, json!({})).expect_err(command);
            assert!(refused.contains("not allowed"), "{command}: {refused}");
        }
        // It hears and tells events.
        assert_eq!(
            invoke(
                &quick,
                "plugin:event|listen",
                json!({ "event": SHOWN_EVENT, "target": { "kind": "Any" }, "handler": 7 }),
            ),
            Ok(())
        );
        assert_eq!(
            invoke(
                &quick,
                "plugin:event|emit",
                json!({ "event": "quick-message:sent", "payload": {} }),
            ),
            Ok(())
        );
    }

    /// A page that may open windows may name one `quick-message` while the
    /// box is not built: that window is not the box, and Rust will not take it
    /// for one.
    #[test]
    fn a_window_a_page_names_quick_message_is_not_the_box() {
        let app = app();
        let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
        create_window(&main, QUICK_MESSAGE_LABEL).unwrap();
        let named = app.get_webview_window(QUICK_MESSAGE_LABEL).unwrap();

        assert_eq!(
            invoke(&named, "quick_message_resize", json!({ "height": 200.0 })),
            Err("\"quick_message_window_required\"".to_owned())
        );
        for (command, body) in [
            ("quick_message_hide", json!({})),
            ("quick_message_show", json!({})),
            ("quick_message_shortcut_set", json!({ "accelerator": null })),
        ] {
            assert_eq!(
                invoke(&named, command, body),
                Err("\"full_window_required\"".to_owned()),
                "{command}"
            );
        }
        let refused = create_window(&named, "win-1-1").unwrap_err();
        assert!(refused.contains("not allowed"), "{refused}");
        let refused = invoke(&named, "plugin:clipboard-manager|read_text", json!({})).unwrap_err();
        assert!(refused.contains("not allowed"), "{refused}");

        let refused = invoke(&main, "quick_message_show", json!({})).unwrap_err();
        assert!(refused.contains("quick_message_unavailable"), "{refused}");
        let refused = invoke(&main, "quick_message_hide", json!({})).unwrap_err();
        assert!(refused.contains("quick_message_unavailable"), "{refused}");
    }

    #[test]
    fn a_window_that_opens_no_windows_cannot_name_one_quick_message() {
        let app = app();
        for label in [
            "desktop-hmux-qa-run-a",
            "win-presentation",
            "win-diff-agent-a",
        ] {
            let page = window(&app, label);
            let refused = create_window(&page, QUICK_MESSAGE_LABEL).expect_err(label);
            assert!(refused.contains("not allowed"), "{label}: {refused}");
            assert!(
                app.get_webview_window(QUICK_MESSAGE_LABEL).is_none(),
                "{label}"
            );
        }
    }
}
