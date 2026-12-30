//! An agent on the chat runtime has no Host clock and no terminal state. Its
//! committed conversation timeline is the activity authority instead: a running
//! or queued turn or an open question keeps it awake, and idle time is measured
//! from the newest committed fact, so neither a backend restart nor an update's
//! own move of the Chat resets it. A stop goes through the fenced hibernation
//! that preserves active work; only a schedule's Chat that is not busy and whose folder is gone, so that nothing
//! could wake it, is stopped for good.
use dure_app::{
    AgentIdV1, AgentInteractionBindingV1, AgentRuntimeBindingAuthorityV1, AgentTimelinePageV1,
};

use super::*;
use crate::agent_conversation_outcome::{ConversationActivity, ConversationAttention, read_tail};
use crate::agent_runtime_transition_apply::deferred::HibernateBodyV1;
use crate::agent_runtime_transition_apply::deferred::idle::{
    FOLDER_GONE, IdleRule, Look, ScheduledRefusalObservation, WAITS_FOR_ANSWER, attempt_interval,
    conversation_position, lock_restable_source, refuse_what_recovery_continues, rest_with_repeat,
    retained_reason_of,
};
use crate::agent_runtime_transition_apply::source_background_work::{
    pending_scheduled_prompts, refuse_busy_structured_source,
};

/// The idle reason of a Chat whose conversation scheduled prompts for itself
/// that are still pending (#2576). Asleep, it would miss them; a recurring
/// one never ends on its own.
pub(crate) const SCHEDULED_PROMPTS_REASON: &str = "agent_scheduled_prompts";

/// The conversation's newest row and its activity facts, which are all a
/// schedule needs.
pub(crate) async fn read(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Result<AgentTimelinePageV1, &'static str> {
    read_tail(&state.store, binding, 1)
        .await
        .map_err(|_| "schedule_runtime_unavailable")?
        .ok_or("schedule_runtime_conversation_changed")
}

/// Holds a chat-runtime agent to `rule`: it hibernates once its conversation
/// has been quiescent for as long as that says. The attempt is bound to the
/// exact source, conversation position and idle interval, so a lost response
/// never authorizes a second stop, and a refused stop is retried once per
/// interval like a native one ([`attempt_interval`]).
pub(crate) async fn look(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    rule: IdleRule,
) -> Result<Look, String> {
    let (selection, binding, page) = {
        let (_guard, selection, authority) = lock_restable_source(state, agent_id).await?;
        let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = *authority else {
            return Err("runtime_idle_source_unsupported".into());
        };
        let page = read(state, &binding).await.map_err(str::to_owned)?;
        (selection, binding, page)
    };
    let activity = ConversationActivity::from_page(&page);
    if !activity.quiescent {
        // Working again: whatever kept it from sleeping no longer holds.
        state.runtime_idle.clear_scheduled_refusal(agent_id);
        return Ok(match activity.attention {
            ConversationAttention::ApprovalRequired | ConversationAttention::InputRequired => {
                Look::Held(None, WAITS_FOR_ANSWER.into())
            }
            ConversationAttention::None | ConversationAttention::Error => Look::Active,
        });
    }
    if binding.provider_conversation_ref.is_none() {
        return Err("agent_runtime_provider_conversation_unavailable".into());
    }
    let now = now_ms().map_err(|_| "runtime_idle_clock_unavailable".to_owned())?;
    let used_at_ms = last_used_ms(state, &selection, &binding, &page, &activity).await;
    let idle_ms = now.saturating_sub(used_at_ms);
    let idle = Duration::from_millis(u64::try_from(idle_ms).unwrap_or_default());
    let Some(attempt) = idle_attempt(&selection, &binding, &page, rule.after, idle_ms) else {
        return Ok(Look::Idle(idle));
    };
    let held = |reason: &str| Ok(Look::Held(Some(idle), reason.to_owned()));
    if !rule.scheduled {
        if activity.attention == ConversationAttention::Error
            && let Err(reason) = refuse_what_recovery_continues(state, agent_id).await
        {
            return held(&reason);
        }
        // Only a host that counts the work a turn left can say that none runs.
        if matches!(
            refuse_busy_structured_source(state, &selection, &binding).await,
            Ok(false)
        ) {
            // Not attached yet, as while the backend starts, or it can't be asked.
            let attached = state.structured_runtimes.source_activity(&binding).await;
            return held(if attached.is_some() {
                "runtime_idle_source_unsupported"
            } else {
                "runtime_idle_source_unavailable"
            });
        }
    }
    // A refusal that repeats is asked again less often (#2554).
    let position = conversation_position(&page);
    if !state.runtime_idle.scheduled_try_due(
        agent_id,
        &position,
        &binding.runtime.runtime_generation,
        now,
    ) {
        return held(
            &state
                .runtime_idle
                .last_refusal(agent_id)
                .unwrap_or_default(),
        );
    }
    if let Some(conversation) = binding.provider_conversation_ref.as_deref()
        && let Some(prompts) = pending_scheduled_prompts(state, &selection, conversation).await
        && !prompts.is_empty()
    {
        let work = digest(prompts.iter().map(|prompt| prompt.id.as_str()));
        state.runtime_idle.record_scheduled_refusal(
            agent_id,
            ScheduledRefusalObservation {
                reason_code: SCHEDULED_PROMPTS_REASON,
                stored_retained_reason: None,
                work,
                position,
                runtime_generation: &binding.runtime.runtime_generation,
            },
            now,
        );
        return held(SCHEDULED_PROMPTS_REASON);
    }
    // A Chat whose folder is gone can't start there again: a schedule's stops
    // for good rather than sleep to be woken, and its next message says why
    // (#2639). One that a person started stays as it is. This stop takes
    // running work along, so a busy one goes on to the hibernation, which
    // refuses it and records why.
    let folder_gone = matches!(
        crate::agent_runtime_transition_apply::runtime_workspace(state, &selection).await,
        Err(crate::agent_runtime_transition_apply::RuntimeWorkspaceError::FolderRemoved(_))
    );
    if folder_gone && !rule.scheduled {
        return held(FOLDER_GONE);
    }
    if folder_gone
        && refuse_busy_structured_source(state, &selection, &binding)
            .await
            .is_ok()
    {
        state.runtime_idle.clear_scheduled_refusal(agent_id);
        return crate::agent_runtime_close_apply::apply(
            state,
            &format!("{attempt}-folder-gone"),
            crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                schema_version: dure_app::AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
                agent_id: agent_id.clone(),
            },
        )
        .await
        .map(|_| Look::Rests(idle))
        .map_err(|error| error.code);
    }
    let prior_retained_reason = state.runtime_idle.scheduled_retained_reason(
        agent_id,
        &position,
        &binding.runtime.runtime_generation,
    );
    // The structured stop refuses a source that became busy after this read.
    match rest_with_repeat(
        state,
        &attempt,
        HibernateBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            expected_source_revision: selection.revision,
            wake_after_stop: false,
            scheduled_work_holds: false,
            stop_background_work: false,
            stop_processes: Vec::new(),
            ended_conversation: None,
            expected_idle: None,
        },
        prior_retained_reason.as_deref(),
    )
    .await
    {
        Ok(_) => {
            state.runtime_idle.clear_scheduled_refusal(agent_id);
            Ok(Look::Rests(idle))
        }
        Err(error) => {
            // The refusal's own reason, or the error itself; of what it names,
            // only a digest is kept, since a label can hold a command line.
            let reason = crate::agent_runtime_transition_apply::refusal_reason(&error);
            let work = error
                .details
                .as_ref()
                .and_then(|details| details.get("backgroundWork"))
                .map(|work| digest([work.to_string().as_str()]))
                .unwrap_or_default();
            state.runtime_idle.record_scheduled_refusal(
                agent_id,
                ScheduledRefusalObservation {
                    reason_code: reason,
                    stored_retained_reason: retained_reason_of(&error),
                    work,
                    position,
                    runtime_generation: &binding.runtime.runtime_generation,
                },
                now,
            );
            held(reason)
        }
    }
}

