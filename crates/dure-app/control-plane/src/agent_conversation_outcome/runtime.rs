//! Project the live Agent runtime and observe its committed conversation.
use dure_app::{
    AgentIdV1, AgentInteractionBindingV1, AgentInteractionProfileV1, AgentRestAfterFailureV1,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeCloseStateV1, AgentRuntimeTransitionStateV1,
    AgentTimelineStore,
};
use dure_app_sqlite::SqliteDomainStore;
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::{ConversationOutcome, OUTCOME_TAIL_ROWS, latest_turn_completed, read_tail};
use crate::ServiceState;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::limit_stop::is_limit;

/// Where an Agent's chat runtime stands, from its runtime projection.
#[derive(Debug)]
pub(crate) enum ChatRuntime {
    /// It runs on this conversation, or is still being stopped: the
    /// conversation is its state.
    Running(AgentInteractionBindingV1),
    /// A change of runtime from or to chat is in progress.
    Changing(AgentInteractionBindingV1),
    /// The chat runtime hibernated while idle and waits for input to wake it.
    Dormant {
        binding: AgentInteractionBindingV1,
        /// Since when the Agent rests (#3928). `None` for one that ended at
        /// its account's limit and waits for the next one.
        resting_since_ms: Option<i64>,
        /// The failure of its last turn, if that had failed before it rested.
        after_failure: Option<AgentRestAfterFailureV1>,
    },
    /// A change of runtime stopped the source and parked for repair; nothing
    /// runs until a person resumes or repairs it (#2439).
    RepairRequired(AgentInteractionBindingV1),
    /// The chat runtime was stopped.
    Stopped(AgentInteractionBindingV1),
}

impl ChatRuntime {
    /// Whether the Agent rests since a usage limit stopped its last turn.
    pub(crate) fn rests_at_limit(&self) -> bool {
        matches!(self, Self::Dormant { after_failure: Some(failure), .. }
            if failure.reason.is_some_and(is_limit))
    }
}

/// A snapshot already has a page of bindings. A rest from that exact
/// binding answers the runtime question for it. All other Chats (including
/// a changed binding or an unreadable journal) take the usual individual read.
pub(crate) async fn resting_chats(
    store: &SqliteDomainStore,
    page: &[AgentInteractionBindingV1],
) -> BTreeMap<AgentIdV1, ChatRuntime> {
    let bindings: BTreeMap<_, _> = page.iter().map(|b| (&b.agent_id, b)).collect();
    let ids: Vec<_> = bindings.keys().copied().collect();
    let mut chats = BTreeMap::new();
    if ids.is_empty() {
        return chats;
    }
    let rests = store
        .resting_agent_transitions(Some(&ids), |_| {})
        .await
        .unwrap_or_default();
    for (transition, _) in rests {
        let after_failure = transition.resting_failure();
        let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } =
            transition.intent.source_authority
        else {
            continue;
        };
        if bindings.get(&binding.agent_id).copied() == Some(&binding) {
            chats.insert(
                binding.agent_id.clone(),
                ChatRuntime::Dormant {
                    binding,
                    resting_since_ms: Some(transition.updated_at_ms),
                    after_failure,
                },
            );
        }
    }
    chats
}

/// The chat runtime the Agent is on, or `None` while it runs in a terminal
/// or has no managed runtime. It takes no Agent lock; a caller that must not
/// race an operation holds one.
pub(crate) async fn chat_runtime(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
) -> Result<Option<ChatRuntime>, String> {
    let observed = read_from(store, agent_id).await?;
    let resting_since_ms = observed.resting_since_ms();
    let after_failure = observed.resting_failure();
    Ok(match observed {
        AgentRuntimeObservedV1::Stable { authority, .. } => match *authority {
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                Some(ChatRuntime::Running(binding))
            }
            AgentRuntimeBindingAuthorityV1::NativeCli { .. } => None,
        },
        AgentRuntimeObservedV1::Closed { close, .. } => {
            let stopped = close.state == AgentRuntimeCloseStateV1::Stopped;
            match close.intent.source_authority {
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } if stopped => {
                    Some(ChatRuntime::Stopped(binding))
                }
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                    Some(ChatRuntime::Running(binding))
                }
                AgentRuntimeBindingAuthorityV1::NativeCli { .. } => None,
            }
        }
        // An Agent that ran on chat once keeps that conversation's record, also
        // while it changes from one terminal to another (it hibernates, or
        // takes another model).
        AgentRuntimeObservedV1::Transitioning { transition, .. }
            if transition.intent.source.interaction_profile
                != AgentInteractionProfileV1::StructuredProtocol
                && transition.intent.target_interaction_profile
                    != AgentInteractionProfileV1::StructuredProtocol =>
        {
            None
        }
        AgentRuntimeObservedV1::Transitioning { transition, .. } => store
            .agent_interaction_for_agent(agent_id)
            .await
            .map_err(|_| "agent_runtime_observation_store_failed".to_string())?
            .map(|binding| {
                if transition.state == AgentRuntimeTransitionStateV1::RepairRequired {
                    ChatRuntime::RepairRequired(binding)
                } else if transition.is_dormant() {
                    ChatRuntime::Dormant {
                        binding,
                        resting_since_ms,
                        after_failure,
                    }
                } else {
                    ChatRuntime::Changing(binding)
                }
            }),
        AgentRuntimeObservedV1::Unmanaged => None,
    })
}

/// The conversation the Agent runs on now, for a client that polls it. `None`
/// while the Agent runs in a terminal, is between runtimes or has no managed
/// runtime; a stopped or repair-parked chat runtime is `stopped`. A read that
/// failed is `unavailable`, never a state of the agent.
pub(crate) async fn observe_agent(state: &ServiceState, agent_id: &AgentIdV1) -> Option<Value> {
    let observed = {
        let _guard = state.agent_operations.acquire(agent_id).await;
        chat_runtime(&state.store, agent_id).await
    };
    let binding = match observed {
        Ok(Some(ChatRuntime::Running(binding))) => binding,
        Ok(Some(
            ChatRuntime::Stopped(_) | ChatRuntime::RepairRequired(_) | ChatRuntime::Dormant { .. },
        )) => {
            return Some(json!({ "state": "stopped" }));
        }
        Ok(Some(ChatRuntime::Changing(_)) | None) => return None,
        Err(code) => return Some(json!({ "state": "unavailable", "errorCode": code })),
    };
    let unavailable = || {
        Some(json!({
            "state": "unavailable",
            "errorCode": "agent_conversation_observation_unavailable",
        }))
    };
    let page = match read_tail(&state.store, &binding, OUTCOME_TAIL_ROWS).await {
        Ok(Some(page)) => page,
        // The conversation moved to another runtime since it was selected.
        Ok(None) => return None,
        Err(_) => return unavailable(),
    };
    let outcome = ConversationOutcome::read(&page, &state.agent_conversation_runtimes);
    if outcome.client_exit.is_some() && outcome.activity.person_wait.is_none() {
        // The observation ended. Released wait clients retry an unavailable
        // read, but settle a stopped observation with an unknown response.
        return Some(json!({ "state": "stopped" }));
    }
    let Ok(latest) = latest_turn_completed(&state.store, &page.binding).await else {
        return unavailable();
    };
    Some(outcome.observation(&page.binding, latest))
}
