//! Goal intent and event-driven continuation over the common conversation API.

use dure_app::{
    AgentClientMessageIdV1, AgentGoalPutRequestV1, AgentGoalRecordV1, AgentGoalStore,
    AgentGoalTurnRequestV1, AgentGoalWriter, AgentIdV1, AgentScopeStore, AgentStartTurnIntentV1,
    AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1, AgentTimelineReadV1,
    AgentTimelineStore, AgentTurnEffectStateV1, AgentTurnIdV1,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{BackendDispatchError, BackendFailureDispositionV1, ServiceState, now_ms};

/// Refusal for an agent whose current runtime cannot carry a goal.
const INTERACTION_PROFILE_UNSUPPORTED: &str = "agent_goal_interaction_profile_unsupported";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Get {
    schema_version: u16,
    agent_id: AgentIdV1,
}

/// Reads or changes a goal for `writer`: the backend operation a person's
/// client calls, or the orchestration method behind the agents' goal tool.
pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
    writer: AgentGoalWriter,
) -> Result<Value, BackendDispatchError> {
    let goal = if operation == "agent_goal.get" {
        let request: Get =
            serde_json::from_value(body.clone()).map_err(|_| "agent_goal_request_invalid")?;
        if request.schema_version != 1 {
            return Err("agent_goal_request_invalid".into());
        }
        state
            .store
            .agent_goal(&request.agent_id)
            .await
            .map_err(|_| "agent_goal_store_failed")?
    } else {
        let request: AgentGoalPutRequestV1 =
            serde_json::from_value(body.clone()).map_err(|_| "agent_goal_request_invalid")?;
        let goal = state
            .store
            .put_agent_goal(
                &request,
                writer,
                now_ms().map_err(|_| "agent_goal_clock_unavailable")?,
            )
            .await
            .map_err(|error| match error {
                dure_app::DomainStoreErrorV1::Unavailable {
                    entity: "agent_goal_interaction_profile",
                    ..
                } => BackendDispatchError {
                    code: INTERACTION_PROFILE_UNSUPPORTED.into(),
                    message: "goals go on only in Chat; this agent runs in a terminal, where an existing goal can be marked complete or paused, and a person can switch the agent back to Chat"
                        .into(),
                    details: Some(json!({ "reasonCode": "native_cli" })),
                    disposition: BackendFailureDispositionV1::Terminal,
                },
                dure_app::DomainStoreErrorV1::IdentityConflict { .. }
                | dure_app::DomainStoreErrorV1::IdempotencyConflict { .. } => {
                    BackendDispatchError::terminal("agent_goal_conflict")
                }
                dure_app::DomainStoreErrorV1::InvalidRecord { .. } => {
                    "agent_goal_request_invalid".into()
                }
                // No interaction binding exists for this agent, so the same
                // request stays refused until a conversation is created.
                dure_app::DomainStoreErrorV1::NotFound { .. } => {
                    BackendDispatchError::terminal("agent_goal_conversation_not_found")
                }
                _ => "agent_goal_store_failed".into(),
            })?;
        state.goal_wakeup.notify_one();
        state
            .agent_conversations
            .publish_goal_change(&goal.agent_id)
            .await
            .map_err(|error| error.code())?;
        Some(goal)
    };
    Ok(json!({ "schemaVersion": 1, "goal": goal }))
}

/// Applies the goal's stop rule while its conversation has no provider, as
/// the preparation of its next turn would once one runs: an agent now running
/// in a terminal, a provider that exited, a turn its runtime's replacement cut
/// off, or a conversation whose new runtimes stopped starting stops the goal.
/// True when it stopped. Before, only that preparation read it, so a provider
/// that exited each time it started was relaunched for as long as the goal
/// stayed active (#3306).
pub(crate) async fn settle_stopped(
    state: &ServiceState,
    goal: &AgentGoalRecordV1,
) -> Result<bool, &'static str> {
    let settled = state
        .store
        .settle_stopped_agent_goal(
            &goal.agent_id,
            goal.revision,
            now_ms().map_err(|_| "agent_goal_clock_unavailable")?,
        )
        .await
        .map_err(|_| "agent_goal_store_failed")?;
    if settled.is_none() {
        return Ok(false);
    }
    state
        .agent_conversations
        .publish_goal_change(&goal.agent_id)
        .await
        .map_err(|error| error.code())?;
    Ok(true)
}

pub(crate) async fn advance(
    state: &ServiceState,
    goal: &AgentGoalRecordV1,
) -> Result<(), &'static str> {
    if !state.is_mutation_authority() {
        return Ok(());
    }
    let binding = state
        .store
        .agent_interaction_for_agent(&goal.agent_id)
        .await
        .map_err(|_| "agent_goal_store_failed")?
        .ok_or("agent_goal_conversation_not_found")?;
    let read = state
        .store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 1,
        })
        .await
        .map_err(|_| "agent_goal_store_failed")?;
    let AgentTimelineReadV1::Page { page } = read else {
        return Err("agent_goal_conversation_changed");
    };
    if page.active_turn.is_some() || !page.pending_requests.is_empty() {
        return Ok(());
    }
    let key = format!(
        "goal-{:x}",
        Sha256::digest(
            serde_json::to_vec(&(
                "dure.goal-turn/v1",
                &goal.agent_id,
                goal.revision,
                &page.final_cursor,
            ))
            .map_err(|_| "agent_goal_request_invalid")?
        )
    );
    let scope = state
        .store
        .agent_scope(&goal.agent_id, None)
        .await
        .map_err(|_| "agent_goal_store_failed")?;
    let request = AgentGoalTurnRequestV1 {
        agent_id: goal.agent_id.clone(),
        goal_revision: goal.revision,
        expected_cursor: page.final_cursor,
        intent: AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: page.binding.interaction_session_id,
            runtime: page.binding.runtime,
            turn_id: AgentTurnIdV1::new(key.clone()).map_err(|_| "agent_goal_request_invalid")?,
            client_message_id: AgentClientMessageIdV1::new(key)
                .map_err(|_| "agent_goal_request_invalid")?,
            input: crate::structured_provider_runtime::goal::continuation_input(
                goal,
                scope.as_ref(),
            ),
            requested_at_ms: now_ms().map_err(|_| "agent_goal_clock_unavailable")?,
        },
    };
    let receipt = match state.agent_conversations.start_goal_turn(&request).await {
        Ok(receipt) => receipt,
        // Runtime recovery owns runtime readiness. No turn has been admitted
        // when command lookup is unavailable; its completion wakes this loop.
        // A goal its conversation stopped asks for no provider.
        Err(crate::agent_conversation_api::AgentConversationApiErrorV1::RuntimeUnavailable) => {
            if !settle_stopped(state, goal).await? {
                crate::agent_runtime_recovery::request_stable(state, &goal.agent_id).await;
            }
            return Ok(());
        }
        Err(error) => return Err(error.code()),
    };
    if receipt
        .as_ref()
        .is_some_and(|receipt| receipt.state == AgentTurnEffectStateV1::Failed)
    {
        return Err(dure_app::AGENT_GOAL_START_UNCONFIRMED_DETAIL);
    }
    Ok(())
}
