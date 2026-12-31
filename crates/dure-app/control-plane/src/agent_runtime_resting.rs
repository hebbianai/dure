//! Every Agent that rests, and since when (#3928): stopped while it was idle,
//! with its conversation kept, until a message or a person wakes it. A
//! Session's Host shows only that its provider exited, so a listing asks here
//! which of those exits is a rest. Reading never wakes one.
use dure_app::{
    AgentIdV1, AgentRestAfterFailureV1, AgentRuntimeBindingAuthorityV1, DomainStoreErrorV1,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_phone_hub::seats::SessionKey;
use dure_phone_hub::watched_rows::Rest;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;

use crate::ServiceState;
use crate::structured_provider_runtime::StructuredProviderRuntimeRegistry;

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

async fn resting(
    store: &SqliteDomainStore,
    runtimes: Option<&StructuredProviderRuntimeRegistry>,
) -> Result<Vec<RestingAgentV1>, DomainStoreErrorV1> {
    let _reading = store.reading_agent_list();
    let rests = store
        .resting_agent_transitions(None, |agent_id| {
            crate::backend_log::record(crate::backend_log::event::resting_agent_skipped(
                crate::backend_log::event::AgentId::of(agent_id),
            ));
        })
        .await?;
    if rests.is_empty() {
        return Ok(Vec::new());
    }
    let scheduled = store.scheduled_agents().await?;
    Ok(rests
        .into_iter()
        .map(|(transition, name)| RestingAgentV1 {
            name,
            resting_since_ms: transition.updated_at_ms,
            last_turn_failed: transition.resting_failure(),
            started_by_schedule: scheduled.contains(&transition.intent.source.agent_id),
            session: rested_session(runtimes, transition.intent.source_authority),
            agent_id: transition.intent.source.agent_id,
        })
        .collect())
}

/// The terminal Sessions whose Agent rests, for rows that name only the
/// Session. Those of a schedule's Agents are left out.
pub(crate) async fn listed_sessions(
    store: &SqliteDomainStore,
) -> Result<HashMap<SessionKey, Rest>, DomainStoreErrorV1> {
    let resting = resting(store, None).await?;
    Ok(resting
        .into_iter()
        .filter(|agent| !agent.started_by_schedule)
        .filter_map(|agent| {
            let failure = agent.last_turn_failed;
            let rest = Rest {
                since_ms: u64::try_from(agent.resting_since_ms).ok()?,
                after_failure: failure.is_some(),
                at_limit: failure
                    .and_then(|failure| failure.reason)
                    .is_some_and(crate::limit_stop::is_limit),
            };
            let source = agent.session?;
            let session = SessionKey {
                session_id: source.session_id,
                workspace_id: source.workspace_id?,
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
    let Ok(all_resting) = resting(&state.store, None).await else {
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
        let failed = agent.last_turn_failed.is_some();
        matches.push((failed, agent.resting_since_ms, agent.agent_id, agent.name));
    }
    matches.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    matches.truncate(limit);
    let mut reports = Vec::with_capacity(matches.len());
    for (_, _, agent_id, name) in matches {
        let name = match crate::agent_name::called_now(&state.store, &agent_id).await {
            Ok(Some(called)) if !called.is_empty() => called,
            _ => name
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
    let agents = resting(&state.store, Some(&state.structured_runtimes))
        .await
        .map_err(|_| "agent_runtime_observation_store_failed")?;
    Ok(json!({ "schemaVersion": 1, "agents": agents }))
}

fn rested_session(
    runtimes: Option<&StructuredProviderRuntimeRegistry>,
    source: AgentRuntimeBindingAuthorityV1,
) -> Option<RestedSessionV1> {
    match source {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => Some(RestedSessionV1 {
            session_id: authority.binding.session_id,
            workspace_id: Some(authority.runtime_workspace_id),
        }),
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            let session_id = runtimes?.recorded_relay(&binding)?;
            Some(RestedSessionV1 {
                session_id,
                workspace_id: None,
            })
        }
    }
}
