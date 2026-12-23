//! The quick message box (#3098): a small floating window that a system-wide
//! shortcut opens over whatever app is in front, in which the person writes to
//! an agent. A thin adapter: the page, and which shortcut to hold, are the
//! frontend's, and Rust keeps nothing on disk. Rust alone builds the box,
//! under [`QUICK_MESSAGE_LABEL`], and it is never a full window: it opens no
//! window and calls none of the full windows' commands.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::utils::config::{Config, WindowConfig};
use tauri::{
    AppHandle, Emitter, Manager, Runtime, Webview, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};
use tauri_plugin_global_shortcut::Shortcut;

// The box's window, whose page is `index.html?quickMessage=1`. Its label
// lives in the file the quit-confirmation example builds on its own.
pub(crate) use crate::durable_window_exit::QUICK_MESSAGE_LABEL;
use crate::full_window::FullWindows;

pub(crate) mod capture;
#[cfg(target_os = "macos")]
mod front;
mod placement;
mod shortcut;

use placement::{fitted_height, spot};
use shortcut::{held_or_taken, let_go, shortcuts, this_session_holds_none, wanted, Wanted};

/// Told to the box each time it is shown or brought forward: its page then
/// asks a full window for fresh state.
const SHOWN_EVENT: &str = "quick-message:shown";
/// Told to every window each time the shortcut's setting settles, with
/// [`QuickMessageShortcutState`]: Settings says in whichever window it is open
/// what the system answered, and the menu bar's row shows the key held.
const SHORTCUT_EVENT: &str = "quick-message:shortcut";
/// The box's size, in logical points. Its window is the box and, around it,
/// the see-through room the page leaves for the box's shadow: 28 points on
/// each side, 20 above and 40 below. The page's `QUICK_MESSAGE_ROOM` is the
/// other half of this.
const BOX_WIDTH: f64 = 616.0;
const ROOM_WIDTH: f64 = 56.0;
const ROOM_HEIGHT: f64 = 60.0;
const WIDTH: f64 = BOX_WIDTH + ROOM_WIDTH;
/// What the plain box asks for first, its room included.
const FIRST_HEIGHT: f64 = 164.0;
const MIN_HEIGHT: f64 = 80.0;
const MAX_HEIGHT: f64 = 640.0;
/// The box's top sits this share of its monitor's height below the
/// monitor's top.
const TOP_SHARE: f64 = 0.22;
/// On Linux, X11 takes the keyboard for the shortcut before it tells of the
/// press, so the box the person is writing in has just lost the focus when
/// the press is read: that long ago, it still counts as focused.
const GRAB_BLUR: Duration = Duration::from_millis(300);

/// What became of the shortcut a full window asked for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum QuickMessageShortcut {
    /// None is held: none was asked for, or the app itself could not ask the
    /// system, which the command's error says.
    #[default]
    Off,
    Registered,
    /// The system refused it, most often because another app holds it. None
    /// is held, the one held before included.
    Taken,
    /// This session cannot hold a system-wide shortcut: Linux under Wayland.
    /// None is held.
    Unsupported,
    /// The text asked for names no shortcut the app holds. None is held. The
    /// command refuses such text with an error; only the state says this.
    Invalid,
}

/// The text last asked for, as it was given, and what became of it. Before
/// any asking: no text, and `off`. The windows show the shortcut from this
/// and keep no answer of their own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct QuickMessageShortcutState {
    accelerator: Option<String>,
    answer: QuickMessageShortcut,
}

/// What Rust knows of the box and its shortcut, for this run of the app only.
#[derive(Default)]
pub(crate) struct QuickMessage {
    /// Whether the box Rust built exists now. A window a page opened under the
    /// box's label is not the box.
    built: AtomicBool,
    /// The shortcut held now.
    held: Mutex<Option<Shortcut>>,
    /// What the last setting of the shortcut came to.
    said: Mutex<QuickMessageShortcutState>,
    /// When the box last lost the focus while it was on screen.
    blurred: Mutex<Option<Instant>>,
    /// How the box Rust built last is drawn.
    form: Mutex<Form>,
    /// macOS: the app that was in front when the box came forward over it.
    #[cfg(target_os = "macos")]
    front: Mutex<Option<front::OtherApp>>,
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

