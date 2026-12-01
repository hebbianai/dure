//! The process census: one bounded `ps` run parsed into a table, shared by
//! every caller in this process and cached for the freshness window.

use crate::agents::classify_agent;
use crate::client::PEER_RECOVERY_INTERVAL;
#[cfg(any(target_os = "macos", target_os = "ios"))]
use crate::os::process_session_id;
use crate::os::{process_cpu_time, process_start_time};
use crate::{
    AgentProcess, AgentProvider, ForegroundProcess, ProcessRecord, ProcessSnapshot,
    ProcessTreeUsage,
};
use hebbian_bounded_process::{CommandFailure, CommandSpec, run as run_bounded};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub(crate) const MAX_PS_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_PROCESS_RECORDS: usize = 131_072;
pub(crate) const MAX_COMMAND_BYTES: usize = 64 * 1024;
/// Budget for a fresh or complete census. Idle retirement waits on these while
/// holding the Host's attach gate, so they stay short and fail closed.
const PROCESS_SAMPLE_TIMEOUT: Duration = Duration::from_secs(1);
/// Budget for a census that only feeds periodic observation.
///
/// This is wall-clock time, which is what a loaded machine takes away: with a
/// run queue ten times the core count, a `ps` needing a quarter of a second of
/// CPU took up to three seconds. Killing it at one second discarded that work,
/// left every Host without an answer, and sent each of them to run its own.
pub(crate) const OBSERVATION_SAMPLE_TIMEOUT: Duration = Duration::from_secs(5);
const COMPLETE_SNAPSHOT_WAIT_TIMEOUT: Duration = Duration::from_millis(1_500);
pub(crate) const MAX_COMPLETE_SNAPSHOT_AGE: Duration = Duration::from_millis(500);
/// How long observers keep the last good table while censuses are failing.
/// Past this the sampler reports unavailable, and clients may observe locally.
const MAX_OBSERVATION_STALENESS: Duration = PEER_RECOVERY_INTERVAL;

pub(crate) fn complete_snapshot_max_age_ms(max_age: Duration) -> io::Result<u32> {
    let max_age_ms = max_age.as_millis();
    if max_age_ms == 0 || max_age > MAX_COMPLETE_SNAPSHOT_AGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "complete process snapshot max age must be between 1ms and {}ms",
                MAX_COMPLETE_SNAPSHOT_AGE.as_millis()
            ),
        ));
    }
    u32::try_from(max_age_ms).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "complete process snapshot max age is out of range",
        )
    })
}

pub(crate) trait ProcessSource: Send + Sync {
    fn sample(&self, timeout: Duration) -> io::Result<ProcessTable>;
}

pub(crate) struct PsProcessSource;

impl ProcessSource for PsProcessSource {
    fn sample(&self, timeout: Duration) -> io::Result<ProcessTable> {
        let mut command = CommandSpec::new("/bin/ps");
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        command.args(["-axo", "pid=,ppid=,pgid=,tpgid=,command="]);
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        command.args(["-axo", "pid=,ppid=,sid=,pgid=,tpgid=,command="]);
        let snapshot = bounded_census_output(&command, timeout)?;
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        return Ok(ProcessTable::parse_with_os_session_ids(&snapshot));
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        Ok(ProcessTable::parse(&snapshot))
    }
}

