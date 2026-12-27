//! Whether somebody is at an agent's start to answer what its provider asks
//! once, such as Claude's question about Code Mode (#4452). The Host starts an
//! unattended agent without what the account has not agreed to; a person who
//! starts one is asked. Nothing here answers for them.

use dure_app::{AgentSpawnJournalReceiptV1, AgentSpawnPreviewRequestV1};

use crate::agent_spawn_support::store_error;
use crate::{ServiceState, agent_start};

/// Who is at a start, as whoever applies it knows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Attendance {
    /// What the Run's records say ([`unattended`]).
    Recorded,
    /// A workflow's step, whose Run records nothing of the workflow.
    Nobody,
}

/// Whether the Run's records say that nobody attends its start: another agent
/// or a schedule makes it. `has_note` says that a person's first note is kept
/// for it, which tells their "Reports to" from an agent's order.
pub(crate) async fn unattended(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
    has_note: bool,
) -> Result<bool, String> {
    let request = &receipt.plan.request;
    if ordered_by_agent(request) {
        // An agent's order outside a project keeps a note as a person's does.
        return Ok(request.parent_client.is_some()
            || !has_note
            || agent_start::is_cli_key(&request.idempotency_key));
    }
    state
        .store
        .schedule_occurrence(&request.idempotency_key)
        .await
        .map(|occurrence| occurrence.is_some())
        .map_err(store_error)
}

/// Whether the request names the agent that starts the Run. From the CLI that
/// is an agent's order; in the app a person can choose it too.
pub(crate) fn ordered_by_agent(request: &AgentSpawnPreviewRequestV1) -> bool {
    request.parent_client.is_some() || request.parent_agent.is_some()
}
