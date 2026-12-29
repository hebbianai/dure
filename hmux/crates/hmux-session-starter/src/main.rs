//! `Dure <service>`: serves the one order waiting at that Mach service.

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;

    let Some(Ok(service)) = std::env::args_os().nth(1).map(|name| name.into_string()) else {
        return ExitCode::from(2);
    };
    match hmux_session_starter::serve(&service, hmux_session_starter::caller::may_ask) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {}