/// When the Chat was last used. A start counts as use, except the restart an
/// update makes by itself (`chat_host_move`): that writes no row, so the
/// conversation's newest one still says when. The start is read for the exact
/// runtime selected now, so any later start counts again.
async fn last_used_ms(
    state: &ServiceState,
    selection: &dure_app::AgentRuntimeSelectionV1,
    binding: &AgentInteractionBindingV1,
    page: &AgentTimelinePageV1,
    activity: &ConversationActivity,
) -> i64 {
    let since_start = activity.last_activity_ms.max(selection.updated_at_ms);
    let authority = AgentRuntimeBindingAuthorityV1::StructuredProtocol {
        binding: binding.clone(),
    };
    if !moved_by_update(state, &selection.agent_id, &authority).await {
        return since_start;
    }
    page.rows
        .iter()
        .map(|row| row.item.created_at_ms)
        .chain(page.latest_failure.iter().map(|one| one.created_at_ms))
        .max()
        .unwrap_or(since_start)
}

pub(super) async fn moved_by_update(
    state: &ServiceState,
    agent: &AgentIdV1,
    authority: &AgentRuntimeBindingAuthorityV1,
) -> bool {
    matches!(
        state.store.agent_last_start(agent, &authority.runtime_ref()).await,
        Ok(Some(start)) if start.cause == AgentStartCauseV1::Update
    )
}

/// A short digest of `parts`, to tell one refusal's work from another's
/// without keeping it.
fn digest<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part.as_bytes());
    }
    format!("{:x}", digest.finalize())[..16].to_owned()
}

fn idle_attempt(
    selection: &dure_app::AgentRuntimeSelectionV1,
    binding: &AgentInteractionBindingV1,
    page: &AgentTimelinePageV1,
    idle_after: Duration,
    elapsed_ms: i64,
) -> Option<String> {
    let after_ms = i64::try_from(idle_after.as_millis())
        .ok()
        .filter(|ms| *ms > 0)?;
    let elapsed = Duration::from_millis(u64::try_from(elapsed_ms).unwrap_or_default());
    let interval = attempt_interval(idle_after, elapsed)?;
    let mut digest = Sha256::new();
    for field in [
        b"dure-schedule-conversation-idle/v1".as_slice(),
        selection.agent_id.as_str().as_bytes(),
        &selection.revision.to_be_bytes(),
        binding.interaction_session_id.as_str().as_bytes(),
        binding.runtime.runtime_generation.as_bytes(),
        page.final_cursor.epoch.as_str().as_bytes(),
        &page.final_cursor.sequence.to_be_bytes(),
        &after_ms.to_be_bytes(),
        &interval.to_be_bytes(),
    ] {
        digest.update((field.len() as u64).to_be_bytes());
        digest.update(field);
    }
    Some(format!(
        "schedule-conversation-idle-{:x}",
        digest.finalize()
    ))
}
