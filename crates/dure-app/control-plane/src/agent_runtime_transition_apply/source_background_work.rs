//! What a busy refusal protects, named for the person deciding whether to wait.
//!
//! The Host's own fact refuses an idle-only transition: the Hmux session
//! state for a Terminal source, the SDK host's Query state for a Chat source.
//! When that fact is running work, the refusal also lists the background work
//! the provider's records show running in the session, through the reader the
//! chat view uses (`dure_provider_profile::background_work`), so the person
//! can see what stopping the session would interrupt. The list is advisory and
//! never persisted: an unreadable or unfamiliar record lists nothing, and only
//! the model-written descriptions are named, never commands or tool input.
//! The prompts the session scheduled to run later (its cron jobs) are named
//! too, by id and schedule: they also keep the Host from reporting the
//! session done, and a recurring one never finishes on its own.
//!
//! A restart someone asked for goes ahead when such prompts are all that is
//! pending, which is the Host's fact too: the provider said that nothing runs.
//! The records then only name them, for the restarted conversation. A restart
//! asked to wait for them, and an idle hibernation, read the records too, for
//! the work the Host can't report (`refuse_recorded_work`). So does a change
//! that waits for its Agent's rest, where the turn settled on an error
//! (`recorded_running_work`), and a move into Chat that waits for it, which
//! ends no prompt its Agent scheduled either (`scheduled_work`).

use std::path::Path;

use dure_app::{
    AgentInteractionBindingV1, AgentRuntimeScheduledPromptV1, AgentRuntimeSelectionV1,
    AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionStore as _,
};
use dure_provider_profile::background_work::{
    BackgroundWorkList, CutOffWorkflow, PendingWakeup, ScheduledPrompt, claude_records_readable,
    last_claude_message_before, last_claude_turn_finished_at, only_scheduled_claude_turns_since,
    read_claude_background_work, read_claude_cut_off_workflows, read_claude_pending_wakeup,
    read_claude_scheduled_prompts,
};
use dure_provider_profile::transcript::{find_claude_conversation, safe_id};
use hmux_client::ManagedStopQuiescenceFence;
use serde::Serialize;

use super::{ServiceState, source_busy};
use crate::hmux_session_inspection::{AgentBusyReason, HmuxSessionInspection};
use crate::provider_credential_profile::provider_state_directory;

/// Items of each list one refusal names; its counts still cover every
/// running item.
pub(super) const MAX_REFUSAL_BACKGROUND_ITEMS: usize = 16;

/// What a busy refusal names. It serializes as the running list with the
/// scheduled prompts beside it, so a client that predates them still reads
/// the running list.
#[derive(Debug, PartialEq, Serialize)]
pub(super) struct SourceBackgroundWork {
    #[serde(flatten)]
    pub(super) running: BackgroundWorkList,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) scheduled: Vec<ScheduledPrompt>,
    /// Whether the scheduled prompts are all that keeps the source busy: its
    /// Host's word, or for `scheduled_work` the records', where they could
    /// be read for what the session left running. Unsaid when unknown.
    #[serde(rename = "scheduledOnly", skip_serializing_if = "Option::is_none")]
    pub(super) scheduled_only: Option<bool>,
}

/// The `agent_runtime_source_busy` refusal for this exact observation.
/// `bound_conversation` is the conversation the Agent's binding names; the
/// Host's own identity for the session takes precedence when it has one.
pub(super) async fn source_busy_refusal(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    inspection: &HmuxSessionInspection,
    bound_conversation: Option<&str>,
) -> crate::BackendDispatchError {
    // Work that an earlier process started cannot still run in this session.
    busy_refusal(
        state,
        source,
        inspection.busy_reason(),
        claude_conversation(inspection, bound_conversation),
        inspection.created_unix_ms(),
        inspection.only_scheduled_work(),
    )
    .await
}

/// The fence for stopping this live Terminal source while only prompts it
/// scheduled to run later are pending, with the ones its records name. `None`
/// when the Host does not say so, or cannot admit such a stop.
pub(super) async fn only_scheduled_prompts(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    inspection: &HmuxSessionInspection,
    bound_conversation: Option<&str>,
) -> Option<(
    ManagedStopQuiescenceFence,
    Vec<AgentRuntimeScheduledPromptV1>,
)> {
    let fence = inspection.managed_stop_scheduled_work_fence().ok()?;
    let since = inspection.created_unix_ms();
    let named = match claude_conversation(inspection, bound_conversation) {
        Some(conversation) => {
            let conversation = conversation.to_owned();
            read_records(state, source, move |projects| {
                scheduled_prompts_in_projects(projects, &conversation, since)
            })
            .await
        }
        None => None,
    };
    Some((fence, named.unwrap_or_default()))
}

/// The prompts a Claude conversation scheduled for itself that are still
/// pending, from the records of the account it runs on; `None` when they
/// can't be read. Jobs from an earlier process of the conversation count:
/// Claude Code brings them back when it resumes it (#2576).
pub(crate) async fn pending_scheduled_prompts(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    conversation: &str,
) -> Option<Vec<AgentRuntimeScheduledPromptV1>> {
    let conversation = conversation.to_owned();
    read_records(state, source, move |projects| {
        scheduled_prompts_in_projects(projects, &conversation, None)
    })
    .await
}

/// Whether the records that name what a conversation left running or scheduled
/// for itself can be read. Only Claude keeps any: another provider's Host says
/// it all.
pub(crate) async fn work_records_readable(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    conversation: &str,
) -> bool {
    if source.provider_id.as_str() != "claude" {
        return true;
    }
    let conversation = conversation.to_owned();
    read_records(state, source, move |projects| {
        if !safe_id(&conversation) {
            return None;
        }
        let (_, file) = find_claude_conversation(projects, &conversation)?;
        claude_records_readable(&file).then_some(())
    })
    .await
    .is_some()
}

/// Refuses to take a source nobody asked to end now, an idle hibernation's
/// or a waiting restart's, when the records of the account it runs on name
/// work its Host can't report. A turn's end alone tells the Host what is
/// left, and a turn the person interrupted has none (#1714); nor has a
/// conversation just resumed, whose cron jobs Claude Code brings back, so
/// earlier processes' jobs count. An idle hibernation gives `running_since`,
/// when its session started: what it left running since then holds it too, and
/// so does a wakeup the records name, though a resume may have dropped that
/// one, until its time has passed. Records that can't be read hold nothing
/// here; an idle rule asks [`work_records_readable`] first.
pub(super) async fn refuse_recorded_work(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    conversation: Option<&str>,
    running_since: Option<u64>,
) -> Result<(), crate::BackendDispatchError> {
    let Some(conversation) = conversation.map(str::to_owned) else {
        return Ok(());
    };
    let now_unix_ms = crate::now_ms().ok().and_then(|now| u64::try_from(now).ok());
    let wakeup_as_of = running_since.and(now_unix_ms);
    let work = read_records(state, source, move |projects| {
        recorded_work_in_projects(projects, &conversation, running_since, wakeup_as_of)
    })
    .await;
    work.map_or(Ok(()), |work| {
        Err(source_busy(AgentBusyReason::BackgroundWork, Some(&work)))
    })
}

/// The busy refusal of a change that waits for its Agent's rest (#3902), when
/// the records of the account `source` runs on name work the conversation
/// started in this session and has not ended. Its Host can't report what a
/// turn that settled on an error left. Prompts scheduled for later hold no
/// such change that stays in its terminal; a move into Chat asks
/// `scheduled_work` too. Records that can't be read hold nothing.
pub(super) async fn recorded_running_work(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    inspection: &HmuxSessionInspection,
    bound_conversation: Option<&str>,
) -> Option<crate::BackendDispatchError> {
    let conversation = claude_conversation(inspection, bound_conversation)?.to_owned();
    let since = inspection.created_unix_ms()?;
    let work = read_records(state, source, move |projects| {
        running_work_in_projects(projects, &conversation, since)
    })
    .await?;
    Some(source_busy(AgentBusyReason::BackgroundWork, Some(&work)))
}

