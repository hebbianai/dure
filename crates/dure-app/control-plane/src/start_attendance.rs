//! Whether somebody is at an agent's start to answer what its provider asks
//! once, such as Claude's question about Code Mode (#4452). The Host starts an
//! unattended agent without what the account has not agreed to; a person who
//! starts one is asked. Nothing here answers for them.

use dure_app::AgentSpawnPreviewRequestV1;

use crate::agent_spawn_support::store_error;
use crate::{ServiceState, agent_spawn_parents, agent_start};

/// Who is at a start, as whoever applies it knows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Attendance {
    /// What the Run's request says ([`unattended`]).
    Recorded,
    /// A workflow's step, whose Run records nothing of the workflow.
    Nobody,
}

/// Whether a Run's recorded request says that nobody attends its start:
/// another agent orders it, or a schedule makes it. A person can link their
/// start to an agent too. In the app and on the phone that is told by the key
/// they give the start; `dure run --parent` in a person's own terminal counts
/// as the agent's order.
pub(crate) async fn unattended(
    state: &ServiceState,
    request: &AgentSpawnPreviewRequestV1,
) -> Result<bool, String> {
    if request.parent_client.is_some() {
        return Ok(true);
    }
    // A command that outlives its agent's move names the Session it began in.
    let ordered = request.parent_agent.is_some()
        || match &request.parent {
            Some(session) => agent_spawn_parents::session_agent(&state.store, session)
                .await?
                .is_some(),
            None => false,
        };
    if ordered {
        return Ok(!agent_start::is_persons_key(&request.idempotency_key));
    }
    state
        .store
        .schedule_occurrence(&request.idempotency_key)
        .await
        .map(|occurrence| occurrence.is_some())
        .map_err(store_error)
}
