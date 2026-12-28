//! The parent a Run records. A caller names its parent as it knows it (a
//! `parentClaim`): an Agent, the exact Session it runs in, or both. The
//! backend records the Agent and the Session that Agent's current binding
//! names at spawn time, so a client view that hasn't followed a rehost yet
//! never decides which Session a Run records. Like the plain `parent` and
//! `parentAgent` fields, the record is a Run fact that readers follow; it
//! grants no authority over either Run.
use dure_app::{
    AgentIdV1, AgentInteractionProfileV1, AgentRuntimeTransitionStore, AgentSpawnJournalReceiptV1,
    AgentSpawnParentAgentV1, AgentSpawnParentV1, AgentSpawnPreviewRequestV1, DomainStore,
};

use crate::ServiceState;
use crate::agent_runtime_session_lookup::session_owners;
use crate::caller_agent_claim::CallerAgentClaimV1;

/// The parent fields a Run's request records.
pub(crate) struct ParentFields {
    pub(crate) parent: Option<AgentSpawnParentV1>,
    pub(crate) parent_agent: Option<AgentSpawnParentAgentV1>,
}

/// Where an Agent runs now, as the backend's records name it.
pub(crate) enum CurrentBinding {
    /// Its current binding is this terminal Session.
    Terminal(AgentSpawnParentV1),
    /// It runs on a chat runtime, with no terminal Session.
    Chat,
    /// The backend manages the Agent but binds no terminal Session to it now.
    Unbound,
    /// The backend has no record of the Agent.
    Unknown,
}

/// A Run's parent as its caller names it: `--parent NAME` names an Agent
/// with the Session the client's Agent list shows; a terminal pane names only
/// its own Session; a Chat agent's tool shell names only its Agent.
pub(crate) type AgentSpawnParentClaimV1 = CallerAgentClaimV1;

impl CallerAgentClaimV1 {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.is_valid() {
            Ok(())
        } else {
            Err("agent_spawn_request_invalid".into())
        }
    }

    /// The claim as the plain fields record it, for an Agent the backend has
    /// no record of: the Session when the claim names one, otherwise the
    /// Agent. Older clients send exactly this.
    fn as_reported(&self) -> ParentFields {
        match &self.session {
            Some(session) => ParentFields {
                parent: Some(session.clone()),
                parent_agent: None,
            },
            None => ParentFields {
                parent: None,
                parent_agent: self
                    .agent_id
                    .clone()
                    .map(|agent_id| AgentSpawnParentAgentV1 { agent_id }),
            },
        }
    }

    /// Whether a recorded request holds what this claim records: the claimed
    /// Agent, or, for an Agent the backend had no record of or a Session-only
    /// claim, exactly the claimed Session. A replay of the same preview
    /// returns its Run as recorded even after the parent moved.
    fn recorded_in(&self, request: &AgentSpawnPreviewRequestV1) -> bool {
        let recorded_agent = request.parent_agent.as_ref().map(|parent| &parent.agent_id);
        let claimed_session = request.parent.is_some() && request.parent == self.session;
        match &self.agent_id {
            Some(agent_id) => {
                recorded_agent == Some(agent_id) || (recorded_agent.is_none() && claimed_session)
            }
            None => claimed_session,
        }
    }
}

impl ParentFields {
    fn of(request: &AgentSpawnPreviewRequestV1) -> Self {
        Self {
            parent: request.parent.clone(),
            parent_agent: request.parent_agent.clone(),
        }
    }
}

/// The parent a preview records for `claim`. A replay returns the parent
/// its Run recorded, when that holds this claim; a new Run records what
/// [`record`] finds now.
pub(crate) async fn for_preview(
    state: &ServiceState,
    claim: &AgentSpawnParentClaimV1,
    existing: Option<&AgentSpawnJournalReceiptV1>,
) -> Result<ParentFields, String> {
    match existing {
        Some(receipt) if claim.recorded_in(&receipt.plan.request) => {
            Ok(ParentFields::of(&receipt.plan.request))
        }
        Some(_) => Err("agent_spawn_idempotency_conflict".into()),
        None => record(state, claim).await,
    }
}

/// A caller naming just its Session may still be running a background
/// command after a move. Consult history only if the Session is unbound.
pub(crate) async fn caller_session_agent(
    state: &ServiceState,
    session: &AgentSpawnParentV1,
) -> Result<Option<AgentIdV1>, String> {
    let owners = session_owners(state, &session.session_id, Some(&session.workspace_id), 2)
        .await
        .ok_or("agent_spawn_store_failed")?;
    match owners.as_slice() {
        [owner] => Ok(Some(owner.binding.agent_id.clone())),
        [] => crate::agent_spawn_parents::session_agent(&state.store, session).await,
        _ => Ok(None),
    }
}

/// The parent a new Run records for `claim`. An Agent is recorded when the
/// backend has a record of it, with the Session its current binding names
/// (none on a chat runtime; the claimed one while it has no binding). A
/// Session-only claim records that Session and its caller when known.
/// An Agent the backend has no record of is recorded as the caller reported
/// it.
async fn record(
    state: &ServiceState,
    claim: &AgentSpawnParentClaimV1,
) -> Result<ParentFields, String> {
    let Some(agent_id) = &claim.agent_id else {
        let session = claim.session.clone();
        let parent_agent = match &session {
            Some(session) => caller_session_agent(state, session).await?,
            None => None,
        };
        return Ok(ParentFields {
            parent: session,
            parent_agent: parent_agent.map(|agent_id| AgentSpawnParentAgentV1 { agent_id }),
        });
    };
    let parent = match current_binding(state, agent_id).await {
        CurrentBinding::Terminal(session) => Some(session),
        CurrentBinding::Chat => None,
        CurrentBinding::Unbound => claim.session.clone(),
        CurrentBinding::Unknown => return Ok(claim.as_reported()),
    };
    Ok(ParentFields {
        parent,
        parent_agent: Some(AgentSpawnParentAgentV1 {
            agent_id: agent_id.clone(),
        }),
    })
}

/// The Agent's runtime selection says whether it runs on a chat runtime; its
/// checkpoint binding names its terminal Session, which a rehost or account
/// switch moves when it publishes the successor. Both are read as they stand
/// now, without waiting out an operation on the Agent: a Run started while
/// one commits records the side it read. A failed read counts as no record.
pub(crate) async fn current_binding(state: &ServiceState, agent_id: &AgentIdV1) -> CurrentBinding {
    let selection = state
        .store
        .agent_runtime_selection(agent_id)
        .await
        .ok()
        .flatten();
    if selection.as_ref().is_some_and(|selection| {
        selection.interaction_profile == AgentInteractionProfileV1::StructuredProtocol
    }) {
        return CurrentBinding::Chat;
    }
    match state
        .store
        .agent_checkpoint_binding_authority(agent_id)
        .await
    {
        Ok(Some(authority)) => CurrentBinding::Terminal(AgentSpawnParentV1 {
            session_id: authority.binding.session_id,
            workspace_id: authority.runtime_workspace_id,
        }),
        _ if selection.is_some() => CurrentBinding::Unbound,
        _ => CurrentBinding::Unknown,
    }
}