/// The busy refusal of a move into Chat that waits for its Agent's rest
/// (#3902), when its conversation scheduled prompts for later, or set a
/// wakeup. A Chat is not told what became of them, as a terminal session's
/// first prompt is. Its Host shows them only after a turn that ended
/// normally (`refuse_recorded_work`), so otherwise the records of the
/// account `source` runs on name them. Earlier processes' jobs count, and
/// what the session left running is named beside them: at a limit nothing
/// else asked for that. Records that can't be read hold nothing.
pub(super) async fn scheduled_work(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    inspection: &HmuxSessionInspection,
    bound_conversation: Option<&str>,
) -> Option<crate::BackendDispatchError> {
    let conversation = claude_conversation(inspection, bound_conversation);
    let since = inspection.created_unix_ms();
    // Its Host's word names them as what holds the move, whatever else it
    // shows: this is asked where a change goes over the rest, as over unsent
    // text at its account's limit.
    if inspection.only_scheduled_work() == Some(true) {
        let reason = AgentBusyReason::BackgroundWork;
        return Some(busy_refusal(state, source, reason, conversation, since, Some(true)).await);
    }
    let conversation = conversation?.to_owned();
    let now_unix_ms = crate::now_ms().ok().and_then(|now| u64::try_from(now).ok());
    let work = read_records(state, source, move |projects| {
        let mut work = recorded_work_in_projects(projects, &conversation, None, now_unix_ms)?;
        // Whether they are all that is pending is known only where what the
        // session left running could be read.
        work.scheduled_only = None;
        if let Some(since) = since {
            let beside = running_work_in_projects(projects, &conversation, since);
            work.scheduled_only = Some(beside.is_none());
            if let Some(beside) = beside {
                work.running = beside.running;
            }
        }
        Some(work)
    })
    .await?;
    Some(source_busy(AgentBusyReason::BackgroundWork, Some(&work)))
}

/// What `recorded_running_work` holds a change for, or `None`.
fn running_work_in_projects(
    projects: &Path,
    conversation_id: &str,
    since_unix_ms: u64,
) -> Option<SourceBackgroundWork> {
    background_work_in_projects(projects, conversation_id, Some(since_unix_ms))
        .filter(|work| !work.running.items.is_empty())
}

/// The work `refuse_recorded_work` and `scheduled_work` hold a
/// source for, or `None`: its pending prompts, what it left running since
/// `running_since`, and the wakeup pending as of `wakeup_as_of`. A wakeup
/// has no id to name, so alone it leaves both lists empty.
fn recorded_work_in_projects(
    projects: &Path,
    conversation_id: &str,
    running_since: Option<u64>,
    wakeup_as_of: Option<u64>,
) -> Option<SourceBackgroundWork> {
    let mut scheduled =
        pending_prompts_in_projects(projects, conversation_id, None).unwrap_or_default();
    // Only what `pending_scheduled_prompts` names holds it, as for a Chat's
    // idle hibernation.
    scheduled.retain(|prompt| {
        AgentRuntimeScheduledPromptV1::new(
            prompt.id.clone(),
            prompt.schedule.clone(),
            prompt.recurring,
        )
        .is_ok()
    });
    scheduled.truncate(MAX_REFUSAL_BACKGROUND_ITEMS);
    let running = running_since
        .and_then(|since| background_work_in_projects(projects, conversation_id, Some(since)))
        .map(|work| work.running)
        .unwrap_or_default();
    let wakeup = wakeup_as_of.and_then(|now| wakeup_in_projects(projects, conversation_id, now));
    let only_scheduled = running.items.is_empty();
    if only_scheduled && scheduled.is_empty() && wakeup.is_none() {
        return None;
    }
    Some(SourceBackgroundWork {
        running,
        scheduled,
        scheduled_only: Some(only_scheduled),
    })
}

/// The wakeup a restarted Claude conversation had set, which Claude Code
/// (2.1.353) drops as it resumes it, read from the records of `source` (or
/// `fallback` if `source`'s credential generation rotated before commit) as of
/// `as_of_unix_ms`, when the restart was asked for; `None` when they name none
/// or can't be read. A Chat's move to this build waits for it instead (#2553).
pub(crate) async fn dropped_wakeup(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    fallback: Option<&AgentRuntimeSelectionV1>,
    conversation: &str,
    as_of_unix_ms: u64,
) -> Option<PendingWakeup> {
    let conversation = conversation.to_owned();
    read_records_with_fallback(state, source, fallback, move |projects| {
        wakeup_in_projects(projects, &conversation, as_of_unix_ms)
    })
    .await
}

/// The workflows cut off when a previous Claude session ended or stopped on
/// an error before finishing, read from the records of `source` (or `fallback`
/// if `source`'s credential generation rotated before commit). Empty when they
/// name none or can't be read.
pub(crate) async fn cut_off_workflows(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    fallback: Option<&AgentRuntimeSelectionV1>,
    conversation: &str,
    cut_off_from_unix_ms: u64,
    started_unix_ms: u64,
) -> Vec<CutOffWorkflow> {
    let conversation = conversation.to_owned();
    read_records_with_fallback(state, source, fallback, move |projects| {
        Some(cut_off_workflows_in_projects(
            projects,
            &conversation,
            cut_off_from_unix_ms,
            started_unix_ms,
        ))
    })
    .await
    .unwrap_or_default()
}

/// What the records of a Claude conversation name that it may have missed
/// while it had no session.
pub(super) struct RestoredWork {
    /// When its last message from before the new session was recorded.
    pub(super) last_message_unix_ms: u64,
    pub(super) prompts: Vec<AgentRuntimeScheduledPromptV1>,
    pub(super) wakeup: Option<PendingWakeup>,
    pub(super) workflows: Vec<CutOffWorkflow>,
}

/// What a Claude conversation Dure brought back after its session had ended
/// may have missed, from the records of the account `session` runs it on:
/// its pending cron jobs, the wakeup that was pending at its last message
/// from before `started_unix_ms`, and any workflows cut off before the new
/// session started. `None` when the records name none of those, or can't be
/// read.
pub(super) async fn restored_work(
    state: &ServiceState,
    session: &AgentRuntimeSelectionV1,
    conversation: &str,
    started_unix_ms: u64,
) -> Option<RestoredWork> {
    let conversation = conversation.to_owned();
    read_records(state, session, move |projects| {
        if !safe_id(&conversation) {
            return None;
        }
        let (_, file) = find_claude_conversation(projects, &conversation)?;
        let last_message_unix_ms = last_claude_message_before(&file, started_unix_ms)?;
        let prompts = scheduled_prompts_in_projects(projects, &conversation, None)?;
        let wakeup = read_claude_pending_wakeup(&file, last_message_unix_ms);
        let workflows = read_claude_cut_off_workflows(&file, last_message_unix_ms, started_unix_ms);
        (!prompts.is_empty() || wakeup.is_some() || !workflows.is_empty()).then_some(RestoredWork {
            last_message_unix_ms,
            prompts,
            wakeup,
            workflows,
        })
    })
    .await
}

