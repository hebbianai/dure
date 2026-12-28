//! Only a retained timed launch can vouch for its agent. The CLI echoes
//! this revision at normal Dispatch stop authorization under the agent lock.
use super::*;
use crate::agent_conversation_outcome::ConversationOutcome;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use dure_app::{
    AgentRuntimeBindingAuthorityV1, AgentSpawnJournalStore, AgentSpawnWorktreePolicyV1,
    AgentTimelineCursorV1, DomainStore, ScheduleLaunchStateV1,
};

pub(super) async fn inspect(
    state: &ServiceState,
    run: &ScheduleOccurrenceRecordV2,
) -> Option<Value> {
    if run.agent_id.is_some() || !matches!(run.trigger, ScheduleTriggerV1::Scheduled { .. }) {
        return None;
    }
    let operation = OperationIdV1::new(run.operation_id.clone()?).ok()?;
    let spawn = state.store.agent_spawn_receipt(&operation).await.ok()??;
    let id = &spawn.plan.agent_id;
    let _guard = state.agent_operations.try_acquire(id)?;
    let name = name(state, &spawn).await?;
    let mut fact = json!({"agentId":id,"name":name});
    match check(state, run, &spawn, &name).await {
        Ok((revision, _)) => fact["revision"] = json!(revision),
        Err(reason) => fact["reason"] = json!(reason),
    }
    Some(fact)
}

async fn name(state: &ServiceState, spawn: &AgentSpawnJournalReceiptV1) -> Option<String> {
    let ids = std::slice::from_ref(&spawn.plan.agent_id);
    let (_, given) = state.store.given_agent_names(ids).await.ok()?.pop()?;
    Some(given.unwrap_or_else(|| spawn.plan.request.agent_name.clone()))
}

pub(crate) async fn confirm(
    state: &ServiceState,
    operation: &OperationIdV1,
    revision: &str,
) -> Option<AgentTimelineCursorV1> {
    let store = &state.store;
    let spawn = store.agent_spawn_receipt(operation).await.ok()??;
    let key = &spawn.plan.request.idempotency_key;
    let (run, _) = store.schedule_occurrence(key).await.ok()??;
    let schedule = store.schedule(&run.schedule_id).await.ok()??;
    schedule.target.run_template()?;
    let name = name(state, &spawn).await?;
    let (current, cursor) = check(state, &run, &spawn, &name).await.ok()?;
    (current == revision).then_some(cursor)
}

fn unreadable<E>(_: E) -> &'static str {
    "unreadable"
}

async fn check(
    state: &ServiceState,
    run: &ScheduleOccurrenceRecordV2,
    spawn: &AgentSpawnJournalReceiptV1,
    name: &str,
) -> Result<(String, AgentTimelineCursorV1), &'static str> {
    if run.launch_state != ScheduleLaunchStateV1::Started
        || run.operation_id.as_deref() != Some(spawn.operation_id.as_str())
        || spawn.plan.request.idempotency_key != run.idempotency_key
        || spawn.state != AgentSpawnJournalStateV1::Succeeded
    {
        return Err("unreadable");
    }
    let id = &spawn.plan.agent_id;
    let store = &state.store;
    let observed = read_locked(state, id).await.map_err(unreadable)?;
    if observed.is_removed() {
        return Err("removed");
    }
    let rest = observed.resting_since_ms();
    let (selection, authority) = match &observed {
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => (selection.as_ref(), authority.as_ref()),
        AgentRuntimeObservedV1::Transitioning { transition, .. } if rest.is_some() => (
            &transition.intent.source,
            &transition.intent.source_authority,
        ),
        _ => return Err("unreadable"),
    };
    // A terminal's pending draft says nothing about already submitted input.
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = authority else {
        return Err("history");
    };
    let original = agent_spawn_apply::structured_binding(spawn).map_err(|_| "history")?;
    let page = conversation::read(state, binding)
        .await
        .map_err(unreadable)?;
    if selection.revision != 1
        || original.interaction_session_id != binding.interaction_session_id
        || !page.binding.history_complete
    {
        return Err("history");
    }
    if store
        .schedule_has_input(binding, &spawn.operation_id)
        .await
        .map_err(unreadable)?
    {
        return Err("input");
    }
    let activity = ConversationOutcome::read(&page, &state.agent_conversation_runtimes).activity;
    let asking = !page.pending_requests.is_empty();
    if rest.is_none() {
        let runtimes = &state.structured_runtimes;
        let provider = runtimes.resolve(&binding.provider_id).ok_or("unreadable")?;
        let live = provider
            .source_activity(binding)
            .await
            .map_err(unreadable)?;
        if provider.reports_background_work()
            && live.as_ref().and_then(|a| a.background_work).is_none()
        {
            return Err("unreadable");
        }
        if live.is_some_and(|a| {
            a.background_work == Some(true) || a.input_pending || (a.working && !asking)
        }) {
            return Err("working");
        }
    }
    if (!activity.quiescent && !asking && activity.person_wait.is_none())
        || crate::agent_recovery::holds_turn(state, id)
            .await
            .map_err(unreadable)?
    {
        return Err("working");
    }
    if crate::agent_runtime_stake::manages(state, id)
        .await
        .map_err(unreadable)?
        > 0
    {
        return Err("manager");
    }
    if let AgentSpawnWorktreePolicyV1::Dedicated { branch, .. } = &spawn.plan.request.worktree {
        let workspace = store
            .workspace(&spawn.plan.workspace_id)
            .await
            .map_err(unreadable)?;
        let workspace = workspace.ok_or("unreadable")?;
        let path = std::path::PathBuf::from(workspace.root_path);
        let branch = branch.clone();
        let safe = tokio::task::spawn_blocking(move || {
            // The schedule sweeper may already have reclaimed a sleeping agent's checkout.
            (rest.is_some() && matches!(path.try_exists(), Ok(false)))
                || dure_git_checkout::git_checkout_is_disposable(&path, &branch).unwrap_or(false)
        })
        .await
        .unwrap_or(false);
        if !safe {
            return Err("worktree");
        }
    }
    let facts = (
        run,
        selection,
        &page.binding,
        &page.final_cursor,
        rest,
        name,
    );
    let snapshot = serde_json::to_vec(&facts).map_err(unreadable)?;
    Ok((format!("{:x}", Sha256::digest(snapshot)), page.final_cursor))
}
