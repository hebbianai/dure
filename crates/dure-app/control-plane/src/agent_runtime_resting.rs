//! Every Agent that rests, and since when (#3928): stopped while it was idle,
//! with its conversation kept, until a message or a person wakes it. A
//! Session's Host shows only that its provider exited, so a listing asks here
//! which of those exits is a rest. Reading never wakes one.
use dure_app::{AgentIdV1, AgentRuntimeBindingAuthorityV1, DomainStore as _};
use serde::Serialize;
use serde_json::{Value, json};

use crate::ServiceState;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};

pub(crate) const OPERATION: &str = "agent_runtime.resting.list";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RestingAgentV1 {
    agent_id: AgentIdV1,
    /// The name this backend records for it, where it can be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    resting_since_ms: i64,
    /// The Session it rested from.
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<RestedSessionV1>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RestedSessionV1 {
    session_id: String,
    /// Left out for a Chat: the ID of its relay's Session names one runtime.
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace_id: Option<String>,
}

pub(crate) async fn list(state: &ServiceState, body: &Value) -> Result<Value, String> {
    if *body != json!({"schemaVersion": 1}) {
        return Err("agent_runtime_inspect_request_invalid".into());
    }
    let candidates = state
        .store
        .deferred_agent_runtime_agents()
        .await
        .map_err(|_| "agent_runtime_observation_store_failed")?;
    let mut agents = Vec::new();
    for agent_id in candidates {
        // One that can't be read costs only its own entry, not everyone's.
        let Ok(observed) = read_from(&state.store, &agent_id).await else {
            crate::backend_log::record(crate::backend_log::event::resting_agent_skipped(
                crate::backend_log::event::AgentId::of(&agent_id),
            ));
            continue;
        };
        let Some(resting_since_ms) = observed.resting_since_ms() else {
            continue;
        };
        let name = state.store.agent(&agent_id).await.ok().flatten();
        agents.push(RestingAgentV1 {
            name: name.map(|agent| agent.display_name),
            resting_since_ms,
            session: rested_session(state, &observed),
            agent_id,
        });
    }
    Ok(json!({ "schemaVersion": 1, "agents": agents }))
}

fn rested_session(
    state: &ServiceState,
    observed: &AgentRuntimeObservedV1,
) -> Option<RestedSessionV1> {
    let AgentRuntimeObservedV1::Transitioning { transition, .. } = observed else {
        return None;
    };
    match &transition.intent.source_authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => Some(RestedSessionV1 {
            session_id: authority.binding.session_id.clone(),
            workspace_id: Some(authority.runtime_workspace_id.clone()),
        }),
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            let session_id = state.structured_runtimes.recorded_relay(binding)?;
            Some(RestedSessionV1 {
                session_id,
                workspace_id: None,
            })
        }
    }
}
