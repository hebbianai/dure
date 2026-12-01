//! Each Run's recorded parent, with the lead Agent it names (#1054).
//!
//! A Run records the Session or the Agent it was started from, once, in its
//! immutable request. An Agent outlives its Sessions, so a client that groups
//! workers under their lead needs the Agent a parent Session belonged to,
//! also after that Session was replaced. This store names it from its own
//! journals (`recorded_session_agents`), never from names, messages or who is
//! running now. The answer has the shape a client records as `runParent`.
use std::collections::{BTreeMap, BTreeSet};

use dure_app::{AgentIdV1, AgentSpawnJournalStore, AgentSpawnParentV1};
use dure_app_sqlite::SqliteDomainStore;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_spawn_support::store_error;

/// Gated by the `agent_spawn.parents.v1` capability the control-plane
/// identity advertises.
pub(crate) const OPERATION: &str = "agent_spawn.parents";
/// The most Agents one read asks about.
const MAX_AGENTS: usize = 128;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AgentSpawnParentsBodyV1 {
    schema_version: u16,
    agent_ids: Vec<AgentIdV1>,
}

/// A Run's parent as its request recorded it.
enum RecordedParent {
    Agent(AgentIdV1),
    Session(AgentSpawnParentV1),
}

/// The parent of each requested Agent that has a Run record with one, once
/// per Agent. An Agent without a Run, or a Run started with no parent, is
/// left out. An Agent whose Run record can't be read now is listed in
/// `unread`, so one bad record never hides the others' answers.
pub(crate) async fn read(
    store: &SqliteDomainStore,
    body: AgentSpawnParentsBodyV1,
) -> Result<Value, String> {
    if body.schema_version != 1 || body.agent_ids.is_empty() || body.agent_ids.len() > MAX_AGENTS {
        return Err("agent_spawn_parents_request_invalid".into());
    }
    let mut recorded = Vec::new();
    let mut unread = Vec::new();
    let mut asked = BTreeSet::new();
    for agent_id in body.agent_ids {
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
        let parent = match (request.parent_agent, request.parent) {
            (Some(parent), _) => RecordedParent::Agent(parent.agent_id),
            (None, Some(session)) => RecordedParent::Session(session),
            (None, None) => continue,
        };
        recorded.push((agent_id, parent));
    }
    let mut sessions: Vec<AgentSpawnParentV1> = recorded
        .iter()
        .filter_map(|(_, parent)| match parent {
            RecordedParent::Session(session) => Some(session.clone()),
            RecordedParent::Agent(_) => None,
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
    let run_parents: Vec<Value> = recorded
        .into_iter()
        .map(|(agent_id, parent)| {
            let run_parent = match parent {
                RecordedParent::Agent(lead) => json!({ "agentId": lead }),
                RecordedParent::Session(session) => {
                    let lead = owners
                        .get(&session_key(&session))
                        .and_then(|owners| sole_lead(owners, &agent_id));
                    let mut run_parent = json!({
                        "sessionId": session.session_id,
                        "workspaceId": session.workspace_id,
                    });
                    if let Some(lead) = lead {
                        run_parent["leadAgentId"] = json!(lead);
                    }
                    run_parent
                }
            };
            json!({ "agentId": agent_id, "runParent": run_parent })
        })
        .collect();
    Ok(json!({ "schemaVersion": 1, "runParents": run_parents, "unread": unread }))
}

fn session_key(session: &AgentSpawnParentV1) -> (String, String) {
    (session.workspace_id.clone(), session.session_id.clone())
}

/// The one Agent other than the child recorded on its parent Session. When
/// several Agents ran in it, which of them started the child is unknown, so
/// there is no lead.
fn sole_lead<'a>(owners: &'a [AgentIdV1], child: &AgentIdV1) -> Option<&'a AgentIdV1> {
    let mut others = owners.iter().filter(|owner| *owner != child);
    let lead = others.next()?;
    others.next().is_none().then_some(lead)
}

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
            sole_lead(&agents(&["agent-lead"]), &child).map(AgentIdV1::as_str),
            Some("agent-lead")
        );
        assert_eq!(
            sole_lead(&agents(&["agent-child", "agent-lead"]), &child).map(AgentIdV1::as_str),
            Some("agent-lead")
        );
        assert_eq!(sole_lead(&agents(&["agent-a", "agent-b"]), &child), None);
        assert_eq!(sole_lead(&agents(&["agent-child"]), &child), None);
        assert_eq!(sole_lead(&[], &child), None);
    }
}
