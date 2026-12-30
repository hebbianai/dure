//! Whether Claude Code still runs a conversation outside the Agent's own
//! terminal (#3893). From 2.1.285 `--resume` opens a background session that
//! still runs, in its old folder, and stopping the terminal doesn't stop that
//! session. Two proofs are read every time, as each misses what the other
//! shows: Claude's own list names a session started in the background, whose
//! command line doesn't name its conversation; the process table names a copy
//! that the left arrow made, which Claude lists only under the copy's own ID.
//! A worker that Claude started in advance can run such a copy and name
//! nothing, so Claude's record of its workers is read too. Claude doesn't
//! document that file: it only ever adds a refusal.
use dure_private_files::Entry;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
#[cfg(test)]
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use dure_provider_profile::usage_check::claude_reader::is_claude_program;
use futures_util::future::try_join_all;
use hebbian_bounded_process::CommandSpec;
use serde::Deserialize;
use serde_json::value::RawValue;

use crate::BackendDispatchError;
use crate::backend_log::event::{MoveProbe, ProbeFailure};
use crate::provider_executable::{
    ProbeError, VERSION_UNAVAILABLE, VERSION_UNSUPPORTED, resolve_provider_executable,
};

// Refusal harm (repeat): Claude's own worker kept running in the old folder after the terminal stopped, beside the session the move starts.
const RUNS: &str = "agent_project_move_background_session";
/// A target's own Claude isn't listed in the first moments of its start.
const START_CHECKS: u32 = 3;
const START_CHECK_WAIT: Duration = Duration::from_secs(1);

const LIST_TIMEOUT: Duration = Duration::from_secs(5);
/// Each is a start of Claude's program.
const LISTS_AT_ONCE: usize = 8;
const MAX_LIST_BYTES: usize = 256 * 1024;
const MAX_ROSTER_BYTES: usize = 1024 * 1024;
/// A process's start is read in whole seconds on some systems.
const START_PRECISION_MS: u64 = 2_000;
const READS: u32 = 5;
const READ_PAUSE: Duration = Duration::from_millis(20);

/// One session of `claude agents --json --all`. Only what the answer needs is
/// read, and only a stop ID ever leaves this module.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    /// Which of [`Proof::accounts`] lists it.
    #[serde(skip)]
    account: usize,
    kind: String,
    session_id: String,
    id: Option<String>,
    pid: Option<u32>,
    state: Option<String>,
    started_at: Option<u64>,
}

impl Listed {
    fn is_terminal(&self) -> bool {
        self.kind == "interactive"
    }

    /// Whether this entry describes `process`: a process that was there when
    /// the entry began and still is has kept its ID to itself.
    fn is(&self, process: &Running) -> bool {
        self.pid == Some(process.pid)
            && self
                .started_at
                .is_some_and(|at| process.started_ms <= at.saturating_add(START_PRECISION_MS))
    }

    /// Stopped, and its process gone: a crash leaves its ID behind.
    fn has_ended(&self) -> bool {
        matches!(self.state.as_deref(), Some("stopped" | "failed"))
            && self.pid.is_none_or(|pid| is_gone(pid, self.started_at))
    }

