//! What a launch that does the person's work gets back from this process: the
//! umask it was started with ([`crate::launch_umask`]) and the environment and
//! working folder the person had before a package launcher changed them
//! ([`crate::launcher_environment`]).

use std::process::Command;

/// Gives `command` the person's umask, the person's value of every recorded
/// variable it does not set or remove itself, and the person's working folder
/// when it did not set one of its own. A command with an environment of its
/// own clears it after this call, which keeps the umask and working folder.
pub fn restore(command: &mut Command) {
    #[cfg(unix)]
    crate::launch_umask::restore(command);
    crate::launcher_environment::restore(command);
}
