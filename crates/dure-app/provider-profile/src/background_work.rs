//! The agent's running background work, and the prompts it scheduled to run
//! later, read from the provider's own records.
//!
//! Claude Code records background shells, monitors, subagents and workflows in
//! its session files: the call and its result in `<conversation>.jsonl`, and
//! per-agent transcripts, metadata and workflow journals beside it in
//! `<conversation>/`. Its session cron jobs are recorded the same way: the
//! call that creates or deletes one, each firing, and the jobs a compaction
//! carries forward. These are internal provider formats, so an item is
//! listed only when every field it needs is present, and an item is never
//! inferred from file activity: its own files only say when it was last
//! active. The items that ended are kept with how and when they ended, so a
//! view can show them beside the work still running. Whether the provider
//! process is alive at all is the Host's fact, not this reader's: callers
//! gate the list with it.
use crate::transcript::{bounded_suffix, safe_id};
use dure_provider_transcript::final_turn::claude_turn_ended;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_BACKGROUND_WORK_ITEMS: usize = 64;
pub const MAX_BACKGROUND_WORK_LABEL_CHARS: usize = 120;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundWorkKind {
    Subagent,
    Workflow,
    Shell,
    Monitor,
}

#[derive(Serialize, Deserialize, Clone, Debug, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundWorkSteps {
    pub done: u32,
    pub total: u32,
}

/// How an item ended, as its end record says.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundWorkOutcome {
    Completed,
    Failed,
    /// Stopped before it finished, by the agent or the person.
    Stopped,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundWorkEnd {
    pub outcome: BackgroundWorkOutcome,
    pub ended_unix_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundWorkItem {
    /// The provider's task, agent or workflow run id.
    pub id: String,
    pub kind: BackgroundWorkKind,
    /// The model-written description of the call; never its command or input.
    pub label: Option<String>,
    pub started_unix_ms: u64,
    pub steps: Option<BackgroundWorkSteps>,
    pub tokens: Option<u64>,
    /// When a running item last wrote to its own records: a subagent's or
    /// workflow's transcript, a monitor's latest event. Absent when they say
    /// nothing about it, as for a shell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity_unix_ms: Option<u64>,
    /// How and when the item ended; absent while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<BackgroundWorkEnd>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundWorkCounts {
    pub subagents: u32,
    pub workflows: u32,
    pub shells: u32,
    pub monitors: u32,
}

/// A prompt the session scheduled to run later: a Claude Code session cron
/// job. It runs nothing until it fires, so it is not running work, but it
/// keeps the session from being done.
#[derive(Serialize, Deserialize, Clone, Debug, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledPrompt {
    /// The provider's job id, which its own tools take to delete the job.
    pub id: String,
    /// When it fires, as the provider shows it (a cron expression); never
    /// the prompt it submits.
    pub schedule: Option<String>,
    /// False for a job that fires once and is then deleted.
    pub recurring: bool,
    pub created_unix_ms: u64,
}

/// A Claude Code workflow run that was cut off when a previous session ended
/// or stopped on an error before finishing: its run ID and optional workflow
/// name, as `background_work` already reads them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CutOffWorkflow {
    pub id: String,
    pub label: Option<String>,
}

/// The wakeup a session set for itself with `ScheduleWakeup` and that has
/// not fired: what it prompts, why, and when it is due. Claude Code (2.1.353)
/// keeps at most one, and drops it when it resumes the conversation, as it
/// doesn't a cron job. So a restart has the new session set it again. Unlike
/// a [`ScheduledPrompt`], it keeps the prompt, and is never serialized.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingWakeup {
    pub prompt: String,
    pub reason: Option<String>,
    pub due_unix_ms: u64,
}

/// Claude Code deletes a recurring session cron job this long after it was
/// created, once it has fired one final time, unless the job's record gives
/// an age limit of its own.
pub const RECURRING_SCHEDULED_PROMPT_LIFETIME_MS: u64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Serialize, Deserialize, Clone, Debug, Default, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundWorkList {
    /// The running items, newest first, at most [`MAX_BACKGROUND_WORK_ITEMS`].
    pub items: Vec<BackgroundWorkItem>,
    /// Every running item, including those cut from `items`.
    pub counts: BackgroundWorkCounts,
    pub truncated: bool,
    /// Items the same provider process started that have ended, each with
    /// its `end`, the most recently ended first, at most
    /// [`MAX_BACKGROUND_WORK_ITEMS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ended: Vec<BackgroundWorkItem>,
}

impl BackgroundWorkList {
    /// The list as every view shows it, the desktop's and the phone's: the
    /// running items, and of the ended ones only those that ended since the
    /// earliest running item started. A failure among work still in flight
    /// stays beside it, and work that ended before any of it started does
    /// not. Nothing ended is kept while nothing runs.
    #[must_use]
    pub fn beside_running(mut self) -> Self {
        let since = self.items.iter().map(|item| item.started_unix_ms).min();
        self.ended.retain(|item| {
            since
                .zip(item.end)
                .is_some_and(|(since, end)| end.ended_unix_ms >= since)
        });
        self
    }
}

pub(crate) struct Limits {
    pub main_bytes: u64,
    pub agent_bytes: u64,
    pub workflow_agent_files: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            main_bytes: 16 * 1024 * 1024,
            agent_bytes: 4 * 1024 * 1024,
            workflow_agent_files: 256,
        }
    }
}

/// `conversation_file` is `<project>/<conversation>.jsonl`. Items started
/// before `since_unix_ms` (the current provider process's start) are dropped.
pub fn read_claude_background_work(
    conversation_file: &Path,
    since_unix_ms: Option<u64>,
) -> BackgroundWorkList {
    read_claude_background_work_at(
        conversation_file,
        since_unix_ms,
        now_unix_ms(),
        &Limits::default(),
    )
}

/// The session cron jobs still pending in `conversation_file`, newest first,
/// at most [`MAX_BACKGROUND_WORK_ITEMS`]. Jobs created before
/// `since_unix_ms` (the current provider process's start) are listed when
/// Claude Code (seen in 2.1.337) brought them back as it resumed the
/// conversation: a recurring job until it expires, a one-time job that was
/// not due yet.
pub fn read_claude_scheduled_prompts(
    conversation_file: &Path,
    since_unix_ms: Option<u64>,
) -> Vec<ScheduledPrompt> {
    read_claude_scheduled_prompts_at(
        conversation_file,
        since_unix_ms,
        now_unix_ms(),
        &Limits::default(),
    )
}

