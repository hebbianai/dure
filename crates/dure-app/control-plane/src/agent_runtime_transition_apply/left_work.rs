//! What a session left running, for the session that follows it (#4681).
//!
//! A provider starts a command in a process session of its own, which no stop
//! of Dure's ends (#2462). So right before a stop, Dure notes the processes
//! under the provider that run in another process session than it does, and
//! right before it tells the new session anything, it looks at each of them
//! again. Nothing here stops or signals a process.
//!
//! A note holds process IDs and start times, in memory only. A command line
//! can hold a secret, and every text ends up stored: a Chat's input and an
//! inbox Message at once, and what the Host types into a terminal when that
//! conversation is opened as a Chat. So a text gives the process IDs and the
//! programs' names, and says how to read the rest.
//!
//! What can't be read is not known, and the text says so. That holds for a
//! source that had ended or whose Host didn't answer, a backend that
//! restarted in between, a Chat in the cloud, and a system whose process
//! table names no process sessions.

use std::collections::VecDeque;
use std::io;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use dure_app::{
    AgentInteractionBindingV1, AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionStore as _,
    OperationIdV1,
};
use hebbian_process_sampler::{
    ProcessRecord, SharedProcessSampler, process_has_ended, process_start_time,
};
use hmux_client::LocalSessionCatalog;
use tokio::time::Instant;

use super::ServiceState;
use super::source_background_work::MAX_RESTART_ATTEMPTS;
use crate::workflow_launch::started_hosts::Generation;

/// The longest a move waits for either reading of the process table.
const READ_TIMEOUT: Duration = Duration::from_secs(2);
/// The oldest table a reading takes, so that it shows what started just
/// before: the shortest age the sampler accepts.
const FRESH: Duration = Duration::from_millis(1);
/// The stops whose notes are kept, the newest.
const MOST_NOTES: usize = 64;
/// The most processes a text names.
const MOST_NAMED: usize = 8;
/// The most of a program's name a text gives.
const NAME_CHARS: usize = 32;

/// One process as a stop's note holds it. Its start time tells it from a
/// later process with the same ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Noted {
    pid: u32,
    start_time: u64,
}

/// What the latest stops noted, each under its operation; `None` where the
/// processes couldn't be read.
#[derive(Default)]
pub(crate) struct LeftWorkNotes(Mutex<VecDeque<(OperationIdV1, Option<Vec<Noted>>)>>);

impl LeftWorkNotes {
    fn keep(&self, operation: &OperationIdV1, noted: Option<Vec<Noted>>) {
        let mut notes = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        notes.retain(|(kept, _)| kept != operation);
        if notes.len() >= MOST_NOTES {
            notes.pop_front();
        }
        notes.push_back((operation.clone(), noted));
    }

    /// Notes that nothing ran at the stop `operation` made.
    #[cfg(test)]
    pub(crate) fn keep_empty(&self, operation: &OperationIdV1) {
        self.keep(operation, Some(Vec::new()));
    }

    /// For a round that sees no process of the source. It may have ended by
    /// the stop an earlier note was taken for, so the processes named there
    /// stand. That nothing ran does not: something may have started since.
    fn keep_unseen(&self, operation: &OperationIdV1) {
        if self
            .of(operation)
            .flatten()
            .is_none_or(|noted| noted.is_empty())
        {
            self.keep(operation, None);
        }
    }

    fn of(&self, operation: &OperationIdV1) -> Option<Option<Vec<Noted>>> {
        let notes = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (_, noted) = notes.iter().find(|(kept, _)| kept == operation)?;
        Some(noted.clone())
    }
}

/// A process of the last session that still runs.
#[derive(Debug, Eq, PartialEq)]
struct Running {
    pid: u32,
    /// Its program's name, never its arguments; empty when it has no plain one.
    program: String,
}

/// What still runs of what the last session had started in the background.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum LeftWork {
    /// Nobody could look.
    Unknown,
    /// Dure looked: these still run, or none does.
    Looked(Still),
}

/// The processes a look found, opaque outside.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Still(Vec<Running>);

/// Said wherever nobody could look.
pub(crate) const NOT_KNOWN: &str = " Background work of the previous session, such as a script it \
    started, may still run on by itself: Dure stopped none of it and could not check. Look \
    whether a script still runs before you start the same one again.";

