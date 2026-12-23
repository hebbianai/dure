//! For a child this crate does not run itself.

use std::process::Command;

/// On Windows, gives the child `command` starts no console window; elsewhere
/// it changes nothing.
///
/// A console program started by a program that has no console, as the app is,
/// gets a console window of its own, which comes to the front and takes the
/// keys. With this the child still has a console, only without a window, and
/// what it starts shares it. Its output has to be read through pipes: there
/// is no window to show it. The commands this crate runs itself already start
/// this way.
pub fn without_console_window(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(
        command,
        windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
    );
    command
}
