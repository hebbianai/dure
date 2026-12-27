use std::time::{Duration, Instant};

use tauri::{Emitter, Manager};

#[cfg(any(target_os = "macos", test))]
#[path = "quit_confirmation.rs"]
mod quit_confirmation;

#[cfg(target_os = "macos")]
#[path = "quit_request.rs"]
pub(crate) mod quit_request;

/// The label of the quick message box, which `quick_message.rs` builds. It
/// is named here because the Quit prompt never hangs on that window and the
/// Dock does not count it as the app's window, and because this file names
/// no other module of the app: the quit-confirmation example builds it on
/// its own.
pub(crate) const QUICK_MESSAGE_LABEL: &str = "quick-message";

/// Told to every window before a quit asks it to close. A window that would
/// stay open for the person, such as a pane window whose panes could not go
/// back, then closes all the same (`useDurableWindowClose.ts`): a window
/// never holds up quitting.
const APP_QUITTING_EVENT: &str = "dure://app/quitting";

/// How long after a quit asked windows to close it still asks the ones that
/// opened meanwhile. That is far longer than a window takes to save and
/// close. Past it a window that could not save holds the quit up, and the
/// person may be working again: the windows opened since are theirs to close.
const LATE_WINDOW_LIMIT: Duration = Duration::from_secs(60);

/// Why the app process is ending.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(
    tag = "cause",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(crate) enum ExitCause {
    /// Quit was confirmed in the app.
    Quit,
    /// The app is relaunching itself, for example after an update.
    Restart,
    WindowsClosed,
    /// The system ended the app without an `ExitRequested`: another process
    /// asked it to quit, or the login session is ending.
    QuitRequested {
        #[cfg(target_os = "macos")]
        requested_by: Vec<quit_request::RequestingProcess>,
    },
}

impl ExitCause {
    fn of_allowed_request(code: Option<i32>) -> Self {
        match code {
            Some(tauri::RESTART_EXIT_CODE) => Self::Restart,
            Some(_) => Self::Quit,
            None => Self::WindowsClosed,
        }
    }

    pub(crate) fn outside_request() -> Self {
        Self::QuitRequested {
            #[cfg(target_os = "macos")]
            requested_by: quit_request::requested_by(),
        }
    }
}

#[cfg(target_os = "macos")]
#[derive(Clone, serde::Deserialize)]
pub(crate) struct QuitConfirmationCopy {
    #[serde(rename = "app.quit.title")]
    title: String,
    #[serde(rename = "app.quit.message")]
    message: String,
    #[serde(rename = "app.quit.confirm")]
    confirm: String,
    #[serde(rename = "app.quit.cancel")]
    cancel: String,
}

#[cfg(target_os = "macos")]
impl Default for QuitConfirmationCopy {
    fn default() -> Self {
        // The native pre-WebView default and t() use the same English catalog.
        serde_json::from_str(include_str!("quit_confirmation.en.json"))
            .expect("canonical app quit translations must match QuitConfirmationCopy")
    }
}

#[cfg(target_os = "macos")]
#[derive(Default)]
pub(crate) struct NativeQuitState {
    copy: std::sync::Mutex<QuitConfirmationCopy>,
    confirmation: quit_confirmation::QuitConfirmation,
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub(crate) fn set_app_quit_confirmation_copy(
    state: tauri::State<'_, NativeQuitState>,
    copy: QuitConfirmationCopy,
) -> Result<(), String> {
    *state.copy.lock().map_err(|error| error.to_string())? = copy;
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn macos_menu_event<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    event: tauri::menu::MenuEvent,
) {
    if event.id() != MACOS_QUIT_MENU_ID {
        return;
    }
    confirm_quit(app);
}

/// The app menu's Quit, which the menu bar item's Quit asks for too: one
/// prompt, then the durable exit.
#[cfg(target_os = "macos")]
pub(crate) fn confirm_quit<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