/// Whether only prompts this Claude conversation scheduled for itself, and with
/// `or_task_reports` tasks it left in the background, started turns in it since
/// `since_unix_ms`, by the records of the account it runs on; false when they
/// can't say.
pub(crate) async fn only_scheduled_turns_since(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    conversation: &str,
    since_unix_ms: u64,
    or_task_reports: bool,
) -> bool {
    let conversation = conversation.to_owned();
    read_records(state, source, move |projects| {
        if !safe_id(&conversation) {
            return None;
        }
        let (_, file) = find_claude_conversation(projects, &conversation)?;
        Some(only_scheduled_claude_turns_since(
            &file,
            since_unix_ms,
            or_task_reports,
        ))
    })
    .await
    .unwrap_or(false)
}

/// When this Claude conversation last finished a turn, by the records of the
/// account it runs on; `None` when they can't say.
pub(crate) async fn last_turn_finished_at(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    conversation: &str,
) -> Option<i64> {
    let conversation = conversation.to_owned();
    read_records(state, source, move |projects| {
        if !safe_id(&conversation) {
            return None;
        }
        let (_, file) = find_claude_conversation(projects, &conversation)?;
        i64::try_from(last_claude_turn_finished_at(&file)?).ok()
    })
    .await
}

fn wakeup_in_projects(
    projects: &Path,
    conversation_id: &str,
    as_of_unix_ms: u64,
) -> Option<PendingWakeup> {
    if !safe_id(conversation_id) {
        return None;
    }
    let (_, file) = find_claude_conversation(projects, conversation_id)?;
    read_claude_pending_wakeup(&file, as_of_unix_ms)
}

fn cut_off_workflows_in_projects(
    projects: &Path,
    conversation_id: &str,
    cut_off_from_unix_ms: u64,
    started_unix_ms: u64,
) -> Vec<CutOffWorkflow> {
    if !safe_id(conversation_id) {
        return Vec::new();
    }
    let Some((_, file)) = find_claude_conversation(projects, conversation_id) else {
        return Vec::new();
    };
    read_claude_cut_off_workflows(&file, cut_off_from_unix_ms, started_unix_ms)
}

/// `ScheduleWakeup`'s shortest delay: it takes a shorter one as this.
const MIN_WAKEUP_DELAY_SECS: u64 = 60;

/// The most a wakeup's call takes in the notice, well within a first
/// prompt's 16 KiB.
const MAX_WAKEUP_CALL_BYTES: usize = 8 * 1024;

/// The attempts of one restart the journal is followed back through; a
/// longer chain names no gap.
pub(super) const MAX_RESTART_ATTEMPTS: usize = 16;

/// The time a committed restart took: from when it was asked for to its
/// commit, when the new session was the Agent's. The old session stops right
/// after the request as a rule, so a scheduled prompt due in between had no
/// session to fire in; where its stop came later it ran until then, which
/// the journal does not time. So the conversation is told the two times and
/// that such a prompt may not have fired, never that nothing ran (#2954).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RestartGap {
    pub(crate) from_unix_ms: i64,
    pub(crate) to_unix_ms: i64,
}

impl RestartGap {
    /// The gap `committed` closed. A restart whose target did not start
    /// stopped its source then, and the Resume that went on names it as its
    /// predecessor: the gap counts from the first such attempt's request,
    /// which can be hours before the last. None when the journal can't name
    /// that attempt, or names more than [`MAX_RESTART_ATTEMPTS`].
    pub(crate) async fn of(
        state: &ServiceState,
        committed: &AgentRuntimeTransitionRecordV1,
    ) -> Option<Self> {
        let mut from_unix_ms = committed.intent.requested_at_ms;
        let mut earlier = committed.predecessor_operation_id.clone();
        for _ in 0..MAX_RESTART_ATTEMPTS {
            let Some(operation) = earlier.take() else {
                break;
            };
            let attempt = state
                .store
                .agent_runtime_transition(&operation)
                .await
                .ok()??;
            from_unix_ms = attempt.intent.requested_at_ms;
            earlier = attempt.predecessor_operation_id;
        }
        earlier.is_none().then_some(Self {
            from_unix_ms,
            to_unix_ms: committed.updated_at_ms,
        })
    }

    /// The one sentence that names both times, in UTC, and the time between
    /// them; nothing for times no calendar holds.
    pub(crate) fn sentence(self) -> Option<String> {
        gap_sentence(
            "The restart was asked for at",
            self.from_unix_ms,
            self.to_unix_ms,
        )
    }
}

/// The one sentence that names the time a conversation had no session by its
/// two ends, in UTC, and the time between them; nothing for times no calendar
/// holds. `from` says what the first time is.
fn gap_sentence(from: &str, from_unix_ms: i64, to_unix_ms: i64) -> Option<String> {
    let secs = u64::try_from(to_unix_ms.checked_sub(from_unix_ms)?).ok()? / 1000;
    Some(format!(
        " {from} {} and this session started at {}, {} later: a cron job due in between may not \
        have fired.",
        utc(from_unix_ms)?,
        utc(to_unix_ms)?,
        span_words(secs),
    ))
}

