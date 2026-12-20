//! A schedule-started agent on the chat runtime has no Host clock and no
//! terminal state. Its committed conversation timeline is the activity
//! authority instead: a running or queued turn or an open question keeps it
//! awake, and idle time is measured from the newest committed fact, so a
//! backend restart does not reset it. A stop goes through the fenced
//! hibernation that preserves active work; only a Chat that is not busy and
//! whose folder is gone, so that nothing could wake it, is stopped for good.
use dure_app::{
    AgentIdV1, AgentInteractionBindingV1, AgentRuntimeBindingAuthorityV1, AgentTimelinePageV1,
};

use super::*;
use crate::agent_conversation_outcome::{ConversationActivity, read_tail};
use crate::agent_runtime_transition_apply::deferred::idle::{
    conversation_position, lock_stable_source,
};
use crate::agent_runtime_transition_apply::deferred::{HibernateBodyV1, hibernate};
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

/// Hibernate a chat-runtime agent whose conversation has been quiescent for
/// `idle_after`. The attempt is bound to the exact source, conversation
/// position and idle interval, so a lost response never authorizes a second
/// stop, and a refused stop is retried once per interval like a native one.
pub(crate) async fn hibernate_if_idle(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    idle_after: Duration,
) -> Result<(), String> {
    let (selection, binding, page) = {
        let (_guard, selection, authority) = lock_stable_source(state, agent_id).await?;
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
        return Ok(());
    }
    if binding.provider_conversation_ref.is_none() {
        return Err("agent_runtime_provider_conversation_unavailable".into());
    }
    let now = now_ms().map_err(|_| "runtime_idle_clock_unavailable".to_owned())?;
    let Some(attempt) = idle_attempt(
        &selection,
        &binding,
        &page,
        idle_after,
        now.saturating_sub(activity.last_activity_ms.max(selection.updated_at_ms)),
    ) else {
        return Ok(());
    };
    // A refusal that repeats is asked again less often (#2554).
    let position = conversation_position(&page);
    if !state
        .runtime_idle
        .scheduled_try_due(agent_id, &position, now)
    {
        return Ok(());
    }
    if let Some(conversation) = binding.provider_conversation_ref.as_deref()
        && let Some(prompts) = pending_scheduled_prompts(state, &selection, conversation).await
        && !prompts.is_empty()
    {
        let work = digest(prompts.iter().map(|prompt| prompt.id.as_str()));
        state.runtime_idle.record_scheduled_refusal(
            agent_id,
            SCHEDULED_PROMPTS_REASON,
            work,
            position,
            &binding.runtime.runtime_generation,
            now,
        );
        return Ok(());
    }
    // A Chat whose folder is gone can't start there again: it stops for good
    // rather than sleep to be woken, and its next message says why (#2639).
    // This stop takes running work along, so a busy one goes on to the
    // hibernation, which refuses it and records why.
    if matches!(
        crate::agent_runtime_transition_apply::runtime_workspace(state, &selection).await,
        Err(crate::agent_runtime_transition_apply::RuntimeWorkspaceError::FolderRemoved(_))
    ) && refuse_busy_structured_source(state, &selection, &binding)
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
        .map(|_| ())
        .map_err(|error| error.code);
    }
    // The structured stop refuses a source that became busy after this read.
    match hibernate(
        state,
        &attempt,
        HibernateBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            expected_source_revision: selection.revision,
            wake_after_stop: false,
            scheduled_work_holds: false,
            expected_idle: None,
        },
    )
    .await
    {
        Ok(_) => {
            state.runtime_idle.clear_scheduled_refusal(agent_id);
            Ok(())
        }
        Err(error) => {
            // The refusal's own reason, or the error itself; of what it names,
            // only a digest is kept, since a label can hold a command line.
            let details = error.details.as_ref();
            let reason = details
                .and_then(|details| details.get("reasonCode"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or(error.code.as_str())
                .to_owned();
            let work = details
                .and_then(|details| details.get("backgroundWork"))
                .map(|work| digest([work.to_string().as_str()]))
                .unwrap_or_default();
            state.runtime_idle.record_scheduled_refusal(
                agent_id,
                &reason,
                work,
                position,
                &binding.runtime.runtime_generation,
                now,
            );
            Err(error.code)
        }
    }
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
    let interval = elapsed_ms / after_ms;
    if interval < 1 {
        return None;
    }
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
