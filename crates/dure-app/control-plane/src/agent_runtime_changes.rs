//! Which Agents' runtime changed on this backend, for the clients that show
//! them. A client that did not make a change (the desktop while the CLI
//! rehosts one of its Agents) holds a projection only the backend can
//! correct. Every commit that changes an Agent's runtime binding announces
//! that Agent here once it has committed, and a subscriber reads the Agent's
//! runtime projection again. Announcements are hints: the committed runtime
//! stays the authority, and a subscriber that may have missed some is told
//! to read again everything it shows.
use std::collections::BTreeSet;
use std::io;
use std::sync::Arc;

use dure_app::AgentIdV1;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{OwnedSemaphorePermit, broadcast};
use tokio::time::Duration;

use crate::agent_conversation_api::{serve_subscription, write_subscription_event};
use crate::{BackendDispatchError, BackendRequest, ServiceState};

pub const SUBSCRIBE_OPERATION: &str = "agent_runtime.changes.subscribe";
const TOPIC: &str = "agent_runtime.changes";
/// Announcements a subscriber may fall behind before it is told to read
/// everything again.
const CAPACITY: usize = 256;
/// Announcements within this window go out as one event: a transition
/// commits each of its stages in quick succession.
const COALESCE: Duration = Duration::from_millis(100);
/// More Agents than this in one window go out as a resync instead.
const MAX_EVENT_AGENTS: usize = 512;

/// The backend's runtime change announcements.
pub(crate) struct AgentRuntimeChanges {
    sender: broadcast::Sender<AgentIdV1>,
}

impl Default for AgentRuntimeChanges {
    fn default() -> Self {
        let (sender, _) = broadcast::channel(CAPACITY);
        Self { sender }
    }
}

/// Announces a committed change to one Agent's runtime to everyone who reads
/// it: runtime change subscribers, and readers of the Agent's chat
/// conversation. Call it after the commit; the commit is the authority.
pub(crate) async fn announce(state: &ServiceState, agent_id: &AgentIdV1) {
    // No subscriber is not a failure: nobody holds a projection to correct.
    let _ = state.agent_runtime_changes.sender.send(agent_id.clone());
    let _ = state
        .agent_conversations
        .publish_runtime_change(agent_id)
        .await;
}

/// What a subscriber is sent.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum RuntimeChangeEvent {
    /// These Agents' runtime changed.
    Changed(Vec<AgentIdV1>),
    /// Announcements were dropped: any Agent's runtime may have changed.
    Resync,
}

/// One subscriber's queue of announcements.
pub(crate) struct RuntimeChangeFeed {
    announcements: broadcast::Receiver<AgentIdV1>,
    coalesce: Duration,
}

impl RuntimeChangeFeed {
    pub(crate) fn open(state: &ServiceState) -> Self {
        Self::with_coalesce(state, COALESCE)
    }

    pub(crate) fn with_coalesce(state: &ServiceState, coalesce: Duration) -> Self {
        Self {
            announcements: state.agent_runtime_changes.sender.subscribe(),
            coalesce,
        }
    }

    /// Waits for the next change. `Err` once the backend stops announcing.
    pub(crate) async fn next(&mut self) -> Result<RuntimeChangeEvent, BackendDispatchError> {
        let mut changed = BTreeSet::new();
        let mut lagged = false;
        match self.announcements.recv().await {
            Ok(agent_id) => {
                changed.insert(agent_id);
            }
            Err(broadcast::error::RecvError::Lagged(_)) => lagged = true,
            Err(broadcast::error::RecvError::Closed) => {
                return Err(BackendDispatchError::from("agent_runtime_changes_closed"));
            }
        }
        if !self.coalesce.is_zero() {
            tokio::time::sleep(self.coalesce).await;
        }
        loop {
            match self.announcements.try_recv() {
                Ok(agent_id) => {
                    changed.insert(agent_id);
                }
                Err(broadcast::error::TryRecvError::Lagged(_)) => lagged = true,
                Err(_) => break,
            }
        }
        Ok(if lagged || changed.len() > MAX_EVENT_AGENTS {
            RuntimeChangeEvent::Resync
        } else {
            RuntimeChangeEvent::Changed(changed.into_iter().collect())
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubscribeBodyV1 {
    schema_version: u16,
}

pub(super) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<UnixStream>,
    request: BackendRequest,
) -> io::Result<()> {
    serve_subscription(
        state,
        reader,
        request,
        |state, body| async move {
            match serde_json::from_value::<SubscribeBodyV1>(body) {
                Ok(body) if body.schema_version == 1 => {}
                _ => {
                    return Err(BackendDispatchError::terminal(
                        "agent_runtime_changes_request_invalid",
                    ));
                }
            }
            Ok((
                json!({ "schemaVersion": 1 }),
                RuntimeChangeFeed::open(&state),
            ))
        },
        stream,
    )
    .await
}

async fn stream(
    state: Arc<ServiceState>,
    stream: UnixStream,
    request_id: String,
    mut feed: RuntimeChangeFeed,
    _subscription_permit: OwnedSemaphorePermit,
) -> io::Result<()> {
    let (mut reader, mut writer) = stream.into_split();
    loop {
        let event = tokio::select! {
            read = reader.read_u8() => {
                let _ = read;
                return Ok(());
            }
            event = feed.next() => event,
        };
        // The subscriber reconnects and reads everything again.
        let Ok(event) = event else {
            return Ok(());
        };
        write_subscription_event(&mut writer, &state, event_body(&request_id, event)).await?;
    }
}

fn event_body(request_id: &str, event: RuntimeChangeEvent) -> Value {
    let mut body = json!({
        "schemaVersion": 1,
        "topic": TOPIC,
        "subscriptionRequestId": request_id,
    });
    match event {
        RuntimeChangeEvent::Changed(agent_ids) => body["agentIds"] = json!(agent_ids),
        RuntimeChangeEvent::Resync => body["resync"] = json!(true),
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_name_their_topic_and_carry_either_agents_or_a_resync() {
        assert_eq!(
            event_body(
                "request-1",
                RuntimeChangeEvent::Changed(vec![
                    AgentIdV1::new("agent-1").unwrap(),
                    AgentIdV1::new("agent-2").unwrap(),
                ]),
            ),
            json!({
                "schemaVersion": 1,
                "topic": "agent_runtime.changes",
                "subscriptionRequestId": "request-1",
                "agentIds": ["agent-1", "agent-2"],
            })
        );
        assert_eq!(
            event_body("request-1", RuntimeChangeEvent::Resync),
            json!({
                "schemaVersion": 1,
                "topic": "agent_runtime.changes",
                "subscriptionRequestId": "request-1",
                "resync": true,
            })
        );
    }
}
