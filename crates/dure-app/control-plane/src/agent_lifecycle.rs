//! Per-Agent lifecycle (`agent_lifecycle.v1`) and automatic backend cleanup
//! for merged, idle ephemeral Agents.
//!
//! Persistent Agents (the default) remain registered until a person removes
//! them. Ephemeral Agents (`dure run --ephemeral`, or `dure runs lifecycle
//! <agent> ephemeral`) are swept automatically by the mutation-authority
//! backend after:
//! 1. The Agent's Runs list at least one pull request and **every** listed
//!    pull request has merged.
//! 2. The Agent's configured grace period after the latest merge (default 30
//!    minutes) has elapsed.
//! 3. The Agent has no active goal, no unread messages, and no active managed
//!    children.
//! 4. The Agent's runtime is stopped or demonstrably settled/idle (fail-closed
//!    on working, pending input/approval, error, or unobservable runtimes).
//!
//! Removal goes through [`crate::agent_runtime_remove_apply::apply`], which
//! preserves workspaces, worktrees, branches, and conversation history.

use std::sync::Arc;
use std::time::Duration;

use dure_app::{
    AGENT_LIFECYCLE_SCHEMA_VERSION_V1, AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1, AgentGoalStatusV1,
    AgentGoalStore, AgentIdV1, AgentLifecycleModeV1, AgentLifecycleStore, AgentLifecycleV1,
    AgentRuntimeCloseStateV1, listed_pull_request_facts, validate_auto_remove_after_merge_ms,
};
use dure_app_sqlite::SqliteDomainStore;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::MissedTickBehavior;

use crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::{BackendDispatchError, ServiceState, now_ms};

pub(crate) const GET_OPERATION: &str = "agent_lifecycle.get";
pub(crate) const PUT_OPERATION: &str = "agent_lifecycle.put";

/// How often the mutation-authority backend scans ephemeral Agents for merge
/// cleanup.
const SWEEP_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GetBodyV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PutBodyV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
    mode: AgentLifecycleModeV1,
    #[serde(default)]
    auto_remove_after_merge_ms: Option<u64>,
}

fn request_invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("backend_request_invalid")
}

fn format_response(agent_id: &AgentIdV1, lifecycle: Option<&AgentLifecycleV1>) -> Value {
    match lifecycle {
        Some(lifecycle) => json!({
            "schemaVersion": AGENT_LIFECYCLE_SCHEMA_VERSION_V1,
            "agentId": agent_id,
            "mode": lifecycle.mode,
            "autoRemoveAfterMergeMs": lifecycle.auto_remove_after_merge_ms,
            "updatedAtMs": lifecycle.updated_at_ms,
        }),
        None => json!({
            "schemaVersion": AGENT_LIFECYCLE_SCHEMA_VERSION_V1,
            "agentId": agent_id,
            "mode": AgentLifecycleModeV1::Persistent,
            "autoRemoveAfterMergeMs": Value::Null,
            "updatedAtMs": Value::Null,
        }),
    }
}

pub(crate) async fn get(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let body: GetBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    if body.schema_version != AGENT_LIFECYCLE_SCHEMA_VERSION_V1 {
        return Err(request_invalid());
    }
    let lifecycle = state
        .store
        .agent_lifecycle(&body.agent_id)
        .await
        .map_err(|_| BackendDispatchError::from("agent_lifecycle_store_failed"))?;
    Ok(format_response(&body.agent_id, lifecycle.as_ref()))
}

pub(crate) async fn put(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let body: PutBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    if body.schema_version != AGENT_LIFECYCLE_SCHEMA_VERSION_V1 {
        return Err(request_invalid());
    }
    let validated_grace =
        validate_auto_remove_after_merge_ms(body.mode, body.auto_remove_after_merge_ms)
            .map_err(|_| request_invalid())?;
    let observed_at_ms =
        now_ms().map_err(|_| BackendDispatchError::from("agent_lifecycle_store_failed"))?;
    let stored = state
        .store
        .put_agent_lifecycle(&body.agent_id, body.mode, validated_grace, observed_at_ms)
        .await
        .map_err(|_| BackendDispatchError::from("agent_lifecycle_store_failed"))?;
    Ok(format_response(&body.agent_id, Some(&stored)))
}