fn bounded_census_output(command: &CommandSpec, timeout: Duration) -> io::Result<String> {
    let output = run_bounded(command, timeout, MAX_PS_OUTPUT_BYTES).map_err(|failure| {
        let kind = if matches!(failure, CommandFailure::Timeout(_)) {
            io::ErrorKind::TimedOut
        } else {
            io::ErrorKind::Other
        };
        io::Error::new(
            kind,
            format!(
                "bounded process table sampling failed at {}",
                failure.stage()
            ),
        )
    })?;
    if !output.status.success() || output.exceeded_limit {
        return Err(io::Error::other("process table sampling failed"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

struct SamplerState {
    freshness: Duration,
    sampled_at: Option<Instant>,
    table_sampled_at: Option<Instant>,
    revision: u64,
    refresh_generation: u64,
    table: Option<ProcessTable>,
    last_sample_failed: bool,
    refresh_in_flight: bool,
    source: Arc<dyn ProcessSource>,
}

pub(crate) struct SharedSamplerState {
    state: Mutex<SamplerState>,
    refresh_completed: Condvar,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum RefreshKind {
    Cached,
    Fresh,
}

impl RefreshKind {
    fn sample_timeout(self) -> Duration {
        match self {
            Self::Cached => OBSERVATION_SAMPLE_TIMEOUT,
            Self::Fresh => PROCESS_SAMPLE_TIMEOUT,
        }
    }
}

impl SharedSamplerState {
    pub(crate) fn new(freshness: Duration, source: Arc<dyn ProcessSource>) -> Self {
        Self {
            state: Mutex::new(SamplerState {
                freshness,
                sampled_at: None,
                table_sampled_at: None,
                revision: 0,
                refresh_generation: 0,
                table: None,
                last_sample_failed: false,
                refresh_in_flight: false,
                source,
            }),
            refresh_completed: Condvar::new(),
        }
    }

    fn refresh(&self, kind: RefreshKind) -> io::Result<()> {
        let source = {
            let mut state = self.lock()?;
            let refresh = kind == RefreshKind::Fresh
                || state
                    .sampled_at
                    .is_none_or(|sampled_at| sampled_at.elapsed() >= state.freshness);
            if !refresh {
                return state.availability();
            }
            if state.refresh_in_flight {
                return if kind == RefreshKind::Cached && state.table.is_some() {
                    Ok(())
                } else {
                    Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "a fresh process table census is already in flight",
                    ))
                };
            }
            state.refresh_in_flight = true;
            Arc::clone(&state.source)
        };

        let refreshed = self.run_refresh(source, kind.sample_timeout());
        // Observers keep the last good table; with none left, report why not.
        if kind == RefreshKind::Cached && refreshed.is_err() && self.lock()?.availability().is_ok()
        {
            return Ok(());
        }
        refreshed
    }

    fn run_refresh(&self, source: Arc<dyn ProcessSource>, timeout: Duration) -> io::Result<()> {
        let sampled =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| source.sample(timeout)))
                .unwrap_or_else(|_| Err(io::Error::other("process table sampler panicked")));
        let mut state = self.lock()?;
        state.sampled_at = Some(Instant::now());
        state.refresh_in_flight = false;
        state.refresh_generation = state.refresh_generation.saturating_add(1).max(1);
        let result = match sampled {
            Ok(table) => {
                state.table = Some(table);
                state.table_sampled_at = state.sampled_at;
                state.revision = state.revision.saturating_add(1).max(1);
                state.last_sample_failed = false;
                Ok(())
            }
            Err(error) => {
                state.last_sample_failed = true;
                Err(error)
            }
        };
        drop(state);
        self.refresh_completed.notify_all();
        result
    }

    pub(crate) fn agent_process(&self, root_pid: u32) -> io::Result<Option<AgentProcess>> {
        self.refresh(RefreshKind::Cached)?;
        let candidate = self
            .lock()?
            .table
            .as_ref()
            .and_then(|table| table.nearest_agent(root_pid));
        let Some(candidate) = candidate else {
            return Ok(None);
        };
        let Some(start_time) = process_start_time(candidate.pid) else {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "agent process exited during sampling",
            ));
        };
        Ok(Some(AgentProcess {
            pid: candidate.pid,
            provider: candidate.provider,
            start_time,
        }))
    }

    pub(crate) fn foreground_process(
        &self,
        root_pid: u32,
    ) -> io::Result<Option<ForegroundProcess>> {
        self.refresh(RefreshKind::Cached)?;
        let candidate = self
            .lock()?
            .table
            .as_ref()
            .and_then(|table| table.nearest_foreground(root_pid));
        let Some(pid) = candidate else {
            return Ok(None);
        };
        let Some(start_time) = process_start_time(pid) else {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "foreground process exited during sampling",
            ));
        };
        Ok(Some(ForegroundProcess { pid, start_time }))
    }

    pub(crate) fn process_tree_usage(&self, root_pid: u32) -> io::Result<Option<ProcessTreeUsage>> {
        self.refresh(RefreshKind::Cached)?;
        let members = self
            .lock()?
            .table
            .as_ref()
            .map_or_else(|| vec![root_pid], |table| table.tree_members(root_pid));
        // The census gives the shape; each member's counters are read now, so
        // a process that exited since the census drops out instead of
        // contributing a stale total. The root comes first.
        let mut cpu_times = members.into_iter().map(process_cpu_time);
        let Some(Some(root_cpu_time)) = cpu_times.next() else {
            return Ok(None);
        };
        let mut usage = ProcessTreeUsage {
            process_count: 1,
            cpu_time: root_cpu_time,
        };
        for cpu_time in cpu_times.flatten() {
            usage.process_count = usage.process_count.saturating_add(1);
            usage.cpu_time = usage.cpu_time.saturating_add(cpu_time);
        }
        Ok(Some(usage))
    }

    pub(crate) fn process_snapshot(&self) -> io::Result<ProcessSnapshot> {
        self.refresh(RefreshKind::Cached)?;
        self.snapshot(false)
    }

    pub(crate) fn fresh_process_snapshot(&self) -> io::Result<ProcessSnapshot> {
        self.refresh(RefreshKind::Fresh)?;
        self.snapshot(true)
    }

    pub(crate) fn complete_process_snapshot_containing(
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
        complete_snapshot_max_age_ms(max_age)?;
        let source = {
            let mut state = self.lock()?;
            if let Some(snapshot) = state.recent_complete_snapshot(required_pid, max_age) {
                return Ok(snapshot);
            }
            if state.refresh_in_flight {
                let observed_generation = state.refresh_generation;
                let (state, timeout) = self
                    .refresh_completed
                    .wait_timeout_while(state, COMPLETE_SNAPSHOT_WAIT_TIMEOUT, |state| {
                        state.refresh_generation == observed_generation
                    })
                    .map_err(|_| {
                        io::Error::other("shared process sampler state lock is poisoned")
                    })?;
                if timeout.timed_out() && state.refresh_generation == observed_generation {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "complete process table census wait timed out",
                    ));
                }
                return state.require_recent_complete_snapshot(required_pid, max_age);
            }
            state.refresh_in_flight = true;
            Arc::clone(&state.source)
        };

        self.run_refresh(source, PROCESS_SAMPLE_TIMEOUT)?;
        self.lock()?
            .require_recent_complete_snapshot(required_pid, max_age)
    }

    fn snapshot(&self, require_complete: bool) -> io::Result<ProcessSnapshot> {
        let state = self.lock()?;
        if require_complete
            && state
                .table
                .as_ref()
                .is_some_and(|table| table.records_truncated || table.session_ids_incomplete)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "fresh process table census is incomplete",
            ));
        }
        Ok(ProcessSnapshot {
            revision: state.revision,
            processes: state
                .table
                .as_ref()
                .map(|table| table.records.clone())
                .unwrap_or_default(),
        })
    }

    fn lock(&self) -> io::Result<std::sync::MutexGuard<'_, SamplerState>> {
        self.state
            .lock()
            .map_err(|_| io::Error::other("shared process sampler state lock is poisoned"))
    }
}

