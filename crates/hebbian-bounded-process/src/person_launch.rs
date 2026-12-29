//! What a launch that does the person's work gets back from this process: the
//! umask it was started with ([`crate::launch_umask`]) and the environment and
//! working folder the person had before a package launcher changed them
//! ([`crate::launcher_environment`]).

use std::ffi::OsString;
use std::process::Command;

#[cfg(any(windows, test))]
mod windows_path;
#[cfg(windows)]
pub use windows_path::cli::update_cli_path;

/// The search path for a new program. Windows installers update the registry
/// while this process keeps the PATH it started with.
pub fn search_path() -> Option<OsString> {
    let inherited = std::env::var_os("PATH");
    #[cfg(windows)]
    return windows_path::current(inherited);
    #[cfg(unix)]
    inherited
}

/// The PATH change for a child that would otherwise inherit a stale value.
/// Unix launches keep their shell or package launcher's path policy.
pub fn path_override() -> Option<(OsString, OsString)> {
    #[cfg(windows)]
    return search_path().map(|path| ("PATH".into(), path));
    #[cfg(unix)]
    None
}

/// For launches that copy and then edit the environment. Windows may spell
/// the inherited key `Path`, which must not survive alongside `PATH`.
pub fn environment() -> impl Iterator<Item = (OsString, OsString)> {
    let variables = std::env::vars_os();
    #[cfg(windows)]
    return windows_path::with_path(variables, search_path());
    #[cfg(unix)]
    variables
}

/// Gives `command` the person's umask, the person's value of every recorded
/// variable it does not set or remove itself, and the person's working folder
/// when it did not set one of its own. A command with an environment of its
/// own clears it after this call, which keeps the umask and working folder.
pub fn restore(command: &mut Command) {
    #[cfg(unix)]
    crate::launch_umask::restore(command);
    crate::launcher_environment::restore(command);
}
