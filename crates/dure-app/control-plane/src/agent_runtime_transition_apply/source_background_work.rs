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
//! asked to wait for them reads the records too, for the prompts the Host
//! doesn't report.

use std::path::Path;

use dure_app::{AgentInteractionBindingV1, AgentRuntimeScheduledPromptV1, AgentRuntimeSelectionV1};
use dure_provider_profile::background_work::{
    BackgroundWorkList, ScheduledPrompt, read_claude_background_work, read_claude_scheduled_prompts,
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
    /// Whether the scheduled prompts are all that keeps the source busy, when
    /// its Host says so; the records cannot prove that nothing else runs.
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

/// Refuses a restart that waits for the prompts its conversation scheduled
/// to run later, when the records of the account it runs on name any still
/// pending: Claude Code brings them back as it resumes the conversation, and
/// its Host reports plain waiting until a turn ends. The refusal names those
/// prompts as the source's only work, from that same read, earlier processes'
/// too. Records that can't be read hold nothing, as for an idle hibernation.
pub(super) async fn refuse_pending_scheduled_prompts(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    conversation: Option<&str>,
) -> Result<(), crate::BackendDispatchError> {
    let Some(conversation) = conversation.map(str::to_owned) else {
        return Ok(());
    };
    let mut scheduled = read_records(state, source, move |projects| {
        pending_prompts_in_projects(projects, &conversation, None)
    })
    .await
    .unwrap_or_default();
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
    if scheduled.is_empty() {
        return Ok(());
    }
    scheduled.truncate(MAX_REFUSAL_BACKGROUND_ITEMS);
    Err(source_busy(
        AgentBusyReason::BackgroundWork,
        Some(&SourceBackgroundWork {
            running: BackgroundWorkList::default(),
            scheduled,
            scheduled_only: Some(true),
        }),
    ))
}

/// The one prompt a restarted Terminal conversation starts with when its
/// provider held scheduled prompts. Claude Code 2.1.337 brings cron jobs back
/// as it resumes, with the same ids, and loses a pending wakeup. So this says
/// which carried over, and has the agent check before it creates one again,
/// which would run it twice. Fixed text around ids and schedules.
pub(super) fn scheduled_prompts_notice(prompts: &[AgentRuntimeScheduledPromptV1]) -> String {
    let named = prompts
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
        .join("; ");
    let carried_over = if named.is_empty() {
        "Any cron job you had scheduled carried over.".to_owned()
    } else {
        format!("These cron jobs you had scheduled carried over: {named}.")
    };
    format!(
        "Dure restarted this conversation in a new session, as requested. {carried_over} Do not \
        create one again unless CronList shows that it is missing. A pending ScheduleWakeup does not \
        carry over: set it again if you still need it."
    )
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
pub(crate) async fn refuse_busy_structured_source(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    binding: &AgentInteractionBindingV1,
) -> Result<(), crate::BackendDispatchError> {
    let Some(reason) = structured_source_busy_reason(state, source, binding).await else {
        return Ok(());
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

/// What a live Chat source's provider reports keeping it busy, when its
/// host can say: admission refuses on it, and a stop that found the source
/// busy names it (#2662).
pub(crate) async fn structured_source_busy_reason(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    binding: &AgentInteractionBindingV1,
) -> Option<AgentBusyReason> {
    state
        .structured_runtimes
        .resolve(&source.provider_id)?
        .source_activity(binding)
        .await
        .ok()
        .flatten()?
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

/// Runs `read` on the Claude records of the account this session runs on;
/// another account's copy of the conversation is not this process's work.
async fn read_records<T: Send + 'static>(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    read: impl FnOnce(&Path) -> Option<T> + Send + 'static,
) -> Option<T> {
    if source.provider_id.as_str() != "claude" {
        return None;
    }
    let resolved = state
        .credential_profiles
        .resolve(&source.provider_id, &source.execution_profile)
        .await
        .ok()?;
    let home = provider_state_directory(&source.provider_id, resolved.as_ref())?;
    tokio::task::spawn_blocking(move || read(&home.join("projects")))
        .await
        .ok()
        .flatten()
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

#[cfg(test)]
mod tests {
    use super::*;
    use dure_provider_profile::background_work::{BackgroundWorkCounts, BackgroundWorkKind};
    use serde_json::json;

    const CONVERSATION: &str = "conversation-1";
    const STARTED: u64 = 1_793_600_000_000; // 2026-11-02T06:13:20Z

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
        let advice = " Do not create one again unless CronList shows that it is missing. A \
            pending ScheduleWakeup does not carry over: set it again if you still need it.";
        let opening = "Dure restarted this conversation in a new session, as requested. ";
        assert_eq!(
            scheduled_prompts_notice(&[
                AgentRuntimeScheduledPromptV1::new("e5a8992b", Some("41 * * * *".into()), true)
                    .unwrap(),
                AgentRuntimeScheduledPromptV1::new("17ab3c4d", None, false).unwrap(),
            ]),
            format!(
                "{opening}These cron jobs you had scheduled carried over: e5a8992b (41 * * * *, \
                recurring); 17ab3c4d (once).{advice}"
            )
        );
        let unnamed = scheduled_prompts_notice(&[]);
        assert_eq!(
            unnamed,
            format!("{opening}Any cron job you had scheduled carried over.{advice}")
        );
        assert!(dure_app::agent_provider_launch_prompt_is_valid(&unnamed));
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
