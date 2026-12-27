//! The client on Windows: a census of this process's own.
//!
//! Elsewhere every Hmux Host polls the machine's processes, so they share one
//! census over a socket. A Host on Windows takes no census, so the backend is
//! its one reader and has nobody to share it with: no socket is opened and no
//! other process is asked.

use crate::census::{LiveProcessSource, SharedSamplerState};
use crate::{AgentProcess, ForegroundProcess, ProcessSnapshot, ProcessTreeUsage};
use std::io;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

/// How old a cached process table may be when the host-default sampler
/// answers from it.
pub const DEFAULT_FRESHNESS: Duration = Duration::from_millis(500);

/// The census of this process, which every sampler in it answers from.
static CENSUS: LazyLock<Arc<SharedSamplerState>> = LazyLock::new(|| {
    Arc::new(SharedSamplerState::new(
        DEFAULT_FRESHNESS,
        Arc::new(LiveProcessSource),
    ))
});

#[derive(Clone)]
pub struct SharedProcessSampler {
    census: Arc<SharedSamplerState>,
}

impl std::fmt::Debug for SharedProcessSampler {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SharedProcessSampler")
            .finish_non_exhaustive()
    }
}

impl SharedProcessSampler {
    /// # Errors
    /// None on Windows. Elsewhere the shared census needs a folder.
    pub fn host_default() -> io::Result<Self> {
        Ok(Self {
            census: Arc::clone(&CENSUS),
        })
    }

    pub fn agent_process(&self, root_pid: u32) -> io::Result<Option<AgentProcess>> {
        if root_pid == 0 {
            return Ok(None);
        }
        self.census.agent_process(root_pid)
    }

    pub fn process_snapshot(&self) -> io::Result<ProcessSnapshot> {
        self.census.process_snapshot()
    }

    /// A new, bounded process census, never one from the freshness cache. A
    /// concurrent census, a source failure or an incomplete table is an error,
    /// so that destructive callers can fail closed.
    pub fn fresh_process_snapshot(&self) -> io::Result<ProcessSnapshot> {
        self.census.fresh_process_snapshot()
    }

    /// A complete census no older than `max_age` that contains `required_pid`.
    pub fn complete_process_snapshot_containing(
        &self,
        required_pid: u32,
        max_age: Duration,
    ) -> io::Result<ProcessSnapshot> {
        if required_pid == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "complete process snapshot requires a nonzero process id",
            ));
        }
        self.census
            .complete_process_snapshot_containing(required_pid, max_age)
    }

    /// Always none: a Windows console has no foreground process group.
    pub fn foreground_process(&self, root_pid: u32) -> io::Result<Option<ForegroundProcess>> {
        if root_pid == 0 {
            return Ok(None);
        }
        self.census.foreground_process(root_pid)
    }

    pub fn process_tree_usage(&self, root_pid: u32) -> io::Result<Option<ProcessTreeUsage>> {
        if root_pid == 0 {
            return Ok(None);
        }
        self.census.process_tree_usage(root_pid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentProvider;
    use std::process::{Command, Stdio};

    const WAITS: &str = "ZZ_WINDOWS_CLIENT_CHILD_WAITS";

    /// Not a test of its own: the program the next test starts.
    #[test]
    fn a_child_waits_for_its_input() {
        if std::env::var_os(WAITS).is_some() {
            let _ = std::io::stdin().read_line(&mut String::new());
        }
    }

    #[test]
    fn an_agent_a_program_here_started_is_found_under_it() {
        let folder = tempfile::Builder::new()
            .prefix("two words ")
            .tempdir()
            .unwrap();
        let program = folder.path().join("claude.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let mut child = Command::new(&program)
            .args(["a_child_waits_for_its_input", "--nocapture"])
            .env(WAITS, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        // Of this test alone: the shared one may have listed before the child
        // was there.
        let sampler = SharedProcessSampler {
            census: Arc::new(SharedSamplerState::new(
                DEFAULT_FRESHNESS,
                Arc::new(LiveProcessSource),
            )),
        };
        let found = sampler.agent_process(std::process::id());
        let foreground = sampler.foreground_process(std::process::id());
        let usage = sampler.process_tree_usage(std::process::id());
        let started = crate::process_start_time(child.id());
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(
            found.unwrap(),
            Some(AgentProcess {
                pid: child.id(),
                provider: AgentProvider::Claude,
                start_time: started.unwrap(),
            })
        );
        assert_eq!(foreground.unwrap(), None);
        assert!(usage.unwrap().is_some());
    }
}
