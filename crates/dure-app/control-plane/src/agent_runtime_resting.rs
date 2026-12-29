//! Every Agent that rests, and since when (#3928): stopped while it was idle,
//! with its conversation kept, until a message or a person wakes it. A
//! Session's Host shows only that its provider exited, so a listing asks here
//! which of those exits is a rest. Reading never wakes one.
use dure_app::{
    AgentIdV1, AgentRestAfterFailureV1, AgentRuntimeBindingAuthorityV1, DomainStore as _,
    DomainStoreErrorV1,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_phone_hub::seats::SessionKey;
use dure_phone_hub::watched_rows::Rest;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;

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
    /// Present when its last turn failed, with the reason where one is known:
    /// resting doesn't settle that.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_turn_failed: Option<AgentRestAfterFailureV1>,
    /// A schedule started it (#566). Its work is over once it rests, so a
    /// list of agents leaves it out, as it does one that ended (#3595).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    started_by_schedule: bool,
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

/// One Agent that rests, as the store shows it.
struct Resting {
    agent_id: AgentIdV1,
    since_ms: i64,
    started_by_schedule: bool,
    observed: AgentRuntimeObservedV1,
}

async fn resting(store: &SqliteDomainStore) -> Result<Vec<Resting>, DomainStoreErrorV1> {
    let mut resting = Vec::new();
    for agent_id in store.deferred_agent_runtime_agents().await? {
        // One that can't be read costs only its own entry, not everyone's.
        let Ok(observed) = read_from(store, &agent_id).await else {
            crate::backend_log::record(crate::backend_log::event::resting_agent_skipped(
                crate::backend_log::event::AgentId::of(&agent_id),
            ));
            continue;
        };
        if let Some(since_ms) = observed.resting_since_ms() {
            resting.push(Resting {
                agent_id,
                since_ms,
                started_by_schedule: false,
                observed,
            });
        }
    }
    if !resting.is_empty() {
        let scheduled = store.scheduled_agents().await?;
        for agent in &mut resting {
            agent.started_by_schedule = scheduled.contains(&agent.agent_id);
        }
    }
    Ok(resting)
}

/// The terminal Sessions whose Agent rests, for rows that name only the
/// Session. Those of a schedule's Agents are left out.
pub(crate) async fn listed_sessions(
    store: &SqliteDomainStore,
) -> Result<HashMap<SessionKey, Rest>, DomainStoreErrorV1> {
    let resting = resting(store).await?;
    Ok(resting
        .into_iter()
        .filter(|agent| !agent.started_by_schedule)
        .filter_map(|agent| {
            let failure = agent.observed.resting_failure();
            let rest = Rest {
                since_ms: u64::try_from(agent.since_ms).ok()?,
                after_failure: failure.is_some(),
                at_limit: failure
                    .and_then(|failure| failure.reason)
                    .is_some_and(crate::limit_stop::is_limit),
            };
            let AgentRuntimeObservedV1::Transitioning { transition, .. } = agent.observed else {
                return None;
            };
            let AgentRuntimeBindingAuthorityV1::NativeCli { authority } =
                transition.intent.source_authority
            else {
                return None;
            };
            let session = SessionKey {
                session_id: authority.binding.session_id,
                workspace_id: authority.runtime_workspace_id,
            };
            Some((session, rest))
        })
        .collect())
}

/// Up to `limit` non-scheduled resting direct reports managed by `manager` on
/// this backend, ordered cleanly-resting first and longest-resting first.
/// Reading never wakes or stops any agent.
pub(crate) async fn direct_reports(
    state: &ServiceState,
    manager: &AgentIdV1,
    limit: usize,
) -> Vec<dure_app::RestingDirectReportV1> {
    if limit == 0 {
        return Vec::new();
    }
    let Ok(all_resting) = resting(&state.store).await else {
        return Vec::new();
    };
    let mut matches = Vec::new();
    for agent in all_resting {
        if agent.started_by_schedule {
            continue;
        }
        if crate::agent_manager::manager_of(&state.store, &agent.agent_id)
            .await
            .ok()
            .flatten()
            .as_ref()
            != Some(manager)
        {
            continue;
        }
        let failed = agent.observed.resting_failure().is_some();
        matches.push((failed, agent.since_ms, agent.agent_id));
    }
    matches.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    matches.truncate(limit);
    let mut reports = Vec::with_capacity(matches.len());
    for (_, _, agent_id) in matches {
        let name = match crate::agent_name::called_now(&state.store, &agent_id).await {
            Ok(Some(called)) if !called.is_empty() => called,
            _ => state
                .store
                .agent(&agent_id)
                .await
                .ok()
                .flatten()
                .map(|agent| agent.display_name)
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| agent_id.to_string()),
        };
        reports.push(dure_app::RestingDirectReportV1 { agent_id, name });
    }
    reports
}

pub(crate) async fn list(state: &ServiceState, body: &Value) -> Result<Value, String> {
    if *body != json!({"schemaVersion": 1}) {
        return Err("agent_runtime_inspect_request_invalid".into());
    }
    let resting = resting(&state.store)
        .await
        .map_err(|_| "agent_runtime_observation_store_failed")?;
    let mut agents = Vec::new();
    for resting in resting {
        let name = state.store.agent(&resting.agent_id).await.ok().flatten();
        agents.push(RestingAgentV1 {
            name: name.map(|agent| agent.display_name),
            resting_since_ms: resting.since_ms,
            last_turn_failed: resting.observed.resting_failure(),
            started_by_schedule: resting.started_by_schedule,
            session: rested_session(state, &resting.observed),
            agent_id: resting.agent_id,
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