/// Attaches `lifecycle` to Run listing entries whose Agent has an `ephemeral`
/// lifecycle. Leaves default persistent entries unchanged.
pub(crate) async fn attach_to_runs(store: &SqliteDomainStore, runs: &mut [Value]) {
    let agent_ids: Vec<AgentIdV1> = runs
        .iter()
        .filter_map(|run| run["agentId"].as_str())
        .filter_map(|id| AgentIdV1::new(id).ok())
        .collect();
    let Ok(lifecycles) = store.agent_lifecycles_for_agents(&agent_ids).await else {
        return;
    };
    for run in runs {
        let Some(lifecycle) = run["agentId"]
            .as_str()
            .and_then(|id| AgentIdV1::new(id).ok())
            .and_then(|id| lifecycles.get(&id))
        else {
            continue;
        };
        if lifecycle.mode == AgentLifecycleModeV1::Ephemeral {
            run["lifecycle"] = json!({
                "mode": lifecycle.mode,
                "autoRemoveAfterMergeMs": lifecycle.effective_auto_remove_after_merge_ms(),
            });
        }
    }
}

/// Background loop that periodically sweeps eligible ephemeral Agents while
/// this backend holds mutation authority.
pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut interval = tokio::time::interval(SWEEP_INTERVAL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        if !state.is_mutation_authority() {
            continue;
        }
        let Ok(current_ms) = now_ms() else {
            continue;
        };
        let _ = sweep_once(&state, current_ms).await;
    }
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SweepOutcome {
    Removed,
    Skipped(&'static str),
    RemoveFailed(String),
}

/// Runs one automatic cleanup sweep over all ephemeral Agents and returns the
/// IDs of Agents removed in this pass.
pub(crate) async fn sweep_once(state: &ServiceState, current_ms: i64) -> Vec<AgentIdV1> {
    if !state.is_mutation_authority() {
        return Vec::new();
    }
    let Ok(candidates) = state.store.list_ephemeral_agent_lifecycles().await else {
        return Vec::new();
    };
    let mut removed = Vec::new();
    for candidate in candidates {
        if try_remove_candidate(state, &candidate.agent_id, &candidate.lifecycle, current_ms)
            .await
            .is_ok()
        {
            removed.push(candidate.agent_id);
        }
    }
    removed
}

#[cfg(test)]
pub(crate) async fn sweep_candidate_for_test(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    current_ms: i64,
) -> SweepOutcome {
    if !state.is_mutation_authority() {
        return SweepOutcome::Skipped("not_mutation_authority");
    }
    let Ok(Some(lifecycle)) = state.store.agent_lifecycle(agent_id).await else {
        return SweepOutcome::Skipped("no_lifecycle");
    };
    match try_remove_candidate(state, agent_id, &lifecycle, current_ms).await {
        Ok(()) => SweepOutcome::Removed,
        Err(CandidateBlock::Skipped(reason)) => SweepOutcome::Skipped(reason),
        Err(CandidateBlock::RemoveFailed(code)) => SweepOutcome::RemoveFailed(code),
    }
}

#[allow(dead_code)]
enum CandidateBlock {
    Skipped(&'static str),
    RemoveFailed(String),
}

async fn try_remove_candidate(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    lifecycle: &AgentLifecycleV1,
    current_ms: i64,
) -> Result<(), CandidateBlock> {
    let Some(grace_ms) = lifecycle.effective_auto_remove_after_merge_ms() else {
        return Err(CandidateBlock::Skipped("not_ephemeral"));
    };

    // 1. Agent runtime must exist and not be removed or mid-transition.
    let Ok(observed) = read_from(&state.store, agent_id).await else {
        return Err(CandidateBlock::Skipped("runtime_unreadable"));
    };
    let already_stopped = match &observed {
        AgentRuntimeObservedV1::Unmanaged | AgentRuntimeObservedV1::Transitioning { .. } => {
            return Err(CandidateBlock::Skipped(
                "runtime_unmanaged_or_transitioning",
            ));
        }
        AgentRuntimeObservedV1::Closed { close, owner } => {
            if !owner.admits_successor() || close.state != AgentRuntimeCloseStateV1::Stopped {
                return Err(CandidateBlock::Skipped(
                    "runtime_already_removed_or_closing",
                ));
            }
            true
        }
        AgentRuntimeObservedV1::Stable { .. } => false,
    };

    // 2. Must have at least one listed PR, ALL listed PRs merged, and the
    //    grace period elapsed since the latest merge.
    let Ok(mut events) = state.store.pull_request_events_of_agent(agent_id).await else {
        return Err(CandidateBlock::Skipped("pr_events_unreadable"));
    };
    // Exclude claims before folding: even a Run's own URL can have a claim-only merge.
    events.retain(|record| record.event.source == dure_app::PullRequestSourceV1::Run);
    let facts = listed_pull_request_facts(&events, |subject| &subject.agent_id == agent_id);
    if facts.is_empty() || facts.iter().any(|fact| fact.merged_at_ms.is_none()) {
        return Err(CandidateBlock::Skipped("pr_missing_or_unmerged"));
    }
    let Some(latest_merged_ms) = facts.iter().filter_map(|fact| fact.merged_at_ms).max() else {
        return Err(CandidateBlock::Skipped("pr_merge_time_missing"));
    };
    let Some(elapsed_ms) = current_ms
        .checked_sub(latest_merged_ms)
        .and_then(|diff| u64::try_from(diff).ok())
    else {
        return Err(CandidateBlock::Skipped("merge_in_future"));
    };
    if elapsed_ms < grace_ms {
        return Err(CandidateBlock::Skipped("within_grace_window"));
    }

    // 3. Fail closed if the Agent has an active goal, unread messages, or
    //    active managed child Agents.
    match state.store.agent_goal(agent_id).await {
        Ok(Some(goal)) if goal.status == AgentGoalStatusV1::Active => {
            return Err(CandidateBlock::Skipped("active_goal"));
        }
        Ok(_) => {}
        Err(_) => return Err(CandidateBlock::Skipped("goal_unreadable")),
    }
    match state.store.agent_kept_awake(agent_id).await {
        Ok(false) => {}
        Ok(true) | Err(_) => return Err(CandidateBlock::Skipped("kept_awake")),
    }
    match state.store.unread_agent_messages(agent_id).await {
        Ok(0) => {}
        Ok(_) | Err(_) => return Err(CandidateBlock::Skipped("unread_messages")),
    }
    match crate::agent_runtime_stake::manages(state, agent_id).await {
        Ok(0) => {}
        Ok(_) | Err(_) => return Err(CandidateBlock::Skipped("manages_children")),
    }

    // 4. If still running, require an explicit settled/idle runtime reading
    //    (fail closed on working, approval/input required, error, or unknown).
    if !already_stopped {
        let settlement = crate::child_result_delivery::settlement(state, agent_id).await;
        if !matches!(
            settlement.reading["state"].as_str(),
            Some("stopped" | "exited" | "session_ended" | "turn_completed")
        ) {
            return Err(CandidateBlock::Skipped("runtime_not_idle"));
        }
    }

    // 5. Remove through the canonical non-destructive backend path (preserves
    //    workspaces, git worktrees, and conversation history).
    let attempt_id = format!(
        "auto-remove-ephemeral:{}:{latest_merged_ms}",
        agent_id.as_str()
    );
    let body = AgentRuntimeStopBodyV1 {
        schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
        agent_id: agent_id.clone(),
    };
    crate::agent_runtime_remove_apply::apply(state, &attempt_id, body)
        .await
        .map(|_| ())
        .map_err(|error| CandidateBlock::RemoveFailed(error.code))
}