    fn stop_id(&self) -> Option<String> {
        self.id
            .clone()
            .filter(|id| {
                id.len() <= 64 && id.starts_with(|first: char| first.is_ascii_alphanumeric())
            })
            .filter(|id| {
                id.bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
    }
}

/// A live Claude process whose command line names the conversation.
struct Running {
    pid: u32,
    started_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Refusal {
    /// It still runs, with the ID `claude stop` takes when one is certain, on
    /// this one of [`Proof::accounts`] when that is known.
    Runs {
        stop_id: Option<String>,
        account: Option<usize>,
    },
    Unchecked(ProbeError),
}

const UNREADABLE_RECORD: Refusal =
    Refusal::Unchecked(MoveProbe::WorkerRecord.failed(ProbeFailure::Unreadable));
const MISSING_SESSION: Refusal =
    Refusal::Unchecked(MoveProbe::WorkerRecord.failed(ProbeFailure::MissingSession));

/// Whether a move that finds this just before its stop keeps the source: the
/// preview passed, so a new one says what changed.
pub(crate) fn keeps_source(code: &str) -> bool {
    [RUNS, VERSION_UNAVAILABLE, VERSION_UNSUPPORTED].contains(&code)
}

/// Whether a start with these arguments exits instead of opening a background
/// session that still runs, as Claude Code does with `--settings`: the last
/// guard against a session that began after the check.
pub(super) fn never_opened_by(arguments: &[String]) -> bool {
    arguments.iter().any(|one| one == "--settings")
}

/// An account's own list and record, as Claude keeps them apart.
pub(super) struct Account {
    pub(super) environment: hmux_client::ProviderStateEnvironment,
    /// The folder Claude keeps this account's sessions in.
    pub(super) folder: PathBuf,
}

/// What proves that Claude runs a conversation in no background session.
pub(crate) struct Proof {
    pub(super) executable: String,
    /// The account the Agent uses now, then those that Dure switched the
    /// conversation away from: a session of theirs goes on there.
    pub(super) accounts: Vec<Account>,
    pub(super) conversation: String,
    /// The name of the folder the Agent works in, by which a person knows its
    /// sessions in Claude's list.
    pub(super) agent_folder: Option<String>,
}

impl Proof {
    /// Refuses while Claude runs the conversation anywhere but in the Agent's
    /// own terminal, whose process is `own` while it runs.
    pub(crate) async fn none_runs(&self, own: Option<u32>) -> Result<(), BackendDispatchError> {
        self.check(own).await.map_err(|refusal| self.words(refusal))
    }

    /// As [`Self::none_runs`] once the source has stopped. What passes by
    /// itself is given time to: a slow answer, and an earlier attempt's target
    /// that Claude doesn't list yet.
    pub(crate) async fn none_runs_at_start(&self) -> Result<(), BackendDispatchError> {
        for _ in 1..START_CHECKS {
            if self.check(None).await.is_ok() {
                return Ok(());
            }
            tokio::time::sleep(START_CHECK_WAIT).await;
        }
        self.none_runs(None).await
    }

    /// The list is read first: a session that goes to the background in
    /// between is then in the process table.
    async fn check(&self, own: Option<u32>) -> Result<(), Refusal> {
        let mut lists = Vec::with_capacity(self.accounts.len());
        for accounts in self.accounts.chunks(LISTS_AT_ONCE) {
            let asked = accounts
                .iter()
                .map(|one| list(&self.executable, &one.environment));
            lists.extend(try_join_all(asked).await?);
        }
        for (account, listed) in lists.iter_mut().enumerate() {
            listed.iter_mut().for_each(|one| one.account = account);
        }
        let records = lists.iter().zip(&self.accounts).map(|(listed, account)| {
            let sessions = background(listed).map(|one| one.session_id.clone());
            (account.folder.clone(), sessions.collect::<Vec<_>>())
        });
        let (name, records) = (self.conversation.clone(), records.collect::<Vec<_>>());
        let (running, recorded) = tokio::task::spawn_blocking(move || {
            let recorded = records
                .iter()
                .map(|(folder, sessions)| roster(folder, &name, sessions))
                .collect::<Result<Vec<_>, _>>()?;
            Ok::<_, Refusal>((running(&name)?, recorded))
        })
        .await
        .map_err(|_| Refusal::Unchecked(MoveProbe::BackgroundCheck.failed(ProbeFailure::Join)))??;
        let listed = lists.iter().flatten().collect::<Vec<_>>();
        let answered = answer(&self.conversation, &listed, &running, own);
        let records = lists.iter().zip(&recorded).enumerate();
        let refused = records.filter_map(|(account, (listed, recorded))| {
            recorded
                .proves(&background(listed).collect::<Vec<_>>(), account)
                .err()
        });
        settle(answered, &refused.collect::<Vec<_>>())
    }

    /// With what a person's `claude stop` needs: the ID, or the folder to find
    /// it by, and the folder of an account that isn't Claude's default, where
    /// alone Claude finds the session.
    fn words(&self, refusal: Refusal) -> BackendDispatchError {
        let (stop_id, account) = match refusal {
            Refusal::Runs { stop_id, account } => (stop_id, account),
            Refusal::Unchecked(error) => return error.record().into(),
        };
        let refused = BackendDispatchError::from(RUNS);
        let folder = self.accounts[account.unwrap_or(0)]
            .environment
            .values()
            .get("CLAUDE_CONFIG_DIR");
        let details: serde_json::Map<_, _> = [
            ("backgroundSessionId", stop_id),
            ("accountFolder", folder.map(ToString::to_string)),
            ("agentFolder", self.agent_folder.clone()),
        ]
        .into_iter()
        .filter_map(|(name, value)| Some((name.to_owned(), value?.into())))
        .collect();
        if details.is_empty() {
            refused
        } else {
            refused.with_details(details.into())
        }
    }
}

/// A process that no list explains names no account, and a record can: that
/// answer comes first, as `claude stop` works on that account only.
fn settle(answered: Result<(), Refusal>, records: &[Refusal]) -> Result<(), Refusal> {
    let named = |refusal: &&Refusal| {
        matches!(
            refusal,
            Refusal::Runs {
                account: Some(_),
                ..
            }
        )
    };
    let listed = answered.as_ref().err();
    listed
        .filter(named)
        .or_else(|| records.iter().find(named))
        .or(listed)
        .or_else(|| records.first())
        .map_or(Ok(()), |refusal| Err(refusal.clone()))
}

fn background(listed: &[Listed]) -> impl Iterator<Item = &Listed> {
    listed.iter().filter(|session| !session.is_terminal())
}

/// Whether the process that had this ID at `started` is shown to have ended:
/// it has, or one that started later has the ID and isn't Claude, as setting
/// the clock moves a start as well. One this user may not look at shows
/// nothing.
fn is_gone(pid: u32, started: Option<u64>) -> bool {
    if hebbian_process_sampler::process_has_ended(pid) {
        return true;
    }
    let started_later = hebbian_process_sampler::process_start_time(pid)
        .and_then(hebbian_process_sampler::process_start_unix_ms)
        .zip(started)
        .is_some_and(|(now, at)| now > at.saturating_add(START_PRECISION_MS));
    started_later
        && match shown(pid) {
            Ok(Some((_, arguments))) => !arguments.is_empty() && !is_claude(&arguments),
            Ok(None) => true,
            Err(_) => false,
        }
}

/// What the check takes from Claude's record of its background workers.
#[derive(Debug, Default, Eq, PartialEq)]
struct Recorded {
    conversation: Named,
    /// Which of the listed sessions it doesn't name.
    missing: Vec<usize>,
}

/// Where the record names the conversation.
#[derive(Debug, Default, Eq, PartialEq)]
enum Named {
    #[default]
    Nowhere,
    /// Only in these workers.
    By(Vec<Worker>),
    /// Somewhere no worker's processes speak for.
    Elsewhere,
}

#[derive(Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Worker {
    pid: u32,
    repl_pid: u32,
    started_at: u64,
}

/// The record's workers, each as it stands in the file: nothing but
/// [`Worker`] is ever parsed.
#[derive(Deserialize)]
struct Workers<'file> {
    #[serde(borrow)]
    workers: HashMap<&'file str, &'file RawValue>,
}

/// The record's bytes, cleared when they are dropped.
struct Bytes(Vec<u8>);

impl Drop for Bytes {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
    }
}

