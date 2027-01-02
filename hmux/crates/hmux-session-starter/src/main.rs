//! Changing this executable requires a new signing run and a new macOS Local Network prompt for every user (#4060).
//!
//! Shared macOS main executable for `Dure.app` and its pre-signed session
//! starter: serves a starter order only when its own live code signature proves
//! it is the hardened, entitlement-free released starter; otherwise loads
//! `Contents/Frameworks/libdure_app.dylib` from its own bundle.

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;

    if hmux_session_starter::is_released_starter_self() {
        if hmux_session_starter::drop_inherited_files().is_err() {
            return ExitCode::FAILURE;
        }
        let Some(Ok(service)) = std::env::args_os().nth(1).map(|name| name.into_string()) else {
            return ExitCode::from(2);
        };
        return match hmux_session_starter::serve(
            &service,
            hmux_session_starter::caller::may_ask,
            hmux_session_starter::caller::no_other_process_counted,
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }

    hmux_session_starter::app_loader::run_bundled_app()
}

#[cfg(not(target_os = "macos"))]
fn main() {}