    /// Whether the box lost the focus only now, to the system taking the
    /// keyboard for the shortcut ([`GRAB_BLUR`]). Read once: the press that
    /// reads it has spent it, so the next press shows the box this one hid.
    fn focus_just_taken(&self) -> bool {
        let blurred = lock(&self.blurred).take();
        cfg!(all(unix, not(target_os = "macos")))
            && blurred.is_some_and(|at| at.elapsed() < GRAB_BLUR)
    }

    /// Notes the app in front, as the hidden box is about to come forward
    /// over it. macOS alone: there a window that hides leaves its own app in
    /// front, where Windows and Linux give the front to the window below.
    fn note_front(&self) {
        #[cfg(target_os = "macos")]
        {
            *lock(&self.front) = front::other_app();
        }
    }

    /// The box has hidden. The app it came forward over gets the front back
    /// when the person was still in the box (`in_box`); one who went to
    /// another window stays there.
    fn hidden(&self, in_box: bool) {
        #[cfg(target_os = "macos")]
        {
            let over = lock(&self.front).take();
            if let Some(over) = over.filter(|_| in_box) {
                over.come_forward();
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = in_box;
    }
}

/// Holds `accelerator` (Tauri's global-shortcut syntax, such as
/// `CommandOrControl+Shift+Space`) as the shortcut that opens the box, in
/// place of the one held before, or holds none for `None`. Only a full window
/// may ask: the app's alerting window says so at start and whenever the
/// setting changes. Text that names no shortcut is an error, and none is held
/// after it. Every window is then told what this came to.
#[tauri::command(async)]
pub(crate) fn quick_message_shortcut_set<R: Runtime>(
    window: WebviewWindow<R>,
    accelerator: Option<String>,
) -> Result<QuickMessageShortcut, String> {
    full_window_caller(&window)?;
    let app = window.app_handle();
    let wanted = wanted(accelerator.as_deref(), this_session_holds_none());
    let state = app.state::<QuickMessage>();
    let _turn = lock(&state.turn);
    let (answer, result) = match wanted {
        Err(invalid) => {
            release(app, &state);
            (QuickMessageShortcut::Invalid, Err(invalid))
        }
        Ok(wanted) => match hold(app, &state, wanted) {
            Ok(answer) => (answer, Ok(answer)),
            Err(error) => (QuickMessageShortcut::Off, Err(error)),
        },
    };
    let next = QuickMessageShortcutState {
        accelerator,
        answer,
    };
    let goes = hidden_box_goes(&lock(&state.said), &next);
    if answer == QuickMessageShortcut::Registered {
        // Built now, hidden, the first press shows it at once.
        if let Err(error) = state.window(app).and_then(|shown| match shown {
            Some(_) => Ok(()),
            None => build(app, &state).map(drop),
        }) {
            eprintln!("[quick-message] the box is built at the first press instead: {error}");
        }
    } else if goes {
        put_away(app, &state);
    }
    say(app, &state, next);
    result
}

/// Whether a hidden box goes after a setting. Without a shortcut it only
/// holds memory, so it goes when a setting leaves none held. A setting that
/// came to what the last one did changes nothing: a key another app holds is
/// asked for again each time the person comes back, and while it is still
/// taken, the box the menu bar's row built stays, with what it is sending.
fn hidden_box_goes(said: &QuickMessageShortcutState, next: &QuickMessageShortcutState) -> bool {
    next.answer != QuickMessageShortcut::Registered && said != next
}

/// Holds what was asked for in place of the shortcut held before, and says
/// what the system answered. An error is the app's own failure, and none is
/// held after it.
fn hold<R: Runtime>(
    app: &AppHandle<R>,
    state: &QuickMessage,
    wanted: Wanted,
) -> Result<QuickMessageShortcut, String> {
    let held = *lock(&state.held);
    match wanted {
        Wanted::Hold(shortcut) if held == Some(shortcut) => Ok(QuickMessageShortcut::Registered),
        wanted => {
            release(app, state);
            match wanted {
                Wanted::Off => Ok(QuickMessageShortcut::Off),
                Wanted::Unsupported => Ok(QuickMessageShortcut::Unsupported),
                Wanted::Hold(shortcut) => {
                    let answer = held_or_taken(shortcuts(app)?.register(shortcut))?;
                    if answer == QuickMessageShortcut::Registered {
                        *lock(&state.held) = Some(shortcut);
                    }
                    Ok(answer)
                }
            }
        }
    }
}

/// Lets the held shortcut go. The record is free again before the system is
/// asked: letting a shortcut go waits for the main thread, where a press
/// reads the record, and neither may wait for the other.
fn release<R: Runtime>(app: &AppHandle<R>, state: &QuickMessage) {
    let held = lock(&state.held).take();
    if let Some(held) = held {
        let_go(app, held);
    }
}

/// Records what the setting came to and tells every window, within the turn
/// that settled it, so the windows hear the settings in their order.
fn say<R: Runtime>(app: &AppHandle<R>, state: &QuickMessage, said: QuickMessageShortcutState) {
    *lock(&state.said) = said.clone();
    if let Err(error) = app.emit(SHORTCUT_EVENT, said) {
        eprintln!("[quick-message] the windows were not told of the shortcut: {error}");
    }
}

/// What the last setting of the shortcut came to. Only a full window may ask:
/// each reads it once and then hears [`SHORTCUT_EVENT`].
#[tauri::command]
pub(crate) fn quick_message_shortcut_state<R: Runtime>(
    window: WebviewWindow<R>,
) -> Result<QuickMessageShortcutState, String> {
    full_window_caller(&window)?;
    Ok(lock(&window.app_handle().state::<QuickMessage>().said).clone())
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
    let place = shown(quick.as_ref(), false) == Shown::Hidden;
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
    let state = app.state::<QuickMessage>();
    match state.window(app)? {
        Some(quick) => hide(&state, &quick),
        None => Ok(()),
    }
}

/// Hides the box, and gives the front back to the app the box came forward
/// over if the person was still in the box.
fn hide<R: Runtime>(state: &QuickMessage, quick: &WebviewWindow<R>) -> Result<(), String> {
    let in_box = quick.is_visible().unwrap_or(false) && quick.is_focused().unwrap_or(false);
    quick.hide().map_err(unavailable)?;
    state.hidden(in_box);
    Ok(())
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
    let height = match window.current_monitor() {
        Ok(Some(monitor)) => fitted_height(height, f64::from(corner.y), &monitor),
        _ => height,
    };
    // Linux: GTK alone, in one change, keeping the top-left corner. With
    // tao's resize and a move back to the corner besides, GTK sometimes did
    // not shrink the window at all. The command is not async: it runs on the
    // main thread, as GTK must.
    #[cfg(all(target_os = "linux", not(test)))]
    {
        gtk_size(&window, width, height)
    }
    #[cfg(not(all(target_os = "linux", not(test))))]
    {
        window
            .set_size(tauri::LogicalSize::new(width, height))
            .map_err(unavailable)?;
        // macOS keeps a window's bottom edge where it was when its size changes.
        window.set_position(corner).map_err(unavailable)
    }
}

/// Linux: GTK makes a window that cannot be resized exactly the height its
/// content asks for, and never shorter than its default height. A webview
/// asks for none, and GTK then gives the window 200 points; tao sets the
/// default height once, when it builds the window. So the box could never be
/// shorter than 200, nor, once taller, shorter than its first height. The
/// box's content asks for the size the page asks for, and the default size
/// follows it. Main thread only.
#[cfg(all(target_os = "linux", not(test)))]
fn gtk_size<R: Runtime>(window: &WebviewWindow<R>, width: f64, height: f64) -> Result<(), String> {
    use gtk::prelude::{GtkWindowExt, WidgetExt};
    let (width, height) = (width.round() as i32, height.round() as i32);
    window
        .default_vbox()
        .map_err(unavailable)?
        .set_size_request(width, height);
    let gtk = window.gtk_window().map_err(unavailable)?;
    gtk.set_default_size(width, height);
    gtk.resize(width, height);
    Ok(())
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
                let in_box = window.is_focused().unwrap_or(false);
                match window.hide() {
                    Ok(()) => state.hidden(in_box),
                    Err(error) => eprintln!("[quick-message] hiding the box failed: {error}"),
                }
            }
        }
        // A box that hides loses the focus too; only one still on screen
        // lost it to something else.
        WindowEvent::Focused(false) if quick && window.is_visible().unwrap_or(false) => {
            *lock(&state.blurred) = Some(Instant::now());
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

/// How the box's window is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Form {
    /// See-through around the box, with room for its shadow.
    #[default]
    SeeThrough,
    /// Linux with no compositor, which draws no window see-through: the window
    /// is the box alone, and its page paints the pane's surface to its edge.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Opaque,
}

impl Form {
    /// The window's width, in logical points.
    fn width(self) -> f64 {
        match self {
            Form::SeeThrough => WIDTH,
            Form::Opaque => BOX_WIDTH,
        }
    }

