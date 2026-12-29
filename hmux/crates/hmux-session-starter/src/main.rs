//! `Dure <service>`: serves the one order waiting at that Mach service.

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;

    if hmux_session_starter::drop_inherited_files().is_err() {
        return ExitCode::FAILURE;
    }
    let Some(Ok(service)) = std::env::args_os().nth(1).map(|name| name.into_string()) else {
        return ExitCode::from(2);
    };
    match hmux_session_starter::serve(
        &service,
        hmux_session_starter::caller::may_ask,
        hmux_session_starter::caller::no_other_process_counted,
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {}
