//! What a calling process says about the agent it runs as: its Agent (a Chat
//! agent's `DURE_AGENT_ID`), the exact Session it runs in, or both. A Run
//! records it as its parent (`agent_spawn_parent_claim`), and a client outbox
//! entry names its sender by it (`client_outbox`). It is a claim, not an
//! authenticated identity: every process here runs as this backend's one
//! user.
use dure_app::{AgentIdV1, AgentSpawnParentV1};
use serde::Deserialize;

use crate::agent_runtime_session_lookup::session_agent;
use crate::{ServiceState, valid_token};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CallerAgentClaimV1 {
    #[serde(default)]
    pub(crate) agent_id: Option<AgentIdV1>,
    #[serde(default)]
    pub(crate) session: Option<AgentSpawnParentV1>,
}

impl CallerAgentClaimV1 {
    /// Whether it names an Agent or a Session, and its Session, if any, is
    /// well formed.
    pub(crate) fn is_valid(&self) -> bool {
        let session_valid = self.session.as_ref().is_none_or(|session| {
            valid_token(&session.session_id) && valid_token(&session.workspace_id)
        });
        session_valid && (self.agent_id.is_some() || self.session.is_some())
    }

    /// The Agent it names: the claimed Agent, otherwise the one Agent bound
    /// to the claimed Session.
    pub(crate) async fn agent(&self, state: &ServiceState) -> Option<AgentIdV1> {
        if !self.is_valid() {
            return None;
        }
        match (&self.agent_id, &self.session) {
            (Some(agent_id), _) => Some(agent_id.clone()),
            (None, Some(session)) => {
                session_agent(state, &session.session_id, &session.workspace_id).await
            }
            (None, None) => None,
        }
    }
}