    /// The window's first height, in logical points.
    fn first_height(self) -> f64 {
        match self {
            Form::SeeThrough => FIRST_HEIGHT,
            Form::Opaque => FIRST_HEIGHT - ROOM_HEIGHT,
        }
    }
}

/// The form of a box built now. Linux: the desktop draws a window see-through
/// only while a compositor runs; GDK says so on the main thread.
#[cfg(all(target_os = "linux", not(test)))]
fn form<R: Runtime>(app: &AppHandle<R>) -> Form {
    let (answer, answered) = mpsc::channel();
    let asked = app.run_on_main_thread(move || {
        let composited = gtk::gdk::Screen::default().is_none_or(|screen| screen.is_composited());
        let _ = answer.send(composited);
    });
    match asked.ok().and_then(|()| answered.recv().ok()) {
        Some(false) => Form::Opaque,
        _ => Form::SeeThrough,
    }
}

#[cfg(any(not(target_os = "linux"), test))]
fn form<R: Runtime>(_app: &AppHandle<R>) -> Form {
    Form::SeeThrough
}

/// The app's page in the box.
fn page(form: Form) -> WebviewUrl {
    match form {
        Form::SeeThrough => WebviewUrl::App("index.html?quickMessage=1".into()),
        Form::Opaque => WebviewUrl::App("index.html?quickMessage=1&opaque=1".into()),
    }
}

/// The box: small, hidden until shown, over every other window and on every
/// workspace, with nothing drawn around the page. It keeps the main window's
/// storage, so its page reads the same settings.
fn window_config(config: &Config, form: Form) -> Result<WindowConfig, String> {
    let storage = crate::webview_storage::window_config(config, QUICK_MESSAGE_LABEL, page(form))
        .map_err(unavailable)?;
    Ok(WindowConfig {
        title: config.product_name.clone().unwrap_or_default(),
        width: form.width(),
        height: form.first_height(),
        resizable: false,
        maximizable: false,
        minimizable: false,
        transparent: form == Form::SeeThrough,
        decorations: false,
        shadow: false,
        always_on_top: true,
        skip_taskbar: true,
        visible_on_all_workspaces: true,
        visible: false,
        // Linux: tao builds a window that is not to take the focus with
        // accept-focus off and turns it on only once the window has drawn,
        // so the first show could not take the focus. macOS and Windows keep
        // it off: there a window built focused can take the keyboard from
        // the main window.
        focus: cfg!(target_os = "linux"),
        // As in the main window, files dropped on the page reach the page.
        drag_drop_enabled: false,
        // A click on the box while another app is in front reaches its page.
        accept_first_mouse: true,
        ..storage
    })
}

fn build<R: Runtime>(app: &AppHandle<R>, state: &QuickMessage) -> Result<WebviewWindow<R>, String> {
    let form = form(app);
    let config = window_config(app.config(), form)?;
    let window = WebviewWindowBuilder::from_config(app, &config)
        .and_then(WebviewWindowBuilder::build)
        .map_err(unavailable)?;
    // Linux: the box is its first height from its first show, not GTK's 200.
    #[cfg(all(target_os = "linux", not(test)))]
    {
        let built = window.clone();
        let fitted = app.run_on_main_thread(move || {
            if let Err(error) = gtk_size(&built, form.width(), form.first_height()) {
                eprintln!("[quick-message] the box keeps GTK's size: {error}");
            }
        });
        if let Err(error) = fitted {
            eprintln!("[quick-message] the box keeps GTK's size: {error}");
        }
    }
    *lock(&state.form) = form;
    state.record(app);
    // The app's last other window may have closed while the box was being
    // built, before the box counted as a window: it would keep the app open
    // with nothing on screen.
    if alone(app.webview_windows().keys().map(String::as_str)) {
        if let Err(error) = window.destroy() {
            eprintln!("[quick-message] the box outlived the app's windows: {error}");
        }
        return Err(unavailable("the app's windows closed"));
    }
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

/// How the box shows now.
fn shown<R: Runtime>(window: Option<&WebviewWindow<R>>, focus_just_taken: bool) -> Shown {
    window.map_or(Shown::Hidden, |window| {
        shows(
            window.is_visible().unwrap_or(false),
            window.is_focused().unwrap_or(false),
            focus_just_taken,
        )
    })
}

/// How a box that exists shows. `focus_just_taken`: it lost the focus only to
/// the system reading the shortcut, and counts as the box being written in.
/// So does one its page has already hidden for that loss: the press that took
/// its focus must not bring it straight back.
fn shows(visible: bool, focused: bool, focus_just_taken: bool) -> Shown {
    if focus_just_taken || (visible && focused) {
        Shown::Focused
    } else if visible {
        Shown::Unfocused
    } else {
        Shown::Hidden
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
    match pressed(
        shown(quick.as_ref(), state.focus_just_taken()),
        full_window_open,
    ) {
        Press::Hide => quick.map_or(Ok(()), |quick| {
            quick.hide().map_err(unavailable)?;
            state.hidden(true);
            Ok(())
        }),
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
        // It was hidden: the app in front now is the one it comes over.
        state.note_front();
        let width = lock(&state.form).width();
        if let Some(spot) = spot(app, width) {
            if let Err(error) = quick.set_position(spot) {
                eprintln!("[quick-message] the box shows where it was: {error}");
            }
        }
    }
    // Linux: the window manager forgets the workspaces of a window that
    // hides, so the box, made sticky once when built, would show again on
    // one workspace only.
    #[cfg(target_os = "linux")]
    if let Err(error) = quick.set_visible_on_all_workspaces(true) {
        eprintln!("[quick-message] the box shows on one workspace: {error}");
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
    fn the_answer_is_one_of_five_words() {
        for (shortcut, word) in [
            (QuickMessageShortcut::Off, "off"),
            (QuickMessageShortcut::Registered, "registered"),
            (QuickMessageShortcut::Taken, "taken"),
            (QuickMessageShortcut::Unsupported, "unsupported"),
            (QuickMessageShortcut::Invalid, "invalid"),
        ] {
            assert_eq!(serde_json::to_value(shortcut).unwrap(), json!(word));
        }
    }

    #[test]
    fn a_hidden_box_goes_only_when_a_setting_that_holds_none_changed_something() {
        let state = |accelerator: Option<&str>, answer| QuickMessageShortcutState {
            accelerator: accelerator.map(str::to_owned),
            answer,
        };
        let taken = state(Some("Control+Alt+KeyK"), QuickMessageShortcut::Taken);
        // Asked again and still taken: the box stays.
        assert!(!hidden_box_goes(&taken, &taken));
        // The first refusal, another key refused and a clear each let it go.
        assert!(hidden_box_goes(
            &QuickMessageShortcutState::default(),
            &taken
        ));
        assert!(hidden_box_goes(
            &taken,
            &state(Some("Control+Alt+KeyJ"), QuickMessageShortcut::Taken)
        ));
        assert!(hidden_box_goes(
            &taken,
            &state(None, QuickMessageShortcut::Off)
        ));
        // A held shortcut keeps the box, whatever was said before.
        let held = state(Some("Control+Alt+KeyK"), QuickMessageShortcut::Registered);
        assert!(!hidden_box_goes(&taken, &held));
        assert!(!hidden_box_goes(&held, &held));
    }

    #[test]
    fn every_full_window_reads_what_the_last_setting_came_to() {
        let app = app();
        let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
        // A second full window, opened as a Desktop tab torn out opens one.
        invoke(
            &main,
            "open_desktop_window",
            json!({ "desktopId": "desk-a", "title": "Dure" }),
        )
        .unwrap();
        let second = app
            .webview_windows()
            .into_iter()
            .find_map(|(label, window)| (label != MAIN_WINDOW_LABEL).then_some(window))
            .unwrap();
        // Before any asking.
        assert_eq!(
            answer(&second, "quick_message_shortcut_state", json!({})),
            Ok(json!({ "accelerator": null, "answer": "off" }))
        );

        // Text that is no shortcut is refused, and the windows read that it
        // was: the one that did not ask too.
        assert!(invoke(
            &main,
            "quick_message_shortcut_set",
            json!({ "accelerator": "Shift+KeyA" }),
        )
        .is_err());
        for page in [&main, &second] {
            assert_eq!(
                answer(page, "quick_message_shortcut_state", json!({})),
                Ok(json!({ "accelerator": "Shift+KeyA", "answer": "invalid" })),
                "{}",
                page.label()
            );
        }

        assert_eq!(
            answer(
                &second,
                "quick_message_shortcut_set",
                json!({ "accelerator": null })
            ),
            Ok(json!("off"))
        );
        assert_eq!(
            answer(&main, "quick_message_shortcut_state", json!({})),
            Ok(json!({ "accelerator": null, "answer": "off" }))
        );

        // The box and the windows that are not full windows read nothing.
        for page in [quick_box(&app), window(&app, "win-popout-desk-a")] {
            assert_eq!(
                invoke(&page, "quick_message_shortcut_state", json!({})),
                Err("\"full_window_required\"".to_owned()),
                "{}",
                page.label()
            );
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
    fn a_box_whose_focus_the_shortcut_just_took_counts_as_written_in_hidden_or_not() {
        assert_eq!(shows(true, true, false), Shown::Focused);
        assert_eq!(shows(true, false, false), Shown::Unfocused);
        assert_eq!(shows(false, false, false), Shown::Hidden);
        // X11 took the keyboard for the shortcut before telling of the press.
        assert_eq!(shows(true, false, true), Shown::Focused);
        // The page hid the box for that loss before the press was read: the
        // press closes it, and does not show it again.
        assert_eq!(shows(false, false, true), Shown::Focused);
        assert_eq!(pressed(shows(false, false, true), true), Press::Hide);
    }

    #[test]
    fn a_press_spends_the_focus_it_found_just_taken() {
        let state = QuickMessage::default();
        *lock(&state.blurred) = Some(Instant::now());
        // Only X11 takes the keyboard for the shortcut.
        assert_eq!(
            state.focus_just_taken(),
            cfg!(all(unix, not(target_os = "macos")))
        );
        // A second press right after finds the box the first one hid, and
        // shows it.
        assert!(!state.focus_just_taken());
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
    fn the_box_shows_the_apps_page_asking_for_the_box_and_for_no_room_when_opaque() {
        assert_eq!(
            page(Form::SeeThrough),
            WebviewUrl::App("index.html?quickMessage=1".into())
        );
        assert_eq!(
            page(Form::Opaque),
            WebviewUrl::App("index.html?quickMessage=1&opaque=1".into())
        );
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
        let see_through = WindowConfig {
            label: QUICK_MESSAGE_LABEL.into(),
            url: page(Form::SeeThrough),
            title: "Dure".into(),
            // The box's 616 points and the room for its shadow.
            width: 672.0,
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
            focus: cfg!(target_os = "linux"),
            drag_drop_enabled: false,
            accept_first_mouse: true,
            data_store_identifier: Some([7; 16]),
            data_directory: Some("configured-directory".into()),
            ..WindowConfig::default()
        };
        assert_eq!(
            window_config(&config, Form::SeeThrough).unwrap(),
            see_through
        );
        // With no compositor: the box alone, its page painted to the edge.
        assert_eq!(
            window_config(&config, Form::Opaque).unwrap(),
            WindowConfig {
                url: page(Form::Opaque),
                width: 616.0,
                height: FIRST_HEIGHT - 60.0,
                transparent: false,
                ..see_through.clone()
            }
        );

        config.app.windows.clear();
        let refused = window_config(&config, Form::SeeThrough).unwrap_err();
        assert!(
            refused.starts_with("quick_message_unavailable: "),
            "{refused}"
        );
    }

    fn app() -> MockApp {
        test_support::app(configure(tauri::test::mock_builder().invoke_handler(
            tauri::generate_handler![
                crate::full_window::open_desktop_window,
                quick_message_shortcut_set,
                quick_message_shortcut_state,
                quick_message_show,
                quick_message_hide,
                quick_message_resize,
                capture::quick_message_capture,
                capture::quick_message_capture_ask,
                capture::quick_message_capture_settings,
                capture::quick_message_capture_target,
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

    /// The system is asked for its permission, and a picture is taken, only
    /// from the box: where the person pressed for it.
    #[test]
    fn only_the_box_itself_asks_for_a_picture() {
        let app = app();
        let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
        let quick = quick_box(&app);
        for page in [&main, &window(&app, "win-popout-desk-a")] {
            for command in [
                "quick_message_capture_target",
                "quick_message_capture",
                "quick_message_capture_ask",
                "quick_message_capture_settings",
            ] {
                assert_eq!(
                    invoke(page, command, json!({})),
                    Err("\"quick_message_window_required\"".to_owned()),
                    "{command} from {}",
                    page.label()
                );
            }
        }
        // None is a command only full windows may call: the app's check of
        // those lets the box's own calls through.
        for command in [
            "quick_message_capture_target",
            "quick_message_capture",
            "quick_message_capture_ask",
            "quick_message_capture_settings",
        ] {
            assert!(
                !crate::full_window::FULL_WINDOW_COMMANDS.contains(&command),
                "{command}"
            );
        }
        // Where the system takes no picture the box hears so, and shows no
        // button. A test's window is none the system could take one under.
        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(
                answer(&quick, "quick_message_capture_target", json!({})),
                Ok(json!(null))
            );
            for command in [
                "quick_message_capture",
                "quick_message_capture_ask",
                "quick_message_capture_settings",
            ] {
                assert_eq!(
                    invoke(&quick, command, json!({})),
                    Err("\"unsupported_platform\"".to_owned()),
                    "{command}"
                );
            }
        }
        #[cfg(target_os = "macos")]
        let _ = quick;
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
            // It draws no menu and no tray, so it can replace neither the
            // app's menu, whose Quit is the durable one, nor the menu bar item.
            "plugin:menu|set_as_app_menu",
            "plugin:menu|new",
            "plugin:tray|new",
            "plugin:tray|remove_by_id",
            "plugin:tray|set_menu",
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
