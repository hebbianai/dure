//! The conversation an ended session's agent was on, as this backend's phone
//! hub reads it (#844): the one the agent's binding records for that exact
//! Host generation, the record `agent_runtime.final_response.read` reads a
//! stopped Agent's answer from too. The Host that reported it is gone; the
//! binding outlives it.

use super::chats::BackendChats;
use crate::ServiceState;
use crate::agent_runtime_native_io::authority_fence;
use crate::agent_runtime_session_lookup::session_owners;
use dure_phone_hub::host::RecordedConversations;
use hmux_client::SessionFence;
use std::time::Duration;

/// How long one read waits for the store. A read it outlasts says the
/// records could not be read now, and the phone offers to ask again.
const READ_WITHIN: Duration = Duration::from_secs(1);

impl RecordedConversations for BackendChats {
    fn recorded(&self, generation: &SessionFence) -> Result<Option<String>, String> {
        let backend = self.backend().map_err(|failure| failure.message)?;
        self.wait(READ_WITHIN, recorded(&backend, generation))
            .unwrap_or_else(|| Err("the records did not answer in time".to_string()))
    }
}

/// The conversation the one Agent bound to `generation`'s session records,
/// while its binding still names that exact Host generation: one rebound
/// since names another. Several Agents bound to the session name none.
async fn recorded(
    backend: &ServiceState,
    generation: &SessionFence,
) -> Result<Option<String>, String> {
    let owners = session_owners(
        backend,
        &generation.session_id,
        Some(&generation.workspace_id),
        2,
    )
    .await
    .ok_or_else(|| "the records could not be read".to_string())?;
    let Ok([owner]) = <[_; 1]>::try_from(owners) else {
        return Ok(None);
    };
    Ok((authority_fence(&owner).ok().as_ref() == Some(generation))
        .then_some(owner.binding.provider_conversation_id)
        .flatten())
}
