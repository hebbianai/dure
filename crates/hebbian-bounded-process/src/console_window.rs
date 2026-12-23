//! For a child this crate does not run itself.
//!
//! On Windows a console program started by a program that has no console, as
//! the app is, gets a console window of its own, which comes to the front and
//! takes the keys. Neither function here changes anything on another system.
//! Whichever is used, the child's output has to be read through pipes: there
//! is no window to show it.

use std::process::Command;

/// Gives the child `command` starts a console without a window, which what
/// it starts shares. The commands this crate runs itself start this way.
///
/// Not for git: see [`without_console`].
pub fn without_console_window(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(
        command,
        windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
    );
    command
}

/// Gives the child `command` starts no console at all. For git.
///
/// Git with no console starts its own children the same way, so none of them
/// opens a window either, and a question it or ssh would put to a person
/// fails at once, as it does on the other systems where the app has no
/// terminal. With a console that only has no window, ssh would wait there for
/// a passphrase nobody can type, and the git command would never end.
///
/// Other programs start their children without saying so, and each of those
/// would open a window: for them, [`without_console_window`].
pub fn without_console(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(
        command,
        windows_sys::Win32::System::Threading::DETACHED_PROCESS,
    );
    command
}