/// The workflows in `conversation_file` that were cut off when a previous
/// session ended or stopped on an error: those started before the new session
/// (`started_unix_ms`) that either never finished, were marked stopped at or
/// after `cut_off_from_unix_ms` (as Claude Code reports unfinished background
/// tasks on resume), or failed after the last completed turn.
pub fn read_claude_cut_off_workflows(
    conversation_file: &Path,
    cut_off_from_unix_ms: u64,
    started_unix_ms: u64,
) -> Vec<CutOffWorkflow> {
    read_claude_cut_off_workflows_at(
        conversation_file,
        cut_off_from_unix_ms,
        started_unix_ms,
        &Limits::default(),
    )
}

pub(crate) fn read_claude_cut_off_workflows_at(
    conversation_file: &Path,
    cut_off_from_unix_ms: u64,
    started_unix_ms: u64,
    limits: &Limits,
) -> Vec<CutOffWorkflow> {
    let Some((tracked, finished, turn_finished_at)) =
        with_scan(conversation_file, limits, |scan| {
            (
                scan.tracked
                    .iter()
                    .filter(|entry| entry.item.kind == BackgroundWorkKind::Workflow)
                    .map(|entry| entry.item.clone())
                    .collect::<Vec<_>>(),
                scan.finished
                    .iter()
                    .filter(|item| item.kind == BackgroundWorkKind::Workflow)
                    .cloned()
                    .collect::<Vec<_>>(),
                scan.turn_finished_at,
            )
        })
    else {
        return Vec::new();
    };
    let side = conversation_file.with_extension("");
    let from_previous_session =
        |started: u64| started <= cut_off_from_unix_ms || started < started_unix_ms;
    let mut cut_off: Vec<BackgroundWorkItem> = tracked
        .into_iter()
        .filter(|item| {
            from_previous_session(item.started_unix_ms)
                && safe_id(&item.id)
                && !side
                    .join("workflows")
                    .join(format!("{}.json", item.id))
                    .exists()
        })
        .collect();
    for item in finished {
        if !from_previous_session(item.started_unix_ms) || !safe_id(&item.id) {
            continue;
        }
        let Some(end) = item.end else {
            continue;
        };
        let interrupted = match end.outcome {
            BackgroundWorkOutcome::Completed => false,
            BackgroundWorkOutcome::Stopped => end.ended_unix_ms >= cut_off_from_unix_ms,
            BackgroundWorkOutcome::Failed => {
                turn_finished_at.is_none_or(|finished| end.ended_unix_ms > finished)
            }
        };
        if interrupted && !cut_off.iter().any(|existing| existing.id == item.id) {
            cut_off.push(item);
        }
    }
    cut_off.sort_by(|a, b| {
        b.started_unix_ms
            .cmp(&a.started_unix_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    cut_off.truncate(MAX_BACKGROUND_WORK_ITEMS);
    cut_off
        .into_iter()
        .map(|item| CutOffWorkflow {
            id: item.id,
            label: item.label,
        })
        .collect()
}

/// The wakeup still pending in `conversation_file`, if its records name one
/// due no earlier than [`EARLY_FIRE_ROOM_MS`] before `as_of_unix_ms`: a live
/// session would have fired one due before, and one an earlier resume dropped
/// leaves no record. `None` too when the file can't be read.
pub fn read_claude_pending_wakeup(
    conversation_file: &Path,
    as_of_unix_ms: u64,
) -> Option<PendingWakeup> {
    read_claude_pending_wakeup_at(conversation_file, as_of_unix_ms, &Limits::default())
}

pub(crate) fn read_claude_pending_wakeup_at(
    conversation_file: &Path,
    as_of_unix_ms: u64,
    limits: &Limits,
) -> Option<PendingWakeup> {
    with_scan(conversation_file, limits, |scan| scan.wakeup.clone())
        .flatten()
        .filter(|wakeup| wakeup.due_unix_ms.saturating_add(EARLY_FIRE_ROOM_MS) >= as_of_unix_ms)
}

/// Whether the records of `conversation_file` can be read. The readers above
/// answer an unreadable file as one that names nothing.
pub fn claude_records_readable(conversation_file: &Path) -> bool {
    with_scan(conversation_file, &Limits::default(), |_| ()).is_some()
}

/// Whether prompts the conversation scheduled for itself, a cron job's or a
/// wakeup's, started every turn in `conversation_file` after
/// `since_unix_ms`, and at least one did. Claude Code (2.1.346 to 2.1.354)
/// names what started a turn on its prompt's record. A prompt that names
/// nothing, or anything else, such as a person or Claude Code's own continue
/// at a limit's reset, is not a scheduled one. With `or_task_reports`, the
/// report of a task left in the background may have started a turn as well,
/// which can go on with what the conversation did before. False when the file
/// can't say.
pub fn only_scheduled_claude_turns_since(
    conversation_file: &Path,
    since_unix_ms: u64,
    or_task_reports: bool,
) -> bool {
    only_scheduled_claude_turns_since_at(
        conversation_file,
        since_unix_ms,
        or_task_reports,
        &Limits::default(),
    )
}

pub(crate) fn only_scheduled_claude_turns_since_at(
    conversation_file: &Path,
    since_unix_ms: u64,
    or_task_reports: bool,
    limits: &Limits,
) -> bool {
    let after = |at: Option<u64>| at.is_some_and(|at| at > since_unix_ms);
    with_scan(conversation_file, limits, |scan| {
        after(scan.scheduled_prompt_at)
            && !after(scan.other_prompt_at)
            && (or_task_reports || !after(scan.task_report_at))
    })
    .unwrap_or(false)
}

/// When the last turn in `conversation_file` that came to its own end did: the
/// provider answered it to the last word. A turn an API error ended, such as a
/// usage limit, or a person interrupted, did not. `None` when the file can't
/// say.
pub fn last_claude_turn_finished_at(conversation_file: &Path) -> Option<u64> {
    with_scan(conversation_file, &Limits::default(), |scan| {
        scan.turn_finished_at
    })
    .flatten()
}

/// How much of a conversation file's end usually holds its last message.
const LAST_MESSAGE_SUFFIX_BYTES: u64 = 1024 * 1024;

/// When the last message `conversation_file` holds from before
/// `before_unix_ms` was recorded: a prompt, an answer or a tool's result, by
/// its own time. A session that ended without being asked records no end, so
/// this is the last time its records show the conversation going on. What a
/// later process wrote from `before_unix_ms` on does not count, nor does a
/// record that is no message, which a process can write as it starts. `None`
/// when the part of the file the other readers scan holds none, or it can't
/// be read.
pub fn last_claude_message_before(conversation_file: &Path, before_unix_ms: u64) -> Option<u64> {
    // A record larger than the usual span, such as a picture's, or many
    // records that are no message can follow the last one.
    [LAST_MESSAGE_SUFFIX_BYTES, Limits::default().main_bytes]
        .into_iter()
        .find_map(|bytes| last_message_in_suffix(conversation_file, bytes, before_unix_ms))
}

fn last_message_in_suffix(
    conversation_file: &Path,
    bytes: u64,
    before_unix_ms: u64,
) -> Option<u64> {
    let text = bounded_suffix(conversation_file, bytes)?;
    text.lines()
        .rev()
        .filter(|line| line.contains("\"timestamp\""))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|record| {
            matches!(
                record.get("type").and_then(Value::as_str),
                Some("user" | "assistant")
            )
        })
        .filter_map(|record| {
            record
                .get("timestamp")
                .and_then(Value::as_str)
                .and_then(parse_unix_ms)
        })
        .find(|at| *at < before_unix_ms)
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

#[derive(Clone)]
struct Call {
    name: String,
    label: Option<String>,
    started: u64,
    /// A cron job's prompt, as `prompt_key` knows it.
    prompt: Option<u64>,
    /// The prompt and reason a `ScheduleWakeup` call sets.
    wakeup: Option<(String, Option<String>)>,
}

/// A scheduled prompt and when it stops being pending by itself: a recurring
/// job's expiry, or when a one-time job is due, if its record says.
#[derive(Clone)]
struct Scheduled {
    prompt: ScheduledPrompt,
    until_unix_ms: Option<u64>,
    /// What the job's prompt is known by when it fires, if its record says.
    fires_as: Option<u64>,
}

impl Scheduled {
    /// `max_age` and `due` are the job record's own, when it has them.
    fn new(
        prompt: ScheduledPrompt,
        max_age: Option<u64>,
        due: Option<u64>,
        fires_as: Option<u64>,
    ) -> Self {
        let until_unix_ms = if prompt.recurring {
            let max_age = max_age.unwrap_or(RECURRING_SCHEDULED_PROMPT_LIFETIME_MS);
            Some(prompt.created_unix_ms.saturating_add(max_age))
        } else {
            due
        };
        Self {
            prompt,
            until_unix_ms,
            fires_as,
        }
    }

    fn is_pending(&self, since_unix_ms: Option<u64>, now_unix_ms: u64) -> bool {
        if self.prompt.recurring {
            return self.until_unix_ms.is_none_or(|expiry| now_unix_ms < expiry);
        }
        // A one-time job ends when it fires (see `Scan::fired`). One that
        // has not may still: after a turn that ran past its time, or once
        // the computer wakes. Only a job as old as a recurring one lives is
        // given up, counted from its time, or from its creation when its
        // time is not known.
        let given_up_at = self
            .until_unix_ms
            .unwrap_or(self.prompt.created_unix_ms)
            .saturating_add(RECURRING_SCHEDULED_PROMPT_LIFETIME_MS);
        if now_unix_ms >= given_up_at {
            return false;
        }
        since_unix_ms.is_none_or(|since| {
            self.prompt.created_unix_ms >= since
                || self.until_unix_ms.is_some_and(|due| due >= since)
        })
    }
}

#[derive(Clone)]
struct Tracked {
    item: BackgroundWorkItem,
    aliases: Vec<String>,
    deadline: Option<u64>,
}

/// An end record for one task id: its outcome, and when it was written if
/// the record says.
#[derive(Clone, Copy)]
struct Ending {
    outcome: BackgroundWorkOutcome,
    at: Option<u64>,
}

impl Ending {
    fn end(self) -> Option<BackgroundWorkEnd> {
        self.at.map(|ended_unix_ms| BackgroundWorkEnd {
            outcome: self.outcome,
            ended_unix_ms,
        })
    }
}

/// What has been read of one conversation file so far. The file only grows,
/// so each read parses what was appended since the last one.
#[derive(Default)]
struct Scan {
    offset: u64,
    calls: HashMap<String, Call>,
    tracked: Vec<Tracked>,
    scheduled: Vec<Scheduled>,
    /// The first end record of each task id.
    ended: HashMap<String, Ending>,
    /// Items that ended, in the order they did, at most
    /// [`MAX_BACKGROUND_WORK_ITEMS`].
    finished: Vec<BackgroundWorkItem>,
    /// Each running monitor's latest event.
    events: HashMap<String, u64>,
    /// The one wakeup pending, as the last record that says so names it.
    wakeup: Option<PendingWakeup>,
    /// The prompt of a cron job whose fire record came last: a terminal
    /// session writes the fired prompt right after it.
    cron_fire: Option<u64>,
    /// When the last prompt the conversation scheduled came.
    scheduled_prompt_at: Option<u64>,
    /// When the last prompt came that the conversation neither scheduled nor
    /// got from its own background work: a person's, another agent's, or one
    /// of Claude Code's own.
    other_prompt_at: Option<u64>,
    /// When the last report of a background task came.
    task_report_at: Option<u64>,
    /// When the last answer came that ended its turn.
    turn_finished_at: Option<u64>,
    /// The file's start was skipped, and no record read since says when.
    start_skipped: bool,
}

const MAX_SCANS: usize = 256;
const MAX_ENDED_IDS: usize = 16_384;

fn scans() -> &'static Mutex<HashMap<PathBuf, Scan>> {
    static SCANS: OnceLock<Mutex<HashMap<PathBuf, Scan>>> = OnceLock::new();
    SCANS.get_or_init(|| Mutex::new(HashMap::new()))
}

impl Scan {
    /// Parse the complete lines appended since the last read. A file that
    /// shrank was replaced; one that grew by more than `main_bytes` since is
    /// read afresh from its last `main_bytes`.
    fn advance(&mut self, conversation_file: &Path, main_bytes: u64) -> Option<()> {
        let mut file = fs::File::open(conversation_file).ok()?;
        let length = file.metadata().ok().filter(fs::Metadata::is_file)?.len();
        if length < self.offset || length - self.offset > main_bytes {
            *self = Scan::default();
            self.offset = length.saturating_sub(main_bytes);
            if self.offset > 0 {
                self.start_skipped = true;
                // Start one byte earlier so a record exactly on the boundary
                // is kept; the partial record before it is skipped below.
                self.offset -= 1;
                file.seek(SeekFrom::Start(self.offset)).ok()?;
                let mut skipped = Vec::new();
                std::io::BufRead::read_until(
                    &mut std::io::BufReader::new(&mut file),
                    b'\n',
                    &mut skipped,
                )
                .ok()?;
                self.offset += skipped.len() as u64;
            }
        }
        file.seek(SeekFrom::Start(self.offset)).ok()?;
        let mut bytes = Vec::new();
        file.take(length - self.offset)
            .read_to_end(&mut bytes)
            .ok()?;
        // A record still being written waits for its newline.
        let complete = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |index| index + 1);
        for line in String::from_utf8_lossy(&bytes[..complete]).lines() {
            self.line(line);
        }
        self.offset += complete as u64;
        self.finish_ended();
        if self.ended.len() > MAX_ENDED_IDS {
            self.ended.clear();
        }
        if self.events.len() > MAX_ENDED_IDS {
            self.events.clear();
        }
        Some(())
    }

    /// Moves each tracked item an end record names to the ended items, and
    /// drops the scheduled prompts one names.
    fn finish_ended(&mut self) {
        let ended = &self.ended;
        let (finished, running): (Vec<_>, Vec<_>) = std::mem::take(&mut self.tracked)
            .into_iter()
            .partition(|entry| entry.aliases.iter().any(|alias| ended.contains_key(alias)));
        self.tracked = running;
        for entry in finished {
            for alias in &entry.aliases {
                self.events.remove(alias);
            }
            let end = entry
                .aliases
                .iter()
                .find_map(|alias| ended.get(alias))
                .and_then(|ending| ending.end());
            // An end without a time cannot be placed beside the others.
            if let Some(end) = end {
                self.finished.push(BackgroundWorkItem {
                    end: Some(end),
                    ..entry.item
                });
            }
        }
        let excess = self
            .finished
            .len()
            .saturating_sub(MAX_BACKGROUND_WORK_ITEMS);
        self.finished.drain(..excess);
        self.scheduled
            .retain(|known| !ended.contains_key(&known.prompt.id));
    }

    /// A one-time job whose prompt came as a fire at `at` is over, if its
    /// time had come or is not known (a job a compaction carried); of two
    /// with the same prompt, the one due first fired.
    /// A terminal session writes a fire record as well, which already ended
    /// the job, so the job due later is left alone.
    fn fired(&mut self, prompt: u64, at: u64) {
        let fired = self
            .scheduled
            .iter()
            .enumerate()
            .filter(|(_, job)| {
                !job.prompt.recurring
                    && job.fires_as == Some(prompt)
                    && job
                        .until_unix_ms
                        .is_none_or(|due| due <= at.saturating_add(EARLY_FIRE_ROOM_MS))
            })
            .min_by_key(|(_, job)| job.until_unix_ms.unwrap_or(u64::MAX))
            .map(|(index, _)| index);
        if let Some(index) = fired {
            self.scheduled.remove(index);
        }
    }

    /// The pending wakeup is over once its prompt came as a fire at `at`,
    /// if its time had come.
    fn wakeup_fired(&mut self, prompt: &str, at: u64) {
        if self.wakeup.as_ref().is_some_and(|wakeup| {
            wakeup.prompt == prompt && wakeup.due_unix_ms <= at.saturating_add(EARLY_FIRE_ROOM_MS)
        }) {
            self.wakeup = None;
        }
    }

    /// Keeps when the prompt in `record` came, and whether the conversation
    /// scheduled it or a task it left in the background reported back. A tool's
    /// result, what Claude Code adds to a turn (meta, with no origin) and a
    /// compaction's summary are none.
    fn note_prompt(&mut self, record: &Value, at: u64) {
        // The part that was skipped may hold any prompt.
        if std::mem::take(&mut self.start_skipped) {
            self.other_prompt_at = Some(at);
        }
        let text = |pointer: &str| record.pointer(pointer).and_then(Value::as_str);
        let origin = match text("/type") {
            Some("user") => {
                let answers_a_tool = record
                    .pointer("/message/content")
                    .and_then(Value::as_array)
                    .is_some_and(|blocks| {
                        blocks.iter().any(|block| {
                            block.get("type").and_then(Value::as_str) == Some("tool_result")
                        })
                    });
                let origin = text("/turnOrigin");
                if answers_a_tool
                    || is_true(record.get("isCompactSummary"))
                    || (origin.is_none() && is_true(record.get("isMeta")))
                {
                    return;
                }
                origin
            }
            // A prompt sent while a turn ran joins that turn.
            Some("attachment") if text("/attachment/type") == Some("queued_command") => {
                (text("/attachment/commandMode") == Some("task-notification"))
                    .then_some("task_notification")
            }
            _ => return,
        };
        match origin {
            Some("scheduled") => self.scheduled_prompt_at = self.scheduled_prompt_at.max(Some(at)),
            Some("task_notification") => self.task_report_at = self.task_report_at.max(Some(at)),
            _ => self.other_prompt_at = self.other_prompt_at.max(Some(at)),
        }
    }

    /// Keeps when the answer in `record` came, if it ended the
    /// conversation's own turn. What Claude Code writes for an API error is
    /// its own message, which ends none.
    fn note_answer(&mut self, record: &Value, at: u64) {
        if claude_turn_ended(record)
            && !is_true(record.get("isApiErrorMessage"))
            && !is_true(record.get("isSidechain"))
        {
            self.turn_finished_at = self.turn_finished_at.max(Some(at));
        }
    }

    fn line(&mut self, line: &str) {
        // Most lines are messages and tool output; parse only those that can
        // start or end background work or a scheduled prompt, are a prompt or
        // end a turn.
        if !(line.contains("\"tool_use\"")
            || line.contains("\"end_turn\"")
            || line.contains("\"type\":\"user\"")
            || line.contains("queued_command")
            || line.contains("\"tool_result\"")
            || line.contains("\"isMeta\":true")
            || line.contains("task-notification")
            || line.contains("scheduled_task_fire")
            || line.contains("session_cron_carry"))
        {
            return;
        }
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let at = record
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(parse_unix_ms);
        if let Some(at) = at {
            self.note_prompt(&record, at);
        }
        match record.get("type").and_then(Value::as_str) {
            Some("assistant") => {
                if let Some(at) = at {
                    self.note_answer(&record, at);
                }
                collect_calls(&record, at, &mut self.calls, &mut self.ended);
            }
            Some("user") => {
                // In an SDK session (2.1.346), Claude writes no fire record:
                // a fired job's prompt comes as a meta prompt of its own.
                if is_true(record.get("isMeta"))
                    && let Some(text) = record.pointer("/message/content").and_then(Value::as_str)
                    && let Some(at) = at
                {
                    self.fired(prompt_key(text), at);
                    if self.cron_fire.take() != Some(prompt_key(text)) {
                        self.wakeup_fired(text, at);
                    }
                }
                self.resolve_results(&record, at);
                if let Some(text) = record.pointer("/message/content").and_then(Value::as_str) {
                    self.collect_notifications(text, at);
                }
            }
            Some("queue-operation") => {
                if let Some(text) = record.get("content").and_then(Value::as_str) {
                    self.collect_notifications(text, at);
                }
            }
            // A one-shot job is deleted once it fires; a recurring one stays.
            Some("system")
                if record.get("subtype").and_then(Value::as_str) == Some("scheduled_task_fire") =>
            {
                let job = record.get("taskId").and_then(Value::as_str);
                // A known cron job's fire is its own, whatever its prompt.
                let cron_job = job
                    .is_some_and(|job| self.scheduled.iter().any(|known| known.prompt.id == job));
                if let Some(job) = job {
                    self.scheduled
                        .retain(|known| known.prompt.recurring || known.prompt.id != job);
                }
                let prompt = record.get("prompt").and_then(Value::as_str);
                self.cron_fire = prompt.filter(|_| cron_job).map(prompt_key);
                if !cron_job && let (Some(prompt), Some(at)) = (prompt, at) {
                    self.wakeup_fired(prompt, at);
                }
            }
            // The jobs still pending when the conversation was compacted,
            // which may have been created before the part this scan read.
            Some("attachment")
                if record.pointer("/attachment/type").and_then(Value::as_str)
                    == Some("session_cron_carry") =>
            {
                let tasks = record
                    .pointer("/attachment/tasks")
                    .and_then(Value::as_array);
                for task in tasks.into_iter().flatten() {
                    schedule(&mut self.scheduled, carried_prompt(task));
                }
                // The wakeup is carried beside the jobs. Claude Code (2.1.353)
                // writes a carry without one when Esc cancels it, too.
                self.wakeup = record
                    .pointer("/attachment/wakeup")
                    .and_then(carried_wakeup);
            }
            _ => {}
        }
    }
}

fn carried_prompt(task: &Value) -> Option<Scheduled> {
    let prompt = ScheduledPrompt {
        id: task.get("id").and_then(Value::as_str)?.to_string(),
        schedule: task.get("cron").and_then(Value::as_str).and_then(label),
        recurring: task.get("recurring").and_then(Value::as_bool)?,
        created_unix_ms: task.get("createdAt").and_then(unix_ms)?,
    };
    let max_age = task.get("maxAgeMs").and_then(unix_ms);
    let fires_as = task.get("prompt").and_then(Value::as_str).map(prompt_key);
    Some(Scheduled::new(prompt, max_age, None, fires_as))
}

fn carried_wakeup(wakeup: &Value) -> Option<PendingWakeup> {
    Some(PendingWakeup {
        prompt: wakeup.get("prompt").and_then(Value::as_str)?.to_string(),
        reason: wakeup
            .get("reason")
            .and_then(Value::as_str)
            .map(str::to_string),
        due_unix_ms: wakeup.get("scheduledFor").and_then(unix_ms)?,
    })
}

/// Adds a job the scan has not seen yet.
/// A time or a span in milliseconds, as a job's record gives it. Claude Code
/// (2.1.346) writes `nextFireAt` with a fraction of a millisecond.
fn unix_ms(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        value
            .as_f64()
            .filter(|ms| ms.is_finite() && *ms >= 0.0 && *ms < u64::MAX as f64)
            .map(|ms| ms as u64)
    })
}

