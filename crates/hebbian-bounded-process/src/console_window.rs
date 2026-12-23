//! For a child this crate does not run itself.

use std::process::Command;

/// On Windows, gives the child `command` starts a console without a window;
/// elsewhere it changes nothing.
///
/// A console program started by a program that has no console, as the app is,
/// gets a console window of its own, which comes to the front and takes the
/// keys. With this the child has a console nobody sees, and what it starts
/// shares it, so none of those opens a window either. Two things follow for
/// the caller: the child's output has to be read through pipes, and a
/// question the child puts to its console waits there unanswered, so a child
/// that may ask one has to be told not to. The commands this crate runs
/// itself already start this way.
pub fn without_console_window(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(
        command,
        windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
    );
    command
}
