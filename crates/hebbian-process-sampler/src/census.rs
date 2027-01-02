//! The process census: the machine's processes listed in this process into a
//! table, shared by every caller in this process and cached for the freshness
//! window. A command line is read only when a request needs it: for an agent,
//! each level of the tree asked about down to the one that holds it. For
//! load, only possible wait commands. For a snapshot, every process.

use crate::agents::classify_agent;
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
use crate::os::listing;
#[cfg(any(target_os = "macos", target_os = "ios"))]
use crate::os::process_session_id;
use crate::os::{process_cpu_time, process_start_time};
use crate::{
    AgentProcess, AgentProvider, DureWait, ForegroundProcess, ProcessRecord, ProcessSnapshot,
    ProcessTreeUsage,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Every command line one table holds, together. A table with more is not
/// complete, as a longer `ps` output was not.
pub(crate) const MAX_COMMAND_TEXT_BYTES: usize = 8 * 1024 * 1024;

mod reader;
use reader::READER;
pub(crate) const MAX_PROCESS_RECORDS: usize = 131_072;
pub(crate) const MAX_COMMAND_BYTES: usize = 64 * 1024;
/// How long a census that only feeds periodic observation may take, its
/// command lines included, and what a peer is given for it beyond the
/// exchange itself.
///
/// This is wall-clock time, which is what a loaded machine takes away. A peer
/// of an earlier build still runs `ps` for its census: with a run queue ten
/// times the core count, one needing a quarter of a second of CPU took up to
/// three seconds.
pub(crate) const OBSERVATION_SAMPLE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a fresh or complete snapshot may take over its command lines.
/// Idle retirement waits on one while holding the Host's attach gate, so this
/// stays short and fails closed, as the strict `ps` census did.
const STRICT_COMMAND_READ_TIMEOUT: Duration = Duration::from_secs(1);
const COMPLETE_SNAPSHOT_WAIT_TIMEOUT: Duration = Duration::from_millis(1_500);
pub(crate) const MAX_COMPLETE_SNAPSHOT_AGE: Duration = Duration::from_millis(500);
/// How long observers keep the last good table while censuses are failing.
/// Past this the sampler reports unavailable, and clients may observe locally.
pub(crate) const MAX_OBSERVATION_STALENESS: Duration = Duration::from_secs(30);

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
    fn sample(&self) -> io::Result<ProcessTable>;
}

/// The machine's processes, listed in this process ([`listing`]).
pub(crate) struct LiveProcessSource;

impl ProcessSource for LiveProcessSource {
    fn sample(&self) -> io::Result<ProcessTable> {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            let (listed, truncated) = listing::list(MAX_PROCESS_RECORDS)?;
            Ok(ProcessTable::from_listing(listed, truncated))
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "processes cannot be listed on this platform",
        ))
    }
}

/// Which processes' command lines a request needs.
#[derive(Clone, Copy)]
enum Needed {
    /// Those that decide the nearest agent in a tree: each level from its root
    /// down to the first that holds an agent.
    NearestAgentOf(u32),
    /// Only potential CLI launchers below this provider.
    WaitLaunchersOf(u32),
    All,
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