/// How long before its time a fire may still be a job's own: Claude fires a
/// one-time job up to 90 seconds early.
const EARLY_FIRE_ROOM_MS: u64 = 3 * 60 * 1_000;

/// What a job's prompt is known by in this process: the reader keeps no
/// prompt text, but for the one pending wakeup, which a restart hands back.
fn prompt_key(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn schedule(scheduled: &mut Vec<Scheduled>, job: Option<Scheduled>) {
    if let Some(job) = job {
        if !scheduled
            .iter()
            .any(|known| known.prompt.id == job.prompt.id)
        {
            scheduled.push(job);
        }
    }
}

/// Runs `read` on the scan of `conversation_file` brought up to date, or
/// `None` when the file cannot be read.
fn with_scan<T>(
    conversation_file: &Path,
    limits: &Limits,
    read: impl FnOnce(&Scan) -> T,
) -> Option<T> {
    let conversation_file = dunce::simplified(conversation_file);
    let mut scans = scans().lock().ok()?;
    if scans.len() >= MAX_SCANS && !scans.contains_key(conversation_file) {
        scans.clear();
    }
    let scan = scans.entry(conversation_file.to_path_buf()).or_default();
    if scan.advance(conversation_file, limits.main_bytes).is_none() {
        scans.remove(conversation_file);
        return None;
    }
    Some(read(scan))
}

pub(crate) fn read_claude_scheduled_prompts_at(
    conversation_file: &Path,
    since_unix_ms: Option<u64>,
    now_unix_ms: u64,
    limits: &Limits,
) -> Vec<ScheduledPrompt> {
    let mut pending = with_scan(conversation_file, limits, |scan| {
        scan.scheduled
            .iter()
            .filter(|job| job.is_pending(since_unix_ms, now_unix_ms))
            .map(|job| job.prompt.clone())
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    pending.sort_by(|a, b| {
        b.created_unix_ms
            .cmp(&a.created_unix_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    pending.truncate(MAX_BACKGROUND_WORK_ITEMS);
    pending
}

pub(crate) fn read_claude_background_work_at(
    conversation_file: &Path,
    since_unix_ms: Option<u64>,
    now_unix_ms: u64,
    limits: &Limits,
) -> BackgroundWorkList {
    let Some((tracked, mut ended)) = with_scan(conversation_file, limits, |scan| {
        let mut tracked: Vec<Tracked> = scan
            .tracked
            .iter()
            .cloned()
            .map(|mut entry| {
                entry.item.last_activity_unix_ms = scan.events.get(&entry.item.id).copied();
                entry
            })
            .collect();
        // A subagent the turn is still waiting on has no result yet.
        for (tool_use_id, call) in &scan.calls {
            if call.name == "Agent" && !scan.ended.contains_key(tool_use_id) {
                tracked.push(Tracked {
                    item: item(
                        tool_use_id.clone(),
                        BackgroundWorkKind::Subagent,
                        call.label.clone(),
                        call.started,
                    ),
                    aliases: vec![tool_use_id.clone()],
                    deadline: None,
                });
            }
        }
        (tracked, scan.finished.clone())
    }) else {
        return BackgroundWorkList::default();
    };
    let side = conversation_file.with_extension("");
    let since =
        |item: &BackgroundWorkItem| since_unix_ms.is_none_or(|since| item.started_unix_ms >= since);

    let mut running: Vec<BackgroundWorkItem> = tracked
        .into_iter()
        .filter(|entry| since(&entry.item))
        .filter(|entry| entry.deadline.is_none_or(|deadline| now_unix_ms < deadline))
        .filter_map(|entry| enrich(entry.item, &side, limits))
        .collect();
    ended.retain(since);
    ended.sort_by(|a, b| {
        let ended_at = |item: &BackgroundWorkItem| item.end.map(|end| end.ended_unix_ms);
        ended_at(b).cmp(&ended_at(a)).then_with(|| a.id.cmp(&b.id))
    });
    let mut counts = BackgroundWorkCounts::default();
    for entry in &running {
        match entry.kind {
            BackgroundWorkKind::Subagent => counts.subagents += 1,
            BackgroundWorkKind::Workflow => counts.workflows += 1,
            BackgroundWorkKind::Shell => counts.shells += 1,
            BackgroundWorkKind::Monitor => counts.monitors += 1,
        }
    }
    running.sort_by(|a, b| {
        b.started_unix_ms
            .cmp(&a.started_unix_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    let truncated = running.len() > MAX_BACKGROUND_WORK_ITEMS;
    running.truncate(MAX_BACKGROUND_WORK_ITEMS);
    BackgroundWorkList {
        items: running,
        counts,
        truncated,
        ended,
    }
}

fn item(
    id: String,
    kind: BackgroundWorkKind,
    label: Option<String>,
    started: u64,
) -> BackgroundWorkItem {
    BackgroundWorkItem {
        id,
        kind,
        label,
        started_unix_ms: started,
        steps: None,
        tokens: None,
        last_activity_unix_ms: None,
        end: None,
    }
}

fn collect_calls(
    record: &Value,
    started: Option<u64>,
    calls: &mut HashMap<String, Call>,
    ended: &mut HashMap<String, Ending>,
) {
    let Some(blocks) = record.pointer("/message/content").and_then(Value::as_array) else {
        return;
    };
    let stopped = Ending {
        outcome: BackgroundWorkOutcome::Stopped,
        at: started,
    };
    for block in blocks
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("tool_use"))
    {
        let (Some(id), Some(name)) = (
            block.get("id").and_then(Value::as_str),
            block.get("name").and_then(Value::as_str),
        ) else {
            continue;
        };
        let input = block.get("input").unwrap_or(&Value::Null);
        match name {
            "TaskStop" => {
                if let Some(task) = input.get("task_id").and_then(Value::as_str) {
                    ended.entry(task.to_string()).or_insert(stopped);
                }
            }
            "CronDelete" => {
                if let Some(job) = input.get("id").and_then(Value::as_str) {
                    ended.entry(job.to_string()).or_insert(stopped);
                }
            }
            // Its result says whether it set a wakeup or stopped the one set.
            "ScheduleWakeup" => {
                calls.insert(
                    id.to_string(),
                    Call {
                        name: name.to_string(),
                        label: None,
                        started: started.unwrap_or_default(),
                        prompt: None,
                        wakeup: input.get("prompt").and_then(Value::as_str).map(|prompt| {
                            (
                                prompt.to_string(),
                                input
                                    .get("reason")
                                    .and_then(Value::as_str)
                                    .map(str::to_string),
                            )
                        }),
                    },
                );
            }
            "Bash" if !is_true(input.get("run_in_background")) => {}
            "Bash" | "Monitor" | "Agent" | "Workflow" | "CronCreate" => {
                let Some(started) = started else { continue };
                calls.insert(
                    id.to_string(),
                    Call {
                        name: name.to_string(),
                        label: input
                            .get("description")
                            .and_then(Value::as_str)
                            .and_then(label),
                        started,
                        prompt: (name == "CronCreate")
                            .then(|| input.get("prompt").and_then(Value::as_str))
                            .flatten()
                            .map(prompt_key),
                        wakeup: None,
                    },
                );
            }
            _ => {}
        }
    }
}

impl Scan {
    fn resolve_results(&mut self, record: &Value, at: Option<u64>) {
        let Some(blocks) = record.pointer("/message/content").and_then(Value::as_array) else {
            return;
        };
        let result = record.get("toolUseResult").unwrap_or(&Value::Null);
        let text = |key: &str| result.get(key).and_then(Value::as_str).map(str::to_string);
        for block in blocks
            .iter()
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("tool_result"))
        {
            let Some(tool_use_id) = block.get("tool_use_id").and_then(Value::as_str) else {
                continue;
            };
            let Some(call) = self.calls.remove(tool_use_id) else {
                continue;
            };
            if call.name == "ScheduleWakeup" {
                // A new wakeup replaces the one pending; a refused call
                // leaves it.
                if is_true(result.get("stopped")) {
                    self.wakeup = None;
                } else if let (Some((prompt, reason)), Some(due_unix_ms)) = (
                    call.wakeup,
                    result
                        .get("scheduledFor")
                        .and_then(unix_ms)
                        .filter(|due| *due > 0),
                ) {
                    self.wakeup = Some(PendingWakeup {
                        prompt,
                        reason,
                        due_unix_ms,
                    });
                }
                continue;
            }
            if call.name == "CronCreate" {
                let prompt = text("id").zip(result.get("recurring").and_then(Value::as_bool));
                schedule(
                    &mut self.scheduled,
                    prompt.map(|(id, recurring)| {
                        Scheduled::new(
                            ScheduledPrompt {
                                id,
                                schedule: text("humanSchedule").as_deref().and_then(label),
                                recurring,
                                created_unix_ms: call.started,
                            },
                            result.get("maxAgeMs").and_then(unix_ms),
                            result.get("nextFireAt").and_then(unix_ms),
                            call.prompt,
                        )
                    }),
                );
                continue;
            }
            let launched = text("status").as_deref() == Some("async_launched");
            if call.name == "Agent" && !launched {
                // The turn waited for this subagent, and its result ends it.
                let outcome = if is_true(block.get("is_error")) {
                    BackgroundWorkOutcome::Failed
                } else {
                    BackgroundWorkOutcome::Completed
                };
                self.ended
                    .entry(tool_use_id.to_string())
                    .or_insert(Ending { outcome, at });
                self.tracked.push(Tracked {
                    item: item(
                        tool_use_id.to_string(),
                        BackgroundWorkKind::Subagent,
                        call.label,
                        call.started,
                    ),
                    aliases: vec![tool_use_id.to_string()],
                    deadline: None,
                });
                continue;
            }
            let entry = match call.name.as_str() {
                "Bash" => text("backgroundTaskId").map(|task| {
                    let aliases = vec![task.clone(), tool_use_id.to_string()];
                    (
                        item(task, BackgroundWorkKind::Shell, call.label, call.started),
                        aliases,
                        None,
                    )
                }),
                "Monitor" => text("taskId").map(|task| {
                    let deadline = (!is_true(result.get("persistent")))
                        .then(|| result.get("timeoutMs").and_then(Value::as_u64))
                        .flatten()
                        .map(|timeout| call.started + timeout);
                    let aliases = vec![task.clone(), tool_use_id.to_string()];
                    (
                        item(task, BackgroundWorkKind::Monitor, call.label, call.started),
                        aliases,
                        deadline,
                    )
                }),
                "Agent" if launched => text("agentId").map(|agent| {
                    let aliases = vec![agent.clone(), tool_use_id.to_string()];
                    (
                        item(
                            agent,
                            BackgroundWorkKind::Subagent,
                            call.label,
                            call.started,
                        ),
                        aliases,
                        None,
                    )
                }),
                "Workflow" if launched => text("runId").map(|run| {
                    let label = text("workflowName").as_deref().and_then(label);
                    let mut aliases = vec![run.clone(), tool_use_id.to_string()];
                    aliases.extend(text("taskId"));
                    (
                        item(run, BackgroundWorkKind::Workflow, label, call.started),
                        aliases,
                        None,
                    )
                }),
                _ => None,
            };
            if let Some((item, aliases, deadline)) = entry {
                self.tracked.push(Tracked {
                    item,
                    aliases,
                    deadline,
                });
            }
        }
    }

    /// A notification ends the tasks it names only when it carries a status: a
    /// running monitor reports each event as a notification without one, which
    /// is that monitor's latest activity. One notification can name several
    /// tasks (the record Claude Code writes for tasks a previous process left
    /// unfinished).
    fn collect_notifications(&mut self, text: &str, at: Option<u64>) {
        for notification in text.split("<task-notification>").skip(1) {
            let body = notification
                .split("</task-notification>")
                .next()
                .unwrap_or("");
            let Some(status) = tag_values(body, "status").first().copied() else {
                if let Some(at) = at {
                    for task in tag_values(body, "task-id") {
                        let latest = self.events.entry(task.to_string()).or_default();
                        *latest = (*latest).max(at);
                    }
                }
                continue;
            };
            let ending = Ending {
                outcome: outcome(status),
                at,
            };
            for tag in ["task-id", "tool-use-id"] {
                for id in tag_values(body, tag) {
                    self.ended.entry(id.to_string()).or_insert(ending);
                }
            }
        }
    }
}

/// What an end record's status says. Claude Code writes `completed`,
/// `failed`, `stopped` and `killed`; any other status still ends the item.
fn outcome(status: &str) -> BackgroundWorkOutcome {
    match status {
        "failed" | "error" => BackgroundWorkOutcome::Failed,
        "stopped" | "killed" | "cancelled" | "canceled" => BackgroundWorkOutcome::Stopped,
        _ => BackgroundWorkOutcome::Completed,
    }
}

fn tag_values<'a>(body: &'a str, tag: &str) -> Vec<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    body.split(open.as_str())
        .skip(1)
        .filter_map(|rest| rest.split(close.as_str()).next())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .collect()
}

/// Adds what the side files know, and drops an item they record as finished.
fn enrich(
    mut item: BackgroundWorkItem,
    side: &Path,
    limits: &Limits,
) -> Option<BackgroundWorkItem> {
    match item.kind {
        BackgroundWorkKind::Subagent => {
            let base = side.join("subagents").join(format!("agent-{}", item.id));
            let meta = fs::read_to_string(base.with_extension("meta.json"))
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok());
            if meta
                .as_ref()
                .is_some_and(|meta| is_true(meta.get("finished")))
            {
                return None;
            }
            let transcript = base.with_extension("jsonl");
            item.tokens = output_tokens(&transcript, limits.agent_bytes);
            item.last_activity_unix_ms = modified_unix_ms(&transcript);
        }
        BackgroundWorkKind::Workflow => {
            if side
                .join("workflows")
                .join(format!("{}.json", item.id))
                .exists()
            {
                return None;
            }
            let run = side.join("subagents").join("workflows").join(&item.id);
            let journal = run.join("journal.jsonl");
            item.steps = journal_steps(&journal, limits.agent_bytes);
            item.tokens = workflow_tokens(&run, limits);
            item.last_activity_unix_ms = modified_unix_ms(&journal);
        }
        BackgroundWorkKind::Shell | BackgroundWorkKind::Monitor => {}
    }
    Some(item)
}

/// When `path` was last written, on the wall clock the records use.
fn modified_unix_ms(path: &Path) -> Option<u64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let elapsed = modified.duration_since(UNIX_EPOCH).ok()?;
    u64::try_from(elapsed.as_millis()).ok()
}

fn journal_steps(journal: &Path, max_bytes: u64) -> Option<BackgroundWorkSteps> {
    let text = bounded_suffix(journal, max_bytes)?;
    let (mut done, mut total) = (0u32, 0u32);
    for record in text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
    {
        match record.get("type").and_then(Value::as_str) {
            Some("started") => total += 1,
            Some("result" | "failed") => done += 1,
            _ => {}
        }
    }
    (total > 0).then_some(BackgroundWorkSteps {
        done: done.min(total),
        total,
    })
}

/// The workflow's agents' output tokens, or `None` while any of them is still
/// being counted or when there are more agent files than one read covers: a
/// partial sum would read as exact.
fn workflow_tokens(run: &Path, limits: &Limits) -> Option<u64> {
    let mut files: Vec<PathBuf> = fs::read_dir(run)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("agent-") && name.ends_with(".jsonl"))
        })
        .take(limits.workflow_agent_files + 1)
        .collect();
    if files.is_empty() || files.len() > limits.workflow_agent_files {
        return None;
    }
    files.sort();
    let mut total = 0u64;
    let mut complete = true;
    for file in &files {
        match output_tokens(file, limits.agent_bytes) {
            Some(tokens) => total = total.saturating_add(tokens),
            None => complete = false,
        }
    }
    complete.then_some(total)
}

