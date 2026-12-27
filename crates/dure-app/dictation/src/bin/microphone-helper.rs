//! The program of "Dure Dictation.app" (scripts/stage-dictation-helper.mjs).

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    let mut asked = std::env::args().skip(1);
    let (Some(service), Some(socket)) = (asked.next(), asked.next()) else {
        return 64.into();
    };
    match dure_dictation::helper::program::serve(&service, socket.as_ref()) {
        Ok(true) => 0,
        // The one that asked is not Dure's app.
        Ok(false) => 77,
        Err(_) => 1,
    }
    .into()
}

#[cfg(not(target_os = "macos"))]
fn main() {}