impl SamplerState {
    /// Whether observers can be answered. A failed census leaves the last good
    /// table usable for a bounded time; destructive callers check separately.
    fn availability(&self) -> io::Result<()> {
        let table_expired = self
            .table_sampled_at
            .is_none_or(|sampled_at| sampled_at.elapsed() > MAX_OBSERVATION_STALENESS);
        if self.table.is_none() || (self.last_sample_failed && table_expired) {
            Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "process table sample is unavailable",
            ))
        } else {
            Ok(())
        }
    }

    fn recent_complete_snapshot(
        &self,
        required_pid: u32,
        max_age: Duration,
    ) -> Option<ProcessSnapshot> {
        if self.last_sample_failed
            || self
                .sampled_at
                .is_none_or(|sampled_at| sampled_at.elapsed() > max_age)
        {
            return None;
        }
        let table = self.table.as_ref()?;
        if table.records_truncated || table.session_ids_incomplete {
            return None;
        }
        if !table
            .records
            .iter()
            .any(|process| process.pid == required_pid)
        {
            return None;
        }
        Some(ProcessSnapshot {
            revision: self.revision,
            processes: table.records.clone(),
        })
    }

    fn require_recent_complete_snapshot(
        &self,
        required_pid: u32,
        max_age: Duration,
    ) -> io::Result<ProcessSnapshot> {
        if let Some(snapshot) = self.recent_complete_snapshot(required_pid, max_age) {
            return Ok(snapshot);
        }
        if self.last_sample_failed || self.table.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "complete process table census is unavailable",
            ));
        }
        let table = self.table.as_ref().expect("process table checked above");
        if table.records_truncated || table.session_ids_incomplete {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "complete process table census is incomplete",
            ));
        }
        if !table
            .records
            .iter()
            .any(|process| process.pid == required_pid)
        {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "complete process table census does not contain the required process",
            ));
        }
        Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "complete process table census is stale",
        ))
    }
}

#[derive(Clone, Default)]
pub(crate) struct ProcessTable {
    pub(crate) children: HashMap<u32, Vec<u32>>,
    pub(crate) agents: HashMap<u32, AgentProvider>,
    pub(crate) terminal_groups: HashMap<u32, TerminalProcessGroups>,
    pub(crate) records: Vec<ProcessRecord>,
    pub(crate) records_truncated: bool,
    pub(crate) session_ids_incomplete: bool,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct TerminalProcessGroups {
    pub(crate) process_group: i32,
    pub(crate) foreground_process_group: i32,
}

impl ProcessTable {
    #[cfg(any(test, not(any(target_os = "macos", target_os = "ios"))))]
    pub(crate) fn parse(snapshot: &str) -> Self {
        Self::parse_with_record_limit(snapshot, MAX_PROCESS_RECORDS)
    }

