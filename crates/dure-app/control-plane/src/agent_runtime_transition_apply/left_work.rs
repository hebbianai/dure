//! What a session left running, for the session that follows it (#4681).
//!
//! A provider starts a command in a process session of its own, which no stop
//! of Dure's ends (#2462). So right before a stop, Dure notes the processes
//! under the provider that run in another process session than it does, and
//! right before it tells the new session anything, it looks at each of them
//! again.
//!
//! A person who agrees to lose them reads their names first (`named`), and
//! the restart carries back exactly that list. After the old session ended,
//! Dure stops a process only when three things hold: it is in that list, Dure
//! itself noted it as the old session's right before the stop, and its ID and
//! start time still match when it is signalled (`stop_agreed`). A list alone,
//! a name or a command line never makes Dure signal anything. The signal goes
//! to that one process, never to its group, its session or its parent. A stop
//! without a list, as every automatic one is, signals nothing. Windows can't
//! hold on to another process yet, so nothing is named or stopped there.
//!
//! A switch keeps restart outcomes, never the list authorizing a stop.
//! A command line can hold a secret, and every text ends up stored: a Chat's input and an
//! inbox Message at once, and what the Host types into a terminal when that
//! conversation is opened as a Chat. So a text gives the process IDs and the
//! programs' names, and says how to read the rest.
//!
//! What can't be read is not known, and the text says so. That holds for a
//! source that had ended or whose Host didn't answer, a backend that
//! restarted in between, a Chat in the cloud, and a system whose process
//! table names no process sessions.

use std::collections::{HashSet, VecDeque};
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use dure_app::{
    AgentInteractionBindingV1, AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionStore as _,
    OperationIdV1,
};
use dure_app_sqlite::{RestartOutcomes, RestartProcess};
use hebbian_process_sampler::{
    ProcessRecord, SharedProcessSampler, process_has_ended, process_start_time,
};
use hmux_client::LocalSessionCatalog;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::ServiceState;
use super::source_background_work::MAX_RESTART_ATTEMPTS;
use crate::held_process::{self, HeldLocalProcess, SIGKILL, SIGTERM};
use dure_session_runtime::workflow_launch::started_hosts::Generation;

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
/// The most processes a person is asked to lose, and a restart may stop: few
/// enough that each is named, as nobody can agree to one they don't see. Any
/// more keep running: the answer names them, and the new session's notice does as
/// [`names`] shortens them.
pub(super) const MOST_AGREED: usize = 16;
/// How long a process that was asked to end has for it.
const TERMINATE_WAIT: Duration = Duration::from_secs(3);
/// And until one that was then ended is gone.
const KILL_WAIT: Duration = Duration::from_secs(2);
const END_POLL: Duration = Duration::from_millis(50);
/// Dure's own programs. One that an agent started, such as a Host of another
/// checkout, may run other people's agents: it and what runs under it are
/// never stopped. This only ever keeps a process running.
const OWN_PROGRAMS: [&str; 5] = [
    "dure",
    "dure-control-plane",
    "dure-desktop",
    "hmux",
    "hmux-runtime",
];

/// One process as a stop's note holds it. Its start time tells it from a
/// later process with the same ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Noted {
    pid: u32,
    start_time: u64,
    /// One of Dure's own, or one that can't be told from those.
    guarded: bool,
}

/// A process a person agreed to lose, as the answer that named it said it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AgreedProcessV1 {
    pub(crate) process_id: u32,
    #[serde(with = "decimal")]
    pub(crate) start_time: u64,
}

/// A process that a restart which agrees to it stops.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NamedProcessV1 {
    process_id: u32,
    #[serde(with = "decimal")]
    start_time: u64,
    /// Its program's name, never its arguments; empty when it has no plain one.
    program: String,
}

/// A start time in decimal digits, as text: some systems count it beyond the
/// whole numbers a JavaScript client keeps.
mod decimal {
    use serde::{Deserialize as _, Deserializer, Serializer, de::Error as _};

    #[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference.
    pub(super) fn serialize<S: Serializer>(time: &u64, to: S) -> Result<S::Ok, S::Error> {
        to.collect_str(time)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<u64, D::Error> {
        let digits = String::deserialize(from)?;
        digits
            .bytes()
            .all(|one| one.is_ascii_digit())
            .then(|| digits.parse().ok())
            .flatten()
            .ok_or_else(|| D::Error::custom("not a start time"))
    }
}

/// A process Dure asked to end.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Asked {
    pid: u32,
    program: String,
    /// Dure looked, and it had ended.
    ended: bool,
}

/// What one stop knows of what its session had started.
#[derive(Clone, Debug)]
struct Stop {
    operation: OperationIdV1,
    /// What it noted, once it did; `None` inside where the processes couldn't
    /// be read.
    noted: Option<Option<Vec<Noted>>>,
    /// What a person agreed to lose by it.
    agreed: Vec<AgreedProcessV1>,
    asked: Vec<Asked>,
}

/// The latest stops, each under its operation.
#[derive(Default)]
pub(crate) struct LeftWorkNotes(Mutex<VecDeque<Stop>>);

impl LeftWorkNotes {
    fn change(&self, operation: &OperationIdV1, change: impl FnOnce(&mut Stop)) {
        let mut stops = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let known = stops.iter().position(|stop| stop.operation == *operation);
        let mut stop = known.and_then(|at| stops.remove(at)).unwrap_or(Stop {
            operation: operation.clone(),
            noted: None,
            agreed: Vec::new(),
            asked: Vec::new(),
        });
        change(&mut stop);
        if stops.len() >= MOST_NOTES {
            stops.pop_front();
        }
        stops.push_back(stop);
    }

