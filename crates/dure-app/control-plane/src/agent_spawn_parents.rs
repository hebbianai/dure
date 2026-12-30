//! Each Run's recorded parent, with the lead Agent it names (#1054).
//!
//! A Run records the Session or the Agent it was started from, once, in its
//! immutable request. An Agent outlives its Sessions, so a client that groups
//! workers under their lead needs the Agent a parent Session belonged to,
//! also after that Session was replaced. This store names it from its own
//! journals (`recorded_session_agents`), never from names, messages or who is
//! running now. The answer has the shape a client records as `runParent`.
use std::collections::{BTreeMap, BTreeSet};

use dure_app::{
    AgentIdV1, AgentSpawnJournalStore, AgentSpawnParentV1, AgentSpawnPreviewRequestV1,
    ChildResultNotifyV1, OperationIdV1,
};
use dure_app_sqlite::{SqliteDomainStore, sole_lead};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_spawn_api::agent_name::agent_name_supplied;
use crate::agent_spawn_support::store_error;
use crate::run_links::LinkedParent;

/// Gated by the `agent_spawn.parents.v1` capability the control-plane
/// identity advertises.
pub(crate) const OPERATION: &str = "agent_spawn.parents";
/// The most Agents one read asks about.
pub(crate) const MAX_AGENTS: usize = 128;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AgentSpawnParentsBodyV1 {
    schema_version: u16,
    agent_ids: Vec<AgentIdV1>,
}

/// A Run's parent as its request recorded it, with the lead Agent its
/// backend records on a parent Session.
pub(crate) enum RunParent {
    /// The Run's direct parent Agent.
    Agent(AgentIdV1),
    /// The Session it was started from, and the one other Agent recorded on
    /// that Session, if there is exactly one.
    Session {
        session: AgentSpawnParentV1,
        lead: Option<AgentIdV1>,
    },
}

impl RunParent {
    /// The shape a client records as `runParent`.
    pub(crate) fn to_json(&self) -> Value {
        match self {
            Self::Agent(lead) => json!({ "agentId": lead }),
            Self::Session { session, lead } => {
                let mut run_parent = json!({
                    "sessionId": session.session_id,
                    "workspaceId": session.workspace_id,
                });
                if let Some(lead) = lead {
                    run_parent["leadAgentId"] = json!(lead);
                }
                run_parent
            }
        }
    }
}

/// What the Run registry records of some Agents' parents.
pub(crate) struct RunParents {
    /// Each Agent whose Run recorded a parent, once, in the order asked.
    pub(crate) parents: Vec<(AgentIdV1, RunParent)>,
    /// The Agents whose Run record can't be read now.
    pub(crate) unread: Vec<AgentIdV1>,
    /// The name each Agent's Run was given at its start, where one was.
    pub(crate) names: BTreeMap<AgentIdV1, String>,
    /// The operation of each Run whose made-up name says a schedule began it.
    pub(crate) scheduled: Vec<(AgentIdV1, OperationIdV1)>,
    /// The Agents whose Run tells its parent nothing (`dure run --notify none`).
    pub(crate) leads_not_told: Vec<AgentIdV1>,
}

/// The parent of each requested Agent that has a Run record with one, once
/// per Agent. An Agent without a Run, or a Run started with no parent, is
/// left out. An Agent whose Run record can't be read now is listed in
/// `unread`, so one bad record never hides the others' answers.
pub(crate) async fn run_parents(
    store: &SqliteDomainStore,
    agent_ids: impl IntoIterator<Item = AgentIdV1>,
) -> Result<RunParents, String> {
    let mut recorded = Vec::new();
    let mut unread = Vec::new();
    let mut names = BTreeMap::new();
    let mut scheduled = Vec::new();
    let mut leads_not_told = Vec::new();
    let mut asked = BTreeSet::new();
    for agent_id in agent_ids {
        if !asked.insert(agent_id.as_str().to_owned()) {
            continue;
        }
        let receipt = match store.agent_spawn_receipt_by_agent_id(&agent_id).await {
            Ok(Some(receipt)) => receipt,
            Ok(None) => continue,
            Err(_) => {
                unread.push(agent_id);
                continue;
            }
        };
        // An Agent parent is the Run's direct parent, as child result
        // delivery reads it; a Session recorded beside it is only where
        // that Agent ran when the Run started.
        let request = receipt.plan.request;
        if LinkedParent::of(&request).is_some() {
            match store.child_result_policy(&receipt.operation_id).await {
                Ok(None) => {}
                Ok(Some(policy)) if policy.notify != ChildResultNotifyV1::None => {}
                // One that can't be read counts as not told, so the person is
                // called at once; its other facts stand.
                Ok(Some(_)) | Err(_) => leads_not_told.push(agent_id.clone()),
            }
        }
        if agent_name_supplied(&request) {
            names.insert(agent_id.clone(), request.agent_name.clone());
        } else if request.agent_name.starts_with("scheduled-") {
            scheduled.push((agent_id.clone(), receipt.operation_id));
        }
        let parent = match (request.parent_agent, request.parent) {
            (Some(parent), _) => RunParent::Agent(parent.agent_id),
            (None, Some(session)) => RunParent::Session {
                session,
                lead: None,
            },
            (None, None) => continue,
        };
        recorded.push((agent_id, parent));
    }
    let mut sessions: Vec<AgentSpawnParentV1> = recorded
        .iter()
        .filter_map(|(_, parent)| match parent {
            RunParent::Session { session, .. } => Some(session.clone()),
            RunParent::Agent(_) => None,
        })
        .collect();
    sessions.sort_by_key(session_key);
    sessions.dedup();
    let mut owners: BTreeMap<(String, String), Vec<AgentIdV1>> = BTreeMap::new();
    for (session, agent_id) in store
        .recorded_session_agents(&sessions)
        .await
        .map_err(store_error)?
    {
        owners
            .entry(session_key(&session))
            .or_default()
            .push(agent_id);
    }
    for (agent_id, parent) in &mut recorded {
        if let RunParent::Session { session, lead } = parent {
            *lead = owners
                .get(&session_key(session))
                .and_then(|owners| sole_lead(owners, Some(agent_id)))
                .cloned();
        }
    }
    Ok(RunParents {
        parents: recorded,
        unread,
        names,
        scheduled,
        leads_not_told,
    })
}