/// Reads Claude's record of its background workers. Only a regular file of
/// this user's, at its own place, is read, and only IDs, process IDs and start
/// times are taken: its bytes are gone when this returns. Its text is searched
/// for the IDs, so another layout of the file hides none.
fn roster(account: &Path, conversation: &str, sessions: &[String]) -> Result<Recorded, Refusal> {
    let nothing = || Recorded {
        missing: (0..sessions.len()).collect(),
        ..Recorded::default()
    };
    let folder = account.join("daemon");
    match Entry::at(&folder) {
        Ok(entry)
            if entry.metadata().is_dir()
                && !entry.is_link()
                && (cfg!(unix) || entry.owner_only()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(nothing()),
        _ => return Err(UNREADABLE_RECORD),
    }
    let mut file = match crate::private_record::open_for_read(&folder.join("roster.json")) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(nothing()),
        Err(_) => return Err(UNREADABLE_RECORD),
    };
    let entry = Entry::of(&file).map_err(|_| UNREADABLE_RECORD)?;
    if !entry.metadata().is_file()
        || !entry.is_this_accounts()
        || (cfg!(windows) && !crate::private_record::private_file(&entry))
        || entry.metadata().len() > MAX_ROSTER_BYTES as u64
    {
        return Err(UNREADABLE_RECORD);
    }
    // At its full size from the start, so that no growth leaves a copy behind.
    let mut bytes = Bytes(vec![0; MAX_ROSTER_BYTES + 1]);
    let mut length = 0;
    loop {
        match file.read(&mut bytes.0[length..]) {
            Ok(0) => break,
            Ok(read) => length += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Err(UNREADABLE_RECORD),
        }
    }
    if length > MAX_ROSTER_BYTES {
        return Err(UNREADABLE_RECORD);
    }
    let text = &bytes.0[..length];
    let missing = (0..sessions.len())
        .filter(|at| names(text, &sessions[*at]) == 0)
        .collect();
    let total = names(text, conversation);
    let conversation = if total == 0 {
        Named::Nowhere
    } else {
        serde_json::from_slice::<Workers>(text)
            .ok()
            .and_then(|record| {
                let mut found = 0;
                let mut by = Vec::new();
                for worker in record.workers.values() {
                    let here = names(worker.get().as_bytes(), conversation);
                    if here > 0 {
                        found += here;
                        by.push(serde_json::from_str(worker.get()).ok()?);
                    }
                }
                (found == total).then_some(Named::By(by))
            })
            .unwrap_or(Named::Elsewhere)
    };
    Ok(Recorded {
        conversation,
        missing,
    })
}

impl Recorded {
    /// Refuses for a conversation the record names, unless every worker that
    /// names it has ended: a crash or a restart of the computer leaves those
    /// there, also after `claude stop`. A background session that runs but
    /// isn't recorded shows a record that moved, was rebuilt or was cut short,
    /// which proves nothing.
    fn proves(&self, background: &[&Listed], account: usize) -> Result<(), Refusal> {
        let ended = |worker: &Worker| {
            let gone = |pid| is_gone(pid, Some(worker.started_at));
            gone(worker.pid) && gone(worker.repl_pid)
        };
        match &self.conversation {
            Named::Nowhere => {}
            Named::By(workers) if workers.iter().all(ended) => {}
            Named::By(_) | Named::Elsewhere => {
                return Err(Refusal::Runs {
                    stop_id: None,
                    account: Some(account),
                });
            }
        }
        // Without a process ID, only a finished one is known not to run.
        let runs = |session: &Listed| match session.pid {
            Some(pid) => !is_gone(pid, session.started_at),
            None => !session.has_ended() && session.state.as_deref() != Some("done"),
        };
        if self.missing.iter().any(|at| runs(background[*at])) {
            return Err(MISSING_SESSION);
        }
        Ok(())
    }
}

