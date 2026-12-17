//! What a launch that does the person's work gets back from this process: the
//! umask it was started with ([`crate::launch_umask`]) and the environment the
//! person had before a package launcher changed it
//! ([`crate::launcher_environment`]).

use std::process::Command;

/// Gives `command` the person's umask and the person's value of every recorded
/// variable it does not set or remove itself. A command with an environment of
/// its own clears it after this call, which keeps only the umask.
pub fn restore(command: &mut Command) {
    #[cfg(unix)]
    crate::launch_umask::restore(command);
    crate::launcher_environment::restore(command);
}
