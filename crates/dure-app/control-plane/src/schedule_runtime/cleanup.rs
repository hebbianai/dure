//! Only a retained timed launch can vouch for its agent. The CLI echoes
//! this revision at normal Dispatch stop authorization under the agent lock.
use super::*;
use crate::agent_conversation_outcome::ConversationOutcome;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use crate::agent_runtime_transition_apply::source_background_work::{
    pending_scheduled_prompts, work_records_readable,
};
use crate::phone_hub::personal_ops;
use dure_app::{
    AgentGoalStatusV1, AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1,
    AgentRuntimeTransitionStore, AgentSpawnJournalStore, AgentSpawnWorktreePolicyV1,
    AgentTimelineCursorV1, AgentTimelineStore, DomainStore, ScheduleLaunchStateV1,
    WorkflowSessionGenerationV1,
};

pub(super) const TIMEOUT: Duration = Duration::from_secs(8);

pub(crate) fn terminal_busy(host: &crate::hmux_session_inspection::HmuxSessionInspection) -> bool {
    host.program_prevents_stop()
        || host.is_agent_working()
        || host.has_background_work()
        || host.controller_input_pending == Some(true)
}

pub(super) async fn inspect(
    state: &ServiceState,
    run: &ScheduleOccurrenceRecordV2,
) -> Option<Value> {
    if run.agent_id.is_some() {
        return None;
    }
    let operation = OperationIdV1::new(run.operation_id.clone()?).ok()?;
    let spawn = state.store.agent_spawn_receipt(&operation).await.ok()??;
    let id = &spawn.plan.agent_id;
    let name = name(state, &spawn).await?;
    let mut fact = json!({"agentId":id,"name":name});
    let result = match state.agent_operations.try_acquire(id) {
        Some(_guard) => check(state, run, &spawn, &name).await,
        None => Err("busy"),
    };
    match result {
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

/// The outer option confirms the exact observation. Only Chat also needs
/// a cursor for the input check inside the close transaction.
pub(crate) async fn confirm(
    state: &ServiceState,
    operation: &OperationIdV1,
    revision: &str,
) -> Option<Option<AgentTimelineCursorV1>> {
    // Confirmation holds the manager lock. Give it the same budget as preview.
    tokio::time::timeout(TIMEOUT, async {
        let store = &state.store;
        let spawn = store.agent_spawn_receipt(operation).await.ok()??;
        let key = &spawn.plan.request.idempotency_key;
        let (run, _) = store.schedule_occurrence(key).await.ok()??;
        let name = name(state, &spawn).await?;
        let (current, cursor) = check(state, &run, &spawn, &name).await.ok()?;
        (current == revision).then_some(cursor)
    })
    .await
    .ok()?
}

fn unreadable<E>(_: E) -> &'static str {
    "unreadable"
}

async fn check(
    state: &ServiceState,
    run: &ScheduleOccurrenceRecordV2,
    spawn: &AgentSpawnJournalReceiptV1,
    name: &str,
) -> Result<(String, Option<AgentTimelineCursorV1>), &'static str> {
    if !matches!(run.trigger, ScheduleTriggerV1::Scheduled { .. }) {
        return Err("manual");
    }
    if run.agent_id.is_some()
        || run.launch_state != ScheduleLaunchStateV1::Started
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
    if name != spawn.plan.request.agent_name {
        return Err("renamed");
    }
    if run.run.as_ref().is_some_and(|r| r.blocked_by.is_some()) {
        return Err("decision");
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
    let terminal = matches!(authority, AgentRuntimeBindingAuthorityV1::NativeCli { .. });
    check_work(state, spawn, terminal).await?;
    if store.agent_kept_awake(id).await.map_err(unreadable)? {
        return Err("awake");
    }
    if selection.revision != 1 {
        check_update(state, spawn, selection, authority).await?;
    }
    let stake = crate::agent_runtime_stake::read(state, id)
        .await
        .map_err(unreadable)?;
    if stake.manages > 0 {
        return Err("manager");
    }
    if matches!(
        stake.goal,
        Some(AgentGoalStatusV1::Active | AgentGoalStatusV1::Paused)
    ) {
        return Err("goal");
    }
    if stake.unread_messages > 0 {
        return Err(if terminal { "input" } else { "messages" });
    }
    let facts = (run, selection, rest, name);
    let (snapshot, cursor) = match authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            // The Host cannot prove past typing. Keep prune's idle terminal
            // rule only until a report arrives, and never wake a sleeper.
            if rest.is_some() || run.run.as_ref().is_some_and(|r| r.completed) {
                return Err("history");
            }
            let host = crate::agent_final_response::inspect_terminal(state, selection, authority)
                .await
                .map_err(unreadable)?
                .ok_or("unreadable")?;
            let runtime = host.agent_runtime_state.as_ref().ok_or("unreadable")?;
            if runtime.last_turn_by_person || host.turn_completed_count().ok_or("unreadable")? > 1 {
                return Err("input");
            }
            if terminal_busy(&host) {
                return Err("working");
            }
            // Stop preview can fill in the conversation without changing the session.
            let session = WorkflowSessionGenerationV1::from_checkpoint_authority(
                authority,
                &selection.provider_id,
            );
            if store
                .terminal_has_inbox_input(&session)
                .await
                .map_err(unreadable)?
            {
                return Err("input");
            }
            (
                serde_json::to_vec(&(facts, session, runtime.revision(), &host.output_seq)),
                None,
            )
        }
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            let page = check_chat(state, spawn, binding, selection, rest.is_some()).await?;
            // Chat has no terminal Dispatch report. Its timeline records completion.
            if rest.is_some()
                && !matches!(
                    run.progress,
                    Some(dure_app::ScheduleProgressV1::Blocked { .. })
                )
                && !run.run.as_ref().is_some_and(|r| r.completed)
                && store
                    .latest_agent_turn_completed(&binding.interaction_session_id)
                    .await
                    .map_err(unreadable)?
                    .is_none()
            {
                return Err("asleep");
            }
            (
                serde_json::to_vec(&(facts, &page.binding, &page.final_cursor)),
                Some(page.final_cursor),
            )
        }
    };
    let snapshot = snapshot.map_err(unreadable)?;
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
    Ok((format!("{:x}", Sha256::digest(snapshot)), cursor))
}