/// How often `text` has `id`, whatever is around it.
fn names(text: &[u8], id: &str) -> usize {
    text.windows(id.len())
        .filter(|window| *window == id.as_bytes())
        .count()
}

fn answer(
    conversation: &str,
    listed: &[&Listed],
    running: &[Running],
    own: Option<u32>,
) -> Result<(), Refusal> {
    for session in listed {
        if session.session_id == conversation && !session.is_terminal() && !session.has_ended() {
            // Its process names nothing, so its ID isn't given.
            return Err(Refusal::Runs {
                stop_id: None,
                account: Some(session.account),
            });
        }
    }
    // The Agent's terminal: its own process, or before that is known, the one
    // terminal Claude lists.
    let mut terminal = None;
    let mut others = Vec::new();
    for process in running {
        let session = listed.iter().find(|session| session.is(process));
        let is_own = own == Some(process.pid)
            || session.is_some_and(|one| one.is_terminal() && one.session_id == conversation);
        if is_own && terminal.is_none() {
            terminal = Some(process.pid);
        } else if session.is_some_and(|one| one.is_terminal() && one.session_id != conversation) {
            // A terminal that began with this conversation and has another now.
        } else {
            others.push(session.filter(|one| !one.is_terminal()));
        }
    }
    if others.is_empty() {
        return Ok(());
    }
    // A worker's host process names the conversation too, unlisted.
    let known = || others.iter().copied().flatten();
    let session = known()
        .find(|one| one.stop_id().is_some())
        .or_else(|| known().next());
    Err(Refusal::Runs {
        stop_id: session.and_then(|one| one.stop_id()),
        account: session.map(|one| one.account),
    })
}

/// Claude's supported list, which starts neither its background service nor a
/// conversation. It gets only what finds the program and the account's folder.
async fn list(
    executable: &str,
    environment: &hmux_client::ProviderStateEnvironment,
) -> Result<Vec<Listed>, Refusal> {
    let program = resolve_provider_executable(executable)
        .map_err(|_| Refusal::Unchecked(MoveProbe::SessionList.failed(ProbeFailure::Lookup)))?;
    let mut command = CommandSpec::new(program);
    command
        .args(["agents", "--json", "--all"])
        .current_dir("/")
        .clear_env()
        .env("DISABLE_AUTOUPDATER", "1")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
    if let Some(path) = hebbian_bounded_process::person_launch::search_path() {
        command.env("PATH", path);
    }
    if let Some(home) = std::env::var_os(crate::person_home::VARIABLE) {
        command.env(crate::person_home::VARIABLE, home);
    }
    for (name, value) in environment.values() {
        command.env(name, value);
    }
    MoveProbe::SessionList
        .read(&mut command, LIST_TIMEOUT, MAX_LIST_BYTES, |bytes| {
            serde_json::from_slice(bytes).ok()
        })
        .await
        .map_err(Refusal::Unchecked)
}

fn running(conversation: &str) -> Result<Vec<Running>, Refusal> {
    let named = hebbian_process_sampler::processes_naming(&[conversation.to_owned()])
        .map_err(|_| unreadable(MoveProbe::ProcessTable))?;
    let mut running = Vec::new();
    for pid in named.into_values().flatten() {
        // One that ended since runs nothing any more.
        let Some((started, arguments)) = shown(pid)? else {
            continue;
        };
        // Something else can name it too: a tool Claude started, or an editor.
        if is_claude(&arguments) && arguments.iter().any(|one| is_or_opens(one, conversation)) {
            running.push(Running {
                pid,
                started_ms: hebbian_process_sampler::process_start_unix_ms(started)
                    .ok_or_else(|| unreadable(MoveProbe::ProcessStart))?,
            });
        }
    }
    Ok(running)
}

fn unreadable(step: MoveProbe) -> Refusal {
    Refusal::Unchecked(step.failed(ProbeFailure::Unreadable))
}

/// When a process started and its arguments, or `None` once it has ended. The
/// tools Claude starts carry the conversation's ID in their environment, and a
/// process that is ending or starting a program shows no arguments for a
/// moment, so one that shows none is read again before it refuses the move.
fn shown(pid: u32) -> Result<Option<(u64, Vec<String>)>, Refusal> {
    let read = || {
        (
            hebbian_process_sampler::process_start_time(pid),
            hebbian_process_sampler::process_argv(pid),
        )
    };
    until_shown(READ_PAUSE, read, || {
        hebbian_process_sampler::process_has_ended(pid)
    })
}

