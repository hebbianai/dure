//! The conversation an ended session's agent was on, as this backend's phone
//! hub reads it (#844): the one the agent's binding records for that exact
//! Host generation, the record `agent_runtime.final_response.read` reads a
//! stopped Agent's answer from too. The Host that reported it is gone; the
//! binding outlives it.

use super::chats::BackendChats;
use crate::ServiceState;
use crate::agent_runtime_session_lookup::session_owner;
use dure_phone_hub::host::RecordedConversations;
use hmux_client::SessionDescriptor;
use std::time::Duration;

/// How long one read waits for the store. A read it outlasts reads as no
/// record, and the phone says there is none to show.
const READ_WITHIN: Duration = Duration::from_secs(1);

impl RecordedConversations for BackendChats {
    fn recorded(&self, session: &SessionDescriptor) -> Option<String> {
        let backend = self.backend().ok()?;
        self.wait(READ_WITHIN, recorded(&backend, session))
            .flatten()
    }
}

/// The conversation the one Agent bound to `session` records, while its
/// binding still names that exact Host generation: one rebound since names
/// another session's conversation.
async fn recorded(backend: &ServiceState, session: &SessionDescriptor) -> Option<String> {
    let owner = session_owner(backend, &session.session_id, &session.workspace_id).await?;
    (owner.terminal_epoch == session.terminal_epoch)
        .then_some(owner.binding.provider_conversation_id)
        .flatten()
}