/// How far one agent transcript has been counted. Transcripts only grow, so
/// each read continues where the last stopped instead of re-reading the file.
#[derive(Default)]
struct Tally {
    offset: u64,
    total: u64,
    /// Message ids just counted: the provider writes one line per content
    /// block of a message, each with the message's usage.
    recent: VecDeque<String>,
}

const MAX_TALLIES: usize = 4096;
const RECENT_MESSAGE_IDS: usize = 16;

fn tallies() -> &'static Mutex<HashMap<PathBuf, Tally>> {
    static TALLIES: OnceLock<Mutex<HashMap<PathBuf, Tally>>> = OnceLock::new();
    TALLIES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Output tokens of an agent transcript, each message counted once. Reads at
/// most `max_bytes` more of the file per call; `None` until the whole file
/// has been counted, so a partial sum is never shown.
fn output_tokens(transcript: &Path, max_bytes: u64) -> Option<u64> {
    let transcript = dunce::simplified(transcript);
    let mut file = fs::File::open(transcript).ok()?;
    let length = file.metadata().ok().filter(fs::Metadata::is_file)?.len();
    let mut tallies = tallies().lock().ok()?;
    if tallies.len() >= MAX_TALLIES && !tallies.contains_key(transcript) {
        tallies.clear();
    }
    let tally = tallies.entry(transcript.to_path_buf()).or_default();
    if length < tally.offset {
        // Replaced or truncated: count it again.
        *tally = Tally::default();
    }
    file.seek(SeekFrom::Start(tally.offset)).ok()?;
    let mut bytes = Vec::new();
    file.take(max_bytes).read_to_end(&mut bytes).ok()?;
    // Complete lines are counted and remembered; a last line without its
    // newline yet is counted for this answer only, once it parses.
    let complete = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |index| index + 1);
    for line in String::from_utf8_lossy(&bytes[..complete]).lines() {
        if let Some((id, tokens)) = message_output_tokens(line) {
            if tally.count(id) {
                tally.total = tally.total.saturating_add(tokens);
            }
        }
    }
    tally.offset += complete as u64;
    if tally.offset + (bytes.len() - complete) as u64 != length {
        // More of the file is left than one read takes: not caught up yet.
        return None;
    }
    let tail = String::from_utf8_lossy(&bytes[complete..]);
    let pending = message_output_tokens(tail.trim())
        .filter(|(id, _)| id.is_empty() || !tally.recent.iter().any(|seen| seen == id))
        .map_or(0, |(_, tokens)| tokens);
    Some(tally.total.saturating_add(pending))
}

