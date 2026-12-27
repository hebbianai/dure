//! How a host that runs the account usage check finds a provider's program:
//! as its own launches find it, so a check runs the program they run, with
//! the environment they get (#3202).

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};

/// Windows matches environment names without regard to ASCII case.
pub(super) fn same_name(one: &str, other: &str) -> bool {
    one == other || (cfg!(windows) && one.eq_ignore_ascii_case(other))
}

/// What a host gives every reader that runs a provider's program.
pub trait Launches: Send + Sync + 'static {
    /// `program` as a launch on this host would run it: the executable its
    /// launches find and the environment they get. `home` is the person's.
    fn launch_command<'a>(
        program: &'static str,
        home: &'a Path,
    ) -> impl Future<Output = Result<LaunchCommand, LaunchError>> + Send + 'a;
}

/// A program found as a launch would find it, with the environment launches
/// get. That environment holds the person's secrets, so it is shown by name
/// alone.
#[derive(Clone, PartialEq)]
pub struct LaunchCommand {
    pub executable: PathBuf,
    pub environment: BTreeMap<String, String>,
}

impl std::fmt::Debug for LaunchCommand {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LaunchCommand")
            .field("executable", &self.executable)
            .field("environment", &self.environment.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Why a program could not be found as a launch would find it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaunchError {
    /// The host's launches would find no such program.
    Unavailable,
    /// The host could not be asked.
    Failed,
}
