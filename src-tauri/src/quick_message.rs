//! The quick message box (#3098): a small floating window that a system-wide
//! shortcut opens over whatever app is in front, in which the person writes to
//! an agent. A thin adapter: the page, and which shortcut to hold, are the
//! frontend's, and Rust keeps nothing on disk. Rust alone builds the box,
//! under [`QUICK_MESSAGE_LABEL`], and it is never a full window: it opens no
//! window and calls none of the full windows' commands.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, PoisonError};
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
use crate::full_window::OpenedWindows;

pub(crate) mod capture;
#[cfg(any(target_os = "macos", test))]
mod panel;
mod placement;
mod shortcut;

use placement::{fitted_height, spot};
use shortcut::{held_or_taken, let_go, shortcuts, this_session_holds_none, wanted, Wanted};

/// Told to the box each time it is shown or brought forward: its page then
/// asks a full window for fresh state.
const SHOWN_EVENT: &str = "quick-message:shown";
/// macOS, told to the box each time it hid. There its page cannot tell by
/// itself: it is told that it is not seen also while a window covers the
/// whole box, as the box's own file window does.
#[cfg(any(target_os = "macos", test))]
const HIDDEN_EVENT: &str = "quick-message:hidden";
/// macOS, told to the box with [`InBox`] each time the person comes into it
/// or leaves it: there the box's page asks this, not its window, who has the
/// keys ([`panel`]).
#[cfg(any(target_os = "macos", test))]
const IN_BOX_EVENT: &str = "quick-message:in-box";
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
    /// macOS: the box's window while it is a panel.
    #[cfg(all(target_os = "macos", not(test)))]
    panel: Mutex<Option<panel::Panel>>,
    /// macOS: the person left the box that is on screen. Says nothing of a
    /// hidden one.
    #[cfg(all(target_os = "macos", not(test)))]
    away: AtomicBool,
    /// macOS: who has the front, and who gets it back from the box.
    #[cfg(all(target_os = "macos", not(test)))]
    over: Mutex<panel::Front>,
    /// macOS: what tells where the person is has been started.
    #[cfg(all(target_os = "macos", not(test)))]
    watched: AtomicBool,
    /// macOS: state for in-flight `dictation_start` calls from the box so a
    /// microphone permission prompt is neither covered by nor dismisses it.
    #[cfg(all(target_os = "macos", not(test)))]
    dictation_panel: Mutex<DictationPanel>,
    /// Linux: the box was shown and has had no word of the focus since.
    #[cfg(all(target_os = "linux", not(test)))]
    comes_up: AtomicBool,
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

    /// The box has hidden. The other app that had the front last gets it back
    /// when the person was still in the box (`in_box`); one who went to
    /// another window stays there. macOS alone: there a window that hides can
    /// leave its own app in front, where the person's next keys would go to a
    /// Dure window. Windows and Linux give the front to the window below.
    fn hidden(&self, in_box: bool) {
        #[cfg(all(target_os = "macos", not(test)))]
        if in_box {
            let back = lock(&self.over).back();
            if let Some(app) = back {
                panel::come_forward(app);
            }
        }
        #[cfg(not(all(target_os = "macos", not(test))))]
        let _ = in_box;
    }

    /// Whether the person is in the box, which is on screen. Its window says
    /// so (`focused`), except on macOS, where a panel's own word on the keys
    /// is not to be relied on and what is seen of the person decides
    /// ([`panel`]). A leave deferred while a microphone permission prompt is
    /// pending still counts as in the box until the prompt settles.
    fn has_keys(&self, focused: impl FnOnce() -> bool) -> bool {
        #[cfg(all(target_os = "macos", not(test)))]
        {
            let _ = focused;
            !self.away.load(Ordering::SeqCst) || lock(&self.dictation_panel).has_deferred_leave()
        }
        #[cfg(not(all(target_os = "macos", not(test))))]
        focused()
    }

    /// macOS: the person is in the box or has left it; its page is told.
    #[cfg(all(target_os = "macos", not(test)))]
    fn person_is<R: Runtime>(&self, app: &AppHandle<R>, in_box: bool) {
        self.away.store(!in_box, Ordering::SeqCst);
        lock(&self.dictation_panel).clear_deferred();
        if let Err(error) = app.emit_to(QUICK_MESSAGE_LABEL, IN_BOX_EVENT, InBox { in_box }) {
            eprintln!("[quick-message] the box's page was not told where the person is: {error}");
        }
    }

    /// The box's window is about to be destroyed, or was. On macOS it gets
    /// its first class back, as it must before it leaves memory. Main thread
    /// only.
    fn plain(&self) {
        #[cfg(all(target_os = "macos", not(test)))]
        if let Some(panel) = lock(&self.panel).take() {
            panel.turn_back();
        }
    }
}

/// What the box's page is told with [`IN_BOX_EVENT`].
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct InBox {
    in_box: bool,
}

/// macOS: the person went somewhere else. A box on screen that they were in
/// is told so once, or deferred until a possible microphone permission prompt
/// settles.
#[cfg(all(target_os = "macos", not(test)))]
fn person_left<R: Runtime>(app: &AppHandle<R>) {
    let Some(state) = app.try_state::<QuickMessage>() else {
        return;
    };
    if state.away.load(Ordering::SeqCst) {
        return;
    }
    let on_screen =
        matches!(state.window(app), Ok(Some(quick)) if quick.is_visible().unwrap_or(false));
    if on_screen {
        if lock(&state.dictation_panel).on_person_left() {
            state.person_is(app, false);
        } else {
            state.away.store(true, Ordering::SeqCst);
        }
    }
}