impl Tally {
    /// Whether a message's usage is new, remembering its id if it is.
    fn count(&mut self, id: String) -> bool {
        if id.is_empty() {
            return true;
        }
        if self.recent.iter().any(|seen| *seen == id) {
            return false;
        }
        if self.recent.len() == RECENT_MESSAGE_IDS {
            self.recent.pop_front();
        }
        self.recent.push_back(id);
        true
    }
}

/// An assistant record's message id and output tokens.
fn message_output_tokens(line: &str) -> Option<(String, u64)> {
    if !line.contains("output_tokens") {
        return None;
    }
    let record = serde_json::from_str::<Value>(line).ok()?;
    if record.get("type").and_then(Value::as_str) != Some("assistant") {
        return None;
    }
    let tokens = record
        .pointer("/message/usage/output_tokens")
        .and_then(Value::as_u64)?;
    let id = record
        .pointer("/message/id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Some((id, tokens))
}

fn is_true(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => text == "true",
        _ => false,
    }
}

/// A one-line description: control characters become spaces, runs of
/// whitespace collapse, and the result is cut on a character boundary.
fn label(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    let joined = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = joined
        .chars()
        .take(MAX_BACKGROUND_WORK_LABEL_CHARS)
        .collect();
    (!cut.is_empty()).then_some(cut)
}

/// `YYYY-MM-DDTHH:MM:SS[.fraction]Z` in UTC, as the provider writes it.
pub(crate) fn parse_unix_ms(text: &str) -> Option<u64> {
    let text = text.strip_suffix('Z')?;
    let (date, time) = text.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
    let (clock, fraction) = time.split_once('.').unwrap_or((time, ""));
    let mut clock_parts = clock.split(':');
    let hour: i64 = clock_parts.next()?.parse().ok()?;
    let minute: i64 = clock_parts.next()?.parse().ok()?;
    let second: i64 = clock_parts.next()?.parse().ok()?;
    if date_parts.next().is_some()
        || clock_parts.next().is_some()
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let millis: i64 = if fraction.is_empty() {
        0
    } else {
        let digits: String = fraction.chars().take(3).collect();
        if !fraction.chars().all(|character| character.is_ascii_digit()) {
            return None;
        }
        format!("{digits:0<3}").parse().ok()?
    };
    // Days from the civil date (proleptic Gregorian).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let ms = ((days * 86_400 + hour * 3600 + minute * 60 + second) * 1000) + millis;
    u64::try_from(ms).ok()
}

#[cfg(test)]
#[path = "background_work_tests.rs"]
mod tests;