fn until_shown(
    pause: Duration,
    mut read: impl FnMut() -> (Option<u64>, Option<Vec<String>>),
    mut ended: impl FnMut() -> bool,
) -> Result<Option<(u64, Vec<String>)>, Refusal> {
    let mut reads = 0;
    loop {
        let step = match read() {
            (Some(started), Some(arguments)) => return Ok(Some((started, arguments))),
            _ if ended() => return Ok(None),
            (None, _) => MoveProbe::ProcessStart,
            (Some(_), None) => MoveProbe::ProcessArguments,
        };
        reads += 1;
        if reads == READS {
            return Err(unreadable(step));
        }
        std::thread::sleep(pause);
    }
}

fn is_claude(arguments: &[String]) -> bool {
    let arguments: Vec<_> = arguments.iter().map(OsString::from).collect();
    is_claude_program(OsStr::new(""), None, &arguments)
}

/// Whether an argument is the conversation's ID or its transcript, alone or
/// after `--option=`. A prompt that mentions the ID opens nothing.
fn is_or_opens(argument: &str, conversation: &str) -> bool {
    let value = match argument.split_once('=') {
        Some((option, value)) if option.starts_with("--") => value,
        _ => argument,
    };
    value == conversation
        || (value.starts_with('/') || !value.contains(char::is_whitespace))
            && Path::new(value)
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(".jsonl"))
                == Some(conversation)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONVERSATION: &str = "11111111-2222-4333-8444-555555555555";
    const COPY: &str = "99999999-2222-4333-8444-555555555555";
    /// In every part of a record that the check doesn't take.
    const MARKER: &str = "not-for-the-check";
    /// Above every system's highest process ID.
    const GONE: u32 = 999_999_999;

    /// `None` is a read that shows the process but not its arguments.
    #[test]
    fn a_process_that_shows_no_arguments_for_a_moment_refuses_nothing() {
        let looked = |shown_at: u32, ended_at: u32| {
            let reads = std::cell::Cell::new(0);
            let read = || {
                reads.set(reads.get() + 1);
                let arguments = (reads.get() >= shown_at).then(|| vec!["node".to_owned()]);
                (Some(7), arguments)
            };
            until_shown(Duration::ZERO, read, || reads.get() >= ended_at)
        };

        assert_eq!(looked(u32::MAX, 3), Ok(None), "it was ending");
        let shown = Some((7, vec!["node".to_owned()]));
        assert_eq!(looked(3, u32::MAX), Ok(shown), "it was starting a program");
        assert_eq!(
            looked(u32::MAX, u32::MAX),
            Err(unreadable(MoveProbe::ProcessArguments)),
            "it runs on and never shows them"
        );
    }

    fn listed(json: serde_json::Value) -> Vec<Listed> {
        serde_json::from_value(json).unwrap()
    }

    fn answer(
        conversation: &str,
        listed: &[Listed],
        running: &[Running],
        own: Option<u32>,
    ) -> Result<(), Refusal> {
        super::answer(
            conversation,
            &listed.iter().collect::<Vec<_>>(),
            running,
            own,
        )
    }

    fn running(pid: u32) -> Running {
        Running {
            pid,
            started_ms: 1_000_000,
        }
    }

    fn session(kind: &str, session: &str, pid: Option<u32>, state: &str) -> serde_json::Value {
        serde_json::json!({
            "kind": kind, "sessionId": session, "id": &session[..8], "pid": pid, "state": state,
            "startedAt": 1_000_400, "cwd": "/somewhere", "name": "private words",
        })
    }

    /// As Claude Code 2.1.358 listed them and the process table showed them.
    #[test]
    fn a_session_outside_the_agents_terminal_is_found_by_either_proof() {
        let runs = |id: Option<&str>| {
            Err(Refusal::Runs {
                stop_id: id.map(str::to_owned),
                account: Some(0),
            })
        };
        let unlisted = || {
            Err(Refusal::Runs {
                stop_id: None,
                account: None,
            })
        };
        let own = session("interactive", CONVERSATION, Some(7), "");
        let mut live = session(
            "background",
            CONVERSATION,
            Some(std::process::id()),
            "stopped",
        );
        live["startedAt"] = u64::MAX.into();
        for (what, list, processes, expected) in [
            ("nothing", vec![], vec![], Ok(())),
            ("the agent's terminal", vec![own.clone()], vec![7], Ok(())),
            (
                "started in the background: only the list names it",
                vec![session("background", CONVERSATION, Some(8), "working")],
                vec![],
                runs(None),
            ),
            (
                "a copy: only the process table names it",
                vec![own.clone(), session("background", COPY, Some(8), "blocked")],
                vec![7, 8],
                runs(Some("99999999")),
            ),
            (
                "a missing pid proves nothing",
                vec![session("background", CONVERSATION, None, "blocked")],
                vec![],
                runs(None),
            ),
            (
                "nor does a finished turn",
                vec![session("background", CONVERSATION, None, "done")],
                vec![],
                runs(None),
            ),
            (
                "a stopped one that still has a process",
                vec![live],
                vec![],
                runs(None),
            ),
            (
                "one stopped after a crash took its process",
                vec![session("background", CONVERSATION, Some(GONE), "stopped")],
                vec![],
                Ok(()),
            ),
            (
                "a terminal that has another conversation now",
                vec![own.clone(), session("interactive", COPY, Some(8), "")],
                vec![7, 8],
                Ok(()),
            ),
            (
                "a stopped one",
                vec![session("background", CONVERSATION, None, "stopped")],
                vec![],
                Ok(()),
            ),
            (
                "another conversation's",
                vec![session("background", COPY, Some(8), "working")],
                vec![],
                Ok(()),
            ),
            ("a process Claude doesn't list", vec![], vec![8], unlisted()),
            (
                "a second terminal",
                vec![own, session("interactive", CONVERSATION, Some(8), "")],
                vec![7, 8],
                unlisted(),
            ),
            (
                "a kind Claude adds later",
                vec![session("cloud", CONVERSATION, None, "working")],
                vec![],
                runs(None),
            ),
        ] {
            let processes = processes.into_iter().map(running).collect::<Vec<_>>();
            let list = listed(serde_json::Value::Array(list));
            assert_eq!(
                answer(CONVERSATION, &list, &processes, None),
                expected,
                "{what}"
            );
        }
    }

    /// The left arrow leaves the terminal at Claude's agents, unlisted, and the
    /// copy's worker has a host process that names the conversation as well.
    #[test]
    fn the_agents_terminal_is_known_by_its_process_while_claude_does_not_list_it() {
        let copy = listed(serde_json::json!([session(
            "background",
            COPY,
            Some(8),
            "blocked"
        )]));
        assert_eq!(
            answer(
                CONVERSATION,
                &copy,
                &[running(7), running(9), running(8)],
                Some(7)
            ),
            Err(Refusal::Runs {
                stop_id: Some("99999999".into()),
                account: Some(0),
            })
        );
        let stopped = listed(serde_json::json!([session(
            "background",
            COPY,
            None,
            "stopped"
        )]));
        assert_eq!(
            answer(CONVERSATION, &stopped, &[running(7)], Some(7)),
            Ok(())
        );
        for own in [None, Some(6)] {
            assert_eq!(
                answer(CONVERSATION, &stopped, &[running(7)], own),
                Err(Refusal::Runs {
                    stop_id: None,
                    account: None
                })
            );
        }
    }

    /// `claude stop` finds a session only in the folder of the account that
    /// runs it.
    #[test]
    fn the_account_that_lists_the_session_is_named() {
        let mut list = listed(serde_json::json!([
            session("interactive", CONVERSATION, Some(7), ""),
            session("background", COPY, Some(8), "blocked"),
        ]));
        list[1].account = 2;
        assert_eq!(
            answer(
                CONVERSATION,
                &list,
                &[running(7), running(9), running(8)],
                None
            ),
            Err(Refusal::Runs {
                stop_id: Some("99999999".into()),
                account: Some(2),
            })
        );
    }

    #[test]
    fn a_record_names_the_account_of_a_process_that_no_list_explains() {
        let runs = |stop_id: Option<&str>, account| Refusal::Runs {
            stop_id: stop_id.map(str::to_owned),
            account,
        };
        let records = [MISSING_SESSION, runs(None, Some(1))];
        for (answered, records, expected) in [
            (Ok(()), &[][..], Ok(())),
            (Ok(()), &records[..1], Err(MISSING_SESSION)),
            (Ok(()), &records, Err(runs(None, Some(1)))),
            (Err(runs(None, None)), &records, Err(runs(None, Some(1)))),
            (Err(runs(None, None)), &records[..1], Err(runs(None, None))),
            (
                Err(runs(Some("a"), Some(0))),
                &records,
                Err(runs(Some("a"), Some(0))),
            ),
        ] {
            assert_eq!(settle(answered, records), expected);
        }
    }

    /// The process that has the listed one's ID now started after it.
    #[test]
    fn a_reused_process_id_names_no_session_to_stop() {
        let list = listed(serde_json::json!([session(
            "background",
            COPY,
            Some(8),
            "blocked"
        )]));
        let later = Running {
            pid: 8,
            started_ms: 1_010_000,
        };
        assert_eq!(
            answer(CONVERSATION, &list, &[later], None),
            Err(Refusal::Runs {
                stop_id: None,
                account: None
            })
        );
    }

    #[test]
    fn a_stop_id_that_is_no_plain_word_is_never_shown() {
        for id in ["", "-x", "a b", "$(x)", "a\nb"] {
            let mut entry = session("background", COPY, Some(8), "blocked");
            entry["id"] = id.into();
            assert_eq!(
                answer(
                    CONVERSATION,
                    &listed(serde_json::json!([entry])),
                    &[running(8)],
                    None
                ),
                Err(Refusal::Runs {
                    stop_id: None,
                    account: Some(0)
                }),
                "{id:?}"
            );
        }
    }

    /// Its answer to a record with this text, in a folder of its own.
    fn record(text: Option<&str>, background: serde_json::Value) -> Result<(), Refusal> {
        let account = tempfile::tempdir().unwrap();
        if let Some(text) = text {
            fs::create_dir(account.path().join("daemon")).unwrap();
            fs::write(account.path().join("daemon/roster.json"), text).unwrap();
        }
        let listed = listed(background);
        let ids: Vec<_> = listed.iter().map(|one| one.session_id.clone()).collect();
        let read = roster(account.path(), CONVERSATION, &ids)?;
        assert!(!format!("{read:?}").contains(MARKER), "{read:?}");
        let answer = read.proves(&listed.iter().collect::<Vec<_>>(), 0);
        assert!(!format!("{answer:?}").contains(MARKER), "{answer:?}");
        answer
    }

    fn background(session_id: &str, pid: u32) -> serde_json::Value {
        let mut entry = session("background", session_id, Some(pid), "blocked");
        entry["startedAt"] = u64::MAX.into();
        entry
    }

    /// A copy in a worker that Claude started in advance: neither the list nor
    /// the process table names the original.
    #[test]
    fn a_copy_that_only_the_record_names_is_refused() {
        let copy = || serde_json::json!([background(COPY, std::process::id())]);
        assert_eq!(answer(CONVERSATION, &listed(copy()), &[], None), Ok(()));
        let made_from = |id: &str| format!(r#"{{"any":["{COPY}","/projects/{id}.jsonl"]}}"#);
        for (text, expected) in [
            (
                Some(made_from(CONVERSATION)),
                Err(Refusal::Runs {
                    stop_id: None,
                    account: Some(0),
                }),
            ),
            (Some(made_from(COPY)), Ok(())),
            (
                Some(made_from(&format!("\\n{CONVERSATION}"))),
                Err(Refusal::Runs {
                    stop_id: None,
                    account: Some(0),
                }),
            ),
            // Cut short, rebuilt or gone: it doesn't name the copy that runs.
            (Some(String::new()), Err(MISSING_SESSION)),
            (Some("{}".into()), Err(MISSING_SESSION)),
            (None, Err(MISSING_SESSION)),
        ] {
            assert_eq!(record(text.as_deref(), copy()), expected, "{text:?}");
        }
        // One that ended leaves its place in the list, not in the record.
        let ended = serde_json::json!([background(COPY, GONE)]);
        let finished = serde_json::json!([
            session("background", COPY, None, "stopped"),
            session("background", COPY, None, "done")
        ]);
        for quiet in [serde_json::json!([]), ended, finished] {
            assert_eq!(record(None, quiet), Ok(()));
        }
        for running in [
            session("background", COPY, None, "blocked"),
            session("cloud", COPY, None, "working"),
        ] {
            assert_eq!(
                record(None, serde_json::json!([running])),
                Err(MISSING_SESSION)
            );
        }
    }

    /// Claude's record after a crash, which `claude stop` leaves as it is.
    #[test]
    fn a_worker_whose_processes_have_ended_no_longer_holds_the_conversation() {
        let alive = std::process::id();
        let worker = |pid: u32, repl: u32, started: u64| {
            serde_json::json!({"pid": pid, "replPid": repl, "startedAt": started, "other": MARKER,
                "names": [format!("/projects/{CONVERSATION}.jsonl")], "more": {"nested": MARKER}})
        };
        let runs = || {
            Err(Refusal::Runs {
                stop_id: None,
                account: Some(0),
            })
        };
        let ended = || worker(GONE, GONE, 1);
        for (what, text, expected) in [
            (
                "both ended",
                serde_json::json!({"workers": {"a": ended()}, "other": MARKER}),
                Ok(()),
            ),
            (
                "a later process has the ID",
                serde_json::json!({"workers": {"a": worker(alive, GONE, 1)}}),
                Ok(()),
            ),
            (
                "Claude still runs",
                serde_json::json!({"workers": {"a": worker(GONE, alive, u64::MAX)}}),
                runs(),
            ),
            (
                "another worker runs",
                serde_json::json!({"workers": {"a": ended(), "b": worker(alive, alive, u64::MAX)}}),
                runs(),
            ),
            (
                "a process it doesn't name",
                serde_json::json!({"workers": {"a": {"pid": GONE, "startedAt": 1, "other": MARKER,
                    "names": [CONVERSATION]}}}),
                runs(),
            ),
            (
                "no process at all",
                serde_json::json!({"workers": {"a": {"names": [CONVERSATION], "pid": MARKER}}}),
                runs(),
            ),
            (
                "named elsewhere",
                serde_json::json!({"workers": {"a": ended()}, "next": CONVERSATION, "other": MARKER}),
                runs(),
            ),
            (
                "another layout",
                serde_json::json!([ended(), MARKER]),
                runs(),
            ),
        ] {
            assert_eq!(
                record(Some(&text.to_string()), serde_json::json!([])),
                expected,
                "{what}"
            );
        }
        let cut_short = format!(r#"{{"workers":{{"a":{{"names":["{CONVERSATION}"],"o":"{MARKER}"#);
        assert_eq!(record(Some(&cut_short), serde_json::json!([])), runs());
    }

    #[test]
    fn only_a_process_shown_to_have_ended_is_gone() {
        assert!(is_gone(GONE, None));
        assert!(!is_gone(std::process::id(), None), "it runs");
        assert!(
            is_gone(std::process::id(), Some(1)),
            "a later one has the ID"
        );
        assert!(!is_gone(std::process::id(), Some(u64::MAX)));
        assert!(!is_gone(0, Some(1)), "no process ID");
        // Windows says of this number that no process has it.
        assert_eq!(is_gone(u32::MAX, Some(1)), cfg!(windows), "no process ID");
    }

    #[test]
    fn only_an_argument_that_is_the_conversation_names_it() {
        for (argument, names) in [
            (CONVERSATION.to_owned(), true),
            (format!("--resume={CONVERSATION}"), true),
            (format!("/home/a b/projects/x/{CONVERSATION}.jsonl"), true),
            (format!("{CONVERSATION}-2"), false),
            (format!("Read /projects/x/{CONVERSATION}.jsonl"), false),
            (format!("Go on with {CONVERSATION}"), false),
        ] {
            assert_eq!(is_or_opens(&argument, CONVERSATION), names, "{argument}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_a_plain_roster_at_its_own_place_is_read() {
        let account = tempfile::tempdir().unwrap();
        let read = || roster(account.path(), CONVERSATION, &[]);
        assert_eq!(read(), Ok(Recorded::default()));
        let folder = account.path().join("daemon");
        fs::create_dir(&folder).unwrap();
        assert_eq!(read(), Ok(Recorded::default()));
        let file = folder.join("roster.json");
        fs::write(&file, "{}").unwrap();
        assert_eq!(read(), Ok(Recorded::default()));
        fs::write(&file, CONVERSATION).unwrap();
        assert_eq!(read().unwrap().conversation, Named::Elsewhere);
        fs::write(&file, vec![b' '; MAX_ROSTER_BYTES + 1]).unwrap();
        assert_eq!(read(), Err(UNREADABLE_RECORD), "too large");
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert_eq!(read(), Err(UNREADABLE_RECORD), "not a file");
        fs::remove_dir(&file).unwrap();
        let elsewhere = account.path().join("elsewhere.json");
        fs::write(&elsewhere, "{}").unwrap();
        std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
        assert_eq!(read(), Err(UNREADABLE_RECORD), "a link");
        fs::remove_file(&file).unwrap();
        let moved = account.path().join("moved");
        fs::rename(&folder, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &folder).unwrap();
        assert_eq!(read(), Err(UNREADABLE_RECORD), "a linked folder");
    }

    #[test]
    fn only_a_start_with_settings_never_opens_a_background_session() {
        let words = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
        assert!(never_opened_by(&words("--settings /s.json --resume id")));
        assert!(!never_opened_by(&words("--resume id")));
    }

    #[test]
    fn claude_is_known_by_its_name_or_its_installers_path() {
        for (program, claude) in [
            ("claude", true),
            ("/opt/tools/2.1.358/claude", true),
            ("/home/person/.local/share/claude/versions/2.1.358", true),
            (
                "/usr/lib/node_modules/@anthropic-ai/claude-code/bin/claude.exe",
                true,
            ),
            ("/usr/bin/vim", false),
            ("/home/claude/bin/vim", false),
            ("hmux-runtime", false),
        ] {
            assert_eq!(is_claude(&[program.to_owned()]), claude, "{program}");
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn only_a_live_claude_that_names_the_conversation_is_counted() {
        use std::io::Read as _;
        use std::os::unix::process::CommandExt as _;

        // A conversation of its own: another run of this test may be alive.
        let conversation = format!("conversation-{}", std::process::id());
        let start = |name: &str| {
            let mut started = std::process::Command::new("/bin/sh")
                .arg0(name)
                .args([
                    "-c",
                    "echo; read _",
                    &format!("/history/{conversation}.jsonl"),
                ])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            // The process table can show the shell before it shows its
            // arguments. Once the shell has said a line, it shows them.
            let said = started.stdout.as_mut().unwrap();
            said.read_exact(&mut [0; 1]).unwrap();
            started
        };
        let (mut claude, mut other) = (start("claude"), start("editor"));
        let found = super::running(&conversation).unwrap();
        assert_eq!(
            found.iter().map(|process| process.pid).collect::<Vec<_>>(),
            [claude.id()]
        );
        // Setting the clock moves a live process's start as well.
        assert!(!is_gone(claude.id(), Some(1)));
        assert!(is_gone(other.id(), Some(1)));
        // One that ended is gone before anything collects it.
        drop(claude.stdin.take());
        let ended = (0..200).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            is_gone(claude.id(), None)
        });
        assert!(ended);
        for process in [&mut claude, &mut other] {
            drop(process.stdin.take());
            process.wait().unwrap();
        }
        assert!(super::running(&conversation).unwrap().is_empty());
    }
}