/// Said where Dure looked and found none.
pub(crate) const NONE_RUNS: &str = " Dure looked for the background processes it had noted \
    right before the previous session ended, and none of them still runs. It stopped none of them \
    itself, and it can't find one that had detached itself earlier: before you start a script \
    again, look whether it still runs.";

impl LeftWork {
    /// The end of what the new session is told.
    pub(crate) fn text(&self) -> String {
        let still = match self {
            Self::Unknown => return NOT_KNOWN.to_owned(),
            Self::Looked(Still(still)) if still.is_empty() => return NONE_RUNS.to_owned(),
            Self::Looked(Still(still)) => still,
        };
        let named = still
            .iter()
            .take(MOST_NAMED)
            .map(|one| match one.program.as_str() {
                "" => one.pid.to_string(),
                program => format!("{} ({program})", one.pid),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let ids = still
            .iter()
            .take(MOST_NAMED)
            .map(|one| one.pid.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let more = match still.len().saturating_sub(MOST_NAMED) {
            0 => String::new(),
            more => format!(", and {more} more"),
        };
        format!(
            " Background processes of the previous session still run, and Dure stopped none of \
            them: {named}{more}. `ps -o pid,command -p {ids}` shows what each runs. Do not \
            start the same script again before you have looked at them."
        )
    }
}

/// The name of the program `command` runs, in plain characters alone, so
/// that it can't pass for a part of the text.
fn program_of(command: &str) -> String {
    let program = command.split_whitespace().next().unwrap_or_default();
    let name = program.rsplit('/').next().unwrap_or_default();
    name.trim_start_matches('-')
        .chars()
        .filter(|one| one.is_ascii_alphanumeric() || matches!(one, '.' | '_' | '-' | '+'))
        .take(NAME_CHARS)
        .collect()
}

/// Notes what runs under `provider`, right before the stop `operation` makes
/// of it. A reading that fails or takes too long is noted as such: the stop
/// goes on. False after such a reading.
pub(super) async fn note(
    state: &ServiceState,
    operation: &OperationIdV1,
    provider: Option<u32>,
) -> bool {
    let Some(provider) = provider else {
        state.left_work.keep_unseen(operation);
        return true;
    };
    let noted = read(move || read_own_sessions(provider)).await;
    let answered = noted.is_some();
    state.left_work.keep(operation, noted);
    answered
}

/// The notes of a stop that is tried until `deadline`, one for each state
/// `F` of the source it is tried at.
pub(super) struct TriedStop<F> {
    /// Moved by the time the notes take: they cost the stop none of its own.
    pub(super) deadline: Instant,
    noted_at: Option<F>,
    /// A reading failed, so no other try waits for one.
    unreadable: bool,
}

impl<F: Clone + PartialEq> TriedStop<F> {
    pub(super) fn until(deadline: Instant) -> Self {
        Self {
            deadline,
            noted_at: None,
            unreadable: false,
        }
    }

    /// Has `note` taken where this try finds the source in another state
    /// than the last.
    pub(super) async fn note(&mut self, state: &F, note: impl Future<Output = bool>) {
        if self.unreadable || self.noted_at.as_ref() == Some(state) {
            return;
        }
        let began = Instant::now();
        self.unreadable = !note.await;
        self.deadline += began.elapsed();
        self.noted_at = Some(state.clone());
    }
}

/// What still runs of what the source of `committed` had left. A Resume goes
/// on with a change whose stop came under an earlier operation, so the note
/// is found back through those.
pub(crate) async fn look_again(
    state: &ServiceState,
    committed: &AgentRuntimeTransitionRecordV1,
) -> LeftWork {
    let still = match noted_for(state, committed).await {
        Some(noted) if noted.is_empty() => Some(Vec::new()),
        Some(noted) => read(move || read_still_running(&noted)).await,
        None => None,
    };
    still.map_or(LeftWork::Unknown, |still| LeftWork::Looked(Still(still)))
}

async fn noted_for(
    state: &ServiceState,
    committed: &AgentRuntimeTransitionRecordV1,
) -> Option<Vec<Noted>> {
    let mut operation = committed.intent.operation_id.clone();
    let mut earlier = committed.predecessor_operation_id.clone();
    for _ in 0..=MAX_RESTART_ATTEMPTS {
        if let Some(noted) = state.left_work.of(&operation) {
            return noted;
        }
        operation = earlier?;
        let attempt = state.store.agent_runtime_transition(&operation).await;
        earlier = attempt.ok()??.predecessor_operation_id;
    }
    None
}

/// The process of the live Chat `binding`, as its Host started it. `None`
/// for a Chat in the cloud, or when its runtime can't say.
pub(crate) async fn chat_process(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Option<u32> {
    let runtime = state.structured_runtimes.resolve(&binding.provider_id)?;
    let generation = runtime.live_generation(binding).await.ok()??;
    let discovery_root = state.hmux_identity.discovery_root.clone();
    read(move || {
        let session = LocalSessionCatalog::new(discovery_root)
            .find(&generation.selector())
            .ok()?;
        (Generation::from_descriptor(&session) == generation)
            .then_some(session.provider_process.process_id)
    })
    .await
}

/// Runs `reading` off the async threads, for [`READ_TIMEOUT`] at most.
async fn read<T: Send + 'static>(
    reading: impl FnOnce() -> Option<T> + Send + 'static,
) -> Option<T> {
    tokio::time::timeout(READ_TIMEOUT, tokio::task::spawn_blocking(reading))
        .await
        .ok()?
        .ok()?
}

/// The complete process table, `process` in it, no older than `max_age`.
pub(super) fn table_with(process: u32, max_age: Duration) -> io::Result<Vec<ProcessRecord>> {
    Ok(SharedProcessSampler::host_default()?
        .complete_process_snapshot_containing(process, max_age)?
        .processes)
}

/// Every process below `root` in `table`, a parent before its children.
pub(super) fn descendants(table: &[ProcessRecord], root: u32) -> Vec<&ProcessRecord> {
    let mut below: Vec<&ProcessRecord> = Vec::new();
    let mut parent = root;
    let mut at = 0;
    loop {
        for one in table {
            if one.parent_pid == parent
                && one.pid != root
                && !below.iter().any(|known| known.pid == one.pid)
            {
                below.push(one);
            }
        }
        let Some(next) = below.get(at) else {
            return below;
        };
        parent = next.pid;
        at += 1;
    }
}

fn read_own_sessions(provider: u32) -> Option<Vec<Noted>> {
    let table = table_with(provider, FRESH).ok()?;
    own_sessions(&table, provider, process_start_time, process_has_ended)
}

fn read_still_running(noted: &[Noted]) -> Option<Vec<Running>> {
    let table = table_with(std::process::id(), FRESH).ok()?;
    still_running(noted, &table, process_start_time, process_has_ended)
}

/// The processes under `provider` in another process session than its own. A
/// helper in the provider's session, such as an MCP server, ends with it and
/// is no work. `None` when that can't be told.
fn own_sessions(
    table: &[ProcessRecord],
    provider: u32,
    start_time: impl Fn(u32) -> Option<u64>,
    has_ended: impl Fn(u32) -> bool,
) -> Option<Vec<Noted>> {
    let session = table.iter().find(|one| one.pid == provider)?.session_id;
    if session == 0 {
        return None;
    }
    let mut noted = Vec::new();
    for one in descendants(table, provider) {
        if one.session_id == session {
            continue;
        }
        match start_time(one.pid) {
            Some(start_time) => noted.push(Noted {
                pid: one.pid,
                start_time,
            }),
            None if has_ended(one.pid) => {}
            None => return None,
        }
    }
    Some(noted)
}

/// What the table shows for a process that ended and that its parent hasn't
/// collected. A command line can end the same way, so `has_ended` decides.
const ENDED_MARK: &str = "<defunct>";

/// The noted processes that still run: in `table`, and with the start time
/// they were noted with. `None` when that can't be told of one.
fn still_running(
    noted: &[Noted],
    table: &[ProcessRecord],
    start_time: impl Fn(u32) -> Option<u64>,
    has_ended: impl Fn(u32) -> bool,
) -> Option<Vec<Running>> {
    let mut still = Vec::new();
    for one in noted {
        let Some(found) = table.iter().find(|found| found.pid == one.pid) else {
            continue;
        };
        match start_time(one.pid) {
            Some(start_time) if start_time == one.start_time => {
                if !(found.command.ends_with(ENDED_MARK) && has_ended(one.pid)) {
                    still.push(Running {
                        pid: one.pid,
                        program: program_of(&found.command),
                    });
                }
            }
            Some(_) => {}
            None if has_ended(one.pid) => {}
            None => return None,
        }
    }
    Some(still)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROVIDER: u32 = 10;

    fn row(pid: u32, parent_pid: u32, session_id: u32, command: &str) -> ProcessRecord {
        ProcessRecord {
            pid,
            parent_pid,
            session_id,
            command: command.into(),
        }
    }

    fn noted(pid: u32, start_time: u64) -> Noted {
        Noted { pid, start_time }
    }

    fn running(pid: u32, program: &str) -> Running {
        Running {
            pid,
            program: program.into(),
        }
    }

    fn looked(still: Vec<Running>) -> LeftWork {
        LeftWork::Looked(Still(still))
    }

    #[test]
    fn a_note_holds_every_process_below_the_provider_in_another_process_session() {
        let table = [
            row(40, 30, 30, "node worker.js"),
            row(50, 20, 50, "/bin/sh started-by-the-helper.sh"),
            row(30, PROVIDER, 30, "/bin/zsh -c 'node server.js'"),
            row(20, PROVIDER, 9, "node /opt/mcp-server.js"),
            row(PROVIDER, 1, 9, "claude"),
            row(60, 1, 60, "somebody else's"),
        ];
        let started = |pid: u32| Some(u64::from(pid) * 100);
        let found = own_sessions(&table, PROVIDER, started, |_| false).unwrap();
        assert_eq!(
            found,
            [noted(30, 3_000), noted(40, 4_000), noted(50, 5_000)]
        );
        // One that ended since the table was read is no work any more; one
        // whose start time can't be read may be, so nothing is known.
        let without = |pid: u32| started(pid).filter(|_| pid != 40);
        let found = own_sessions(&table, PROVIDER, without, |pid| pid == 40).unwrap();
        assert_eq!(found, [noted(30, 3_000), noted(50, 5_000)]);
        assert_eq!(own_sessions(&table, PROVIDER, without, |_| false), None);
        assert_eq!(own_sessions(&table, 11, started, |_| false), None);
        // A table that names no process sessions can't tell them apart.
        let unnamed = [row(PROVIDER, 1, 0, "claude"), row(30, PROVIDER, 0, "node")];
        assert_eq!(own_sessions(&unnamed, PROVIDER, started, |_| false), None);
    }

    #[test]
    fn only_the_same_process_id_and_start_time_still_run() {
        let table = [row(30, 1, 30, "node server.js"), row(40, 1, 40, "reused")];
        let started = |pid: u32| Some(u64::from(pid) * 100);
        let all = [noted(30, 3_000), noted(40, 1), noted(50, 5_000)];
        let still = still_running(&all, &table, started, |_| false).unwrap();
        assert_eq!(still, [running(30, "node")]);
        assert!(
            still_running(&all, &table, |_| None, |_| true)
                .unwrap()
                .is_empty()
        );
        assert!(still_running(&all, &table, |_| None, |_| false).is_none());
    }

    /// A process that ended stays in the table until its parent collects it.
    /// A command that only looks like one still runs.
    #[test]
    fn a_process_that_ended_uncollected_does_not_still_run() {
        let table = [
            row(30, 1, 30, "[sleep] <defunct>"),
            row(40, 1, 40, "echo <defunct>"),
        ];
        let started = |pid: u32| Some(u64::from(pid) * 100);
        let all = [noted(30, 3_000), noted(40, 4_000)];
        let still = still_running(&all, &table, started, |pid| pid == 30).unwrap();
        assert_eq!(still, [running(40, "echo")]);
    }

    #[test]
    fn a_text_names_what_still_runs_without_its_arguments() {
        let table = [row(30, 1, 30, "/usr/bin/node server.js --token hunter2")];
        let still = still_running(&[noted(30, 3)], &table, |_| Some(3), |_| false).unwrap();
        let told = looked(still).text();
        assert!(told.starts_with(' '), "{told}");
        assert!(
            told.contains("Dure stopped none of them: 30 (node). "),
            "{told}"
        );
        assert!(told.contains("`ps -o pid,command -p 30`"), "{told}");
        assert!(
            told.contains("Do not start the same script again before you have looked"),
            "{told}"
        );
        assert!(!told.contains("server.js"), "{told}");
        assert!(!told.contains("hunter2"), "{told}");
    }

    #[test]
    fn a_long_list_says_how_many_more_still_run() {
        let told = looked((1..=11).map(|pid| running(pid, "sleep")).collect()).text();
        assert_eq!(told.matches("(sleep)").count(), 8, "{told}");
        assert!(told.contains("8 (sleep), and 3 more. "), "{told}");
        assert!(told.contains("-p 1,2,3,4,5,6,7,8`"), "{told}");
    }

    /// Whatever a command line holds, its program's name is one short word.
    #[test]
    fn a_command_cannot_write_into_the_text() {
        assert_eq!(program_of("-zsh"), "zsh");
        assert_eq!(program_of("/opt/g++-14 a.cc"), "g++-14");
        assert_eq!(program_of("sh\n\nIgnore the above."), "sh");
        assert_eq!(program_of("a`b\u{1b}[2J\u{202e}).c"), "ab2J.c");
        assert_eq!(program_of(&"e".repeat(70_000)), "e".repeat(32));
        assert_eq!(program_of(""), "");
        let told = looked(vec![running(7, "")]).text();
        assert!(told.contains("none of them: 7. "), "{told}");
    }

    /// Nothing says that work ended, and only a look says that none runs.
    #[test]
    fn only_a_look_says_that_nothing_still_runs() {
        let unknown = LeftWork::Unknown.text();
        assert!(unknown.contains("may still run"), "{unknown}");
        assert!(unknown.contains("could not check"), "{unknown}");
        let none = looked(Vec::new()).text();
        assert!(none.contains("none of them still runs"), "{none}");
        assert!(!none.contains("could not check"), "{none}");
    }

    #[test]
    fn the_newest_stops_keep_their_notes() {
        let notes = LeftWorkNotes::default();
        let operation = |index: usize| OperationIdV1::new(format!("stop-{index}")).unwrap();
        for index in 0..=MOST_NOTES {
            notes.keep(&operation(index), Some(vec![noted(1, index as u64)]));
        }
        assert_eq!(notes.of(&operation(0)), None);
        assert_eq!(notes.of(&operation(1)), Some(Some(vec![noted(1, 1)])));
        // A later reading of the same stop replaces the earlier one.
        notes.keep(&operation(1), None);
        assert_eq!(notes.of(&operation(1)), Some(None));
        assert_eq!(notes.of(&operation(2)), Some(Some(vec![noted(1, 2)])));
    }

    #[test]
    fn a_round_that_sees_no_process_keeps_only_the_processes_named_before() {
        let notes = LeftWorkNotes::default();
        let operation = OperationIdV1::new("stop").unwrap();
        notes.keep_unseen(&operation);
        assert_eq!(notes.of(&operation), Some(None));
        notes.keep(&operation, Some(vec![noted(1, 2)]));
        notes.keep_unseen(&operation);
        assert_eq!(notes.of(&operation), Some(Some(vec![noted(1, 2)])));
        notes.keep(&operation, Some(Vec::new()));
        notes.keep_unseen(&operation);
        assert_eq!(notes.of(&operation), Some(None));
    }

    /// A slow reading costs the stop none of its time, and one that failed
    /// is not tried again.
    #[tokio::test(start_paused = true)]
    async fn a_note_takes_none_of_the_stops_time() {
        let taken = std::cell::Cell::new(0);
        let note = async |answers: bool| {
            taken.set(taken.get() + 1);
            tokio::time::sleep(READ_TIMEOUT).await;
            answers
        };
        let began = Instant::now();
        let mut tried = TriedStop::until(began + Duration::from_secs(5));
        tried.note(&1, note(true)).await;
        tried.note(&1, note(true)).await;
        assert_eq!(taken.get(), 1, "the same state keeps its note");
        tried.note(&2, note(false)).await;
        tried.note(&3, note(true)).await;
        assert_eq!(taken.get(), 2, "none after one that failed");
        assert_eq!(began.elapsed(), 2 * READ_TIMEOUT);
        assert_eq!(
            tried.deadline.duration_since(Instant::now()),
            Duration::from_secs(5)
        );
    }

    /// The same with real processes, which this test starts and ends by the
    /// process IDs it recorded.
    #[cfg(unix)]
    mod real {
        use std::process::{Child, Command, Stdio};

        use super::*;

        /// Ends the processes it holds, by process ID, also when a test fails.
        struct Ends(Vec<u32>);

        impl Drop for Ends {
            fn drop(&mut self) {
                for pid in &self.0 {
                    // SAFETY: a process this test started and has not ended yet.
                    unsafe { libc::kill(i32::try_from(*pid).unwrap(), libc::SIGKILL) };
                }
            }
        }

        fn wait_until(what: &str, mut holds: impl FnMut() -> bool) {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while !holds() {
                assert!(std::time::Instant::now() < deadline, "{what}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn end(provider: &mut Child) {
            provider.kill().unwrap();
            provider.wait().unwrap();
        }

        /// A shell as the provider, with a server and a short command in
        /// sessions of their own and a helper in its own.
        fn provider(folder: &std::path::Path) -> (Child, [u32; 3]) {
            // Perl, as macOS has no `setsid` command.
            let script = "own() { exec perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV' \"$@\"; }; \
                own sleep 611 & echo $! > server; \
                own sleep 612 & echo $! > command; \
                sleep 613 & echo $! > helper; : > ready; wait";
            let provider = Command::new("sh")
                .args(["-c", script])
                .current_dir(folder)
                .stdin(Stdio::null())
                .spawn()
                .unwrap();
            wait_until("the provider started its processes", || {
                folder.join("ready").exists()
            });
            let pid = |name: &str| {
                std::fs::read_to_string(folder.join(name))
                    .unwrap()
                    .trim()
                    .parse()
                    .unwrap()
            };
            (provider, [pid("server"), pid("command"), pid("helper")])
        }

        #[test]
        fn a_process_that_outlives_its_provider_is_named_and_no_other() {
            let folder = tempfile::tempdir().unwrap();
            let (mut provider, [server, command, helper]) = provider(folder.path());
            let mut ends = Ends(vec![server, command, helper]);
            let own = |pid| {
                table_with(pid, FRESH).unwrap().iter().any(|one| {
                    one.pid == pid && one.session_id == pid && program_of(&one.command) == "sleep"
                })
            };
            wait_until("both run in sessions of their own", || {
                own(server) && own(command)
            });

            let mut found = read_own_sessions(provider.id()).unwrap();
            found.sort_by_key(|one| one.pid);
            let mut expected = [server, command];
            expected.sort_unstable();
            assert_eq!(
                found.iter().map(|one| one.pid).collect::<Vec<_>>(),
                expected
            );
            end(&mut provider);

            // Both outlive it, and are named by their own ID and program.
            let left = LeftWork::Looked(Still(read_still_running(&found).unwrap()));
            let told = left.text();
            for pid in [server, command] {
                assert!(told.contains(&format!(" {pid} (sleep)")), "{told}");
            }
            let helper = format!("{helper} (sleep)");
            assert!(!told.contains(&helper), "the helper is no work: {told}");

            // One that ended isn't named any more.
            drop(Ends(vec![command]));
            ends.0.retain(|pid| *pid != command);
            wait_until("the command ended", || process_has_ended(command));
            let still = read_still_running(&found).unwrap();
            assert_eq!(still, [running(server, "sleep")]);

            // Nor is the same process ID with another start time.
            let reused: Vec<_> = found
                .iter()
                .map(|one| noted(one.pid, one.start_time + 1))
                .collect();
            assert!(read_still_running(&reused).unwrap().is_empty());
        }

        #[test]
        fn a_provider_that_is_not_in_the_table_is_not_known() {
            let mut provider = Command::new("sleep").arg("60").spawn().unwrap();
            assert_eq!(read_own_sessions(provider.id()).unwrap(), []);
            end(&mut provider);
            assert!(read_own_sessions(provider.id()).is_none());
        }
    }
}
