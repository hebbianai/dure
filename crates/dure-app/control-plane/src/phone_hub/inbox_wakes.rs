//! The messages behind Dure's inbox wakes, as this backend's phone hub names
//! them in a terminal agent's chat (#2009): the read `interaction.wake.inspect`
//! answers the app with (`orchestration_wake_inspection`), by the same exact
//! reference, with the name this backend has for each sender Agent. The app
//! names a sender from its own list of Agents; a phone has none.

use super::chats::BackendChats;
use crate::ServiceState;
use crate::interaction_wake::names_one_delivery;
use crate::orchestration_wake_inspection::WokenMessage;
use dure_app::{AgentIdV1, DomainStore as _};
use dure_hub_protocol::agent_chat::AgentChatNoticeRemote;
use dure_hub_protocol::conversation::{InboxMessage, MAX_WAKE_MESSAGES};
use dure_phone_hub::host::InboxWakes;
use std::time::Duration;

/// How long one wake's read waits for the store. A read it outlasts names no
/// message, and its row says only that one arrived.
const READ_WITHIN: Duration = Duration::from_secs(1);

impl InboxWakes for BackendChats {
    fn told(&self, reference: &str, messages: u64) -> Vec<InboxMessage> {
        if !names_one_delivery(reference) {
            return Vec::new();
        }
        let Ok(backend) = self.backend() else {
            return Vec::new();
        };
        let most = usize::try_from(messages).map_or(MAX_WAKE_MESSAGES, |messages| {
            messages.min(MAX_WAKE_MESSAGES)
        });
        self.wait(READ_WITHIN, told(&backend, reference, most))
            .unwrap_or_default()
    }
}

/// The first `most` messages of the wake that names `reference`, each with
/// its sender Agent's name here. A store that cannot read them names none.
async fn told(backend: &ServiceState, reference: &str, most: usize) -> Vec<InboxMessage> {
    let Ok(mut woken) = backend.store.orchestration_wake_messages(reference).await else {
        return Vec::new();
    };
    let mut told = Vec::new();
    for woken in woken.iter_mut().take(most) {
        if crate::child_result_delivery::requests::refresh(backend, &mut woken.interaction)
            .await
            .is_err()
        {
            continue;
        }
        let common = woken.interaction.common();
        let WokenMessage {
            sender,
            framed,
            text,
        } = WokenMessage::of(woken);
        let agent_id = sender
            .and_then(|sender| sender.agent.as_ref())
            .map(|agent| agent.as_str().to_owned());
        let agent_name = match &agent_id {
            Some(agent_id) => agent_name(backend, agent_id).await,
            None => None,
        };
        told.push(InboxMessage {
            interaction_id: common.id.as_str().to_owned(),
            agent_id,
            agent_name,
            label: sender.and_then(|sender| sender.label.clone()),
            remote: sender
                .and_then(|sender| sender.remote.as_ref())
                .map(|remote| AgentChatNoticeRemote {
                    profile_id: remote.profile_id.clone(),
                    agent_id: remote.agent_id.clone(),
                    name: remote.name.clone(),
                }),
            framed,
            title: common.title.clone(),
            text,
            truncated: false,
        });
    }
    told
}

/// The name the person knows the Agent `agent_id` by
/// ([`super::PhoneHubService::agent_name`]); none for one this backend no
/// longer has.
async fn agent_name(backend: &ServiceState, agent_id: &str) -> Option<String> {
    let agent_id = AgentIdV1::new(agent_id).ok()?;
    let agent = backend.store.agent(&agent_id).await.ok()??;
    Some(backend.phone_hub.agent_name(&backend.store, agent).await)
}
