//! Which Agents' runtime changed on this backend, for the clients that show
//! them. A client that did not make a change (the desktop while the CLI
//! rehosts one of its Agents) holds a projection only the backend can
//! correct. Every commit that changes an Agent's runtime binding announces
//! that Agent here once it has committed, and a subscriber reads the Agent's
//! runtime projection again ([`crate::agent_change_feed`]).
use std::io;
use std::sync::Arc;

use dure_app::AgentIdV1;
use dure_backend_client::local_stream::LocalStream;
use tokio::io::BufReader;

use crate::agent_change_feed::{self, AgentChangeTopic};
use crate::{BackendRequest, ServiceState};

pub const SUBSCRIBE_OPERATION: &str = "agent_runtime.changes.subscribe";

/// The backend's runtime change announcements.
pub(crate) fn topic() -> AgentChangeTopic {
    AgentChangeTopic::new(
        "agent_runtime.changes",
        "agent_runtime_changes_request_invalid",
        "agent_runtime_changes_closed",
    )
}

/// Announces a committed change to one Agent's runtime to everyone who reads
/// it: runtime change subscribers, and readers of the Agent's chat
/// conversation. Call it after the commit; the commit is the authority.
pub(crate) async fn announce(state: &ServiceState, agent_id: &AgentIdV1) {
    state.compactions.runtime_changed(agent_id);
    state.agent_runtime_changes.announce(agent_id);
    state.pull_requests.observations().failures.resume(agent_id);
    // What the Work list says of a message can turn on where its Agent runs,
    // or on its stop: open lists and pages read again.
    state.phone_hub.personal_progress.invalidate();
    let _ = state
        .agent_conversations
        .publish_runtime_change(agent_id)
        .await;
}

pub(super) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<LocalStream>,
    request: BackendRequest,
) -> io::Result<()> {
    agent_change_feed::handle_subscription(state, reader, request, |state| {
        &state.agent_runtime_changes
    })
    .await
}