async fn check_work(
    state: &ServiceState,
    spawn: &AgentSpawnJournalReceiptV1,
    terminal: bool,
) -> Result<(), &'static str> {
    let Some(workspace) = personal_ops::existing(state).await.map_err(unreadable)? else {
        return Ok(());
    };
    let home = personal_ops::home_of(state).map_err(unreadable)?;
    let agent = dure_team::id::AgentRef::new(spawn.plan.agent_id.as_str()).map_err(unreadable)?;
    let questions = workspace
        .open_questions(&home, &agent)
        .await
        .map_err(unreadable)?;
    if questions.is_some_and(|(_, open)| !open.is_empty()) {
        return Err("decision");
    }
    if terminal {
        let first = crate::agent_start::note_client_id(spawn).map_err(unreadable)?;
        if workspace
            .has_followup(&home, &agent, &first, spawn.created_at_ms)
            .await
            .map_err(unreadable)?
        {
            return Err("input");
        }
    }
    Ok(())
}

/// Only the last start cause is retained. At revision two it can account
/// for the entire move from the original Chat to the current runtime.
async fn check_update(
    state: &ServiceState,
    spawn: &AgentSpawnJournalReceiptV1,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentRuntimeBindingAuthorityV1,
) -> Result<(), &'static str> {
    if selection.revision != 2
        || !matches!(
            authority,
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }
        )
        || !conversation::moved_by_update(state, &selection.agent_id, authority).await
    {
        return Err("history");
    }
    let operation = selection
        .selected_by_operation_id
        .as_ref()
        .ok_or("history")?;
    let change = state
        .store
        .agent_runtime_transition(operation)
        .await
        .map_err(unreadable)?
        .ok_or("history")?;
    let original = agent_spawn_apply::structured_binding(spawn).map_err(|_| "history")?;
    match &change.intent.source_authority {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding }
            if original.same_runtime_authority(binding) =>
        {
            Ok(())
        }
        _ => Err("history"),
    }
}

async fn check_chat(
    state: &ServiceState,
    spawn: &AgentSpawnJournalReceiptV1,
    binding: &dure_app::AgentInteractionBindingV1,
    selection: &AgentRuntimeSelectionV1,
    resting: bool,
) -> Result<dure_app::AgentTimelinePageV1, &'static str> {
    let original = agent_spawn_apply::structured_binding(spawn).map_err(|_| "history")?;
    let page = conversation::read(state, binding)
        .await
        .map_err(unreadable)?;
    if original.interaction_session_id != binding.interaction_session_id
        || !page.binding.history_complete
    {
        return Err("history");
    }
    if crate::agent_recovery::holds_turn(state, &spawn.plan.agent_id)
        .await
        .map_err(unreadable)?
    {
        return Err("working");
    }
    if state
        .store
        .schedule_has_input(binding, &spawn.operation_id)
        .await
        .map_err(unreadable)?
    {
        return Err("input");
    }
    if let Some(conversation) = binding.provider_conversation_ref.as_deref() {
        if !work_records_readable(state, selection, conversation).await {
            return Err("unreadable");
        }
        if pending_scheduled_prompts(state, selection, conversation)
            .await
            .is_some_and(|jobs| !jobs.is_empty())
        {
            return Err("working");
        }
    }
    let activity = ConversationOutcome::read(&page, &state.agent_conversation_runtimes).activity;
    let asking = !page.pending_requests.is_empty();
    if !resting {
        let runtimes = &state.structured_runtimes;
        let provider = runtimes.resolve(&binding.provider_id).ok_or("unreadable")?;
        let reports_work = provider.reports_background_work();
        // Like source_work, let the Host finish even if our deadline expires.
        let binding = binding.clone();
        let live = tokio::spawn(async move { provider.source_activity(&binding).await })
            .await
            .map_err(unreadable)?
            .map_err(unreadable)?;
        if reports_work && live.as_ref().and_then(|a| a.background_work).is_none() {
            return Err("unreadable");
        }
        if live.is_some_and(|a| {
            a.background_work == Some(true) || a.input_pending || (a.working && !asking)
        }) {
            return Err("working");
        }
    }
    if !activity.quiescent && !asking && activity.person_wait.is_none() {
        return Err("working");
    }
    Ok(page)
}
