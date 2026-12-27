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
        let tauri::RunEvent::ExitRequested { code, api, .. } = event else {
            return;
        };
        let windows = app.webview_windows();

        match self.decide(code, windows.len()) {
            ExitDecision::Allow => {}
            ExitDecision::CloseWindows => {
                api.prevent_exit();
                tell_windows_of_quit(app);
                for window in windows.into_values() {
                    if let Err(error) = window.close() {
                        eprintln!(
                            "[durable-window-exit] close request failed: label={} error={error}",
                            window.label()
                        );
                    }
                }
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