    fn keep(&self, operation: &OperationIdV1, noted: Option<Vec<Noted>>) {
        self.change(operation, |stop| stop.noted = Some(noted));
    }

    /// The person who asked for the restart `operation` makes agreed to lose
    /// these processes. In memory only: after a restart of the backend the
    /// stop signals none.
    pub(super) fn agree(&self, operation: &OperationIdV1, agreed: &[AgreedProcessV1]) {
        if !agreed.is_empty() {
            self.change(operation, |stop| stop.agreed = agreed.to_vec());
        }
    }

    fn stop(&self, operation: &OperationIdV1) -> Option<Stop> {
        let stops = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let found = stops.iter().find(|stop| stop.operation == *operation);
        found.cloned()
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
        self.stop(operation)?.noted
    }
}

/// A process of the last session, as a text names it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Running {
    #[serde(rename = "processId")]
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

/// What became of what the last session had started in the background.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct AfterStop {
    /// Dure asked these to end, as agreed, and saw that they did.
    stopped: Vec<Running>,
    /// Dure asked these to end, as agreed, and they still run.
    persists: Vec<Running>,
    /// All that Dure asked nothing of.
    left: LeftWork,
}

/// The same, as the answer to a restart that carried a list says it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AfterStopV1 {
    stopped: Vec<Running>,
    /// Those that were to be stopped and still run.
    still_running: Vec<Running>,
    /// Those that nobody agreed to lose, which still run too. Left out where
    /// there are none, or nobody could look.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    others: Vec<Running>,
    /// What the new session is to be told, for a client that tells it.
    notice: String,
}

impl AfterStop {
    /// `still` runs of what a stop noted, which had asked `asked` to end.
    fn of(asked: Vec<Asked>, still: Option<Vec<Running>>) -> Self {
        let named = |one: Asked| Running {
            pid: one.pid,
            program: one.program,
        };
        let Some(still) = still else {
            let ended = asked.into_iter().filter(|one| one.ended);
            return Self {
                stopped: ended.map(named).collect(),
                persists: Vec::new(),
                left: LeftWork::Unknown,
            };
        };
        let (persists, left): (Vec<_>, Vec<_>) = still
            .into_iter()
            .partition(|one| asked.iter().any(|asked| asked.pid == one.pid));
        let stopped = asked
            .into_iter()
            .filter(|asked| !persists.iter().any(|one| one.pid == asked.pid))
            .map(named)
            .collect();
        Self {
            stopped,
            persists,
            left: LeftWork::Looked(Still(left)),
        }
    }

    /// The end of what the new session is told.
    pub(crate) fn text(&self) -> String {
        if self.stopped.is_empty() && self.persists.is_empty() {
            return self.left.text();
        }
        let mut text = String::new();
        if !self.stopped.is_empty() {
            text += &format!(
                " Dure stopped these background processes of the previous session, as was agreed \
                for this restart: {}.",
                names(&self.stopped)
            );
        }
        if !self.persists.is_empty() {
            text += &format!(
                " Dure tried to stop these too, as was agreed, but they still run: {}. \
                `ps -o pid,command -p {}` shows what each runs.",
                names(&self.persists),
                ids(&self.persists)
            );
        }
        text += &match &self.left {
            LeftWork::Unknown => OTHERS_NOT_KNOWN.to_owned(),
            LeftWork::Looked(Still(still)) if still.is_empty() => NO_OTHER_RUNS.to_owned(),
            left => left.text(),
        };
        text
    }

    fn answer(self) -> AfterStopV1 {
        AfterStopV1 {
            notice: self.text(),
            stopped: self.stopped,
            still_running: self.persists,
            others: match self.left {
                LeftWork::Looked(Still(still)) => still,
                LeftWork::Unknown => Vec::new(),
            },
        }
    }
}

/// The first [`MOST_NAMED`] of `processes`, and how many more there are.
fn names(processes: &[Running]) -> String {
    let named = processes
        .iter()
        .take(MOST_NAMED)
        .map(|one| match one.program.as_str() {
            "" => one.pid.to_string(),
            program => format!("{program} ({})", one.pid),
        })
        .collect::<Vec<_>>()
        .join(", ");
    match processes.len().saturating_sub(MOST_NAMED) {
        0 => named,
        more => format!("{named}, and {more} more"),
    }
}