/// macOS: `who`, if the system said, came to the front.
#[cfg(all(target_os = "macos", not(test)))]
fn came_to_the_front<R: Runtime>(app: &AppHandle<R>, who: Option<(panel::Owner, i32)>) {
    let Some(state) = app.try_state::<QuickMessage>() else {
        return;
    };
    let helper_came = matches!(who, Some((panel::Owner::Helper, _)));
    let came = who.map_or(panel::Came::Left, |(owner, pid)| {
        lock(&state.over).came(owner, pid)
    });
    match came {
        panel::Came::Left => person_left(app),
        panel::Came::Back => person_back(app),
        panel::Came::Stays if helper_came => {
            if state.has_keys(|| false) && lock(&state.dictation_panel).helper_came() {
                if let Ok(Some(quick)) = state.window(app) {
                    if quick.is_visible().unwrap_or(false) {
                        unfloat(&quick);
                    }
                }
            }
        }
        panel::Came::Stays => {}
    }
}

/// macOS: a helper of the system that took the front, such as the emoji
/// picker, gave it back. A person who has not left the box types on in it.
#[cfg(all(target_os = "macos", not(test)))]
fn person_back<R: Runtime>(app: &AppHandle<R>) {
    let Some(state) = app.try_state::<QuickMessage>() else {
        return;
    };
    if state.away.load(Ordering::SeqCst) {
        return;
    }
    if let Ok(Some(quick)) = state.window(app) {
        if quick.is_visible().unwrap_or(false) {
            // The app that got the front back may have come over a box that
            // had made room for the system's question. Keep it unfloated if a
            // microphone permission prompt is still pending.
            if !lock(&state.dictation_panel).defers_leave() {
                float(&quick);
            }
            if let Err(error) = panel::take_keys(&quick) {
                eprintln!("[quick-message] the box did not get the keys back: {error}");
            }
        }
    }
}

/// macOS: lets a question of the system's show in front of the box. The box
/// floats again once the question gives the front back, dictation finishes
/// opening, or the box next shows.
#[cfg(target_os = "macos")]
fn unfloat<R: Runtime>(quick: &WebviewWindow<R>) {
    if let Err(error) = quick.set_always_on_top(false) {
        eprintln!("[quick-message] the box may cover the system's question: {error}");
    }
}

/// macOS: the box is over every window again, after a question of the
/// system's that it made room for (`capture` or dictation permission).
#[cfg(all(target_os = "macos", not(test)))]
fn float<R: Runtime>(quick: &WebviewWindow<R>) {
    if let Err(error) = quick.set_always_on_top(true) {
        eprintln!("[quick-message] the box may be under other windows: {error}");
    }
}

/// What macOS should do on the box once `dictation_start` settles.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct DictationOpenAction {
    float: bool,
    take_keys: bool,
    clear_away: bool,
    emit_deferred_leave: bool,
}

/// The active `dictation_start` turn for the box's current showing on macOS.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy)]
struct ActiveOpening {
    id: u64,
    may_prompt: bool,
    prompt_seen: bool,
    unfloated: bool,
    deferred_leave: bool,
}

/// macOS: single owner of Quick Message panel state while `dictation_start`
/// is opening, so a system microphone permission prompt is neither covered by
/// nor able to dismiss the box before the person answers, while normal
/// post-permission opens remain immediately dismissible. Keyed by monotonic
/// turn token so a superseded or hidden turn can never clobber a newer one.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Default)]
struct DictationPanel {
    next_id: u64,
    active: Option<ActiveOpening>,
}

#[cfg(any(target_os = "macos", test))]
impl DictationPanel {
    /// Starts tracking a new opening turn and returns `(id, should_unfloat)`.
    /// Replaces any earlier still-unwinding turn for this showing, carrying
    /// forward its prompt, unfloat, and deferred-leave state.
    fn begin(&mut self, may_prompt: bool) -> (u64, bool) {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = self.next_id;
        let prev = self.active;
        let active = ActiveOpening {
            id,
            may_prompt: may_prompt || prev.is_some_and(|p| p.may_prompt),
            prompt_seen: prev.is_some_and(|p| p.prompt_seen),
            unfloated: may_prompt || prev.is_some_and(|p| p.unfloated),
            deferred_leave: prev.is_some_and(|p| p.deferred_leave),
        };
        self.active = Some(active);
        (id, active.unfloated)
    }

    fn defers_leave(&self) -> bool {
        self.active.is_some_and(|a| a.may_prompt || a.prompt_seen)
    }

    fn has_deferred_leave(&self) -> bool {
        self.active.is_some_and(|a| a.deferred_leave)
    }

    /// A system or own helper came to the front while dictation is opening
    /// (catches prompts even after `tccutil reset Microphone` mid-run).
    fn helper_came(&mut self) -> bool {
        let Some(active) = self.active.as_mut() else {
            return false;
        };
        active.prompt_seen = true;
        active.unfloated = true;
        true
    }

    /// Records a `person_left` event. Returns true to emit `in-box(false)` now,
    /// or false when deferred until the permission prompt settles.
    fn on_person_left(&mut self) -> bool {
        if let Some(active) = self.active.as_mut() {
            if active.may_prompt || active.prompt_seen {
                active.deferred_leave = true;
                return false;
            }
        }
        true
    }

    fn clear_deferred(&mut self) {
        if let Some(active) = self.active.as_mut() {
            active.deferred_leave = false;
        }
    }

    /// Invalidates the active opening when the box hides (`off_screen`), so a
    /// stale unwinding turn can never affect a subsequent showing.
    fn reset(&mut self) {
        self.active = None;
    }