    let state = app.state::<NativeQuitState>();
    let copy = state.copy.lock()
        .unwrap_or_else(|error| error.into_inner()).clone();
    let exit_app = app.clone();
    state.confirmation.request(
        |reply| {
            let mut dialog = app.dialog()
                .message(copy.message)
                .title(copy.title)
                .buttons(MessageDialogButtons::OkCancelCustom(copy.confirm, copy.cancel));
            let windows = app.webview_windows();
            // Never the quick message box: a prompt hung on it would be lost
            // when it hides.
            if let Some(parent) = windows.values()
                .filter(|window| window.label() != QUICK_MESSAGE_LABEL)
                .find(|window| window.is_focused().unwrap_or(false))
            {
                dialog = dialog.parent(parent);
            }
            dialog.show(reply);
        },
        move || exit_app.exit(0),
    );
}

#[derive(Debug, Default, PartialEq, Eq)]
enum ExitPhase {
    #[default]
    Idle,
    ClosingWindows { requested_code: Option<i32> },
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct DurableWindowExitCoordinator {
    phase: ExitPhase,
    allowed: Option<ExitCause>,
    /// The open windows that the quit has asked to close, and when it last
    /// asked one.
    asked: std::collections::BTreeSet<String>,
    asked_at: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
enum ExitDecision {
    Allow,
    CloseWindows,
    Reissue(i32),
}

pub(crate) fn reveal_window<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    for (action, result) in [
        ("unminimize", window.unminimize()),
        ("show", window.show()),
        ("focus", window.set_focus()),
    ] {
        if let Err(error) = result {
            eprintln!(
                "[durable-window-exit] reveal action failed: label={} action={action} error={error}",
                window.label()
            );
        }
    }
}

impl DurableWindowExitCoordinator {
    fn decide(&mut self, requested_code: Option<i32>, window_count: usize) -> ExitDecision {
        let decision = self.next_decision(requested_code, window_count);
        if decision == ExitDecision::Allow {
            self.allowed = Some(ExitCause::of_allowed_request(requested_code));
        }
        decision
    }

    fn next_decision(&mut self, requested_code: Option<i32>, window_count: usize) -> ExitDecision {
        if requested_code == Some(tauri::RESTART_EXIT_CODE) {
            return ExitDecision::Allow;
        }

        if window_count > 0 {
            let preserved_code = match self.phase {
                ExitPhase::ClosingWindows { requested_code } => requested_code,
                ExitPhase::Idle => requested_code,
            };
            self.phase = ExitPhase::ClosingWindows {
                requested_code: preserved_code,
            };
            return ExitDecision::CloseWindows;
        }

        match std::mem::take(&mut self.phase) {
            ExitPhase::ClosingWindows {
                requested_code: Some(code),
            } if requested_code != Some(code) => ExitDecision::Reissue(code),
            ExitPhase::Idle | ExitPhase::ClosingWindows { .. } => ExitDecision::Allow,
        }
    }

    /// Remembers that the quit asked the window `label` to close at `now`.
    fn remember_asked(&mut self, label: String, now: Instant) {
        self.asked.insert(label);
        self.asked_at = Some(now);
    }

    /// Which of the windows `open` the quit asks to close at `now`, when an
    /// event of a window came; `gone` names that window if it was destroyed,
    /// and is forgotten. A quit asks the windows open when it begins, and the
    /// app ends when the last window is gone. One that opened after that was
    /// not asked, and nothing else would end the app (#3635): it is asked
    /// once no window that the quit asked is open any more. While one of
    /// those is open it may be holding the quit up, because it could not
    /// save, and then the windows opened since stay with it. No window is
    /// asked a second time: asked again, one that could not save closes all
    /// the same.
    fn late_windows<'a>(
        &mut self,
        gone: Option<&str>,
        open: impl IntoIterator<Item = &'a str>,
        now: Instant,
    ) -> Vec<String> {
        if let Some(gone) = gone {
            // A window opened later under this label was not asked.
            self.asked.remove(gone);
        }
        if !self.asks_at(now) {
            return Vec::new();
        }
        let mut late = Vec::new();
        for label in open {
            // The quick message box hides when it is asked, and goes by
            // itself with the last other window.
            if label == QUICK_MESSAGE_LABEL {
                continue;
            }
            if self.asked.contains(label) {
                return Vec::new();
            }
            late.push(label.to_owned());
        }
        late
    }

    /// Whether a quit asked a window to close no longer than
    /// `LATE_WINDOW_LIMIT` before `now`.
    fn asks_at(&self, now: Instant) -> bool {
        self.asked_at
            .is_some_and(|asked_at| now.duration_since(asked_at) <= LATE_WINDOW_LIMIT)
    }

