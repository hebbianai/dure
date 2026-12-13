//! The umask a service gives the programs it launches.
//!
//! A service that keeps its own files private runs with umask 077. Every child
//! inherits that, so without this module the files an agent or a command
//! writes in the person's folders would be private too. The service records
//! the umask it was started with, and a launch that does the person's work
//! puts it back in the child alone.

use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::OnceLock;

static LAUNCH_UMASK: OnceLock<libc::mode_t> = OnceLock::new();

/// Makes every file this process creates from now on private to its owner.
/// The umask it had before the first call is the one [`restore`] gives.
pub fn keep_own_files_private() {
    // SAFETY: umask swaps this process's mask and cannot fail.
    let previous = unsafe { libc::umask(0o077) };
    LAUNCH_UMASK.get_or_init(|| previous);
}

/// Has `command` run with the umask this process was started with. A process
/// that never kept its files private launches its programs unchanged.
pub fn restore(command: &mut Command) {
    let Some(&umask) = LAUNCH_UMASK.get() else {
        return;
    };
    // SAFETY: umask is async-signal-safe, and the hook owns a plain integer.
    unsafe {
        command.pre_exec(move || {
            libc::umask(umask);
            Ok(())
        });
    }
}