    /// Finishes the turn identified by `id`. Stale turns (superseded by a
    /// newer `begin` or invalidated by `reset`) are no-ops. `answered` is true
    /// when `dictation_start` settled after the permission check (`Ok(())`,
    /// `MicrophoneNotAllowed`, or `MicrophoneMissing`), rather than a cancel,
    /// timeout, or other failure.
    fn finish(
        &mut self,
        id: u64,
        visible: bool,
        away: bool,
        answered: bool,
    ) -> DictationOpenAction {
        let Some(active) = self.active else {
            return DictationOpenAction::default();
        };
        if active.id != id {
            return DictationOpenAction::default();
        }
        self.active = None;
        if !visible {
            return DictationOpenAction::default();
        }
        if away {
            if answered && active.deferred_leave {
                return DictationOpenAction {
                    float: active.unfloated,
                    take_keys: true,
                    clear_away: true,
                    emit_deferred_leave: false,
                };
            }
            return DictationOpenAction {
                emit_deferred_leave: active.deferred_leave,
                ..DictationOpenAction::default()
            };
        }
        DictationOpenAction {
            float: active.unfloated,
            take_keys: active.unfloated,
            clear_away: false,
            emit_deferred_leave: false,
        }
    }
}

/// Guard held while `dictation_start` is opening from the quick message box.
/// On macOS it makes room for a possible microphone permission dialog before
/// opening, defers `in-box(false)` while that prompt is pending, and restores
/// floating, non-activating panel keys, and `away` when finished.
pub(crate) struct DictationOpening<R: Runtime> {
    #[cfg(all(target_os = "macos", not(test)))]
    state: Option<(AppHandle<R>, u64)>,
    #[cfg(not(all(target_os = "macos", not(test))))]
    _runtime: std::marker::PhantomData<fn() -> R>,
}

/// Marks dictation as opening from the box. When `may_prompt` is true on
/// macOS, drops `always_on_top` so the system microphone permission alert is
/// not hidden behind the floating panel. Skips registration if `stop` is
/// already stopped or the box is no longer visible.
pub(crate) fn dictation_opening<R: Runtime>(
    app: &AppHandle<R>,
    may_prompt: bool,
    stop: Arc<dure_dictation::Stop>,
) -> DictationOpening<R> {
    #[cfg(all(target_os = "macos", not(test)))]
    {
        let handle = app.clone();
        let entered = on_main(app, move || {
            if stop.stopped() {
                return None;
            }
            let state = handle.try_state::<QuickMessage>()?;
            let Ok(Some(quick)) = state.window(&handle) else {
                return None;
            };
            if !quick.is_visible().unwrap_or(false) {
                return None;
            }
            let (id, should_unfloat) = lock(&state.dictation_panel).begin(may_prompt);
            if should_unfloat {
                unfloat(&quick);
            }
            Some(id)
        });
        match entered {
            Ok(Some(id)) => DictationOpening {
                state: Some((app.clone(), id)),
            },
            Ok(None) => DictationOpening { state: None },
            Err(error) => {
                eprintln!("[quick-message] the box may cover the system's question: {error}");
                DictationOpening { state: None }
            }
        }
    }
    #[cfg(not(all(target_os = "macos", not(test))))]
    {
        let _ = (app, may_prompt, stop);
        DictationOpening {
            _runtime: std::marker::PhantomData,
        }
    }
}

impl<R: Runtime> DictationOpening<R> {
    /// Ends the opening phase before `dictation_start` replies to the page.
    /// Runs synchronously on the macOS main thread so floating, panel keys,
    /// and any deferred leave settle in strict main-thread order.
    pub(crate) fn finish(self, answered: bool) {
        #[cfg(all(target_os = "macos", not(test)))]
        {
            let mut this = self;
            if let Some((app, id)) = this.state.take() {
                let handle = app.clone();
                if let Err(error) = on_main(&app, move || {
                    finish_dictation_opening(&handle, id, answered);
                }) {
                    eprintln!("[quick-message] the box stayed unfloated after dictation: {error}");
                }
            }
        }
        #[cfg(not(all(target_os = "macos", not(test))))]
        {
            let _ = (self, answered);
        }
    }
}

#[cfg(all(target_os = "macos", not(test)))]
impl<R: Runtime> Drop for DictationOpening<R> {
    fn drop(&mut self) {
        if let Some((app, id)) = self.state.take() {
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                finish_dictation_opening(&handle, id, false);
            });
        }
    }
}

#[cfg(all(target_os = "macos", not(test)))]
fn finish_dictation_opening<R: Runtime>(app: &AppHandle<R>, id: u64, answered: bool) {
    let Some(state) = app.try_state::<QuickMessage>() else {
        return;
    };
    let visible = matches!(
        state.window(app),
        Ok(Some(quick)) if quick.is_visible().unwrap_or(false)
    );
    let away = state.away.load(Ordering::SeqCst);
    let action = lock(&state.dictation_panel).finish(id, visible, away, answered);
    if action.clear_away {
        state.away.store(false, Ordering::SeqCst);
    }
    if action.float || action.take_keys {
        if let Ok(Some(quick)) = state.window(app) {
            if action.float {
                float(&quick);
            }
            if action.take_keys {
                if let Err(error) = panel::take_keys(&quick) {
                    eprintln!("[quick-message] the box did not get the keys back: {error}");
                }
            }
        }
    }
    if action.emit_deferred_leave {
        state.person_is(app, false);
    }
}