    /// Asks the windows that `late_windows` names to close. It is called at
    /// every event of a window: the app may not list a new window yet when
    /// the last one that the quit asked goes.
    fn ask_late_windows<R: tauri::Runtime>(
        &mut self,
        app: &tauri::AppHandle<R>,
        gone: Option<&str>,
        now: Instant,
    ) {
        // Window events are many, and outside a quit no window is asked.
        let mut windows = if self.asks_at(now) {
            app.webview_windows()
        } else {
            Default::default()
        };
        let late = self.late_windows(gone, windows.keys().map(String::as_str), now);
        if late.is_empty() {
            return;
        }
        let late = late.into_iter().filter_map(|label| {
            let window = windows.remove(&label)?;
            Some((label, window))
        });
        self.ask_to_close(app, late);
    }

    /// Asks `windows` to close for the quit, and remembers which it asked.
    fn ask_to_close<R: tauri::Runtime>(
        &mut self,
        app: &tauri::AppHandle<R>,
        windows: impl IntoIterator<Item = (String, tauri::WebviewWindow<R>)>,
    ) {
        tell_windows_of_quit(app);
        let now = Instant::now();
        for (label, window) in windows {
            if let Err(error) = window.close() {
                eprintln!(
                    "[durable-window-exit] close request failed: label={label} error={error}"
                );
            }
            self.remember_asked(label, now);
        }
    }

    /// Why the process is ending, once `RunEvent::Exit` arrives, for the
    /// record of the app's runs. The Windows shell keeps no such record.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn exit_cause(&mut self) -> ExitCause {
        self.allowed
            .take()
            .unwrap_or_else(ExitCause::outside_request)
    }

    pub(crate) fn handle<R: tauri::Runtime>(
        &mut self,
        app: &tauri::AppHandle<R>,
        event: tauri::RunEvent,
    ) {
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen {
            has_visible_windows,
            ..
        } = &event
        {
            self.handle_reopen(app, *has_visible_windows);
            return;
        }
        if let tauri::RunEvent::WindowEvent {
            label,
            event: window_event,
            ..
        } = &event
        {
            let gone = matches!(window_event, tauri::WindowEvent::Destroyed);
            self.ask_late_windows(app, gone.then_some(label.as_str()), Instant::now());
            return;
        }
        let tauri::RunEvent::ExitRequested { code, api, .. } = event else {
            return;
        };
        let windows = app.webview_windows();

        match self.decide(code, windows.len()) {
            ExitDecision::Allow => {}
            ExitDecision::CloseWindows => {
                api.prevent_exit();
                self.ask_to_close(app, windows);
            }
            ExitDecision::Reissue(code) => {
                api.prevent_exit();
                app.exit(code);
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn handle_reopen<R: tauri::Runtime>(
        &mut self,
        app: &tauri::AppHandle<R>,
        has_visible_windows: bool,
    ) {
        // The quick message box floats over other apps: while it is the only
        // window on screen, the Dock still brings the app's window back.
        let windows = app.webview_windows();
        let box_alone = shown_alone(
            windows
                .iter()
                .map(|(label, window)| (label.as_str(), window.is_visible().unwrap_or(false))),
        );
        if has_visible_windows && !box_alone {
            return;
        }
        reopen_main(app);
    }
}

/// Says that the app is quitting, before its windows are asked to close.
fn tell_windows_of_quit<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    if let Err(error) = app.emit(APP_QUITTING_EVENT, ()) {
        eprintln!("[durable-window-exit] windows not told of the quit: error={error}");
    }
}

/// Whether the quick message box is the only one of `windows` on screen,
/// each a label and whether it shows.
#[cfg(any(target_os = "macos", test))]
fn shown_alone<'a>(windows: impl IntoIterator<Item = (&'a str, bool)>) -> bool {
    let mut quick = false;
    for (label, visible) in windows {
        if !visible {
            continue;
        }
        if label != QUICK_MESSAGE_LABEL {
            return false;
        }
        quick = true;
    }
    quick
}