        let refreshed = self.run_refresh(source);
        // Observers keep the last good table; with none left, report why not.
        if kind == RefreshKind::Cached && refreshed.is_err() && self.lock()?.availability().is_ok()
        {
            return Ok(());
        }
        refreshed
    }

    fn run_refresh(&self, source: Arc<dyn ProcessSource>) -> io::Result<()> {
        let sampled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| source.sample()))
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
        let candidate = self.with_command_lines(
            Needed::NearestAgentOf(root_pid),
            OBSERVATION_SAMPLE_TIMEOUT,
            |state| {
                let Some(table) = state.table.as_ref() else {
                    return Ok(None);
                };
                let candidate = table.nearest_agent(root_pid);
                if table.hides_a_nearer_agent(root_pid, candidate.map(|agent| agent.pid)) {
                    // Not "no agent": the `ps` census answered nothing either
                    // when it could not run.
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "a process whose command line could not be read may be the agent",
                    ));
                }
                Ok(candidate)
            },
        )?;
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
        let members = self.with_command_lines(
            Needed::WaitLaunchersOf(root_pid),
            OBSERVATION_SAMPLE_TIMEOUT,
            |state| {
                let table = state
                    .table
                    .as_ref()
                    .ok_or_else(|| io::Error::other("process table unavailable"))?;
                Ok(table.load_members(root_pid))
            },
        )?;
        Ok(tree_usage(members, process_cpu_time))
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
        // The census is as old as `max_age` at most when asked for; reading
        // its command lines after that does not age it.
        let not_before = Instant::now().checked_sub(max_age);
        let source = {
            let mut state = self.lock()?;
            if state.has_recent_complete_table(required_pid, not_before) {
                drop(state);
                return self.complete_snapshot(required_pid, not_before);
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
                drop(state);
                return self.complete_snapshot(required_pid, not_before);
            }
            state.refresh_in_flight = true;
            Arc::clone(&state.source)
        };

        self.run_refresh(source)?;
        self.complete_snapshot(required_pid, not_before)
    }

    fn complete_snapshot(
        &self,
        required_pid: u32,
        not_before: Option<Instant>,
    ) -> io::Result<ProcessSnapshot> {
        self.with_command_lines(Needed::All, STRICT_COMMAND_READ_TIMEOUT, |state| {
            state.require_recent_complete_snapshot(required_pid, not_before)
        })
    }

    fn snapshot(&self, require_complete: bool) -> io::Result<ProcessSnapshot> {
        let timeout = if require_complete {
            STRICT_COMMAND_READ_TIMEOUT
        } else {
            OBSERVATION_SAMPLE_TIMEOUT
        };
        self.with_command_lines(Needed::All, timeout, |state| {
            Self::snapshot_of(state, require_complete)
        })
    }

    fn snapshot_of(state: &SamplerState, require_complete: bool) -> io::Result<ProcessSnapshot> {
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

    /// `answer` from the state once the table holds every command line
    /// `needed` names, within `timeout`. They are read without
    /// the state lock, by this process's reader ([`reader`]), since a read may
    /// wait on the process it reads. Each is kept only for the process
    /// listed: one that exited or whose pid was reused meanwhile shows its
    /// name instead. A census that replaces the table in between leaves the
    /// newer table to read.
    fn with_command_lines<T>(
        &self,
        needed: Needed,
        timeout: Duration,
        answer: impl Fn(&SamplerState) -> io::Result<T>,
    ) -> io::Result<T> {
        let deadline = Instant::now() + timeout;
        loop {
            let unread = {
                let state = self.lock()?;
                let unread = state
                    .table
                    .as_ref()
                    .map(|table| table.unread(needed))
                    .unwrap_or_default();
                if unread.is_empty() {
                    return answer(&state);
                }
                unread
            };
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the command lines a process census needed could not be read in time",
                ));
            }
            let read = READER.read(unread, deadline);
            let mut state = self.lock()?;
            if let Some(table) = state.table.as_mut() {
                for read in read {
                    table.learn(read);
                }
            }
        }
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

    /// Whether the table is complete, holds `required_pid` and was sampled no
    /// earlier than `not_before`.
    fn has_recent_complete_table(&self, required_pid: u32, not_before: Option<Instant>) -> bool {
        !self.last_sample_failed
            && self.sampled_at.is_some_and(|sampled_at| {
                not_before.is_none_or(|not_before| sampled_at >= not_before)
            })
            && self.table.as_ref().is_some_and(|table| {
                !table.records_truncated
                    && !table.session_ids_incomplete
                    && table
                        .records
                        .iter()
                        .any(|process| process.pid == required_pid)
            })
    }

    fn require_recent_complete_snapshot(
        &self,
        required_pid: u32,
        not_before: Option<Instant>,
    ) -> io::Result<ProcessSnapshot> {
        if self.has_recent_complete_table(required_pid, not_before) {
            let table = self.table.as_ref().expect("process table checked above");
            return Ok(ProcessSnapshot {
                revision: self.revision,
                processes: table.records.clone(),
            });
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

#[derive(Clone, Copy)]
struct LoadMember {
    pid: u32,
    program_key: u64,
    waiting: bool,
}

/// An exec keeps the pid and start time. Compare the OS short name too,
/// even after a command line read replaces it for display. A name can
/// change for other reasons, so this only restarts the silence clock.
#[cfg(any(target_os = "macos", target_os = "linux", windows, test))]
fn program_key(start_time: Option<u64>, name: &str) -> u64 {
    let mut key = DefaultHasher::new();
    (start_time, name).hash(&mut key);
    key.finish()
}

/// Only live members count. A child that exited since the census takes
/// neither its CPU nor its wait with it. Keep the root first and sort the
/// others so that a different listing order never restarts the quiet hour.
fn tree_usage(
    mut members: Vec<LoadMember>,
    cpu: impl Fn(u32) -> Option<Duration>,
) -> Option<ProcessTreeUsage> {
    use std::num::NonZeroU64;

    let (root, rest) = members.split_first_mut()?;
    let mut cpu_time = cpu(root.pid)?;
    let mut process_count = 1;
    let mut waiting = false;
    let mut key = DefaultHasher::new();
    (root.pid, root.program_key).hash(&mut key);
    rest.sort_unstable_by_key(|member| member.pid);
    for member in rest {
        if let Some(time) = cpu(member.pid) {
            process_count += 1;
            cpu_time = cpu_time.saturating_add(time);
            (member.pid, member.program_key).hash(&mut key);
            waiting |= member.waiting;
        }
    }
    Some(ProcessTreeUsage {
        process_count,
        cpu_time,
        quiet_key: if waiting {
            None
        } else {
            NonZeroU64::new(key.finish().max(1))
        },
    })
}

#[derive(Clone, Default)]
pub(crate) struct ProcessTable {
    pub(crate) children: HashMap<u32, Vec<u32>>,
    /// The agents among the processes whose command lines are read.
    pub(crate) agents: HashMap<u32, AgentProvider>,
    pub(crate) terminal_groups: HashMap<u32, TerminalProcessGroups>,
    pub(crate) records: Vec<ProcessRecord>,
    pub(crate) records_truncated: bool,
    pub(crate) session_ids_incomplete: bool,
    /// Listed processes whose command lines are not read yet.
    pub(crate) unread: HashMap<u32, Unread>,
    /// Processes shown by name because the read of their command line is
    /// stuck: any of them may be an agent.
    pub(crate) hidden: HashSet<u32>,
    /// Index and private observations that stay out of process snapshots.
    pub(crate) record_of: HashMap<u32, Entry>,
    pub(crate) command_bytes: usize,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Entry {
    index: usize,
    program_key: u64,
    wait: Option<DureWait>,
    #[cfg(windows)]
    control_plane: bool,
}

/// What a listed process's command line is read against later.
#[derive(Clone)]
pub(crate) struct Unread {
    start_time: Option<u64>,
    /// Its short name and whether it is a zombie, shown when its command line
    /// can't be read.
    name: String,
    zombie: bool,
}

impl Unread {
    /// The command line of `pid` while it is still the process listed. A pid
    /// reused before or during the read starts later, so one check after it
    /// tells.
    fn read_command_line(&self, pid: u32) -> Option<(String, Option<DureWait>)> {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        return listing::command_line(pid)
            .filter(|_| self.start_time.is_some() && process_start_time(pid) == self.start_time);
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = pid;
            None
        }
    }

    fn shown_without_command_line(&self) -> String {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        return listing::shown_without_command_line(&self.name, self.zombie);
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        self.name.clone()
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct TerminalProcessGroups {
    pub(crate) process_group: i32,
    pub(crate) foreground_process_group: i32,
}

impl ProcessTable {
    /// A table of `listed` processes, none of whose command lines is read yet.
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn from_listing(listed: Vec<listing::Listed>, truncated: bool) -> Self {
        let mut table = Self {
            records_truncated: truncated,
            ..Self::default()
        };
        for process in listed {
            let session_id = match process.session_id {
                Some(session_id) => session_id,
                #[cfg(target_os = "macos")]
                None => match process_session_id(process.pid) {
                    Ok(Some(session_id)) => session_id,
                    // It exited after it was listed.
                    Ok(None) => continue,
                    Err(_) => {
                        table.session_ids_incomplete = true;
                        0
                    }
                },
                #[cfg(not(target_os = "macos"))]
                None => {
                    table.session_ids_incomplete = true;
                    0
                }
            };
            table
                .children
                .entry(process.parent_pid)
                .or_default()
                .push(process.pid);
            table.terminal_groups.insert(
                process.pid,
                TerminalProcessGroups {
                    process_group: process.process_group,
                    foreground_process_group: process.foreground_process_group,
                },
            );
            table.record_of.insert(
                process.pid,
                Entry {
                    index: table.records.len(),
                    program_key: program_key(process.start_time, &process.name),
                    wait: None,
                    #[cfg(windows)]
                    control_plane: process.name.eq_ignore_ascii_case("dure-control-plane"),
                },
            );
            table.records.push(ProcessRecord {
                pid: process.pid,
                parent_pid: process.parent_pid,
                session_id,
                command: String::new(),
            });
            table.unread.insert(
                process.pid,
                Unread {
                    start_time: process.start_time,
                    name: process.name,
                    zombie: process.zombie,
                },
            );
        }
        table
    }

    /// The processes `needed` names whose command lines are not read yet.
    fn unread(&self, needed: Needed) -> Vec<(u32, Unread)> {
        let unread = |pid: u32| self.unread.get(&pid).map(|unread| (pid, unread.clone()));
        match needed {
            Needed::NearestAgentOf(root_pid) => {
                // The shallowest level still unread, unless a level above it
                // already holds an agent: `nearest_agent` looks no deeper.
                let mut seen = HashSet::from([root_pid]);
                let mut level = vec![root_pid];
                while !level.is_empty() {
                    let unread: Vec<_> = level.iter().copied().filter_map(unread).collect();
                    if !unread.is_empty() {
                        return unread;
                    }
                    if level.iter().any(|pid| self.agents.contains_key(pid)) {
                        return Vec::new();
                    }
                    level = level
                        .iter()
                        .filter_map(|pid| self.children.get(pid))
                        .flatten()
                        .copied()
                        .filter(|pid| seen.insert(*pid))
                        .collect();
                }
                Vec::new()
            }
            Needed::WaitLaunchersOf(root) => self
                .tree_members(root)
                .into_iter()
                .skip(1)
                .filter_map(|pid| {
                    let process = self.unread.get(&pid)?;
                    (!process.zombie && DureWait::possible_launcher(&process.name))
                        .then(|| (pid, process.clone()))
                })
                .collect(),
            Needed::All => self.unread.keys().copied().filter_map(unread).collect(),
        }
    }

    /// `command` read for `pid`, kept while `pid` is still the process this
    /// table listed with `start_time`.
    fn learn(&mut self, read: reader::Read) {
        let reader::Read {
            pid,
            start_time,
            command,
            stuck,
            wait,
        } = read;
        if self
            .unread
            .get(&pid)
            .is_none_or(|unread| unread.start_time != start_time)
        {
            return;
        }
        self.unread.remove(&pid);
        if stuck {
            self.hidden.insert(pid);
        }
        if let Some(provider) = classify_agent(&command) {
            self.agents.insert(pid, provider);
        }
        let command = bounded_process_command(&command);
        let Some(entry) = self.record_of.get_mut(&pid) else {
            return;
        };
        entry.wait = wait;
        let Some(record) = self.records.get_mut(entry.index) else {
            return;
        };
        if self.command_bytes.saturating_add(command.len()) > MAX_COMMAND_TEXT_BYTES {
            self.records_truncated = true;
            return;
        }
        self.command_bytes += command.len();
        record.command = command;
    }

    /// A table from `ps -axo pid=,ppid=,sid=,pgid=,tpgid=,command=` output,
    /// every command line read.
    #[cfg(test)]
    pub(crate) fn parse(snapshot: &str) -> Self {
        Self::parse_with_record_limit(snapshot, MAX_PROCESS_RECORDS)
    }

    #[cfg(test)]
    fn parse_with_record_limit(snapshot: &str, record_limit: usize) -> Self {
        Self::parse_with_layout(snapshot, record_limit, true)
    }

    /// The same without the `sid` column, from `getsid` instead, as macOS's
    /// `ps` has none.
    #[cfg(all(test, any(target_os = "macos", target_os = "ios")))]
    fn parse_with_os_session_ids(snapshot: &str) -> Self {
        Self::parse_with_layout(snapshot, MAX_PROCESS_RECORDS, false)
    }

    #[cfg(test)]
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

    /// Whether a process hidden by a stuck read comes before `found` as
    /// `nearest_agent` searches, or anywhere in the tree when it found none:
    /// then the nearest agent is not known.
    fn hides_a_nearer_agent(&self, root_pid: u32, found: Option<u32>) -> bool {
        if self.hidden.is_empty() {
            return false;
        }
        let mut queue = VecDeque::from([root_pid]);
        let mut seen = HashSet::new();
        while let Some(pid) = queue.pop_front() {
            if Some(pid) == found {
                return false;
            }
            if !seen.insert(pid) {
                continue;
            }
            if self.hidden.contains(&pid) {
                return true;
            }
            if let Some(children) = self.children.get(&pid) {
                queue.extend(children.iter().copied());
            }
        }
        false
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

    fn turn_has_command(&self, pid: u32) -> bool {
        let Some(children) = self.children.get(&pid) else {
            return false;
        };
        // On Windows the CLI starts a gateway to hold the queue connection.
        // The command runs alongside it only after the turn is granted.
        #[cfg(windows)]
        if let [only] = children.as_slice()
            && self
                .record_of
                .get(only)
                .is_some_and(|entry| entry.control_plane)
        {
            return false;
        }
        !children.is_empty()
    }

    fn load_members(&self, root_pid: u32) -> Vec<LoadMember> {
        self.tree_members(root_pid)
            .into_iter()
            .map(|pid| {
                let entry = self.record_of.get(&pid).copied().unwrap_or_default();
                LoadMember {
                    pid,
                    program_key: entry.program_key,
                    waiting: pid != root_pid
                        && entry
                            .wait
                            .is_some_and(|wait| wait.waiting(self.turn_has_command(pid))),
                }
            })
            .collect()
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

#[cfg(test)]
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
    #[cfg(unix)]
    use crate::wire::{RESPONSE_HEADER_BYTES, SamplerResponse, decode_response, encode_response};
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
    fn a_quiet_tree_compares_live_members_and_their_start_times_in_any_order() {
        let member = |pid, start| LoadMember {
            pid,
            program_key: program_key(Some(start), "sh"),
            waiting: false,
        };
        let key = |members| {
            tree_usage(members, |pid| (pid != 19).then_some(Duration::ZERO))
                .unwrap()
                .quiet_key
        };
        let root = member(10, 1);
        let helper = member(11, 2);
        let command = member(12, 3);
        let first = key(vec![root, helper, command]);
        assert!(first.is_some());
        let exited_wait = LoadMember {
            waiting: true,
            ..member(19, 2)
        };
        assert_eq!(first, key(vec![root, exited_wait, command, helper]));
        assert_ne!(first, key(vec![root, helper, member(13, 3)]));
        assert_ne!(first, key(vec![root, helper, member(12, 4)]));
    }

    #[test]
    fn a_queued_turn_explains_silence_until_it_starts_its_command() {
        let mut table = ProcessTable::default();
        table.children.insert(10, vec![11, 12]);
        table.record_of.insert(
            11,
            Entry {
                wait: Some(DureWait::Turn),
                ..Entry::default()
            },
        );
        let usage = |table: &ProcessTable| {
            tree_usage(table.load_members(10), |_| Some(Duration::from_secs(1))).unwrap()
        };
        let queued = usage(&table);
        assert_eq!(queued.quiet_key, None);
        assert_eq!(queued.process_count, 3);
        assert_eq!(queued.cpu_time, Duration::from_secs(3));
        table.children.insert(10, vec![11]);
        table.children.insert(11, vec![13]);
        let running = usage(&table);
        assert_eq!(running.process_count, queued.process_count);
        assert!(running.quiet_key.is_some());
        table.record_of.get_mut(&11).unwrap().wait = Some(DureWait::Wait);
        assert_eq!(usage(&table).quiet_key, None);
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_turn_opens_its_gateway_before_it_starts_the_command() {
        let process = |pid, parent_pid, name: &str| listing::Listed {
            pid,
            parent_pid,
            name: name.to_owned(),
            start_time: Some(1),
            process_group: 0,
            foreground_process_group: -1,
            session_id: Some(0),
            zombie: false,
        };
        let mut table = ProcessTable::from_listing(
            vec![
                process(11, 10, "node"),
                process(12, 11, "dure-control-plane"),
            ],
            false,
        );
        table.record_of.get_mut(&11).unwrap().wait = Some(DureWait::Turn);
        let sample = |table: &ProcessTable| {
            tree_usage(table.load_members(10), |_| Some(Duration::ZERO)).unwrap()
        };
        let queued = sample(&table);
        assert_eq!(queued.process_count, 3);
        assert_eq!(queued.quiet_key, None);
        table.children.get_mut(&11).unwrap().push(13);
        assert!(sample(&table).quiet_key.is_some());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_new_program_in_the_same_process_starts_its_own_quiet_hour() {
        use std::io::Write as _;
        use std::process::{Command, Stdio};

        let mut child = Command::new("/bin/sh")
            .args(["-c", "read -r line && exec /bin/cat"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        let listed = || {
            // Exclude children of other tests running in parallel.
            listing::list(MAX_PROCESS_RECORDS)
                .unwrap()
                .0
                .into_iter()
                .find(|process| process.pid == pid)
                .unwrap()
        };
        let sample = |process| {
            let table = ProcessTable::from_listing(vec![process], false);
            let usage =
                tree_usage(table.load_members(std::process::id()), process_cpu_time).unwrap();
            assert_eq!(usage.process_count, 2);
            usage.quiet_key.unwrap()
        };
        let shell = sample(listed());
        child.stdin.as_mut().unwrap().write_all(b"go\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let cat = loop {
            let process = listed();
            if process.name == "cat" {
                break sample(process);
            }
            assert!(Instant::now() < deadline, "the shell did not exec cat");
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(cat, sample(listed()));
        assert!(child.wait().unwrap().success());
        assert_ne!(shell, cat);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_live_wait_is_recognized_through_the_load_reader() {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        // On Linux the runtime names its main thread MainThread while
        // argv[0] still says node. Model both names without a runtime dependency.
        let scratch = tempfile::tempdir().unwrap();
        let launcher = scratch.path().join("MainThread");
        std::os::unix::fs::symlink("/bin/sh", &launcher).unwrap();
        let cli = scratch.path().join("a path/dure.mjs");
        std::fs::create_dir(cli.parent().unwrap()).unwrap();
        std::fs::write(&cli, "read -r line || exit 0\n").unwrap();
        let mut child = Command::new(launcher)
            .arg0("node")
            .arg(cli)
            .arg("wait")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        // Exclude any children of tests running in parallel.
        let (mut listed, _) = listing::list(MAX_PROCESS_RECORDS).unwrap();
        listed.retain(|process| process.pid == child.id());
        let source = CountingSource {
            samples: AtomicUsize::new(0),
            table: ProcessTable::from_listing(listed, false),
        };
        let sampler = SharedSamplerState::new(Duration::ZERO, Arc::new(source));
        let result = sampler.process_tree_usage(std::process::id());
        // wait closes stdin so the fixture can finish.
        assert!(child.wait().unwrap().success());
        let usage = result.unwrap().unwrap();
        assert_eq!(usage.process_count, 2);
        assert_eq!(usage.quiet_key, None);
    }

    #[test]
    fn load_samples_only_request_arguments_for_possible_waits_below_the_root() {
        let mut table = ProcessTable::default();
        table.children.insert(10, vec![11, 12]);
        table.children.insert(11, vec![13]);
        for (pid, name) in [
            (10, "node"),
            (11, "sh"),
            (12, "cat"),
            (13, "node"),
            (14, "dure"),
        ] {
            table.unread.insert(
                pid,
                Unread {
                    start_time: Some(1),
                    name: name.into(),
                    zombie: false,
                },
            );
        }
        let asked = table.unread(Needed::WaitLaunchersOf(10));
        assert_eq!(asked.iter().map(|(pid, _)| *pid).collect::<Vec<_>>(), [13]);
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

    #[cfg(unix)]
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
                ..ProcessTable::default()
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
        assert!(started.elapsed() < Duration::from_secs(2));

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

    /// Rows of `table` for `root_pid`'s tree, as `ps -o pid,ppid,sid,pgid,tpgid,command`
    /// shows them.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn tree_rows(
        table: &ProcessTable,
        root_pid: u32,
    ) -> std::collections::BTreeSet<(u32, u32, u32, i32, i32, String)> {
        table
            .tree_members(root_pid)
            .into_iter()
            .filter_map(|pid| {
                let record = table.records.iter().find(|record| record.pid == pid)?;
                let groups = table.terminal_groups.get(&pid)?;
                Some((
                    pid,
                    record.parent_pid,
                    record.session_id,
                    groups.process_group,
                    groups.foreground_process_group,
                    record.command.clone(),
                ))
            })
            .collect()
    }

    /// The processes a test started, each stopped by the pid it recorded.
    #[cfg(unix)]
    struct Started(Vec<u32>);

    #[cfg(unix)]
    impl Started {
        fn stop(&mut self) {
            for pid in self.0.drain(..) {
                if let Ok(pid) = libc::pid_t::try_from(pid) {
                    // SAFETY: a signal to a process this test started.
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
            }
        }
    }

    #[cfg(unix)]
    impl Drop for Started {
        fn drop(&mut self) {
            self.stop();
        }
    }

    /// The census read in this process gives what `ps` gave for a Host's own
    /// tree: the same processes, parents, sessions, groups, commands, agent
    /// and foreground.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn the_listed_census_answers_as_ps_did_for_a_hosts_tree() {
        let scratch = tempfile::tempdir().unwrap();
        // Read by `sh`, never run itself: an agent entrypoint by its name.
        let agent = scratch.path().join("claude");
        std::fs::write(&agent, "sleep 30; :\n").unwrap();
        // Started apart from this test process, whose own tree other tests
        // expect to hold no agent.
        let launched = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                r#"/bin/sh -c '/bin/sh "$1" & sleep 30 & wait' host-root "$1" >/dev/null 2>&1 &
echo $!"#,
                "launcher",
            ])
            .arg(&agent)
            .output()
            .unwrap();
        let root_pid: u32 = String::from_utf8(launched.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut started = Started(vec![root_pid]);
        let live = SharedSamplerState::new(Duration::ZERO, Arc::new(LiveProcessSource));
        let deadline = Instant::now() + Duration::from_secs(10);
        // The tree is whole once both its `sleep`s run: the agent's own and
        // the root's other child.
        let (agent_pid, observed, live_rows) = loop {
            let found = live.agent_process(root_pid).unwrap();
            let observed = live.lock().unwrap().table.clone().unwrap();
            let rows = live
                .with_command_lines(Needed::All, OBSERVATION_SAMPLE_TIMEOUT, |state| {
                    Ok(tree_rows(state.table.as_ref().unwrap(), root_pid))
                })
                .unwrap();
            let sleeping = rows.iter().filter(|row| row.5 == "sleep 30").count();
            if let Some(found) = found
                && rows.len() == 4
                && sleeping == 2
            {
                break (found, observed, rows);
            }
            assert!(
                Instant::now() < deadline,
                "the tree never formed: {rows:#?}"
            );
            thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(agent_pid.provider, AgentProvider::Claude);
        started.0 = observed.tree_members(root_pid);
        // The agent's level was read to find it, and nothing below it.
        assert!(!observed.unread.contains_key(&root_pid));
        assert!(!observed.unread.contains_key(&agent_pid.pid));
        let below = &observed.children[&agent_pid.pid];
        assert!(below.iter().all(|pid| observed.unread.contains_key(pid)));

        #[cfg(target_os = "macos")]
        let columns = "pid=,ppid=,pgid=,tpgid=,command=";
        #[cfg(target_os = "linux")]
        let columns = "pid=,ppid=,sid=,pgid=,tpgid=,command=";
        let shown = std::process::Command::new("/bin/ps")
            .args(["-axo", columns])
            .output()
            .unwrap();
        let shown = String::from_utf8_lossy(&shown.stdout);
        #[cfg(target_os = "macos")]
        let ps = ProcessTable::parse_with_os_session_ids(&shown);
        #[cfg(target_os = "linux")]
        let ps = ProcessTable::parse(&shown);
        started.stop();

        assert_eq!(live_rows, tree_rows(&ps, root_pid));
        let live_table = live.lock().unwrap().table.clone().unwrap();
        assert_eq!(
            live_table.nearest_agent(root_pid).map(|agent| agent.pid),
            ps.nearest_agent(root_pid).map(|agent| agent.pid)
        );
        assert_eq!(
            live_table.nearest_foreground(root_pid),
            ps.nearest_foreground(root_pid)
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    #[test]
    fn a_snapshot_reads_every_command_line_and_a_tree_only_its_own() {
        let state = SharedSamplerState::new(Duration::from_secs(30), Arc::new(LiveProcessSource));
        let pid = std::process::id();
        state.agent_process(pid).unwrap();
        let before = state.lock().unwrap().table.clone().unwrap();
        assert!(before.unread.len() < before.records.len());
        assert!(!before.unread.contains_key(&pid));
        let snapshot = state
            .complete_process_snapshot_containing(pid, MAX_COMPLETE_SNAPSHOT_AGE)
            .unwrap();
        assert!(
            state
                .lock()
                .unwrap()
                .table
                .as_ref()
                .unwrap()
                .unread
                .is_empty()
        );
        let me = snapshot
            .processes
            .iter()
            .find(|process| process.pid == pid)
            .unwrap();
        assert!(!me.command.is_empty());
        assert!(
            snapshot
                .processes
                .iter()
                .all(|process| !process.command.is_empty())
        );
    }

    #[test]
    fn a_command_line_is_kept_only_for_the_process_listed() {
        let mut table = ProcessTable::default();
        table.record_of.insert(9, Entry::default());
        table.records.push(ProcessRecord {
            pid: 9,
            parent_pid: 1,
            session_id: 9,
            command: String::new(),
        });
        table.unread.insert(
            9,
            Unread {
                start_time: Some(100),
                name: "claude".into(),
                zombie: false,
            },
        );
        // A reused pid's command line is not this process's.
        let read = |start_time| reader::Read {
            pid: 9,
            start_time: Some(start_time),
            command: "/usr/local/bin/claude".into(),
            stuck: false,
            wait: None,
        };
        table.learn(read(200));
        assert!(table.agents.is_empty());
        assert!(table.unread.contains_key(&9));
        table.learn(read(100));
        assert_eq!(table.agents.get(&9), Some(&AgentProvider::Claude));
        assert_eq!(table.records[0].command, "/usr/local/bin/claude");
        assert!(table.unread.is_empty());
    }

    #[test]
    fn command_lines_past_the_tables_budget_leave_it_incomplete() {
        let mut table = ProcessTable::default();
        let long = "x".repeat(MAX_COMMAND_BYTES);
        let fits = MAX_COMMAND_TEXT_BYTES / MAX_COMMAND_BYTES;
        for pid in 1..=u32::try_from(fits + 1).unwrap() {
            table.record_of.insert(
                pid,
                Entry {
                    index: table.records.len(),
                    ..Entry::default()
                },
            );
            table.records.push(ProcessRecord {
                pid,
                parent_pid: 0,
                session_id: pid,
                command: String::new(),
            });
            table.unread.insert(
                pid,
                Unread {
                    start_time: Some(1),
                    name: String::new(),
                    zombie: false,
                },
            );
            table.learn(reader::Read {
                pid,
                start_time: Some(1),
                command: long.clone(),
                stuck: false,
                wait: None,
            });
        }
        assert!(table.records_truncated);
        assert_eq!(table.command_bytes, fits * MAX_COMMAND_BYTES);
    }

    /// A live snapshot crosses the wire: what the server sends every client.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_live_complete_snapshot_can_be_sent_to_a_client() {
        let state = SharedSamplerState::new(Duration::from_secs(30), Arc::new(LiveProcessSource));
        let snapshot = state
            .complete_process_snapshot_containing(std::process::id(), MAX_COMPLETE_SNAPSHOT_AGE)
            .unwrap();
        assert!(snapshot.processes.iter().all(|process| process.pid != 0));
        crate::wire::encode_response(crate::wire::SamplerResponse::Snapshot(snapshot)).unwrap();
    }

    #[test]
    fn a_process_hidden_by_a_stuck_read_before_the_agent_leaves_it_unknown() {
        let mut table = ProcessTable::default();
        // 1 -> [2, 3], 3 -> [4]; 3 is an agent.
        table.children.insert(1, vec![2, 3]);
        table.children.insert(3, vec![4]);
        table.agents.insert(3, AgentProvider::Claude);
        assert!(!table.hides_a_nearer_agent(1, Some(3)));
        // 2 comes before 3 as the search goes, and may be the agent.
        table.hidden.insert(2);
        assert_eq!(table.nearest_agent(1).map(|agent| agent.pid), Some(3));
        assert!(table.hides_a_nearer_agent(1, Some(3)));
        // Below the agent it can't be nearer.
        table.hidden.clear();
        table.hidden.insert(4);
        assert!(!table.hides_a_nearer_agent(1, Some(3)));
        // With no agent found, any hidden process leaves it unknown.
        table.agents.clear();
        assert!(table.hides_a_nearer_agent(1, None));
    }
}