/// macOS: a key or a press reached `window`, one of the app's own. In the
/// box they had left, the person is back in it; a press on another of the
/// app's own windows leaves the box immediately (never a system prompt).
#[cfg(all(target_os = "macos", not(test)))]
fn person_touched<R: Runtime>(app: &AppHandle<R>, window: *mut std::ffi::c_void, pressed: bool) {
    let Some(state) = app.try_state::<QuickMessage>() else {
        return;
    };
    if window.is_null() {
        return;
    }
    let Ok(Some(quick)) = state.window(app) else {
        return;
    };
    if !quick.is_visible().unwrap_or(false) {
        return;
    }
    if quick.ns_window().is_ok_and(|own| own == window) {
        if state.away.load(Ordering::SeqCst) {
            if !lock(&state.dictation_panel).defers_leave() {
                float(&quick);
            }
            state.person_is(app, true);
        }
        return;
    }
    if pressed && state.has_keys(|| false) {
        let other_window = app.webview_windows().into_iter().any(|(label, other)| {
            label != QUICK_MESSAGE_LABEL && other.ns_window().is_ok_and(|own| own == window)
        });
        if other_window {
            state.person_is(app, false);
        }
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
    let place = shown(&state, quick.as_ref(), false) == Shown::Hidden;
    show(app, &state, quick, place)
}

/// Hides the box; it is never destroyed here. The box itself or a full window
/// may ask. `handed_over`: the app's own window came forward for the person,
/// and keeps the front.
#[tauri::command]
pub(crate) fn quick_message_hide<R: Runtime>(
    window: WebviewWindow<R>,
    handed_over: Option<bool>,
) -> Result<(), String> {
    if !is_box(window.as_ref()) {
        full_window_caller(&window)?;
    }
    let app = window.app_handle();
    let state = app.state::<QuickMessage>();
    let handed_over = handed_over.unwrap_or(false);
    #[cfg(all(target_os = "macos", not(test)))]
    if handed_over && !is_box(window.as_ref()) {
        show_hidden_app(&window)?;
    }
    match state.window(app)? {
        Some(quick) => hide(&state, &quick, handed_over),
        None => Ok(()),
    }
}

/// macOS: shows the app if Command+H hid it, with `window` in front. The box
/// shows without the app, and a window of a hidden app that is asked to come
/// forward stays hidden.
#[cfg(all(target_os = "macos", not(test)))]
fn show_hidden_app<R: Runtime>(window: &WebviewWindow<R>) -> Result<(), String> {
    let app = window.app_handle();
    if on_main(app, panel::app_is_hidden)? {
        app.show().map_err(unavailable)?;
        window.set_focus().map_err(unavailable)?;
    }
    Ok(())
}

/// Whether the person is in the box or has left it; `None` while it is not on
/// screen. Its page asks once as it starts to listen for [`IN_BOX_EVENT`]: a
/// box shown as it is built is told before its page can hear. Only the box
/// may ask.
#[tauri::command]
pub(crate) fn quick_message_in_box<R: Runtime>(
    window: WebviewWindow<R>,
) -> Result<Option<bool>, String> {
    if !is_box(window.as_ref()) {
        return Err("quick_message_window_required".to_owned());
    }
    let state = window.app_handle().state::<QuickMessage>();
    let on_screen = window.is_visible().unwrap_or(false);
    Ok(on_screen.then(|| state.has_keys(|| window.is_focused().unwrap_or(false))))
}

/// Hides the box, and gives the front back to the other app that had it last
/// if the person was still in the box and was not `handed_over` to the app's
/// own window.
fn hide<R: Runtime>(
    state: &QuickMessage,
    quick: &WebviewWindow<R>,
    handed_over: bool,
) -> Result<(), String> {
    let in_box = !handed_over
        && quick.is_visible().unwrap_or(false)
        && state.has_keys(|| quick.is_focused().unwrap_or(false));
    off_screen(quick)?;
    state.hidden(in_box);
    Ok(())
}

/// Takes the box off the screen. macOS: a file window open on it goes first,
/// or its page would wait for files behind a box nobody sees, and the page is
/// told that the box hid.
fn off_screen<R: Runtime>(quick: &WebviewWindow<R>) -> Result<(), String> {
    #[cfg(all(target_os = "macos", not(test)))]
    {
        let shown = quick.clone();
        on_main(quick.app_handle(), move || panel::close_files(&shown))??;
    }
    quick.hide().map_err(unavailable)?;
    // Nobody sees its microphone button any more.
    crate::dictation::end_recording_of(quick.app_handle(), quick.label());
    #[cfg(all(target_os = "macos", not(test)))]
    {
        let shown = quick.clone();
        let handle = quick.app_handle().clone();
        let _ = on_main(quick.app_handle(), move || {
            if shown.is_visible().unwrap_or(false) {
                return;
            }
            if let Some(state) = handle.try_state::<QuickMessage>() {
                lock(&state.dictation_panel).reset();
            }
        });
    }
    #[cfg(all(target_os = "macos", not(test)))]
    if let Err(error) = quick
        .app_handle()
        .emit_to(QUICK_MESSAGE_LABEL, HIDDEN_EVENT, ())
    {
        eprintln!("[quick-message] the box's page was not told it hid: {error}");
    }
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
/// follows it.
///
/// The window itself asks for that size too: without its own size request, a
/// late `ConfigureNotify` of the old height from the window manager as the box
/// shows again (seen under KWin on X11) makes GTK write the old height back
/// into `WM_NORMAL_HINTS` and grow the window back to it. Main thread only.
#[cfg(all(target_os = "linux", not(test)))]
fn gtk_size<R: Runtime>(window: &WebviewWindow<R>, width: f64, height: f64) -> Result<(), String> {
    use gtk::prelude::{GtkWindowExt, WidgetExt};
    let (width, height) = (width.round() as i32, height.round() as i32);
    window
        .default_vbox()
        .map_err(unavailable)?
        .set_size_request(width, height);
    let gtk = window.gtk_window().map_err(unavailable)?;
    gtk.set_size_request(width, height);
    gtk.set_default_size(width, height);
    gtk.resize(width, height);
    Ok(())
}

/// Linux: the box has a window of the system's, also before it first shows.
#[cfg(all(target_os = "linux", not(test)))]
fn realized<R: Runtime>(app: &AppHandle<R>, quick: &WebviewWindow<R>) -> Result<(), String> {
    use gtk::prelude::WidgetExt;
    let quick = quick.clone();
    on_main(app, move || {
        if let Ok(gtk) = quick.gtk_window() {
            gtk.realize();
        }
    })
}

/// Linux under X11: the person asks for the box now. A window comes with the
/// time of the last key or press in the app's own windows, and the shortcut
/// is not one of them: another program's window the person has worked in since
/// is newer then, and most window managers leave such a box without the keys.
/// What the person types for it would go to the other program.
#[cfg(all(target_os = "linux", not(test)))]
fn asked_for_now<R: Runtime>(app: &AppHandle<R>, quick: &WebviewWindow<R>) -> Result<(), String> {
    use gtk::prelude::{Cast, WidgetExt};
    let quick = quick.clone();
    on_main(app, move || {
        let Ok(gtk) = quick.gtk_window() else {
            return;
        };
        gtk.realize();
        let own = gtk.window().map(|own| own.downcast::<gdkx11::X11Window>());
        if let Some(Ok(own)) = own {
            own.set_user_time(gdkx11::functions::x11_get_server_time(&own));
        }
    })
}

/// Linux under X11: GNOME's window manager puts a window that would come under
/// one that stays on top, such as a terminal that drops down, below it, and
/// only then gives it the keys: the person would type into a box they do not
/// see. With the keys, the box may come up. Main thread only.
#[cfg(all(target_os = "linux", not(test)))]
fn raise<R: Runtime>(window: &tauri::Window<R>) {
    use gtk::prelude::WidgetExt;
    match window.gtk_window() {
        Ok(gtk) => {
            if let Some(own) = gtk.window() {
                own.raise();
            }
        }
        Err(error) => eprintln!("[quick-message] the box may be under other windows: {error}"),
    }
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
    // Linux: only the first word of the focus after a show. The box hears of
    // it again as Alt+Tab ends, and Xfce's window manager answers a raise with
    // the keys, which are then the chosen window's.
    #[cfg(all(target_os = "linux", not(test)))]
    if let (true, WindowEvent::Focused(focused)) = (quick, event) {
        if state.comes_up.swap(false, Ordering::SeqCst) && *focused {
            raise(window);
        }
    }
    match event {
        WindowEvent::CloseRequested { api, .. } if quick && state.built.load(Ordering::SeqCst) => {
            if !alone(app.webview_windows().keys().map(String::as_str)) {
                api.prevent_close();
                // Quitting asks this of a box that is hidden too, and then no
                // other app may come in front of the windows that close.
                let hidden = state
                    .window(app)
                    .and_then(|quick| quick.map_or(Ok(()), |quick| hide(&state, &quick, false)));
                if let Err(error) = hidden {
                    eprintln!("[quick-message] hiding the box failed: {error}");
                }
            } else {
                state.plain();
            }
        }
        // macOS: the keys came to the box, or to another of the app's
        // windows while the box is on screen. When a helper is dismissing and
        // returning activation to this app, AppKit briefly focuses the main
        // window before `NSWorkspaceDidActivateApplicationNotification` runs
        // `person_back`; an actual click on that window still leaves via
        // `person_touched`.
        #[cfg(all(target_os = "macos", not(test)))]
        WindowEvent::Focused(true) if quick => state.person_is(app, true),
        #[cfg(all(target_os = "macos", not(test)))]
        WindowEvent::Focused(true) => {
            if !lock(&state.over).helper_over_own() {
                person_left(app);
            }
        }
        // A box that hides loses the focus too; only one still on screen
        // lost it to something else.
        WindowEvent::Focused(false) if quick && window.is_visible().unwrap_or(false) => {
            *lock(&state.blurred) = Some(Instant::now());
        }
        WindowEvent::Destroyed if quick => {
            state.built.store(false, Ordering::SeqCst);
            // Whatever destroyed it: on macOS a closed panel stays in memory
            // until it is a window again.
            state.plain();
        }
        WindowEvent::Destroyed if alone(app.webview_windows().keys().map(String::as_str)) => {
            if let Some(quick) = app.get_webview_window(QUICK_MESSAGE_LABEL) {
                state.plain();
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
    #[cfg(all(target_os = "macos", not(test)))]
    become_panel(app, &window);
    // The app's last other window may have closed while the box was being
    // built, before the box counted as a window: it would keep the app open
    // with nothing on screen.
    if alone(app.webview_windows().keys().map(String::as_str)) {
        #[cfg(all(target_os = "macos", not(test)))]
        plain_on_main(app);
        if let Err(error) = window.destroy() {
            eprintln!("[quick-message] the box outlived the app's windows: {error}");
        }
        return Err(unavailable("the app's windows closed"));
    }
    Ok(window)
}

/// macOS: makes the box that was just built a panel, and starts telling it
/// where the person is. A box that could not be made one stays a window,
/// which brings the app to the front when it shows, as it did before.
#[cfg(all(target_os = "macos", not(test)))]
fn become_panel<R: Runtime>(app: &AppHandle<R>, window: &WebviewWindow<R>) {
    let (handle, built) = (app.clone(), window.clone());
    let turned = on_main(app, move || {
        let state = handle.state::<QuickMessage>();
        if !state.watched.swap(true, Ordering::SeqCst) {
            panel::watch(&handle);
            let front = panel::in_front_now();
            if let Some((owner, pid)) = front {
                lock(&state.over).came(owner, pid);
            }
        }
        if let Err(error) = panel::open_files_on(&built) {
            eprintln!("[quick-message] the box's file window opens apart from it: {error}");
        }
        panel::turn(&built).map(|panel| *lock(&state.panel) = Some(panel))
    });
    if let Err(error) = turned.and_then(|turned| turned) {
        eprintln!("[quick-message] the box stays a window: {error}");
    }
}

/// macOS: the box's window gets its first class back, from any thread.
#[cfg(all(target_os = "macos", not(test)))]
fn plain_on_main<R: Runtime>(app: &AppHandle<R>) {
    let handle = app.clone();
    if let Err(error) = on_main(app, move || handle.state::<QuickMessage>().plain()) {
        eprintln!("[quick-message] the box keeps a panel's class: {error}");
    }
}

/// Runs `work` on the main thread and waits for what it answers.
fn on_main<R: Runtime, T: Send + 'static>(
    app: &AppHandle<R>,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let (done, finished) = mpsc::channel();
    app.run_on_main_thread(move || {
        let _ = done.send(work());
    })
    .map_err(unavailable)?;
    finished.recv().map_err(unavailable)
}

/// Without a shortcut, a hidden box only holds memory: it goes, unless it
/// shows now.
fn put_away<R: Runtime>(app: &AppHandle<R>, state: &QuickMessage) {
    match state.window(app) {
        Ok(Some(quick)) if !quick.is_visible().unwrap_or(true) => {
            #[cfg(all(target_os = "macos", not(test)))]
            plain_on_main(app);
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
fn shown<R: Runtime>(
    state: &QuickMessage,
    window: Option<&WebviewWindow<R>>,
    focus_just_taken: bool,
) -> Shown {
    window.map_or(Shown::Hidden, |window| {
        shows(
            window.is_visible().unwrap_or(false),
            state.has_keys(|| window.is_focused().unwrap_or(false)),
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
        .try_state::<OpenedWindows>()
        .is_some_and(|windows| windows.any_open().is_some());
    match pressed(
        shown(&state, quick.as_ref(), state.focus_just_taken()),
        full_window_open,
    ) {
        Press::Hide => quick.map_or(Ok(()), |quick| hide(&state, &quick, false)),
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
    let handle = app.clone();
    on_main(app, move || crate::full_window::reopen_main(&handle))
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
    #[cfg(all(target_os = "macos", not(test)))]
    note_front(app, place)?;
    // A box never shown has no window of the system's before this, and the
    // window in front is noted from it.
    #[cfg(all(target_os = "linux", not(test)))]
    realized(app, &quick)?;
    #[cfg(all(any(windows, target_os = "linux"), not(test)))]
    capture::note_front(&quick);
    let target = if place {
        let width = lock(&state.form).width();
        spot(app, width)
    } else {
        None
    };
    if let Some(spot) = target {
        if let Err(error) = quick.set_position(spot) {
            eprintln!("[quick-message] the box shows where it was: {error}");
        }
    }
    // Linux: the window manager forgets the workspaces of a window that
    // hides, so the box, made sticky once when built, would show again on
    // one workspace only.
    #[cfg(target_os = "linux")]
    if let Err(error) = quick.set_visible_on_all_workspaces(true) {
        eprintln!("[quick-message] the box shows on one workspace: {error}");
    }
    #[cfg(all(target_os = "macos", not(test)))]
    {
        let should_float = if !quick.is_visible().unwrap_or(false) {
            lock(&state.dictation_panel).reset();
            true
        } else {
            !lock(&state.dictation_panel).defers_leave()
        };
        if should_float {
            float(&quick);
        }
    }
    // Last before it shows: what the person types elsewhere meanwhile is newer.
    #[cfg(all(target_os = "linux", not(test)))]
    if let Err(error) = asked_for_now(app, &quick) {
        eprintln!("[quick-message] the box may show without the keys: {error}");
    }
    #[cfg(all(target_os = "linux", not(test)))]
    state.comes_up.store(true, Ordering::SeqCst);
    quick.show().map_err(unavailable)?;
    #[cfg(windows)]
    if let Some(tauri::Position::Physical(expected)) = target {
        settle_position(app, &quick, expected);
    }
    // macOS: a panel takes the keys as it shows, and the app stays where it
    // is. Bringing the app to the front would take the person off another
    // app's full screen.
    #[cfg(all(target_os = "macos", not(test)))]
    let takes_keys_itself = lock(&state.panel).is_some();
    #[cfg(not(all(target_os = "macos", not(test))))]
    let takes_keys_itself = false;
    if !takes_keys_itself {
        if let Err(error) = quick.set_focus() {
            eprintln!("[quick-message] the box shows unfocused: {error}");
        }
    }
    #[cfg(all(target_os = "macos", not(test)))]
    {
        tell_where_seen(app, state, &quick)
    }
    #[cfg(not(all(target_os = "macos", not(test))))]
    {
        tell_shown(app);
        Ok(())
    }
}

/// Windows: after a display disconnects and comes back, showing the hidden
/// box can leave it where Windows moved it while its display was gone
/// instead of at the target spot set before `show`. Once shown, check its
/// outer position and move it again if it drifted.
#[cfg(windows)]
fn settle_position<R: Runtime>(
    app: &AppHandle<R>,
    quick: &WebviewWindow<R>,
    expected: tauri::PhysicalPosition<i32>,
) {
    let read = || -> Result<tauri::PhysicalPosition<i32>, String> {
        // Wait for the prior Show or SetPosition on the main thread so any
        // messages it posted to the queue run before `outer_position` reads.
        on_main(app, || ())?;
        quick.outer_position().map_err(unavailable)
    };
    let place = |spot: tauri::PhysicalPosition<i32>| -> Result<(), String> {
        quick.set_position(spot).map_err(unavailable)
    };
    if let Err(error) = placement::settle(expected, read, place) {
        eprintln!("[quick-message] the box shows where it was: {error}");
    }
}

/// Tells the box's page that the box shows.
fn tell_shown<R: Runtime>(app: &AppHandle<R>) {
    if let Err(error) = app.emit_to(QUICK_MESSAGE_LABEL, SHOWN_EVENT, ShownPayload {}) {
        eprintln!("[quick-message] the box's page was not told it shows: {error}");
    }
}

/// macOS: notes who has the front, as the box, `hidden` or left on screen, is
/// about to show over it. A box the person is in keeps the app it came over.
#[cfg(all(target_os = "macos", not(test)))]
fn note_front<R: Runtime>(app: &AppHandle<R>, hidden: bool) -> Result<(), String> {
    let handle = app.clone();
    on_main(app, move || {
        let state = handle.state::<QuickMessage>();
        let front = panel::in_front_now();
        let mut over = lock(&state.over);
        if let Some((owner, pid)) = front {
            over.came(owner, pid);
        }
        if hidden || state.away.load(Ordering::SeqCst) {
            over.box_shows();
        }
    })
}

/// macOS: tells the page of a box that has just shown on the desktop the
/// person is looking at that it shows and that they are in it. One that is
/// not there hides again and gives back the keys it took: nobody types into a
/// box they cannot see.
#[cfg(all(target_os = "macos", not(test)))]
fn tell_where_seen<R: Runtime>(
    app: &AppHandle<R>,
    state: &QuickMessage,
    quick: &WebviewWindow<R>,
) -> Result<(), String> {
    let (handle, shown) = (app.clone(), quick.clone());
    let seen = on_main(app, move || {
        let state = handle.state::<QuickMessage>();
        let seen = panel::on_the_desktop_in_front(&shown).unwrap_or_else(|error| {
            eprintln!("[quick-message] the box's desktop is not known: {error}");
            true
        });
        // Told within this turn of the main thread, which is where a leave
        // is seen: one that follows at once is told after, not before.
        if seen {
            state.person_is(&handle, true);
            tell_shown(&handle);
        }
        seen
    })?;
    if !seen {
        eprintln!("[quick-message] the box is not on the desktop in front: it hides again");
        off_screen(quick)?;
        state.hidden(true);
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
    fn the_page_reads_where_the_person_is_by_these_names() {
        assert_eq!(HIDDEN_EVENT, "quick-message:hidden");
        assert_eq!(IN_BOX_EVENT, "quick-message:in-box");
        assert_eq!(
            serde_json::to_value(InBox { in_box: true }).unwrap(),
            json!({ "inBox": true })
        );
        assert_eq!(
            serde_json::to_value(InBox { in_box: false }).unwrap(),
            json!({ "inBox": false })
        );
    }

    #[test]
    fn dictation_panel_defers_leaves_only_for_a_possible_or_observed_permission_prompt() {
        let none = DictationOpenAction::default();

        // First press (may_prompt = true): unfloats, defers a prompt-induced leave,
        // and on Allow/Don't Allow re-floats, reclaims keys, and clears away without
        // ever having emitted `in-box(false)` to the page.
        let mut panel = DictationPanel::default();
        let (t1, unfloat) = panel.begin(true);
        assert!(unfloat);
        assert!(panel.defers_leave());
        assert!(!panel.has_deferred_leave());
        assert!(!panel.on_person_left());
        assert!(panel.has_deferred_leave());
        assert_eq!(
            panel.finish(t1, true, true, true),
            DictationOpenAction {
                float: true,
                take_keys: true,
                clear_away: true,
                emit_deferred_leave: false,
            }
        );
        assert!(!panel.defers_leave());
        assert!(!panel.has_deferred_leave());

        // First press, person walked away and opening timed out / cancelled (answered = false):
        // does not float or steal keys, and delivers the deferred `in-box(false)`.
        let mut panel = DictationPanel::default();
        let (t1, unfloat) = panel.begin(true);
        assert!(unfloat);
        assert!(!panel.on_person_left());
        assert_eq!(
            panel.finish(t1, true, true, false),
            DictationOpenAction {
                float: false,
                take_keys: false,
                clear_away: false,
                emit_deferred_leave: true,
            }
        );

        // First press where the person explicitly clicked another Dure window
        // (`person_is(false)` already emitted `in-box(false)` and cleared deferred_leave):
        // even when `dictation_start` settles with `answered = true`, finish must NOT
        // reclaim keys, re-float, clear `away`, or emit again.
        let mut panel = DictationPanel::default();
        let (t1, unfloat) = panel.begin(true);
        assert!(unfloat);
        assert!(!panel.on_person_left());
        panel.clear_deferred();
        assert_eq!(panel.finish(t1, true, true, true), none);

        // Explicit click on another Dure window before any `person_left` fired:
        // `away = true, deferred_leave = false`; settling with `answered = true` is a no-op.
        let mut panel = DictationPanel::default();
        let (t1, unfloat) = panel.begin(true);
        assert!(unfloat);
        assert_eq!(panel.finish(t1, true, true, true), none);

        // Subsequent press (may_prompt = false, no helper): never unfloats, emits
        // `in-box(false)` immediately if the person leaves, and never steals keys back.
        let mut panel = DictationPanel::default();
        let (t1, unfloat) = panel.begin(false);
        assert!(!unfloat);
        assert!(!panel.defers_leave());
        assert!(panel.on_person_left());
        assert_eq!(panel.finish(t1, true, true, true), none);

        // Subsequent press where a helper actually activates (e.g. `tccutil reset` mid-run):
        // unfloats, defers leaves, and reclaims keys once answered.
        let mut panel = DictationPanel::default();
        let (t1, unfloat) = panel.begin(false);
        assert!(!unfloat);
        assert!(panel.helper_came());
        assert!(panel.defers_leave());
        assert!(!panel.on_person_left());
        assert_eq!(
            panel.finish(t1, true, true, true),
            DictationOpenAction {
                float: true,
                take_keys: true,
                clear_away: true,
                emit_deferred_leave: false,
            }
        );

        // Overlapping cancelled Turn 1 unwinding AFTER Turn 2 already finished:
        // Turn 2 owns restoration and stale Turn 1's finish is a no-op (never closes Turn 2).
        let mut panel = DictationPanel::default();
        let (t1, _) = panel.begin(true);
        let (t2, unfloat2) = panel.begin(false);
        assert!(unfloat2);
        assert!(!panel.on_person_left());
        assert_eq!(
            panel.finish(t2, true, true, true),
            DictationOpenAction {
                float: true,
                take_keys: true,
                clear_away: true,
                emit_deferred_leave: false,
            }
        );
        assert_eq!(panel.finish(t1, true, true, false), none);

        // Overlapping cancelled Turn 1 unwinding BEFORE Turn 2 finishes:
        // Turn 1's finish is a no-op; Turn 2 keeps deferred state and restores on finish.
        let mut panel = DictationPanel::default();
        let (t1, _) = panel.begin(true);
        let (t2, _) = panel.begin(true);
        assert!(!panel.on_person_left());
        assert_eq!(panel.finish(t1, true, false, false), none);
        assert!(panel.defers_leave());
        assert_eq!(
            panel.finish(t2, true, true, true),
            DictationOpenAction {
                float: true,
                take_keys: true,
                clear_away: true,
                emit_deferred_leave: false,
            }
        );

        // Hide (`reset`) + immediate re-show while old turn is still unwinding:
        // new showing does not inherit stale hold, and old turn's finish is a no-op.
        let mut panel = DictationPanel::default();
        let (t1, _) = panel.begin(true);
        assert!(!panel.on_person_left());
        panel.reset();
        assert!(!panel.defers_leave());
        assert!(!panel.has_deferred_leave());
        assert!(panel.on_person_left());
        assert_eq!(panel.finish(t1, true, true, true), none);

        // Regaining focus clears deferred leave without unfloating over the active prompt.
        let mut panel = DictationPanel::default();
        let (t1, _) = panel.begin(true);
        assert!(!panel.on_person_left());
        assert!(panel.has_deferred_leave());
        panel.clear_deferred();
        assert!(!panel.has_deferred_leave());
        assert!(panel.defers_leave());
        assert_eq!(
            panel.finish(t1, true, false, true),
            DictationOpenAction {
                float: true,
                take_keys: true,
                clear_away: false,
                emit_deferred_leave: false,
            }
        );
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
                quick_message_in_box,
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
        assert!(create_window(&main, "win-9-9").is_err());
        let mut others = vec![window(&app, "win-9-9"), quick_box(&app)];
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
    fn only_the_box_itself_asks_where_the_person_is() {
        let app = app();
        let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
        let quick = quick_box(&app);
        for page in [&main, &window(&app, "win-popout-desk-a")] {
            assert_eq!(
                invoke(page, "quick_message_in_box", json!({})),
                Err("\"quick_message_window_required\"".to_owned()),
                "{}",
                page.label()
            );
        }
        // A test's window is on screen and never has the focus.
        assert_eq!(
            answer(&quick, "quick_message_in_box", json!({})),
            Ok(json!(false))
        );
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
        // button. Where it takes one, the box is let through to that, and
        // stops there: a test's window is none of the display's.
        #[cfg(target_os = "linux")]
        {
            let none = shortcut::this_session_holds_none();
            let stops = "\"window_handle_failed: no X11 window\"".to_owned();
            assert_eq!(
                answer(&quick, "quick_message_capture_target", json!({})),
                if none {
                    Ok(json!(null))
                } else {
                    Err(stops.clone())
                }
            );
            assert_eq!(
                invoke(&quick, "quick_message_capture", json!({})),
                Err(if none {
                    "\"screencapture_failed\"".to_owned()
                } else {
                    stops
                })
            );
        }
        // macOS alone has a permission to ask for.
        #[cfg(not(target_os = "macos"))]
        for command in [
            "quick_message_capture_ask",
            "quick_message_capture_settings",
        ] {
            assert_eq!(
                invoke(&quick, command, json!({})),
                Err("\"unsupported_platform\"".to_owned()),
                "{command}"
            );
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
        let windows = app.state::<OpenedWindows>();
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

    /// No window may create `quick-message` from JS, and even an unrecorded
    /// window under that label is not taken for the box.
    #[test]
    fn a_window_a_page_names_quick_message_is_not_the_box() {
        let app = app();
        let main = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();
        let refused = create_window(&main, QUICK_MESSAGE_LABEL).unwrap_err();
        assert!(refused.contains("not allowed"), "{refused}");
        let named = window(&app, QUICK_MESSAGE_LABEL);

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