/// The process IDs [`names`] names, for `ps`.
fn ids(processes: &[Running]) -> String {
    processes
        .iter()
        .take(MOST_NAMED)
        .map(|one| one.pid.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// Said after what Dure stopped, where nobody could look for the rest.
const OTHERS_NOT_KNOWN: &str = " Other background work of the previous session, such as a script \
    it started, may still run on by itself: Dure could not check. Look whether a script still \
    runs before you start the same one again.";

/// Said after what Dure stopped, where it looked and found no other.
const NO_OTHER_RUNS: &str = " No other background process it had noted right before the previous \
    session ended still runs. It can't find one that had detached itself earlier: before you \
    start a script again, look whether it still runs.";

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
        let (named, ids) = (names(still), ids(still));
        format!(
            " Background processes of the previous session still run, and Dure stopped none of \
            them: {named}. `ps -o pid,command -p {ids}` shows what each runs. Do not \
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
    // Only a stop that may signal some has to know which are Dure's own.
    let agreed = state
        .left_work
        .stop(operation)
        .is_some_and(|stop| !stop.agreed.is_empty());
    let hosts = agreed.then(|| state.hmux_identity.discovery_root.clone());
    let noted = read(move || {
        let table = table_with(provider, FRESH).ok()?;
        let mut noted = own_sessions(&table, provider, process_start_time, process_has_ended)?;
        if let Some(root) = hosts {
            guard(&mut noted, &table, provider, hosts_at(root).as_deref());
        }
        Some(noted)
    })
    .await;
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

/// The processes a restart that agrees to it stops: what runs under `provider`
/// in another process session, and is the person's own and not Dure's. Empty
/// when there are none, and where they can't be told.
/// With them, how many others it doesn't stop: those past [`MOST_AGREED`],
/// and those Dure can't or won't signal.
pub(super) async fn named(state: &ServiceState, provider: u32) -> (Vec<NamedProcessV1>, usize) {
    let discovery_root = state.hmux_identity.discovery_root.clone();
    read(move || read_named(provider, hosts_at(discovery_root).as_deref(), MOST_AGREED))
        .await
        .unwrap_or_default()
}

fn read_named(
    provider: u32,
    hosts: Option<&[u32]>,
    most: usize,
) -> Option<(Vec<NamedProcessV1>, usize)> {
    let table = table_with(provider, FRESH).ok()?;
    let mut noted = own_sessions(&table, provider, process_start_time, process_has_ended)?;
    guard(&mut noted, &table, provider, hosts);
    let all = noted.len();
    let named: Vec<_> = noted
        .into_iter()
        .filter(|one| !one.guarded && hold(*one).is_some())
        .take(most)
        .map(|one| NamedProcessV1 {
            process_id: one.pid,
            start_time: one.start_time,
            program: program_in(&table, one.pid),
        })
        .collect();
    let more = all - named.len();
    Some((named, more))
}

/// Stops what the person who asked for the restart `operation` makes agreed
/// to lose, once its old session has ended. It takes [`TERMINATE_WAIT`] and
/// [`KILL_WAIT`] at most, and a process that runs on holds nothing back.
pub(crate) async fn stop_agreed(state: &ServiceState, operation: &OperationIdV1) {
    let Some(stop) = state.left_work.stop(operation) else {
        return;
    };
    let to_end = agreed_and_noted(&stop);
    if to_end.is_empty() {
        return;
    }
    // Once for each stop. Until it is known how that went, a look says which
    // of them still run.
    state.left_work.change(operation, |stop| {
        stop.agreed.clear();
        stop.asked = to_end
            .iter()
            .map(|one| Asked {
                pid: one.pid,
                program: String::new(),
                ended: false,
            })
            .collect();
    });
    let ending = move || end_each(&to_end, TERMINATE_WAIT, KILL_WAIT);
    if let Ok(asked) = tokio::task::spawn_blocking(ending).await {
        state.left_work.change(operation, |stop| stop.asked = asked);
    }
}

/// What became of the processes the restart `operation` made was to stop.
/// `None` when it made no stop.
pub(super) async fn after_agreed(
    state: &ServiceState,
    operation: &OperationIdV1,
) -> Option<AfterStopV1> {
    let stop = state.left_work.stop(operation)?;
    stop.noted.as_ref()?;
    Some(after(Some(stop)).await.answer())
}

/// What `stop` may signal: agreed to, and noted by Dure itself as the old
/// session's, with the same start time, and none of Dure's own.
fn agreed_and_noted(stop: &Stop) -> Vec<Noted> {
    let noted = stop.noted.iter().flatten().flatten();
    noted
        .filter(|one| {
            !one.guarded
                && stop.agreed.iter().any(|agreed| {
                    agreed.process_id == one.pid && agreed.start_time == one.start_time
                })
        })
        .copied()
        .collect()
}

/// Holds `one` while it is the process that was noted and runs as this
/// user. While it is held, no other process can take its place.
fn hold(one: Noted) -> Option<HeldLocalProcess> {
    let held = HeldLocalProcess::hold(one.pid).ok()?;
    is_same(one, &held).then_some(held)
}

/// Whether the held process is the one noted. That it is still there is asked
/// last, as the other answers are read by its ID.
fn is_same(one: Noted, held: &HeldLocalProcess) -> bool {
    let user = held_process::user();
    process_start_time(one.pid) == Some(one.start_time)
        && held
            .owner()
            .is_ok_and(|owner| owner.real_user == user && owner.effective_user == user)
        && matches!(held.is_current(), Ok(true))
}

/// Whether the held process was seen to have ended. One that nobody
/// collected yet has.
fn has_ended(one: Noted, held: &HeldLocalProcess) -> bool {
    match held.is_current() {
        Ok(there) => !there || process_has_ended(one.pid),
        Err(_) => false,
    }
}

/// Asks each process to end, and ends those that don't within `terminate`.
/// Only that it is still the noted process lets a signal go to it, each time.
/// Answers those that got one.
fn end_each(to_end: &[Noted], terminate: Duration, kill: Duration) -> Vec<Asked> {
    let table = table_with(std::process::id(), FRESH).unwrap_or_default();
    let mut left: Vec<_> = to_end
        .iter()
        .filter_map(|one| Some((*one, hold(*one)?)))
        .collect();
    let mut asked: Vec<Asked> = Vec::new();
    for (signal, wait) in [(SIGTERM, terminate), (SIGKILL, kill)] {
        for (one, held) in &left {
            if has_ended(*one, held)
                || !is_same(*one, held)
                || !held.signal(signal).is_ok_and(|sent| sent)
            {
                continue;
            }
            if !asked.iter().any(|known| known.pid == one.pid) {
                asked.push(Asked {
                    pid: one.pid,
                    program: program_in(&table, one.pid),
                    ended: false,
                });
            }
        }
        let until = std::time::Instant::now() + wait;
        loop {
            left.retain(|(one, held)| !has_ended(*one, held));
            if left.is_empty() || std::time::Instant::now() >= until {
                break;
            }
            std::thread::sleep(END_POLL);
        }
    }
    for one in &mut asked {
        one.ended = !left.iter().any(|(still, _)| still.pid == one.pid);
    }
    asked
}

/// The processes of the Hosts that run now and of their providers; `None`
/// when that can't be read.
fn hosts_at(discovery_root: PathBuf) -> Option<Vec<u32>> {
    let sessions = LocalSessionCatalog::new(discovery_root).list().ok()?;
    let processes = sessions.iter().flat_map(|session| {
        [
            session.host_process.process_id,
            session.provider_process.process_id,
        ]
    });
    Some(processes.collect())
}

/// Guards those of `noted` that are Dure's: this process, the Hosts in
/// `hosts`, Dure's other programs, and all that runs under one of them, except
/// under those that run `provider` itself. All of them where `hosts` can't
/// be told.
fn guard(noted: &mut [Noted], table: &[ProcessRecord], provider: u32, hosts: Option<&[u32]>) {
    let here = std::process::id();
    let above = ancestors(table, provider);
    let mut own: HashSet<u32> = ancestors(table, here).into_iter().collect();
    let programs = table
        .iter()
        .filter(|one| {
            OWN_PROGRAMS.contains(&program_of(&one.command).to_ascii_lowercase().as_str())
        })
        .map(|one| one.pid);
    let hosting = hosts.unwrap_or_default().iter().copied();
    for root in programs.chain(hosting).chain([here]) {
        own.insert(root);
        if !above.contains(&root) {
            own.extend(descendants(table, root).iter().map(|one| one.pid));
        }
    }
    for one in noted {
        one.guarded = hosts.is_none() || own.contains(&one.pid);
    }
}

/// `process` and every process above it in `table`.
fn ancestors(table: &[ProcessRecord], process: u32) -> Vec<u32> {
    let mut above = vec![process];
    let mut at = process;
    while let Some(one) = table.iter().find(|one| one.pid == at) {
        at = one.parent_pid;
        if above.contains(&at) {
            break;
        }
        above.push(at);
    }
    above
}

/// The name of the program `process` runs in `table`; empty when it isn't there.
fn program_in(table: &[ProcessRecord], process: u32) -> String {
    table
        .iter()
        .find(|one| one.pid == process)
        .map(|one| program_of(&one.command))
        .unwrap_or_default()
}

/// Only a discard while an account change waits starts a report. The
/// switch itself can extend it, even if its target later fails to start.
pub(super) async fn keep_restart(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<(), String> {
    let intent = &transition.intent;
    let switching = if transition.deferred_target.is_some()
        && intent.source_stop_policy == dure_app::AgentRuntimeSourceStopPolicyV1::Discard
    {
        None
    } else if intent.moves_account()
        && let Some(change) = transition
            .ends_at_rest
            .as_ref()
            .and_then(|end| end.change_id.as_deref())
    {
        Some(change)
    } else {
        return Ok(());
    };
    let processes = state.left_work.stop(&intent.operation_id).and_then(|stop| {
        Some(
            stop.noted
                .flatten()?
                .into_iter()
                .map(|one| RestartProcess {
                    pid: one.pid,
                    start_time: one.start_time,
                    stopped: stop
                        .asked
                        .iter()
                        .find(|asked| asked.pid == one.pid && asked.ended)
                        .map(|asked| asked.program.clone()),
                })
                .collect(),
        )
    });
    state
        .store
        .record_restart_outcome(
            &intent.source.agent_id,
            &intent.operation_id,
            intent.requested_at_ms,
            switching,
            processes,
        )
        .await
        .map_err(super::store_error)
}

/// Read the switch's own stop in the usual way. Its saved observations
/// stand in for that note when the backend restarted before delivery.
pub(super) async fn switch_text(
    state: &ServiceState,
    mut outcomes: RestartOutcomes,
    committed: Option<&AgentRuntimeTransitionRecordV1>,
) -> String {
    let mut running = Vec::new();
    let mut unknown = false;
    if let Some(committed) = committed {
        let operation = &committed.intent.operation_id;
        match look_again(state, committed).await.left {
            LeftWork::Looked(Still(still)) => {
                outcomes.remove(operation);
                running = still;
            }
            LeftWork::Unknown => unknown = !outcomes.contains_key(operation),
        }
    }
    let mut stopped = Vec::new();
    let mut noted = Vec::new();
    let mut seen = HashSet::new();
    for outcome in outcomes.into_values() {
        let Some(processes) = outcome else {
            unknown = true;
            continue;
        };
        for one in processes {
            if let Some(program) = one.stopped {
                stopped.push(Running {
                    pid: one.pid,
                    program,
                });
            } else if seen.insert((one.pid, one.start_time)) {
                noted.push(Noted {
                    pid: one.pid,
                    start_time: one.start_time,
                    guarded: true,
                });
            }
        }
    }
    if !noted.is_empty() {
        match read(move || read_still_running(&noted)).await {
            Some(still) => running.extend(still),
            None => unknown = true,
        }
    }
    running.sort_by_key(|one| one.pid);
    running.dedup_by_key(|one| one.pid);
    let mut text = String::new();
    for group in stopped.chunks(MOST_NAMED) {
        text += &format!(
            " Dure stopped these background processes as agreed during the restart: {}.",
            names(group)
        );
    }
    for group in running.chunks(MOST_NAMED) {
        text += &format!(
            " These background processes still run: {}. Check them before starting the same work again.",
            names(group)
        );
    }
    if unknown {
        text += OTHERS_NOT_KNOWN;
    } else if running.is_empty() {
        text += " None of the other background processes Dure noted still run.";
    }
    text
}

/// What still runs of what the source of `committed` had left. A Resume goes
/// on with a change whose stop came under an earlier operation, so the note
/// is found back through those.
pub(crate) async fn look_again(
    state: &ServiceState,
    committed: &AgentRuntimeTransitionRecordV1,
) -> AfterStop {
    after(stop_for(state, committed).await).await
}

async fn after(stop: Option<Stop>) -> AfterStop {
    let Some(stop) = stop else {
        return AfterStop::of(Vec::new(), None);
    };
    let still = match stop.noted.flatten() {
        Some(noted) if noted.is_empty() => Some(Vec::new()),
        Some(noted) => read(move || read_still_running(&noted)).await,
        None => None,
    };
    AfterStop::of(stop.asked, still)
}

async fn stop_for(
    state: &ServiceState,
    committed: &AgentRuntimeTransitionRecordV1,
) -> Option<Stop> {
    let mut operation = committed.intent.operation_id.clone();
    let mut earlier = committed.predecessor_operation_id.clone();
    for _ in 0..=MAX_RESTART_ATTEMPTS {
        let stop = state.left_work.stop(&operation);
        if stop.as_ref().is_some_and(|stop| stop.noted.is_some()) {
            return stop;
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

#[cfg(test)]
tokio::task_local! {
    pub(crate) static QUIET_WAIT: Option<bool>;
}

/// An explicit CLI wait below a quiet provider explains its silence. A
/// restarted backend may not have seen the waiting CLI reconnect yet.
/// Missing evidence means try again. Arguments stay on this computer.
pub(crate) async fn has_dure_wait(provider: u32) -> Option<bool> {
    #[cfg(test)]
    if let Ok(wait) = QUIET_WAIT.try_with(|wait| *wait) {
        return wait;
    }
    read(move || {
        let table = table_with(provider, FRESH).ok()?;
        tree_wait(&table, provider, hebbian_process_sampler::process_argv)
    })
    .await
}

fn tree_wait(
    table: &[ProcessRecord],
    provider: u32,
    argv: impl Fn(u32) -> Option<Vec<String>>,
) -> Option<bool> {
    let below = descendants(table, provider);
    for one in &below {
        // A listing joins arguments with spaces, even inside a path.
        // Only read exact arguments for possible launchers. Unrelated
        // tools can run under other users and be unreadable.
        if !one.command.split_whitespace().any(|word| {
            let name = file_name(word.trim_matches(['(', ')', '[', ']']));
            is_node(name) || is_cli(name)
        }) {
            continue;
        }
        let args = argv(one.pid)?;
        if is_dure_wait(&args, || below.iter().any(|p| p.parent_pid == one.pid)) {
            return Some(true);
        }
    }
    Some(false)
}

fn file_name(path: &str) -> &str {
    std::path::Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
}

fn is_node(name: &str) -> bool {
    matches!(name, "node" | "node.exe")
}

fn is_cli(name: &str) -> bool {
    matches!(
        name,
        "dure" | "dure.mjs" | "dure.exe" | "hebbian-ade" | "hebbian-ide"
    )
}

fn is_dure_wait(argv: &[String], has_command: impl FnOnce() -> bool) -> bool {
    let cli = match argv {
        [node, args @ ..] if is_node(file_name(node)) => args,
        args => args,
    };
    matches!(cli, [program, command, ..] if is_cli(file_name(program))
        && (command == "wait" || (command == "turn" && !has_command())))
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
                guarded: false,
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

    #[test]
    fn a_quiet_child_wait_is_a_cli_invocation_and_never_quoted_text() {
        let waiting = |args: &[&str]| {
            is_dure_wait(
                &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                || false,
            )
        };
        assert!(waiting(&["/bin/dure", "wait", "--children", "any"]));
        assert!(waiting(&[
            "/bin/node",
            "/a path/dure.mjs",
            "wait",
            "worker"
        ]));
        assert!(!waiting(&["sh", "-c", "dure wait worker"]));
        assert!(!waiting(&["node", "build.mjs", "dure", "wait"]));
        assert!(waiting(&["dure", "turn", "build"]));
    }

    #[test]
    fn quiet_child_waits_with_spaces_in_the_launcher_and_legacy_cli_names() {
        for bin in ["dure.mjs", "hebbian-ade", "hebbian-ide"] {
            let args = vec![
                "/opt/Node Tools/bin/node".into(),
                format!("/a path/{bin}"),
                "wait".into(),
            ];
            let table = [row(11, PROVIDER, 1, &args.join(" "))];
            assert_eq!(
                tree_wait(&table, PROVIDER, |_| Some(args.clone())),
                Some(true)
            );
        }
        for unreadable in ["(node)", "[dure]"] {
            let table = [row(11, PROVIDER, 1, unreadable)];
            assert_eq!(tree_wait(&table, PROVIDER, |_| None), None);
        }
    }

    #[test]
    fn quiet_child_before_a_turn_reconnects_is_waiting_until_its_command_starts() {
        let mut table = vec![row(11, PROVIDER, 1, "node")];
        let args = |pid| {
            Some(if pid == 11 {
                vec![
                    "node".into(),
                    "dure.mjs".into(),
                    "turn".into(),
                    "build".into(),
                ]
            } else {
                vec!["build".into()]
            })
        };
        assert_eq!(tree_wait(&table, PROVIDER, args), Some(true));
        table.push(row(12, 11, 1, "build"));
        assert_eq!(tree_wait(&table, PROVIDER, args), Some(false));
        assert_eq!(tree_wait(&table, PROVIDER, |_| None), None);
        let mut provider = vec![row(PROVIDER, 1, 1, "provider")];
        assert_eq!(tree_wait(&provider, PROVIDER, args), Some(false));
        provider.push(row(13, PROVIDER, 1, "sudo"));
        assert_eq!(tree_wait(&provider, PROVIDER, |_| None), Some(false));
    }

    fn row(pid: u32, parent_pid: u32, session_id: u32, command: &str) -> ProcessRecord {
        ProcessRecord {
            pid,
            parent_pid,
            session_id,
            command: command.into(),
        }
    }

    fn noted(pid: u32, start_time: u64) -> Noted {
        Noted {
            pid,
            start_time,
            guarded: false,
        }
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
            told.contains("Dure stopped none of them: node (30). "),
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
        assert_eq!(told.matches("sleep (").count(), 8, "{told}");
        assert!(told.contains("sleep (8), and 3 more. "), "{told}");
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

    fn agreed(process_id: u32, start_time: u64) -> AgreedProcessV1 {
        AgreedProcessV1 {
            process_id,
            start_time,
        }
    }

    fn asked(pid: u32, ended: bool) -> Asked {
        Asked {
            pid,
            program: "node".into(),
            ended,
        }
    }

    /// Only what was agreed to, what Dure noted itself, and what has the same
    /// start time in both may be signalled.
    #[test]
    fn only_a_process_that_was_agreed_to_and_noted_is_stopped() {
        let guarded = Noted {
            guarded: true,
            ..noted(60, 6)
        };
        let stop = |noted, agreed| Stop {
            operation: OperationIdV1::new("stop").unwrap(),
            noted,
            agreed,
            asked: Vec::new(),
        };
        let found = vec![noted(30, 3), noted(40, 4), noted(50, 5), guarded];
        let list = vec![agreed(30, 3), agreed(50, 6), agreed(60, 6), agreed(70, 7)];
        assert_eq!(
            agreed_and_noted(&stop(Some(Some(found.clone())), list.clone())),
            [noted(30, 3)]
        );
        assert_eq!(agreed_and_noted(&stop(Some(Some(found)), Vec::new())), []);
        assert_eq!(agreed_and_noted(&stop(Some(None), list.clone())), []);
        assert_eq!(agreed_and_noted(&stop(None, list)), []);
    }

    #[test]
    fn what_a_person_agreed_to_stays_with_the_stop_it_was_agreed_for() {
        let notes = LeftWorkNotes::default();
        let operation = OperationIdV1::new("stop").unwrap();
        notes.agree(&operation, &[]);
        assert!(notes.stop(&operation).is_none(), "no list, no entry");
        notes.agree(&operation, &[agreed(30, 3)]);
        assert_eq!(notes.of(&operation), None, "a list is no note");
        notes.keep(&operation, Some(vec![noted(30, 3)]));
        let stop = notes.stop(&operation).unwrap();
        assert_eq!(agreed_and_noted(&stop), [noted(30, 3)]);
        let other = OperationIdV1::new("other").unwrap();
        notes.keep(&other, Some(vec![noted(30, 3)]));
        assert_eq!(agreed_and_noted(&notes.stop(&other).unwrap()), []);
    }

    /// Dure's own processes are never stopped, whoever started them: this
    /// one, a Host and what runs under it, and Dure's programs of another
    /// checkout. The Host that runs the provider keeps none of its work.
    #[test]
    fn dures_own_processes_are_guarded() {
        let here = std::process::id();
        let host = 5;
        let table = [
            row(here, 1, 1, "dure-control-plane serve"),
            row(host, here, 5, "/opt/hmux-runtime host"),
            row(PROVIDER, host, 9, "claude"),
            row(30, PROVIDER, 30, "node server.js"),
            row(40, PROVIDER, 40, "zsh"),
            row(41, 40, 41, "other-host"),
            row(42, 41, 42, "codex"),
            row(50, PROVIDER, 50, "/src/dure/target/debug/hmux-runtime host"),
            row(51, 50, 51, "claude"),
        ];
        let mut found: Vec<_> = [30, 40, 41, 42, 50, 51, here]
            .map(|pid| noted(pid, 1))
            .to_vec();
        let guarded = |found: &[Noted]| -> Vec<u32> {
            let own = found.iter().filter(|one| one.guarded);
            own.map(|one| one.pid).collect()
        };
        guard(
            &mut found,
            &table,
            PROVIDER,
            Some(&[host, PROVIDER, 41, 42]),
        );
        assert_eq!(guarded(&found), [41, 42, 50, 51, here]);
        // Where the Hosts can't be read, nothing says which are Dure's.
        guard(&mut found, &table, PROVIDER, None);
        assert_eq!(guarded(&found).len(), found.len());
    }

    /// A start time is text both ways, and nothing else is one.
    #[test]
    fn a_list_goes_out_and_comes_back_the_same() {
        let named = NamedProcessV1 {
            process_id: 30,
            start_time: u64::MAX,
            program: "node".into(),
        };
        let told = serde_json::to_value(&named).unwrap();
        assert_eq!(
            told,
            serde_json::json!({
                "processId": 30, "startTime": "18446744073709551615", "program": "node"
            })
        );
        let read = |start: serde_json::Value| {
            serde_json::from_value::<AgreedProcessV1>(
                serde_json::json!({ "processId": 30, "startTime": start }),
            )
        };
        assert_eq!(
            read(told["startTime"].clone()).unwrap(),
            agreed(30, u64::MAX)
        );
        for other in [serde_json::json!(3), "".into(), "-3".into(), "+3".into()] {
            assert!(read(other.clone()).is_err(), "{other}");
        }
    }

    #[test]
    fn a_text_says_what_dure_stopped_and_what_still_runs() {
        let told = AfterStop::of(vec![asked(30, true)], Some(Vec::new())).text();
        assert!(
            told.starts_with(" Dure stopped these background processes"),
            "{told}"
        );
        assert!(
            told.contains("for this restart: node (30). No other"),
            "{told}"
        );
        assert!(!told.contains("stopped none"), "{told}");

        // One that runs on is never said to have ended, whatever was seen
        // before; one that Dure asked nothing of is told as ever.
        let still = Some(vec![running(40, "node"), running(50, "sleep")]);
        let told = AfterStop::of(vec![asked(30, true), asked(40, false)], still);
        let text = told.text();
        assert!(text.contains("for this restart: node (30). "), "{text}");
        assert!(text.contains("but they still run: node (40). "), "{text}");
        assert!(
            text.contains("stopped none of them: sleep (50). "),
            "{text}"
        );
        assert_eq!(told.persists, [running(40, "node")]);
        let answer = serde_json::to_value(told.answer()).unwrap();
        assert_eq!(
            answer["others"],
            serde_json::json!([{ "processId": 50, "program": "sleep" }])
        );

        // Where nobody could look, only what was seen to end is said to have.
        let told = AfterStop::of(vec![asked(30, true), asked(40, false)], None).text();
        assert!(
            told.contains("for this restart: node (30). Other"),
            "{told}"
        );
        assert!(!told.contains("40"), "{told}");
        assert!(told.contains("could not check"), "{told}");
        assert_eq!(
            AfterStop::of(vec![asked(40, false)], None).text(),
            NOT_KNOWN
        );

        // Without a list everything is told as before.
        assert_eq!(AfterStop::of(Vec::new(), None).text(), NOT_KNOWN);
        assert_eq!(
            AfterStop::of(Vec::new(), Some(Vec::new())).text(),
            NONE_RUNS
        );

        let many = (1..=11).map(|pid| asked(pid, true)).collect();
        let told = AfterStop::of(many, Some(Vec::new())).text();
        assert!(told.contains("node (8), and 3 more. "), "{told}");
    }

    /// The same with real processes, which this test starts and ends by the
    /// process IDs it recorded.
    #[cfg(unix)]
    mod real {
        use std::process::{Child, Command, Stdio};

        use super::*;

        fn read_own_sessions(provider: u32) -> Option<Vec<Noted>> {
            let table = table_with(provider, FRESH).ok()?;
            own_sessions(&table, provider, process_start_time, process_has_ended)
        }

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

        /// The tests here run one at a time: they share the host's process
        /// table, and one that another test just had read shows a process
        /// that this one ended since.
        fn alone() -> std::sync::MutexGuard<'static, ()> {
            static ALONE: Mutex<()> = Mutex::new(());
            ALONE
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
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
            let _alone = alone();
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
                assert!(told.contains(&format!(" sleep ({pid})")), "{told}");
            }
            let helper = format!("sleep ({helper})");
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

        /// Waits until `pid` runs `sleep` in a session of its own.
        fn own_session(pid: u32) {
            wait_until("it runs in a session of its own", || {
                table_with(pid, FRESH).is_ok_and(|table| {
                    table.iter().any(|one| {
                        one.pid == pid
                            && one.session_id == pid
                            && program_of(&one.command) == "sleep"
                    })
                })
            });
        }

        /// What the backend does with a list: it notes, the session ends,
        /// and it stops what may be stopped.
        fn stop_with(mut provider: Child, list: &[AgreedProcessV1]) -> AfterStop {
            let stop = Stop {
                operation: OperationIdV1::new("stop").unwrap(),
                noted: Some(read_own_sessions(provider.id())),
                agreed: list.to_vec(),
                asked: Vec::new(),
            };
            end(&mut provider);
            let quick = Duration::from_millis(500);
            let asked = end_each(&agreed_and_noted(&stop), quick, TERMINATE_WAIT);
            let noted = stop.noted.flatten().unwrap();
            AfterStop::of(asked, read_still_running(&noted))
        }

        fn as_named(pid: u32) -> AgreedProcessV1 {
            agreed(pid, process_start_time(pid).unwrap())
        }

        // Linux and macOS alone can hold on to a process; elsewhere nothing
        // is named or stopped.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        #[test]
        fn a_named_process_ends_and_one_that_was_not_named_lives() {
            let _alone = alone();
            let folder = tempfile::tempdir().unwrap();
            let (provider, [server, command, helper]) = provider(folder.path());
            let _ends = Ends(vec![server, command, helper]);
            own_session(server);
            own_session(command);

            let (named, more) = read_named(provider.id(), Some(&[]), MOST_AGREED).unwrap();
            assert_eq!(more, 0);
            let mut pids: Vec<_> = named.iter().map(|one| one.process_id).collect();
            pids.sort_unstable();
            let mut both = [server, command];
            both.sort_unstable();
            assert_eq!(pids, both, "the helper is no work");
            assert!(named.iter().all(|one| one.program == "sleep"));
            // Past the limit they are counted, not named.
            let (named, more) = read_named(provider.id(), Some(&[]), 1).unwrap();
            assert_eq!((named.len(), more), (1, 1));
            // Where the Hosts can't be told, none is named.
            let untold = read_named(provider.id(), None, MOST_AGREED).unwrap();
            assert_eq!(untold, (Vec::new(), 2));

            // The person's list names the server alone.
            let after = stop_with(provider, &[as_named(server)]);
            assert!(process_has_ended(server));
            assert!(!process_has_ended(command), "it was not named");
            assert_eq!(after.stopped, [running(server, "sleep")]);
            assert_eq!(after.persists, []);
            let told = after.text();
            let lives = format!("stopped none of them: sleep ({command}). ");
            assert!(told.contains(&lives), "{told}");
        }

        /// A client's list alone never makes Dure signal a process.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        #[test]
        fn a_list_stops_nothing_that_dure_did_not_note_or_that_is_another() {
            let _alone = alone();
            let folder = tempfile::tempdir().unwrap();
            let (provider, [server, command, helper]) = provider(folder.path());
            let _ends = Ends(vec![server, command, helper]);
            own_session(server);
            own_session(command);
            let mut other = Command::new("sleep").arg("614").spawn().unwrap();
            let later = AgreedProcessV1 {
                start_time: process_start_time(server).unwrap() + 1,
                process_id: server,
            };
            let list = [later, as_named(helper), as_named(other.id())];
            let after = stop_with(provider, &list);
            for pid in [server, command, helper, other.id()] {
                assert!(!process_has_ended(pid), "{pid}");
            }
            assert_eq!(after.stopped, []);
            assert_eq!(after.persists, []);
            end(&mut other);

            // Nor is one signalled whose start time is another by then.
            let reused = noted(command, process_start_time(command).unwrap() + 1);
            assert_eq!(end_each(&[reused], KILL_WAIT, KILL_WAIT), []);
            assert!(!process_has_ended(command));
        }

        #[cfg(any(target_os = "linux", target_os = "macos"))]
        #[test]
        fn a_stop_without_a_list_signals_nothing() {
            let _alone = alone();
            let folder = tempfile::tempdir().unwrap();
            let (provider, [server, command, helper]) = provider(folder.path());
            let _ends = Ends(vec![server, command, helper]);
            own_session(server);
            own_session(command);
            let after = stop_with(provider, &[]);
            assert!(!process_has_ended(server) && !process_has_ended(command));
            assert_eq!(after.stopped, []);
        }

        /// The signal goes to the one process, not to its group or session.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        #[test]
        fn one_that_ignores_sigterm_is_killed_and_its_group_lives() {
            let _alone = alone();
            let folder = tempfile::tempdir().unwrap();
            let script = "perl -MPOSIX -e 'POSIX::setsid(); $SIG{TERM} = \"IGNORE\"; \
                if (!fork()) { exec \"sleep\", \"616\" } \
                open(my $f, \">\", \"ready\"); close($f); exec \"sleep\", \"615\"' & \
                echo $! > stubborn; wait";
            let provider = Command::new("sh")
                .args(["-c", script])
                .current_dir(folder.path())
                .stdin(Stdio::null())
                .spawn()
                .unwrap();
            wait_until("it started", || folder.path().join("ready").exists());
            let stubborn = std::fs::read_to_string(folder.path().join("stubborn"));
            let stubborn: u32 = stubborn.unwrap().trim().parse().unwrap();
            let mut ends = Ends(vec![stubborn]);
            own_session(stubborn);
            let table = table_with(stubborn, FRESH).unwrap();
            let child = descendants(&table, stubborn)[0].pid;
            ends.0.push(child);
            // SAFETY: getpgid takes no pointers.
            let group = unsafe { libc::getpgid(i32::try_from(child).unwrap()) };
            assert_eq!(u32::try_from(group).unwrap(), stubborn);

            let began = std::time::Instant::now();
            let after = stop_with(provider, &[as_named(stubborn)]);
            assert!(
                began.elapsed() >= Duration::from_millis(500),
                "it had its time"
            );
            assert!(process_has_ended(stubborn));
            assert!(!process_has_ended(child), "nothing else was signalled");
            assert_eq!(after.stopped, [running(stubborn, "sleep")]);
        }

        #[test]
        fn a_provider_that_is_not_in_the_table_is_not_known() {
            let _alone = alone();
            let mut provider = Command::new("sleep").arg("60").spawn().unwrap();
            assert_eq!(read_own_sessions(provider.id()).unwrap(), []);
            end(&mut provider);
            // The first reading after it ended may still show it: a table up
            // to FRESH old is reused, and a census under way when it ended is
            // shared (#5520). A reading taken after that has it no more.
            wait_until("an ended provider is not known", || {
                read_own_sessions(provider.id()).is_none()
            });
        }
    }
}