/// A time as a notice gives it: UTC, to the second. None for a time no
/// calendar holds.
fn utc(unix_ms: i64) -> Option<String> {
    chrono::DateTime::from_timestamp_millis(unix_ms)
        .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

/// A length of time by its two largest units that are not zero, such as
/// "11 seconds", "1 hour 38 minutes" or "2 days 7 seconds"; what is smaller
/// than those is left out.
fn span_words(secs: u64) -> String {
    let mut left = secs;
    let words = [
        ("day", 86_400),
        ("hour", 3_600),
        ("minute", 60),
        ("second", 1),
    ]
    .into_iter()
    .filter_map(|(unit, size)| {
        let count = left / size;
        left %= size;
        let plural = if count == 1 { "" } else { "s" };
        (count > 0).then(|| format!("{count} {unit}{plural}"))
    })
    .take(2)
    .collect::<Vec<_>>();
    if words.is_empty() {
        "under a second".to_owned()
    } else {
        words.join(" ")
    }
}

/// The one prompt a restarted Terminal conversation starts with when its
/// provider held scheduled prompts. Claude Code (2.1.337 to 2.1.353) brings
/// cron jobs back as it resumes, with the same ids, and drops a pending
/// wakeup. So this says how long the restart took (`gap`, when the journal
/// names it) and which carried over, and has the agent check before it
/// creates one again, which would run it twice. A `wakeup` the records name
/// is handed over with the call that sets it again as of `now_unix_ms`;
/// where they name none, which they can miss, any is covered. Fixed text
/// around times, ids, schedules and that call.
pub(super) fn scheduled_prompts_notice(
    prompts: &[AgentRuntimeScheduledPromptV1],
    gap: Option<RestartGap>,
    wakeup: Option<&PendingWakeup>,
    workflows: &[CutOffWorkflow],
    now_unix_ms: u64,
) -> String {
    carried_over_notice(
        "Dure restarted this conversation in a new session, as requested.",
        gap.and_then(RestartGap::sentence),
        prompts,
        wakeup,
        workflows,
        now_unix_ms,
    )
}

/// The one prompt a Claude Terminal conversation starts with when Dure
/// brought it back after its session had ended and its records name a cron
/// job, a wakeup or cut-off workflows (#2954). Nothing records when a session
/// nobody asked to stop did stop, so it is told when its last message was
/// recorded (`last_message_unix_ms`) and when this session started
/// (`started_unix_ms`), then what a restarted one is told
/// ([`scheduled_prompts_notice`]). It only has the agent check: Dure sets
/// no job or wakeup again and drives no provider workflow engine.
pub(super) fn restored_session_notice(
    prompts: &[AgentRuntimeScheduledPromptV1],
    last_message_unix_ms: u64,
    started_unix_ms: u64,
    wakeup: Option<&PendingWakeup>,
    workflows: &[CutOffWorkflow],
    now_unix_ms: u64,
) -> String {
    let gap = i64::try_from(last_message_unix_ms)
        .ok()
        .zip(i64::try_from(started_unix_ms).ok())
        .and_then(|(last, started)| gap_sentence("The last record here is from", last, started));
    carried_over_notice(
        "Dure brought this conversation back in a new session after the one before had ended.",
        gap,
        prompts,
        wakeup,
        workflows,
        now_unix_ms,
    )
}

/// Names `prompts` by the provider's ids, with when each fires.
fn named_prompts(prompts: &[AgentRuntimeScheduledPromptV1]) -> String {
    prompts
        .iter()
        .map(|prompt| {
            let repeats = if prompt.recurring {
                "recurring"
            } else {
                "once"
            };
            match &prompt.schedule {
                Some(schedule) => format!("{} ({schedule}, {repeats})", prompt.id),
                None => format!("{} ({repeats})", prompt.id),
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// What a move to another provider ended: that provider has none of the
/// source's schedules (#2857).
pub(super) fn ended_work_notice(
    prompts: &[AgentRuntimeScheduledPromptV1],
    wakeup: Option<&PendingWakeup>,
    workflows: &[CutOffWorkflow],
) -> String {
    let mut ended = String::new();
    if !prompts.is_empty() {
        ended += &format!(
            " These prompts you had scheduled ended with the earlier session: {}.",
            named_prompts(prompts)
        );
    }
    if let Some(wakeup) = wakeup {
        let at = i64::try_from(wakeup.due_unix_ms)
            .ok()
            .and_then(utc)
            .unwrap_or_default();
        ended += &format!(" The wakeup you had set for {at}");
        // As JSON, so that no character of it reaches the terminal as a key.
        let prompt = serde_json::Value::from(wakeup.prompt.as_str()).to_string();
        if prompt.len() <= MAX_WAKEUP_CALL_BYTES && !prompt.chars().any(char::is_control) {
            ended += &format!(", to do this: {prompt},");
        }
        ended += " ended with the earlier session.";
    }
    if !ended.is_empty() {
        ended += " Tell the person if the work needs them.";
    }
    ended += &cut_off_workflows_notice(workflows);
    if ended.is_empty() {
        ended
    } else {
        format!("\n\n{}", ended.trim_start())
    }
}

/// What a gap adds after the jobs: one that carried over still missed a run
/// that came due while the conversation had no session.
const MISSED_RUN: &str = " If one came due in that time, check whether its work still needs doing.";

/// What a conversation in a new session is told of its scheduled prompts,
/// after `opening` says how it came to that session and `gap`, where its
/// two times are known, how long it had none.
fn carried_over_notice(
    opening: &str,
    gap: Option<String>,
    prompts: &[AgentRuntimeScheduledPromptV1],
    wakeup: Option<&PendingWakeup>,
    workflows: &[CutOffWorkflow],
    now_unix_ms: u64,
) -> String {
    let named = named_prompts(prompts);
    let carried_over = if named.is_empty() {
        "Any cron job you had scheduled carried over.".to_owned()
    } else {
        format!("These cron jobs you had scheduled carried over: {named}.")
    };
    let wakeup = wakeup.map_or_else(
        || {
            " A pending ScheduleWakeup does not carry over: set it again if you still need it."
                .to_owned()
        },
        |wakeup| wakeup_notice(wakeup, now_unix_ms),
    );
    let missed_run = if gap.is_some() { MISSED_RUN } else { "" };
    let gap = gap.unwrap_or_default();
    let workflows = cut_off_workflows_notice(workflows);
    format!(
        "{opening}{gap} {carried_over}{missed_run} Do not create one again unless CronList shows \
        that it is missing.{wakeup}{workflows}"
    )
}

/// Names workflows that were cut off when the previous session ended, using
/// only the run IDs and optional names `background_work` already reads.
/// Empty when none were cut off.
pub(crate) fn cut_off_workflows_notice(workflows: &[CutOffWorkflow]) -> String {
    if workflows.is_empty() {
        return String::new();
    }
    let named = workflows
        .iter()
        .take(MAX_REFUSAL_BACKGROUND_ITEMS)
        .map(|workflow| match workflow.label.as_deref() {
            Some(label) => format!("{} ({label})", workflow.id),
            None => workflow.id.clone(),
        })
        .collect::<Vec<_>>()
        .join("; ");
    format!(
        " These workflows were cut off: {named}. Their journals are kept; check what is done \
        before you run them again."
    )
}

/// The shared suffix appended to continuation prompts after an account move
/// or a new sign-in: the restart gap (so missed cron jobs are noted), any
/// cut-off workflows, and any dropped `ScheduleWakeup`.
pub(crate) fn session_continuation_addons(
    gap: Option<RestartGap>,
    workflows: &[CutOffWorkflow],
    wakeup: Option<&PendingWakeup>,
    now_unix_ms: u64,
) -> String {
    let mut addons = String::new();
    if let Some(sentence) = gap.and_then(RestartGap::sentence) {
        addons.push_str(&sentence);
    }
    addons.push_str(&cut_off_workflows_notice(workflows));
    if let Some(wakeup) = wakeup {
        addons.push_str(&wakeup_notice(wakeup, now_unix_ms));
    }
    addons
}

/// Has the new session set again the wakeup its restart dropped, if it
/// still needs it: due in the time left, or with the shortest delay once
/// its time has passed. The time it was due is given too, for a notice read
/// later. A call too long to give, or with characters a prompt can't carry,
/// is left to the session's own record of it.
pub(crate) fn wakeup_notice(wakeup: &PendingWakeup, now_unix_ms: u64) -> String {
    let left_secs = wakeup
        .due_unix_ms
        .saturating_sub(now_unix_ms)
        .div_ceil(1000);
    let delay_secs = left_secs.max(MIN_WAKEUP_DELAY_SECS);
    let at = i64::try_from(wakeup.due_unix_ms)
        .ok()
        .and_then(utc)
        .unwrap_or_default();
    let when = if left_secs == 0 {
        format!(
            "Its time, {at}, has passed, so it is due now: if you still need it, set it again \
            with the shortest delay"
        )
    } else {
        let minutes = left_secs.div_ceil(60);
        let unit = if minutes == 1 { "minute" } else { "minutes" };
        format!("It is due in {minutes} {unit}, at {at}: if you still need it, set it again")
    };
    let call = serde_json::json!({
        "delaySeconds": delay_secs,
        "reason": wakeup.reason.as_deref().unwrap_or("Set again after a restart"),
        "prompt": wakeup.prompt,
    })
    .to_string();
    let call = if call.len() <= MAX_WAKEUP_CALL_BYTES && !call.chars().any(char::is_control) {
        format!("with ScheduleWakeup {call}")
    } else {
        format!(
            "with ScheduleWakeup, delaySeconds {delay_secs}, and the prompt and reason of the last \
            one you set"
        )
    };
    format!(" The wakeup you had set with ScheduleWakeup did not carry over. {when} {call}.")
}

/// The conversation whose records describe this session: the Host's own
/// identity for it when it has one, otherwise the one the Agent's binding
/// names. Only Claude's records are read.
fn claude_conversation<'a>(
    inspection: &'a HmuxSessionInspection,
    bound_conversation: Option<&'a str>,
) -> Option<&'a str> {
    (inspection.provider_id == "claude")
        .then(|| {
            inspection
                .provider_conversation_identity
                .as_ref()
                .map(|identity| identity.conversation_id.as_str())
                .or(bound_conversation)
        })
        .flatten()
}

/// Refuses an idle-only transition of a live Chat source its provider's host
/// reports busy, with the reason a Terminal source gives. A host that cannot
/// say admits the transition, and its idle-only stop still refuses busy work.
/// Returns whether the host said that the source rests. A host that did not
/// say whether work goes on after the turn, for a provider that leaves such
/// work running, has not said so.
pub(crate) async fn refuse_busy_structured_source(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, crate::BackendDispatchError> {
    let Some(activity) = state.structured_runtimes.source_activity(binding).await else {
        return Ok(false);
    };
    let Some(reason) = activity.busy_reason() else {
        return Ok(counts_work_left(state, binding, activity));
    };
    // The binding last changed when its current provider process attached.
    let since = u64::try_from(binding.updated_at_ms).ok();
    Err(busy_refusal(
        state,
        source,
        reason,
        binding.provider_conversation_ref.as_deref(),
        since,
        None,
    )
    .await)
}

/// Whether a reading of a live Chat source says if work goes on after its
/// turn. One that doesn't, for a provider that leaves such work running,
/// never says that the Chat rests.
fn counts_work_left(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    activity: crate::hmux_session_inspection::AgentActivityEvidence,
) -> bool {
    activity.background_work.is_some()
        || !state
            .structured_runtimes
            .resolve(&binding.provider_id)
            .is_some_and(|runtime| runtime.reports_background_work())
}

/// Whether the host of a live Chat source will say when the Chat rests. A
/// change is kept for no other: it would wait until its deadline (#3902).
pub(crate) async fn shows_structured_rest(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> bool {
    state
        .structured_runtimes
        .source_activity(binding)
        .await
        .is_some_and(|activity| counts_work_left(state, binding, activity))
}

/// What a live Chat source's provider reports keeping it busy, when its
/// host can say: admission refuses on it, and a stop that found the source
/// busy names it (#2662).
pub(crate) async fn structured_source_busy_reason(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Option<AgentBusyReason> {
    state
        .structured_runtimes
        .source_activity(binding)
        .await?
        .busy_reason()
}

async fn busy_refusal(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    reason: AgentBusyReason,
    conversation: Option<&str>,
    since_unix_ms: Option<u64>,
    scheduled_only: Option<bool>,
) -> crate::BackendDispatchError {
    let work = match (reason, conversation) {
        (AgentBusyReason::BackgroundWork | AgentBusyReason::Working, Some(conversation)) => {
            let conversation = conversation.to_owned();
            read_records(state, source, move |projects| {
                background_work_in_projects(projects, &conversation, since_unix_ms)
            })
            .await
            .map(|work| SourceBackgroundWork {
                scheduled_only,
                ..work
            })
        }
        _ => None,
    };
    source_busy(reason, work.as_ref())
}

/// Resolves the Claude projects directory of `selection`, returning `None`
/// when it is not Claude or its credential generation can no longer be bound.
async fn claude_projects_directory(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
) -> Option<std::path::PathBuf> {
    if selection.provider_id.as_str() != "claude" {
        return None;
    }
    let account = state
        .credential_profiles
        .with_generation(&selection.provider_id, &selection.execution_profile)
        .await
        .ok()?;
    let resolved = state
        .credential_profiles
        .resolve_bound(&selection.provider_id, &account)
        .await
        .ok()?;
    Some(provider_state_directory(&selection.provider_id, resolved.as_ref())?.join("projects"))
}

/// Runs `read` on the Claude records of `source`, falling back to `fallback`
/// when `source`'s credential generation can no longer be resolved (for
/// example after a renewed sign-in rotated its generation on the same
/// account).
async fn read_records_with_fallback<T: Send + 'static>(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    fallback: Option<&AgentRuntimeSelectionV1>,
    read: impl FnOnce(&Path) -> Option<T> + Send + 'static,
) -> Option<T> {
    let projects = match claude_projects_directory(state, source).await {
        Some(projects) => projects,
        None => claude_projects_directory(state, fallback?).await?,
    };
    tokio::task::spawn_blocking(move || read(&projects))
        .await
        .ok()
        .flatten()
}

/// Runs `read` on the Claude records of the account this session runs on;
/// another account's copy of the conversation is not this process's work.
async fn read_records<T: Send + 'static>(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    read: impl FnOnce(&Path) -> Option<T> + Send + 'static,
) -> Option<T> {
    read_records_with_fallback(state, source, None, read).await
}

/// The pending scheduled prompts the records of one Claude conversation name.
fn pending_prompts_in_projects(
    projects: &Path,
    conversation_id: &str,
    since_unix_ms: Option<u64>,
) -> Option<Vec<ScheduledPrompt>> {
    if !safe_id(conversation_id) {
        return None;
    }
    let (_, file) = find_claude_conversation(projects, conversation_id)?;
    Some(read_claude_scheduled_prompts(&file, since_unix_ms))
}

/// Those prompts as the journal records them.
fn scheduled_prompts_in_projects(
    projects: &Path,
    conversation_id: &str,
    since_unix_ms: Option<u64>,
) -> Option<Vec<AgentRuntimeScheduledPromptV1>> {
    Some(
        pending_prompts_in_projects(projects, conversation_id, since_unix_ms)?
            .into_iter()
            .filter_map(|prompt| {
                AgentRuntimeScheduledPromptV1::new(prompt.id, prompt.schedule, prompt.recurring)
                    .ok()
            })
            .collect(),
    )
}

/// The running background work and pending scheduled prompts of one Claude
/// conversation under `projects`, bounded for a refusal, or `None` when
/// there is nothing to name.
pub(super) fn background_work_in_projects(
    projects: &Path,
    conversation_id: &str,
    since_unix_ms: Option<u64>,
) -> Option<SourceBackgroundWork> {
    if !safe_id(conversation_id) {
        return None;
    }
    let (_, file) = find_claude_conversation(projects, conversation_id)?;
    // A refusal names what stopping the session would interrupt, so not the
    // work that already ended.
    let mut running = BackgroundWorkList {
        ended: Vec::new(),
        ..read_claude_background_work(&file, since_unix_ms)
    };
    let mut scheduled = read_claude_scheduled_prompts(&file, since_unix_ms);
    if running.items.is_empty() && scheduled.is_empty() {
        return None;
    }
    if running.items.len() > MAX_REFUSAL_BACKGROUND_ITEMS {
        running.items.truncate(MAX_REFUSAL_BACKGROUND_ITEMS);
        running.truncated = true;
    }
    scheduled.truncate(MAX_REFUSAL_BACKGROUND_ITEMS);
    Some(SourceBackgroundWork {
        running,
        scheduled,
        scheduled_only: None,
    })
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;
    use dure_provider_profile::background_work::{BackgroundWorkCounts, BackgroundWorkKind};
    use serde_json::json;

    const CONVERSATION: &str = "conversation-1";
    const STARTED: u64 = 1_793_600_000_000; // 2026-11-02T06:13:20Z
    /// A restart asked for 11 seconds before `STARTED`, when it committed.
    const GAP: Option<RestartGap> = Some(RestartGap {
        from_unix_ms: 1_793_599_989_000,
        to_unix_ms: 1_793_600_000_000,
    });
    const RESTART_TOOK: &str = " The restart was asked for at 2026-11-02T06:13:09Z and this session \
        started at 2026-11-02T06:13:20Z, 11 seconds later: a cron job due in between may not have fired.";

    fn iso(ms: u64) -> String {
        // Fixture timestamps sit inside one known day.
        let seconds = (ms - STARTED) / 1_000 + 6 * 3_600 + 13 * 60 + 20;
        format!(
            "2026-11-02T{:02}:{:02}:{:02}.{:03}Z",
            seconds / 3_600,
            (seconds % 3_600) / 60,
            seconds % 60,
            ms % 1_000
        )
    }

    fn background_shell(lines: &mut Vec<String>, at: u64, index: usize, description: &str) {
        let call = format!("tool-{index}");
        lines.push(
            json!({"type": "assistant", "timestamp": iso(at), "message": {
                "id": format!("message-{index}"), "role": "assistant", "content": [{
                    "type": "tool_use", "id": call, "name": "Bash",
                    "input": {"command": "sleep 600 && echo secret", "description": description,
                        "run_in_background": true}}]}})
            .to_string(),
        );
        lines.push(
            json!({"type": "user", "timestamp": iso(at + 10), "message": {"role": "user",
                "content": [{"type": "tool_result", "tool_use_id": call, "content": "ok"}]},
                "toolUseResult": {"backgroundTaskId": format!("shell-{index}"), "stdout": "",
                    "stderr": "", "interrupted": false}})
            .to_string(),
        );
    }

    /// 2100-01-01, in Unix milliseconds.
    const NOT_DUE_YET: u64 = 4_102_444_800_000;

    /// A one-time job, due long after the reader's clock: a recurring job,
    /// or a one-time job that never fired, is given up a week after this
    /// fixture's fixed date.
    fn cron_job(lines: &mut Vec<String>, at: u64, job: &str, schedule: &str) {
        let call = format!("tool-{job}");
        lines.push(
            json!({"type": "assistant", "timestamp": iso(at), "message": {
                "id": format!("message-{job}"), "role": "assistant", "content": [{
                    "type": "tool_use", "id": call, "name": "CronCreate",
                    "input": {"cron": schedule, "prompt": "Check the inbox secret-prompt",
                        "recurring": false}}]}})
            .to_string(),
        );
        lines.push(
            json!({"type": "user", "timestamp": iso(at + 10), "message": {"role": "user",
                "content": [{"type": "tool_result", "tool_use_id": call, "content": "ok"}]},
                "toolUseResult": {"id": job, "humanSchedule": schedule, "recurring": false,
                    "durable": false, "nextFireAt": NOT_DUE_YET}})
            .to_string(),
        );
    }

    fn write_conversation(projects: &Path, lines: &[String]) {
        let project = projects.join("-work-project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join(format!("{CONVERSATION}.jsonl")),
            lines.join("\n") + "\n",
        )
        .unwrap();
    }

    #[test]
    fn a_refusal_names_running_shells_by_their_description_only() {
        let home = tempfile::tempdir().unwrap();
        let projects = home.path().join("projects");
        let mut lines = Vec::new();
        background_shell(&mut lines, STARTED, 1, "Run the release checks");
        write_conversation(&projects, &lines);

        let work = background_work_in_projects(&projects, CONVERSATION, Some(STARTED)).unwrap();
        assert_eq!(work.scheduled, []);
        let list = work.running;

        assert_eq!(list.items.len(), 1);
        assert_eq!(list.items[0].id, "shell-1");
        assert_eq!(list.items[0].kind, BackgroundWorkKind::Shell);
        assert_eq!(
            list.items[0].label.as_deref(),
            Some("Run the release checks")
        );
        assert_eq!(
            list.counts,
            BackgroundWorkCounts {
                shells: 1,
                ..Default::default()
            }
        );
        let encoded = serde_json::to_string(&list).unwrap();
        assert!(!encoded.contains("secret"), "{encoded}");
    }

    #[test]
    fn a_change_that_waits_is_held_by_running_work_and_not_by_a_scheduled_prompt() {
        let home = tempfile::tempdir().unwrap();
        let projects = home.path().join("projects");
        let mut lines = Vec::new();
        cron_job(&mut lines, STARTED, "e5a8992b", "41 12 2 11 *");
        write_conversation(&projects, &lines);
        assert_eq!(
            running_work_in_projects(&projects, CONVERSATION, STARTED),
            None
        );

        background_shell(&mut lines, STARTED + 1_000, 1, "Run the release checks");
        write_conversation(&projects, &lines);
        let held = running_work_in_projects(&projects, CONVERSATION, STARTED).unwrap();
        assert_eq!(held.running.items.len(), 1);
        // A shell an earlier process of the conversation left can't run here.
        assert_eq!(
            running_work_in_projects(&projects, CONVERSATION, STARTED + 60_000),
            None
        );
    }

    #[test]
    fn a_refusal_names_a_session_cron_job_by_id_and_schedule_only() {
        let home = tempfile::tempdir().unwrap();
        let projects = home.path().join("projects");
        let mut lines = Vec::new();
        cron_job(&mut lines, STARTED, "e5a8992b", "41 12 2 11 *");
        write_conversation(&projects, &lines);

        let work = background_work_in_projects(&projects, CONVERSATION, Some(STARTED)).unwrap();
        let details = source_busy(AgentBusyReason::BackgroundWork, Some(&work))
            .details
            .unwrap();

        assert_eq!(
            details["backgroundWork"],
            json!({
                "items": [],
                "counts": {"subagents": 0, "workflows": 0, "shells": 0, "monitors": 0},
                "truncated": false,
                "scheduled": [{"id": "e5a8992b", "schedule": "41 12 2 11 *", "recurring": false,
                    "createdUnixMs": STARTED}],
            })
        );
        assert!(!details.to_string().contains("secret-prompt"), "{details}");
        for scheduled_only in [true, false] {
            let said = SourceBackgroundWork {
                running: BackgroundWorkList::default(),
                scheduled: work.scheduled.clone(),
                scheduled_only: Some(scheduled_only),
            };
            let details = source_busy(AgentBusyReason::BackgroundWork, Some(&said))
                .details
                .unwrap();
            assert_eq!(details["backgroundWork"]["scheduledOnly"], scheduled_only);
        }
    }

    #[test]
    fn work_from_before_the_session_and_finished_work_are_not_named() {
        let home = tempfile::tempdir().unwrap();
        let projects = home.path().join("projects");
        let mut lines = Vec::new();
        // An earlier process on the old account left this shell without an end.
        background_shell(&mut lines, STARTED, 1, "Left by the previous process");
        background_shell(&mut lines, STARTED + 60_000, 2, "Finished already");
        lines.push(
            json!({"type": "queue-operation", "operation": "enqueue",
                "timestamp": iso(STARTED + 90_000),
                "content": "<task-notification>\n<task-id>shell-2</task-id>\n<tool-use-id>tool-2</tool-use-id>\n<status>completed</status>\n</task-notification>"})
            .to_string(),
        );
        write_conversation(&projects, &lines);

        assert_eq!(
            background_work_in_projects(&projects, CONVERSATION, Some(STARTED + 30_000)),
            None
        );
    }

    #[test]
    fn a_refusal_names_only_the_work_a_stop_would_interrupt() {
        let home = tempfile::tempdir().unwrap();
        let projects = home.path().join("projects");
        let mut lines = Vec::new();
        background_shell(&mut lines, STARTED, 1, "Still running");
        background_shell(&mut lines, STARTED + 1_000, 2, "Failed already");
        lines.push(
            json!({"type": "queue-operation", "operation": "enqueue",
                "timestamp": iso(STARTED + 5_000),
                "content": "<task-notification>\n<task-id>shell-2</task-id>\n<tool-use-id>tool-2</tool-use-id>\n<status>failed</status>\n</task-notification>"})
            .to_string(),
        );
        write_conversation(&projects, &lines);

        let work = background_work_in_projects(&projects, CONVERSATION, Some(STARTED)).unwrap();
        let details = source_busy(AgentBusyReason::BackgroundWork, Some(&work))
            .details
            .unwrap();

        let named = &details["backgroundWork"];
        assert_eq!(named["items"].as_array().unwrap().len(), 1);
        assert_eq!(named["items"][0]["id"], "shell-1");
        assert!(named.get("ended").is_none(), "{named}");
        assert!(!named.to_string().contains("Failed already"), "{named}");
    }

    #[test]
    fn a_long_list_is_bounded_and_keeps_complete_counts() {
        let home = tempfile::tempdir().unwrap();
        let projects = home.path().join("projects");
        let mut lines = Vec::new();
        let total = MAX_REFUSAL_BACKGROUND_ITEMS + 4;
        for index in 0..total {
            background_shell(
                &mut lines,
                STARTED + index as u64 * 1_000,
                index,
                &format!("Shell {index}"),
            );
        }
        write_conversation(&projects, &lines);

        let list = background_work_in_projects(&projects, CONVERSATION, None)
            .unwrap()
            .running;

        assert_eq!(list.items.len(), MAX_REFUSAL_BACKGROUND_ITEMS);
        assert!(list.truncated);
        assert_eq!(list.counts.shells as usize, total);
    }

    #[test]
    fn the_scheduled_prompts_the_records_name_are_listed_without_their_text() {
        let home = tempfile::tempdir().unwrap();
        let projects = home.path().join("projects");
        let mut lines = Vec::new();
        cron_job(&mut lines, STARTED, "e5a8992b", "41 12 2 11 *");
        cron_job(&mut lines, STARTED + 1_000, "17ab3c4d", "0 9 3 11 *");
        // An id Dure cannot record as a token is left out, not the others.
        cron_job(&mut lines, STARTED + 2_000, "job one", "0 10 3 11 *");
        write_conversation(&projects, &lines);

        let named = scheduled_prompts_in_projects(&projects, CONVERSATION, Some(STARTED)).unwrap();
        assert_eq!(
            named,
            [("17ab3c4d", "0 9 3 11 *"), ("e5a8992b", "41 12 2 11 *")].map(|(id, schedule)| {
                AgentRuntimeScheduledPromptV1::new(id, Some(schedule.into()), false).unwrap()
            })
        );
        assert!(
            !serde_json::to_string(&named)
                .unwrap()
                .contains("secret-prompt")
        );
        assert_eq!(
            scheduled_prompts_in_projects(&projects, "other", None),
            None
        );
    }

    /// The jobs are not to be created twice, whatever the provider restores,
    /// and a wakeup no record names is covered too.
    #[test]
    fn the_restarted_conversation_is_told_which_scheduled_prompts_carried_over() {
        let advice = " If one came due in that time, check whether its work still needs doing. \
            Do not create one again unless CronList shows that it is missing.";
        let any_wakeup =
            " A pending ScheduleWakeup does not carry over: set it again if you still need it.";
        let opening = format!(
            "Dure restarted this conversation in a new session, as requested.{RESTART_TOOK} "
        );
        let jobs = [
            AgentRuntimeScheduledPromptV1::new("e5a8992b", Some("41 * * * *".into()), true)
                .unwrap(),
            AgentRuntimeScheduledPromptV1::new("17ab3c4d", None, false).unwrap(),
        ];
        assert_eq!(
            scheduled_prompts_notice(&jobs, GAP, None, &[], STARTED),
            format!(
                "{opening}These cron jobs you had scheduled carried over: e5a8992b (41 * * * *, \
                recurring); 17ab3c4d (once).{advice}{any_wakeup}"
            )
        );
        let unnamed = scheduled_prompts_notice(&[], GAP, None, &[], STARTED);
        assert_eq!(
            unnamed,
            format!("{opening}Any cron job you had scheduled carried over.{advice}{any_wakeup}")
        );
        assert!(dure_app::agent_provider_launch_prompt_is_valid(&unnamed));
    }

    /// A conversation Dure brought back after its session had ended is told
    /// from when on its records hold no message, never when it stopped,
    /// which nothing records; the rest is what a restarted one is told
    /// (#2954).
    #[test]
    fn the_restored_conversation_is_told_when_its_last_record_is_from() {
        let last = u64::try_from(GAP.unwrap().from_unix_ms).unwrap();
        let job = AgentRuntimeScheduledPromptV1::new("e5a8992b", Some("41 * * * *".into()), true)
            .unwrap();
        let jobs = [job];
        let restored = restored_session_notice(&jobs, last, STARTED, None, &[], STARTED);
        assert_eq!(
            restored,
            "Dure brought this conversation back in a new session after the one before had \
            ended. The last record here is from 2026-11-02T06:13:09Z and this session started \
            at 2026-11-02T06:13:20Z, 11 seconds later: a cron job due in between may not have \
            fired. These cron jobs you had scheduled carried over: e5a8992b (41 * * * *, \
            recurring). If one came due in that time, check whether its work still needs doing. \
            Do not create one again unless CronList shows that it is missing. A pending \
            ScheduleWakeup does not carry over: set it again if you still need it."
        );
        assert!(dure_app::agent_provider_launch_prompt_is_valid(&restored));
        // From its own words on, it is the restarted conversation's notice.
        let shared = |notice: &str| notice[notice.find(" These cron jobs").unwrap()..].to_owned();
        assert_eq!(
            shared(&restored),
            shared(&scheduled_prompts_notice(&jobs, GAP, None, &[], STARTED))
        );
        // The wakeup the records name is handed over as a restart hands it.
        let pending = PendingWakeup {
            due_unix_ms: STARTED + 600_000,
            prompt: "Check the deploy".into(),
            reason: Some("Watch the deploy".into()),
        };
        let with_wakeup = restored_session_notice(&[], last, STARTED, Some(&pending), &[], STARTED);
        assert!(
            with_wakeup.ends_with(&wakeup_notice(&pending, STARTED)),
            "{with_wakeup}"
        );
        // Cut-off workflows are named with their run ID and journal notice.
        let workflows = [
            CutOffWorkflow {
                id: "wf_abc-123".into(),
                label: Some("review-all".into()),
            },
            CutOffWorkflow {
                id: "wf_def-456".into(),
                label: None,
            },
        ];
        let with_workflows = restored_session_notice(&[], last, STARTED, None, &workflows, STARTED);
        assert!(
            with_workflows.ends_with(
                " These workflows were cut off: wf_abc-123 (review-all); wf_def-456. Their \
                journals are kept; check what is done before you run them again."
            ),
            "{with_workflows}"
        );
        assert!(dure_app::agent_provider_launch_prompt_is_valid(
            &with_workflows
        ));
        // A last record after the session's start is no span: no length, and
        // no run to ask after in a time the notice does not name.
        let no_span = restored_session_notice(&jobs, STARTED + 1, STARTED, None, &[], STARTED);
        assert!(
            no_span.starts_with(
                "Dure brought this conversation back in a new session after the one before \
                had ended. These cron jobs"
            ),
            "{no_span}"
        );
        assert!(!no_span.contains("came due in that time"), "{no_span}");
    }

    /// A cron job due while the conversation had no session did not fire,
    /// which the conversation cannot see: it is told when the restart was
    /// asked for and when its new session started (#2954).
    #[test]
    fn the_restarted_conversation_is_told_how_long_its_restart_took() {
        let asked = GAP.unwrap().from_unix_ms;
        let told = |millis: i64| {
            let gap = RestartGap {
                from_unix_ms: asked,
                to_unix_ms: asked + millis,
            };
            scheduled_prompts_notice(&[], Some(gap), None, &[], STARTED)
        };
        let opening = "Dure restarted this conversation in a new session, as requested.";
        let sentence = |started: &str, took: &str| {
            format!(
                " The restart was asked for at 2026-11-02T06:13:09Z and this session started at \
                {started}, {took} later: a cron job due in between may not have fired."
            )
        };
        for (millis, sentence) in [
            (11_000, RESTART_TOOK.to_owned()),
            // The time a job was due is read from the two times, so what is
            // smaller than the two largest units is left out of the length.
            (
                5_889_999,
                sentence("2026-11-02T07:51:18Z", "1 hour 38 minutes"),
            ),
            (
                61_000,
                sentence("2026-11-02T06:14:10Z", "1 minute 1 second"),
            ),
            (
                2 * 86_400_000 + 7_000,
                sentence("2026-11-04T06:13:16Z", "2 days 7 seconds"),
            ),
            (999, sentence("2026-11-02T06:13:09Z", "under a second")),
        ] {
            let notice = told(millis);
            assert!(
                notice.starts_with(&format!("{opening}{sentence} Any cron job")),
                "{notice}"
            );
            assert!(dure_app::agent_provider_launch_prompt_is_valid(&notice));
        }
        // Times that are no span, and a notice given no gap, say nothing
        // rather than a wrong length, and ask after no run in a time they
        // do not name.
        for notice in [
            told(-1),
            told(i64::MAX - asked),
            scheduled_prompts_notice(&[], None, None, &[], STARTED),
        ] {
            assert!(
                notice.starts_with(&format!("{opening} Any cron job")),
                "{notice}"
            );
            assert!(!notice.contains("came due in that time"), "{notice}");
        }
    }

    fn wakeup(prompt: &str, due_unix_ms: u64) -> PendingWakeup {
        PendingWakeup {
            prompt: prompt.into(),
            reason: Some("Watch the deploy".into()),
            due_unix_ms,
        }
    }

    /// Claude Code drops a pending wakeup as it resumes, so the new session
    /// is handed the call that sets it again: its prompt and reason, and the
    /// time left. The cron job beside it, which Claude Code brings back, is
    /// named once, as one not to create again.
    #[test]
    fn a_dropped_wakeup_is_handed_over_with_its_prompt_and_the_time_left() {
        let job = AgentRuntimeScheduledPromptV1::new("e5a8992b", Some("41 * * * *".into()), true)
            .unwrap();
        let pending = wakeup(
            "Check the deploy, then \"report\"\nback",
            STARTED + 1_680_000,
        );
        let notice = scheduled_prompts_notice(
            std::slice::from_ref(&job),
            GAP,
            Some(&pending),
            &[],
            STARTED + 400,
        );
        assert_eq!(
            notice,
            "Dure restarted this conversation in a new session, as requested. The restart was \
            asked for at 2026-11-02T06:13:09Z and this session started at 2026-11-02T06:13:20Z, \
            11 seconds later: a cron job due in between may not have fired. These cron jobs \
            you had scheduled carried over: e5a8992b (41 * * * *, recurring). If one came due in \
            that time, check whether its work still needs doing. Do not create one again unless \
            CronList shows that it is missing. The wakeup you had set with \
            ScheduleWakeup did not carry over. It is due in 28 minutes, at 2026-11-02T06:41:20Z: \
            if you still need it, set it again with ScheduleWakeup {\"delaySeconds\":1680,\"prompt\":\"Check the deploy, then \\\"report\\\"\\nback\",\
            \"reason\":\"Watch the deploy\"}."
        );
        assert_eq!(notice.matches("e5a8992b").count(), 1);
        assert!(dure_app::agent_provider_launch_prompt_is_valid(&notice));
        assert!(!notice.chars().any(|c| c.is_control()), "{notice}");
    }

    /// A wakeup whose time passed while the restart ran is due now: it is
    /// set again with the shortest delay, so that it fires as it would have.
    #[test]
    fn a_dropped_wakeup_whose_time_passed_is_due_now() {
        let pending = wakeup("Check the deploy", STARTED);
        let notice = scheduled_prompts_notice(&[], GAP, Some(&pending), &[], STARTED + 1);
        assert!(
            notice.ends_with(
                " The wakeup you had set with ScheduleWakeup did not carry over. Its time, \
                2026-11-02T06:13:20Z, has passed, so it is due now: if you still need it, set it \
                again with the shortest delay with ScheduleWakeup {\"delaySeconds\":60,\"prompt\":\
                \"Check the deploy\",\"reason\":\"Watch the deploy\"}."
            ),
            "{notice}"
        );
        // Less than a minute left is set as the shortest delay too.
        let soon = scheduled_prompts_notice(&[], GAP, Some(&pending), &[], STARTED - 20_000);
        assert!(
            soon.contains(
                "It is due in 1 minute, at 2026-11-02T06:13:20Z: if you still need it, set it \
                again with ScheduleWakeup {\"delaySeconds\":60,"
            ),
            "{soon}"
        );
    }

    /// A prompt too long for a first prompt, or with a character no prompt
    /// can carry, is left to the session's own record of its call.
    #[test]
    fn a_wakeup_too_long_or_unsafe_to_quote_is_named_without_its_prompt() {
        for prompt in ["x".repeat(MAX_WAKEUP_CALL_BYTES), "Check\u{7f} it".into()] {
            let pending = wakeup(&prompt, STARTED + 120_000);
            let notice = scheduled_prompts_notice(&[], GAP, Some(&pending), &[], STARTED);
            assert!(
                notice.ends_with(
                    "It is due in 2 minutes, at 2026-11-02T06:15:20Z: if you still need it, set it \
                    again with ScheduleWakeup, delaySeconds 120, and the prompt and reason of the \
                    last one you set."
                ),
                "{notice}"
            );
            assert!(dure_app::agent_provider_launch_prompt_is_valid(&notice));
            assert!(!notice.contains("xxxx") && !notice.contains('\u{7f}'));
        }
    }

    /// The wakeup is read from the conversation's records; an unknown or
    /// unsafe conversation names none.
    #[test]
    fn the_records_name_the_wakeup_the_conversation_set() {
        let home = tempfile::tempdir().unwrap();
        let projects = home.path().join("projects");
        let mut lines = Vec::new();
        cron_job(&mut lines, STARTED, "17ab3c4d", "0 9 3 11 *");
        write_conversation(&projects, &lines);
        assert_eq!(wakeup_in_projects(&projects, CONVERSATION, STARTED), None);
        lines.push(
            json!({"type": "assistant", "timestamp": iso(STARTED + 1_000), "message": {
                "id": "message-wake", "role": "assistant", "content": [{
                    "type": "tool_use", "id": "tool-wake", "name": "ScheduleWakeup",
                    "input": {"delaySeconds": 900, "reason": "Watch the deploy",
                        "prompt": "Check the deploy"}}]}})
            .to_string(),
        );
        lines.push(
            json!({"type": "user", "timestamp": iso(STARTED + 1_010), "message": {"role": "user",
                "content": [{"type": "tool_result", "tool_use_id": "tool-wake", "content": "ok"}]},
                "toolUseResult": {"scheduledFor": STARTED + 901_000, "clampedDelaySeconds": 900,
                    "wasClamped": false, "endsTurnWhenAlone": false}})
            .to_string(),
        );
        write_conversation(&projects, &lines);
        assert_eq!(
            wakeup_in_projects(&projects, CONVERSATION, STARTED + 2_000),
            Some(wakeup("Check the deploy", STARTED + 901_000))
        );
        // It is not a cron job.
        assert_eq!(
            scheduled_prompts_in_projects(&projects, CONVERSATION, None)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(wakeup_in_projects(&projects, "other", STARTED), None);
        assert_eq!(
            wakeup_in_projects(&projects, "../-work-project/conversation-1", STARTED),
            None
        );
    }

    #[test]
    fn an_unknown_or_unsafe_conversation_names_nothing() {
        let home = tempfile::tempdir().unwrap();
        let projects = home.path().join("projects");
        let mut lines = Vec::new();
        background_shell(&mut lines, STARTED, 1, "Running");
        write_conversation(&projects, &lines);

        assert_eq!(background_work_in_projects(&projects, "other", None), None);
        assert_eq!(
            background_work_in_projects(&projects, "../-work-project/conversation-1", None),
            None
        );
        assert_eq!(
            background_work_in_projects(&home.path().join("absent"), CONVERSATION, None),
            None
        );
    }
}
