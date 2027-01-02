#![forbid(unsafe_op_in_unsafe_fn)]

//! One process census shared by every Hmux Host of a user on this machine.
//!
//! - `census` lists the machine's processes into a table, reads the command
//!   lines a question needs, and answers agent, foreground, tree-usage and
//!   snapshot questions from the cached table.
//! - `agents` decides which census rows are agent CLIs.
//! - `server` serves that census on a per-user socket; `client` asks the
//!   socket peer, starts a server when nobody serves it, and falls back to a
//!   private census when the peer cannot serve this build.
//! - `wire` is the frame format between the two. On Windows there is neither:
//!   the client answers from this process's own census.
//! - `os` reads one live process's cwd, argv, start time, CPU time and
//!   resources, finds the processes that name something, and lists the
//!   programs this user runs with their arguments and environment.

#[cfg(not(any(unix, windows)))]
compile_error!("hebbian-process-sampler requires Unix or Windows process APIs");

mod agents;
mod census;
#[cfg(unix)]
mod client;
#[cfg(windows)]
#[path = "client/windows.rs"]
mod client;
// The control plane's tests write their fixtures the same way.
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[path = "../../dure-app/control-plane/src/fixture_executable.rs"]
mod fixture_executable;
mod os;
#[cfg(unix)]
mod server;
#[cfg(test)]
mod test_sources;
mod wait;
#[cfg(unix)]
mod wire;

pub use client::{DEFAULT_FRESHNESS, SharedProcessSampler};
pub use hebbian_agent_provider::AgentProvider;
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
pub use os::listing::process_has_ended;
pub use os::naming::processes_naming;
pub use os::programs::{RunningProgram, running_programs};
pub use os::{
    ProcessResources, foreground_process_argv, process_argv, process_cpu_time, process_cwd,
    process_resources, process_start_time, process_start_unix_ms,
};
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use os::{ProcessState, process_state};
use std::time::Duration;
pub use wait::DureWait;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AgentProcess {
    pub pid: u32,
    pub provider: AgentProvider,
    pub start_time: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ForegroundProcess {
    pub pid: u32,
    pub start_time: u64,
}

/// What one process tree is using, read when it was asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcessTreeUsage {
    /// Live processes in the tree, its root included.
    pub process_count: u32,
    /// CPU time the live processes have used, plus what the descendants they
    /// already reaped used. Reaping moves a child's time into its parent, so
    /// the total only drops when a process leaves the tree some other way.
    pub cpu_time: Duration,
    /// An opaque comparison of the tree across samples, absent during an
    /// explicit CLI wait. For timing silence only, never process identity.
    pub quiet_key: Option<std::num::NonZeroU64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProcessRecord {
    pub pid: u32,
    pub parent_pid: u32,
    /// 0 for every process on Windows, which has no such sessions: a caller
    /// there must tell programs apart another way.
    ///
    /// POSIX process-session id (`sid`), sampled on the Host that owns the
    /// process. A remote client must never infer this from its local process
    /// table.
    pub session_id: u32,
    pub command: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProcessSnapshot {
    /// Increments only after the shared sampler completes a fresh OS census.
    pub revision: u64,
    pub processes: Vec<ProcessRecord>,
}