/// The lead of a Run that recorded only a Session: the one Agent other than
/// its own recorded on it, also after that Agent went on in another Session.
pub(crate) async fn session_lead(
    store: &SqliteDomainStore,
    session: &AgentSpawnParentV1,
    child: &AgentIdV1,
) -> Result<Option<AgentIdV1>, String> {
    let recorded = store
        .recorded_session_agents(std::slice::from_ref(session))
        .await
        .map_err(store_error)?;
    Ok(sole_lead(recorded.iter().map(|(_, id)| id), Some(child)).cloned())
}

/// Older commands can record just a Session. A plain terminal pane has no
/// agent, but a command can outlive its agent's move to another Session.
pub(crate) async fn has_local_agent_parent(
    store: &SqliteDomainStore,
    request: &AgentSpawnPreviewRequestV1,
) -> Result<bool, String> {
    Ok(request.parent_agent.is_some()
        || match &request.parent {
            Some(session) => session_agent(store, session).await?.is_some(),
            None => false,
        })
}

/// The one Agent recorded on a Session, which a caller that names only the
/// Session is.
pub(crate) async fn session_agent(
    store: &SqliteDomainStore,
    session: &AgentSpawnParentV1,
) -> Result<Option<AgentIdV1>, String> {
    let recorded = store
        .recorded_session_agents(std::slice::from_ref(session))
        .await
        .map_err(store_error)?;
    Ok(sole_lead(recorded.iter().map(|(_, id)| id), None).cloned())
}

pub(crate) async fn read(
    store: &SqliteDomainStore,
    body: AgentSpawnParentsBodyV1,
) -> Result<Value, String> {
    if body.schema_version != 1 || body.agent_ids.is_empty() || body.agent_ids.len() > MAX_AGENTS {
        return Err("agent_spawn_parents_request_invalid".into());
    }
    let RunParents {
        parents, unread, ..
    } = run_parents(store, body.agent_ids).await?;
    let run_parents: Vec<Value> = parents
        .iter()
        .map(|(agent_id, parent)| json!({ "agentId": agent_id, "runParent": parent.to_json() }))
        .collect();
    Ok(json!({ "schemaVersion": 1, "runParents": run_parents, "unread": unread }))
}

fn session_key(session: &AgentSpawnParentV1) -> (String, String) {
    (session.workspace_id.clone(), session.session_id.clone())
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    fn agents(ids: &[&str]) -> Vec<AgentIdV1> {
        ids.iter().map(|id| AgentIdV1::new(*id).unwrap()).collect()
    }

    #[test]
    fn a_parent_session_names_its_lead_only_when_one_other_agent_ran_in_it() {
        let child = AgentIdV1::new("agent-child").unwrap();
        assert_eq!(
            sole_lead(&agents(&["agent-lead"]), Some(&child)).map(AgentIdV1::as_str),
            Some("agent-lead")
        );
        assert_eq!(
            sole_lead(&agents(&["agent-child", "agent-lead"]), Some(&child)).map(AgentIdV1::as_str),
            Some("agent-lead")
        );
        assert_eq!(
            sole_lead(&agents(&["agent-a", "agent-b"]), Some(&child)),
            None
        );
        assert_eq!(sole_lead(&agents(&["agent-child"]), Some(&child)), None);
        assert_eq!(sole_lead(&[], Some(&child)), None);
    }
}