    #[cfg(any(test, not(any(target_os = "macos", target_os = "ios"))))]
    fn parse_with_record_limit(snapshot: &str, record_limit: usize) -> Self {
        Self::parse_with_layout(snapshot, record_limit, true)
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    fn parse_with_os_session_ids(snapshot: &str) -> Self {
        Self::parse_with_layout(snapshot, MAX_PROCESS_RECORDS, false)
    }

    fn parse_with_layout(snapshot: &str, record_limit: usize, has_session_column: bool) -> Self {
        let mut table = Self::default();
        for line in snapshot.lines() {
            let text = line.trim_start();
            let Some((pid, rest)) = text.split_once(char::is_whitespace) else {
                continue;
            };
            let Some((parent, remaining)) = rest.trim_start().split_once(char::is_whitespace)
            else {
                continue;
            };
            let (Ok(pid), Ok(parent)) = (pid.parse::<u32>(), parent.parse::<u32>()) else {
                continue;
            };
            let (session_id, remaining) = if has_session_column {
                let Some((session_id, remaining)) =
                    remaining.trim_start().split_once(char::is_whitespace)
                else {
                    continue;
                };
                let Ok(session_id) = session_id.parse::<u32>() else {
                    continue;
                };
                (session_id, remaining)
            } else {
                #[cfg(any(target_os = "macos", target_os = "ios"))]
                {
                    let session_id = match process_session_id(pid) {
                        Ok(Some(session_id)) => session_id,
                        Ok(None) => continue,
                        Err(_) => {
                            table.session_ids_incomplete = true;
                            0
                        }
                    };
                    (session_id, remaining)
                }
                #[cfg(not(any(target_os = "macos", target_os = "ios")))]
                {
                    unreachable!("OS session id resolution is Darwin-only")
                }
            };
            let remaining = remaining.trim_start();
            let (groups, command) = parse_terminal_process_groups(remaining)
                .map_or((None, remaining), |(groups, command)| {
                    (Some(groups), command)
                });
            table.children.entry(parent).or_default().push(pid);
            if let Some(groups) = groups {
                table.terminal_groups.insert(pid, groups);
            }
            if let Some(provider) = classify_agent(command) {
                table.agents.insert(pid, provider);
            }
            if table.records.len() < record_limit {
                table.records.push(ProcessRecord {
                    pid,
                    parent_pid: parent,
                    session_id,
                    command: bounded_process_command(command),
                });
            } else {
                table.records_truncated = true;
            }
        }
        table
    }

    fn nearest_agent(&self, root_pid: u32) -> Option<AgentCandidate> {
        let mut queue = VecDeque::from([root_pid]);
        let mut seen = HashSet::new();
        while let Some(pid) = queue.pop_front() {
            if !seen.insert(pid) {
                continue;
            }
            if let Some(provider) = self.agents.get(&pid) {
                return Some(AgentCandidate {
                    pid,
                    provider: *provider,
                });
            }
            if let Some(children) = self.children.get(&pid) {
                queue.extend(children.iter().copied());
            }
        }
        None
    }

    /// `root_pid` and every process the census shows descending from it.
    fn tree_members(&self, root_pid: u32) -> Vec<u32> {
        let mut queue = VecDeque::from([root_pid]);
        let mut seen = HashSet::new();
        let mut members = Vec::new();
        while let Some(pid) = queue.pop_front() {
            if !seen.insert(pid) {
                continue;
            }
            members.push(pid);
            if let Some(children) = self.children.get(&pid) {
                queue.extend(children.iter().copied());
            }
        }
        members
    }

    fn nearest_foreground(&self, root_pid: u32) -> Option<u32> {
        let mut queue = VecDeque::from([root_pid]);
        let mut seen = HashSet::new();
        while let Some(pid) = queue.pop_front() {
            if !seen.insert(pid) {
                continue;
            }
            if self.terminal_groups.get(&pid).is_some_and(|groups| {
                groups.process_group > 0
                    && groups.process_group == groups.foreground_process_group
                    && u32::try_from(groups.process_group) == Ok(pid)
            }) {
                return Some(pid);
            }
            if let Some(children) = self.children.get(&pid) {
                queue.extend(children.iter().copied());
            }
        }
        None
    }
}

fn parse_terminal_process_groups(input: &str) -> Option<(TerminalProcessGroups, &str)> {
    let (process_group, rest) = input.split_once(char::is_whitespace)?;
    let (foreground_process_group, command) = rest.trim_start().split_once(char::is_whitespace)?;
    Some((
        TerminalProcessGroups {
            process_group: process_group.parse().ok()?,
            foreground_process_group: foreground_process_group.parse().ok()?,
        },
        command.trim_start(),
    ))
}

fn bounded_process_command(command: &str) -> String {
    let mut end = command.len().min(MAX_COMMAND_BYTES);
    while !command.is_char_boundary(end) {
        end -= 1;
    }
    command[..end].to_string()
}

#[derive(Clone, Copy)]
struct AgentCandidate {
    pid: u32,
    provider: AgentProvider,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_sources::*;
    use crate::wire::{
        IO_TIMEOUT, RESPONSE_HEADER_BYTES, SamplerResponse, decode_response, encode_response,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    #[test]
    fn process_tree_uses_the_nearest_real_agent_process() {
        let snapshot = "\
100 1 100 100 100 /bin/zsh -l
110 100 100 110 110 /bin/zsh -lic claude
120 110 100 120 120 /usr/bin/node /opt/codex/bin/codex
130 120 100 130 130 /opt/codex/bin/codex worker
";
        let table = ProcessTable::parse(snapshot);
        let agent = table.nearest_agent(100).unwrap();
        assert_eq!(agent.pid, 120);
        assert_eq!(agent.provider, AgentProvider::Codex);
        assert_eq!(classify_agent("/bin/zsh -lic claude"), None);
    }

    #[test]
    fn foreground_process_follows_the_session_terminal_group() {
        let table = ProcessTable::parse(
            "\
88266 1 88266 88266 0 /app/session __serve term-desk -- zsh -l
88268 88266 88266 88268 26011 zsh -l
26011 88268 88266 26011 26011 ssh rts@211.181.122.124
",
        );

        assert_eq!(table.nearest_foreground(88268), Some(26011));
    }

    #[test]
    fn background_ssh_does_not_replace_the_local_foreground_shell() {
        let table = ProcessTable::parse(
            "\
100 1 100 100 100 zsh -l
110 100 100 110 100 ssh -N remote
",
        );

        assert_eq!(table.nearest_foreground(100), Some(100));
    }

    #[test]
    fn process_table_carries_session_ids_and_detects_record_truncation() {
        let table = ProcessTable::parse_with_record_limit(
            "\
100 1 100 100 100 zsh -l
110 100 100 110 100 ssh -N remote
",
            1,
        );

        assert_eq!(table.records.len(), 1);
        assert_eq!(table.records[0].session_id, 100);
        assert!(table.records_truncated);
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn darwin_process_table_resolves_the_posix_session_id_from_the_os() {
        let pid = std::process::id();
        let table = ProcessTable::parse_with_os_session_ids(&format!(
            "{pid} 1 {pid} {pid} /bin/test-process"
        ));

        assert!(!table.session_ids_incomplete);
        assert_eq!(table.records.len(), 1);
        assert_eq!(
            table.records[0].session_id,
            process_session_id(pid).unwrap().unwrap()
        );
        assert_ne!(table.records[0].session_id, 0);
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn darwin_process_table_skips_a_process_that_disappeared_after_ps() {
        let table = ProcessTable::parse_with_os_session_ids(
            "2147483647 1 2147483647 2147483647 /bin/already-gone",
        );

        assert!(table.records.is_empty());
        assert!(!table.session_ids_incomplete);
    }

    #[test]
    fn process_tree_members_follow_parent_links_from_the_root() {
        let table = ProcessTable::parse(
            "\
100 1 100 100 100 /bin/zsh -l
110 100 100 110 110 /opt/agents/claude
120 110 100 120 120 /bin/zsh -c cargo test
130 120 100 120 120 cargo test
200 1 200 200 200 /bin/zsh -l
",
        );
        assert_eq!(table.tree_members(100), vec![100, 110, 120, 130]);
        assert_eq!(table.tree_members(120), vec![120, 130]);
        // A root the census has not seen yet is still its own tree.
        assert_eq!(table.tree_members(300), vec![300]);
    }

    #[test]
    fn oversized_unrelated_command_does_not_hide_valid_attach_records() {
        let oversized = "한".repeat(MAX_COMMAND_BYTES);
        let table = ProcessTable::parse(&format!(
            "\
2 1 2 2 2 /opt/unrelated {oversized}
10 1 10 10 10 /app/hebbian-session __serve term-1 -- zsh
11 10 10 11 11 /usr/local/bin/hmux attach healthy
"
        ));
        assert_eq!(table.records.len(), 3);
        assert!(table.records[0].command.len() <= MAX_COMMAND_BYTES);

        let encoded = encode_response(SamplerResponse::Snapshot(ProcessSnapshot {
            revision: 1,
            processes: table.records,
        }))
        .unwrap();
        let header: [u8; RESPONSE_HEADER_BYTES] =
            encoded[..RESPONSE_HEADER_BYTES].try_into().unwrap();
        let SamplerResponse::Snapshot(decoded) =
            decode_response(header, &encoded[RESPONSE_HEADER_BYTES..]).unwrap()
        else {
            panic!("snapshot response expected");
        };
        assert!(decoded.processes[1].command.contains("__serve term-1"));
        assert!(decoded.processes[2].command.contains("hmux attach healthy"));
    }

    #[test]
    fn explicit_fresh_snapshots_never_reuse_the_freshness_cache() {
        let source = Arc::new(CountingSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable::default(),
        });
        let state = SharedSamplerState::new(Duration::from_secs(30), source.clone());

        assert_eq!(state.process_snapshot().unwrap().revision, 1);
        assert_eq!(state.process_snapshot().unwrap().revision, 1);
        assert_eq!(state.fresh_process_snapshot().unwrap().revision, 2);
        assert_eq!(state.fresh_process_snapshot().unwrap().revision, 3);
        assert_eq!(source.samples.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn explicit_fresh_snapshot_fails_closed_after_record_truncation() {
        let source = Arc::new(CountingSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable {
                records_truncated: true,
                ..ProcessTable::default()
            },
        });
        let state = SharedSamplerState::new(Duration::from_secs(30), source.clone());

        // Preserve the existing observational API: cached callers still get
        // the bounded projection they got before this safety API existed.
        assert!(state.process_snapshot().is_ok());
        let error = state.fresh_process_snapshot().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(source.samples.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn complete_census_rejects_a_recent_snapshot_from_before_the_required_process() {
        let source = Arc::new(AppearingProcessSource {
            samples: AtomicUsize::new(0),
            pid: 42,
        });
        let state = SharedSamplerState::new(Duration::from_secs(30), source.clone());

        assert_eq!(state.process_snapshot().unwrap().revision, 1);
        let complete = state
            .complete_process_snapshot_containing(42, MAX_COMPLETE_SNAPSHOT_AGE)
            .unwrap();
        assert_eq!(complete.revision, 2);
        assert!(complete.processes.iter().any(|process| process.pid == 42));
        assert_eq!(
            state
                .complete_process_snapshot_containing(42, MAX_COMPLETE_SNAPSHOT_AGE)
                .unwrap()
                .revision,
            2
        );
        assert_eq!(source.samples.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn complete_census_never_reuses_an_incomplete_snapshot() {
        let source = Arc::new(CountingSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable {
                records: vec![ProcessRecord {
                    pid: 42,
                    parent_pid: 1,
                    session_id: 42,
                    command: "/bin/sh".into(),
                }],
                records_truncated: true,
                ..ProcessTable::default()
            },
        });
        let state = SharedSamplerState::new(Duration::from_secs(30), source.clone());

        assert_eq!(state.process_snapshot().unwrap().revision, 1);
        let error = state
            .complete_process_snapshot_containing(42, MAX_COMPLETE_SNAPSHOT_AGE)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(source.samples.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn process_census_runs_outside_the_shared_state_lock() {
        let pid = std::process::id();
        let (refresh_started_tx, refresh_started_rx) = std::sync::mpsc::channel();
        let (release_refresh_tx, release_refresh_rx) = std::sync::mpsc::channel();
        let source = Arc::new(BlockingRefreshSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable {
                children: HashMap::new(),
                agents: HashMap::from([(pid, AgentProvider::Codex)]),
                terminal_groups: HashMap::new(),
                records: vec![ProcessRecord {
                    pid,
                    parent_pid: 1,
                    session_id: pid,
                    command: "/opt/agents/codex".into(),
                }],
                records_truncated: false,
                session_ids_incomplete: false,
            },
            fail_refresh: false,
            refresh_started: Mutex::new(Some(refresh_started_tx)),
            release_refresh: Mutex::new(release_refresh_rx),
        });
        let state = Arc::new(SharedSamplerState::new(Duration::ZERO, source.clone()));
        assert!(state.agent_process(pid).unwrap().is_some());

        let refresh_state = Arc::clone(&state);
        let refresh = thread::spawn(move || refresh_state.process_snapshot());
        refresh_started_rx
            .recv_timeout(Duration::from_secs(1))
            .unwrap();

        let (agent_result_tx, agent_result_rx) = std::sync::mpsc::channel();
        let agent_state = Arc::clone(&state);
        let agent = thread::spawn(move || {
            agent_result_tx
                .send(agent_state.agent_process(pid))
                .unwrap();
        });
        let agent_result = agent_result_rx.recv_timeout(Duration::from_secs(1));
        release_refresh_tx.send(()).unwrap();
        assert!(agent_result.unwrap().unwrap().is_some());
        agent.join().unwrap();
        assert!(refresh.join().unwrap().is_ok());
        assert_eq!(source.samples.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn concurrent_fresh_census_fails_instead_of_returning_cached_records() {
        let (refresh_started_tx, refresh_started_rx) = std::sync::mpsc::channel();
        let (release_refresh_tx, release_refresh_rx) = std::sync::mpsc::channel();
        let source = Arc::new(BlockingRefreshSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable::default(),
            fail_refresh: false,
            refresh_started: Mutex::new(Some(refresh_started_tx)),
            release_refresh: Mutex::new(release_refresh_rx),
        });
        let state = Arc::new(SharedSamplerState::new(
            Duration::from_secs(30),
            source.clone(),
        ));
        assert_eq!(state.process_snapshot().unwrap().revision, 1);

        let refresh_state = Arc::clone(&state);
        let refresh = thread::spawn(move || refresh_state.fresh_process_snapshot());
        refresh_started_rx
            .recv_timeout(Duration::from_secs(1))
            .unwrap();

        let error = state.fresh_process_snapshot().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        release_refresh_tx.send(()).unwrap();
        assert_eq!(refresh.join().unwrap().unwrap().revision, 2);
        assert_eq!(source.samples.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn concurrent_complete_census_never_reuses_cached_records_after_failure() {
        let (refresh_started_tx, refresh_started_rx) = std::sync::mpsc::channel();
        let (release_refresh_tx, release_refresh_rx) = std::sync::mpsc::channel();
        let source = Arc::new(BlockingRefreshSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable::default(),
            fail_refresh: true,
            refresh_started: Mutex::new(Some(refresh_started_tx)),
            release_refresh: Mutex::new(release_refresh_rx),
        });
        let state = Arc::new(SharedSamplerState::new(
            Duration::from_secs(30),
            source.clone(),
        ));
        assert_eq!(state.process_snapshot().unwrap().revision, 1);
        thread::sleep(Duration::from_millis(5));

        let refresh_state = Arc::clone(&state);
        let refresh = thread::spawn(move || {
            refresh_state.complete_process_snapshot_containing(42, Duration::from_millis(1))
        });
        refresh_started_rx
            .recv_timeout(Duration::from_secs(1))
            .unwrap();

        let concurrent_state = Arc::clone(&state);
        let concurrent = thread::spawn(move || {
            concurrent_state.complete_process_snapshot_containing(42, Duration::from_millis(1))
        });
        thread::sleep(Duration::from_millis(20));
        assert!(!concurrent.is_finished());
        release_refresh_tx.send(()).unwrap();

        assert!(refresh.join().unwrap().is_err());
        assert!(concurrent.join().unwrap().is_err());
        assert_eq!(source.samples.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn panicking_complete_census_releases_waiters_and_allows_recovery() {
        let (refresh_started_tx, refresh_started_rx) = std::sync::mpsc::channel();
        let (release_refresh_tx, release_refresh_rx) = std::sync::mpsc::channel();
        let source = Arc::new(PanickingRefreshSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable {
                records: vec![ProcessRecord {
                    pid: 42,
                    parent_pid: 1,
                    session_id: 42,
                    command: "/bin/sh".into(),
                }],
                ..ProcessTable::default()
            },
            refresh_started: Mutex::new(Some(refresh_started_tx)),
            release_refresh: Mutex::new(release_refresh_rx),
        });
        let state = Arc::new(SharedSamplerState::new(
            Duration::from_secs(30),
            source.clone(),
        ));
        assert_eq!(state.process_snapshot().unwrap().revision, 1);
        thread::sleep(Duration::from_millis(5));

        let refresh_state = Arc::clone(&state);
        let refresh = thread::spawn(move || {
            refresh_state.complete_process_snapshot_containing(42, Duration::from_millis(1))
        });
        refresh_started_rx
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        let waiter_state = Arc::clone(&state);
        let waiter = thread::spawn(move || {
            waiter_state.complete_process_snapshot_containing(42, Duration::from_millis(1))
        });
        thread::sleep(Duration::from_millis(20));
        assert!(!waiter.is_finished());
        release_refresh_tx.send(()).unwrap();

        assert!(refresh.join().unwrap().is_err());
        assert!(waiter.join().unwrap().is_err());
        assert_eq!(
            state
                .complete_process_snapshot_containing(42, MAX_COMPLETE_SNAPSHOT_AGE)
                .unwrap()
                .revision,
            2
        );
        assert_eq!(source.samples.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn complete_census_wait_is_bounded_and_does_not_stick_the_sampler() {
        let (refresh_started_tx, refresh_started_rx) = std::sync::mpsc::channel();
        let (release_refresh_tx, release_refresh_rx) = std::sync::mpsc::channel();
        let source = Arc::new(BlockingRefreshSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable {
                records: vec![ProcessRecord {
                    pid: 42,
                    parent_pid: 1,
                    session_id: 42,
                    command: "/bin/sh".into(),
                }],
                ..ProcessTable::default()
            },
            fail_refresh: false,
            refresh_started: Mutex::new(Some(refresh_started_tx)),
            release_refresh: Mutex::new(release_refresh_rx),
        });
        let state = Arc::new(SharedSamplerState::new(
            Duration::from_secs(30),
            source.clone(),
        ));
        assert_eq!(state.process_snapshot().unwrap().revision, 1);
        thread::sleep(Duration::from_millis(5));

        let refresh_state = Arc::clone(&state);
        let refresh = thread::spawn(move || refresh_state.fresh_process_snapshot());
        refresh_started_rx
            .recv_timeout(Duration::from_secs(1))
            .unwrap();

        let started = Instant::now();
        let error = state
            .complete_process_snapshot_containing(42, Duration::from_millis(1))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < IO_TIMEOUT);

        release_refresh_tx.send(()).unwrap();
        assert_eq!(refresh.join().unwrap().unwrap().revision, 2);
        assert_eq!(
            state
                .complete_process_snapshot_containing(42, MAX_COMPLETE_SNAPSHOT_AGE)
                .unwrap()
                .revision,
            2
        );
        assert_eq!(source.samples.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn sample_failures_are_coalesced_for_the_freshness_window() {
        let source = Arc::new(FailingSource {
            samples: AtomicUsize::new(0),
        });
        let state = SharedSamplerState::new(Duration::from_secs(30), source.clone());

        assert!(state.agent_process(std::process::id()).is_err());
        assert!(state.agent_process(std::process::id()).is_err());
        assert!(state.process_snapshot().is_err());
        assert_eq!(source.samples.load(Ordering::SeqCst), 1);
    }

    fn table_containing(pid: u32) -> ProcessTable {
        ProcessTable {
            records: vec![ProcessRecord {
                pid,
                parent_pid: 1,
                session_id: pid,
                command: "/bin/sh".into(),
            }],
            ..ProcessTable::default()
        }
    }

    #[test]
    fn observation_census_outlasts_a_loaded_machine_but_strict_census_stays_tight() {
        let mut slow = CommandSpec::new("/bin/sh");
        slow.args(["-c", "sleep 1.5; printf census"]);

        assert_eq!(
            bounded_census_output(&slow, RefreshKind::Cached.sample_timeout()).unwrap(),
            "census"
        );
        assert_eq!(
            bounded_census_output(&slow, RefreshKind::Fresh.sample_timeout())
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn failed_census_keeps_the_last_table_for_observers_until_it_is_too_old() {
        let pid = std::process::id();
        let source = Arc::new(FailsAfterFirstSource {
            samples: AtomicUsize::new(0),
            table: table_containing(pid),
        });
        let state = SharedSamplerState::new(Duration::ZERO, source.clone());

        assert_eq!(state.process_snapshot().unwrap().revision, 1);
        // Zero freshness makes this poll run a census, and that census fails.
        assert_eq!(state.process_snapshot().unwrap().revision, 1);
        assert_eq!(source.samples.load(Ordering::SeqCst), 2);

        // Destructive callers still fail closed on the same failure.
        assert!(state.fresh_process_snapshot().is_err());
        assert!(
            state
                .complete_process_snapshot_containing(pid, MAX_COMPLETE_SNAPSHOT_AGE)
                .is_err()
        );

        state.lock().unwrap().table_sampled_at =
            Instant::now().checked_sub(MAX_OBSERVATION_STALENESS + Duration::from_secs(1));
        assert!(state.process_snapshot().is_err());
    }

    #[test]
    fn failed_strict_census_does_not_disturb_observers() {
        let pid = std::process::id();
        let source = Arc::new(FailsAfterFirstSource {
            samples: AtomicUsize::new(0),
            table: table_containing(pid),
        });
        let state = SharedSamplerState::new(Duration::from_secs(30), source.clone());

        assert_eq!(state.process_snapshot().unwrap().revision, 1);
        assert!(state.fresh_process_snapshot().is_err());
        // Without this, each failed strict census sent every polling host to
        // its own private `ps` for the rest of the freshness window.
        assert_eq!(state.process_snapshot().unwrap().revision, 1);
        assert_eq!(source.samples.load(Ordering::SeqCst), 2);
    }
}