/// Brings the app's window back as a click on the macOS Dock icon does: the
/// configured window, revealed, or built from the configuration when it is
/// gone.
pub(crate) fn reopen_main<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    let Some(config) = app.config().app.windows.iter().find(|window| window.create) else {
        eprintln!("[durable-window-exit] reopen failed: primary window config is missing");
        return;
    };
    if let Some(window) = app.get_webview_window(&config.label) {
        reveal_window(&window);
        return;
    }
    match tauri::WebviewWindowBuilder::from_config(app, config)
        .and_then(tauri::WebviewWindowBuilder::build)
    {
        Ok(window) => reveal_window(&window),
        Err(error) => eprintln!(
            "[durable-window-exit] reopen failed: label={} error={error}",
            config.label
        ),
    }
}

#[cfg(target_os = "macos")]
pub(crate) const MACOS_QUIT_MENU_ID: &str = "dure.durable-quit";

#[cfg(target_os = "macos")]
pub(crate) fn macos_menu<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> tauri::Result<tauri::menu::Menu<R>> {
    use tauri::menu::{Menu, MenuItemBuilder, MenuItemKind};

    let menu = Menu::default(app)?;
    let top_level_items = menu.items()?;
    let app_menu = top_level_items
        .first()
        .and_then(MenuItemKind::as_submenu)
        .ok_or_else(|| macos_default_menu_error("application submenu is missing"))?;
    let app_menu_items = app_menu.items()?;
    let quit_index = app_menu_items
        .len()
        .checked_sub(1)
        .ok_or_else(|| macos_default_menu_error("application submenu is empty"))?;
    if !matches!(app_menu_items.last(), Some(MenuItemKind::Predefined(_))) {
        return Err(macos_default_menu_error(
            "native Quit item is not the final application menu item",
        ));
    }
    app_menu.remove_at(quit_index)?;
    let durable_quit = MenuItemBuilder::with_id(
        MACOS_QUIT_MENU_ID,
        format!("Quit {}", app.package_info().name),
    )
    .accelerator("CmdOrCtrl+Q")
    .build(app)?;
    app_menu.append(&durable_quit)?;
    Ok(menu)
}

#[cfg(target_os = "macos")]
fn macos_default_menu_error(detail: &str) -> tauri::Error {
    std::io::Error::other(format!(
        "cannot install durable Quit in the macOS default menu: {detail}"
    ))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dock_brings_main_back_while_the_box_alone_shows() {
        assert!(shown_alone([(QUICK_MESSAGE_LABEL, true)]));
        assert!(shown_alone([(QUICK_MESSAGE_LABEL, true), ("main", false)]));
        assert!(!shown_alone([(QUICK_MESSAGE_LABEL, true), ("main", true)]));
        assert!(!shown_alone([(QUICK_MESSAGE_LABEL, false)]));
        assert!(!shown_alone([("main", true)]));
        assert!(!shown_alone([]));
    }

    #[test]
    fn a_quit_is_told_to_the_windows() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use tauri::Listener;

        let app = tauri::test::mock_app();
        let told = Arc::new(AtomicUsize::new(0));
        let heard = Arc::clone(&told);
        app.listen(APP_QUITTING_EVENT, move |_| {
            heard.fetch_add(1, Ordering::SeqCst);
        });

        tell_windows_of_quit(app.handle());

        assert_eq!(told.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn app_exit_closes_state_owning_windows_before_it_is_allowed() {
        let mut coordinator = DurableWindowExitCoordinator::default();

        assert_eq!(coordinator.decide(None, 3), ExitDecision::CloseWindows);
        assert_eq!(coordinator.decide(None, 0), ExitDecision::Allow);
    }

    #[test]
    fn explicit_exit_code_survives_the_window_close_round_trip() {
        let mut coordinator = DurableWindowExitCoordinator::default();

        assert_eq!(coordinator.decide(Some(42), 2), ExitDecision::CloseWindows);
        assert_eq!(coordinator.decide(None, 0), ExitDecision::Reissue(42));
        assert_eq!(coordinator.decide(Some(42), 0), ExitDecision::Allow);
    }

    #[test]
    fn a_repeated_request_keeps_the_original_exit_code_until_windows_close() {
        let mut coordinator = DurableWindowExitCoordinator::default();

        assert_eq!(coordinator.decide(Some(42), 2), ExitDecision::CloseWindows);
        assert_eq!(coordinator.decide(None, 1), ExitDecision::CloseWindows);
        assert_eq!(coordinator.decide(None, 0), ExitDecision::Reissue(42));
    }

    /// A quit that asked the windows `labels` to close at `at`.
    fn quit_that_asked(labels: &[&str], at: Instant) -> DurableWindowExitCoordinator {
        let mut coordinator = DurableWindowExitCoordinator::default();
        assert_eq!(
            coordinator.decide(Some(0), labels.len()),
            ExitDecision::CloseWindows
        );
        for label in labels {
            coordinator.remember_asked((*label).into(), at);
        }
        coordinator
    }

    #[test]
    fn a_window_that_opens_during_a_quit_is_asked_once_the_asked_ones_are_gone() {
        let began = Instant::now();
        let mut coordinator = quit_that_asked(&["main", "win-2"], began);

        // It opened while the two were still closing. Wherever it comes in
        // the list, one of them still open keeps it from being asked.
        assert!(coordinator
            .late_windows(Some("win-2"), ["win-popout-a", "main"], began)
            .is_empty());
        assert!(coordinator
            .late_windows(None, ["main", "win-popout-a"], began)
            .is_empty());
        assert_eq!(
            coordinator.late_windows(Some("main"), ["win-popout-a"], began),
            ["win-popout-a"]
        );
    }

    #[test]
    fn a_window_not_listed_yet_when_the_last_asked_one_went_is_asked_at_its_own_event() {
        let began = Instant::now();
        let mut coordinator = quit_that_asked(&["main"], began);

        assert!(coordinator
            .late_windows(Some("main"), std::iter::empty(), began)
            .is_empty());
        assert_eq!(
            coordinator.late_windows(None, ["win-popout-a"], began),
            ["win-popout-a"]
        );
    }

    #[test]
    fn a_window_asked_already_is_not_asked_again_by_itself() {
        let began = Instant::now();
        let mut coordinator = quit_that_asked(&["main", "win-2", "win-popout-a"], began);

        // Asked twice, a window that could not save would close all the same.
        assert!(coordinator
            .late_windows(Some("main"), ["win-popout-a", "win-2"], began)
            .is_empty());
        assert!(coordinator
            .late_windows(Some("win-2"), ["win-popout-a"], began)
            .is_empty());
        assert!(coordinator
            .late_windows(None, ["win-popout-a"], began)
            .is_empty());
    }

    #[test]
    fn a_window_opened_again_under_an_asked_label_is_late() {
        let began = Instant::now();
        let mut coordinator = quit_that_asked(&["main", "win-popout-a"], began);

        // The pane window closed, and was opened again while main still closes.
        assert!(coordinator
            .late_windows(Some("win-popout-a"), ["main"], began)
            .is_empty());
        assert_eq!(
            coordinator.late_windows(Some("main"), ["win-popout-a"], began),
            ["win-popout-a"]
        );
    }

    #[test]
    fn the_quick_message_box_neither_keeps_a_late_window_open_nor_is_one() {
        let began = Instant::now();

        // The box hid when the quit asked it, and goes with the last other window.
        let mut coordinator = quit_that_asked(&["main", QUICK_MESSAGE_LABEL], began);
        assert_eq!(
            coordinator.late_windows(Some("main"), [QUICK_MESSAGE_LABEL, "win-popout-a"], began),
            ["win-popout-a"]
        );

        // A box built after the quit began goes the same way.
        let mut coordinator = quit_that_asked(&["main"], began);
        assert!(coordinator
            .late_windows(Some("main"), [QUICK_MESSAGE_LABEL], began)
            .is_empty());
    }

    #[test]
    fn a_quit_held_up_for_long_leaves_the_windows_opened_after_it_alone() {
        let began = Instant::now();

        // One window could not save and stays. The person works on, opens
        // another, and closes the first one much later.
        let mut coordinator = quit_that_asked(&["main", "win-2"], began);
        assert!(coordinator
            .late_windows(Some("main"), ["win-3", "win-2"], began)
            .is_empty());
        let much_later = began + LATE_WINDOW_LIMIT + Duration::from_secs(1);
        assert!(coordinator
            .late_windows(Some("win-2"), ["win-3"], much_later)
            .is_empty());
        // The window that went is forgotten all the same.
        assert!(coordinator.asked.is_empty());

        // The limit itself is still in time.
        let mut coordinator = quit_that_asked(&["win-2"], began);
        assert_eq!(
            coordinator.late_windows(Some("win-2"), ["win-3"], began + LATE_WINDOW_LIMIT),
            ["win-3"]
        );
    }

    #[test]
    fn the_limit_runs_from_the_last_window_asked() {
        let began = Instant::now();
        let mut coordinator = quit_that_asked(&["main"], began);

        // A late window was asked shortly before the limit, and another
        // opened while that one closed.
        let asked_late = began + LATE_WINDOW_LIMIT - Duration::from_secs(1);
        coordinator.remember_asked("win-popout-a".into(), asked_late);
        assert_eq!(
            coordinator.late_windows(
                Some("win-popout-a"),
                ["win-popout-b"],
                asked_late + Duration::from_secs(2)
            ),
            ["win-popout-b"]
        );
    }

    #[test]
    fn windows_are_left_alone_outside_a_quit() {
        let now = Instant::now();
        let mut coordinator = DurableWindowExitCoordinator::default();
        assert!(coordinator
            .late_windows(Some("win-2"), ["main"], now)
            .is_empty());
        assert!(coordinator.late_windows(None, ["main"], now).is_empty());
    }

    #[test]
    fn a_late_window_is_told_of_the_quit_and_asked_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use tauri::Listener;

        let app = tauri::test::mock_app();
        for label in ["win-popout-a", QUICK_MESSAGE_LABEL] {
            tauri::WebviewWindowBuilder::new(&app, label, Default::default())
                .build()
                .unwrap();
        }
        let told = Arc::new(AtomicUsize::new(0));
        let heard = Arc::clone(&told);
        app.listen(APP_QUITTING_EVENT, move |_| {
            heard.fetch_add(1, Ordering::SeqCst);
        });
        // The quit asked main, which is gone now.
        let mut coordinator = quit_that_asked(&["main"], Instant::now());

        coordinator.ask_late_windows(app.handle(), Some("main"), Instant::now());
        assert_eq!(told.load(Ordering::SeqCst), 1);
        assert_eq!(
            coordinator.asked.iter().collect::<Vec<_>>(),
            ["win-popout-a"]
        );

        // Its later events do not ask it again.
        assert!(app.get_webview_window("win-popout-a").is_some());
        coordinator.ask_late_windows(app.handle(), None, Instant::now());
        assert_eq!(told.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn tauri_restart_is_not_intercepted_because_it_cannot_be_prevented() {
        let mut coordinator = DurableWindowExitCoordinator::default();

        assert_eq!(
            coordinator.decide(Some(tauri::RESTART_EXIT_CODE), 2),
            ExitDecision::Allow
        );
    }

    #[test]
    fn the_allowed_request_names_what_ended_the_app() {
        for (requests, cause) in [
            (vec![(Some(0), 2), (None, 0), (Some(0), 0)], ExitCause::Quit),
            (
                vec![(Some(tauri::RESTART_EXIT_CODE), 2)],
                ExitCause::Restart,
            ),
            (vec![(None, 0)], ExitCause::WindowsClosed),
        ] {
            let mut coordinator = DurableWindowExitCoordinator::default();
            for (code, window_count) in requests {
                coordinator.decide(code, window_count);
            }
            assert_eq!(coordinator.exit_cause(), cause);
        }
    }

    #[test]
    fn an_exit_nobody_allowed_is_an_outside_request() {
        let mut coordinator = DurableWindowExitCoordinator::default();
        assert_eq!(coordinator.exit_cause(), ExitCause::outside_request());

        // Quit was asked for in the app, but its windows were still open.
        assert_eq!(coordinator.decide(Some(0), 1), ExitDecision::CloseWindows);
        assert_eq!(coordinator.exit_cause(), ExitCause::outside_request());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn reopen_recreates_the_configured_window_once() {
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context.config_mut().app.windows.push(Default::default());
        let app = tauri::test::mock_builder().build(context).unwrap();
        let mut coordinator = DurableWindowExitCoordinator::default();

        coordinator.handle_reopen(app.handle(), true);
        assert!(app.get_webview_window("main").is_none());

        coordinator.handle_reopen(app.handle(), false);
        coordinator.handle_reopen(app.handle(), false);

        assert!(app.get_webview_window("main").is_some());
        assert_eq!(app.webview_windows().len(), 1);
    }
}
