//! This backend's own chat agents, as its phone hub lists and drives them.
//!
//! The hub's chat module (`dure_phone_hub::agent_chat`) is the same in every
//! host. It asks the conversation service here directly: the same operations
//! the desktop's chat asks over the socket, with the same codes back.
//!
//! The list comes from this backend's records, not from what a screen
//! published, so it holds with the app closed and after a restart.

use crate::agent_conversation_api::AgentConversationApi;
use crate::agent_conversation_outcome::{ChatRuntime, chat_runtime};
use crate::{BackendDispatchError, agent_conversation_api_error};
use dure_app::{AgentIdV1, AgentTimelineStore as _, DomainStore as _};
use dure_app_sqlite::SqliteDomainStore;
use dure_phone_hub::agent_chat::{BackendFailure, ChatBackend, ChatChanges};
use dure_phone_hub::host::ChatAgents;
use dure_phone_hub::layout::ChatAgent;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::mpsc;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

/// The profile clients know this backend by on its own computer.
const LOCAL_PROFILE: &str = "local";
const PAGE: usize = 256;
const UNREADABLE: &str = "This computer could not read its chat agents";

pub(super) struct BackendChats {
    store: Arc<SqliteDomainStore>,
    conversations: Arc<AgentConversationApi<SqliteDomainStore>>,
    /// The hub answers each phone on a thread of its own, which waits here.
    runtime: Handle,
}

impl BackendChats {
    /// On the runtime the caller runs on.
    pub(super) fn new(
        store: Arc<SqliteDomainStore>,
        conversations: Arc<AgentConversationApi<SqliteDomainStore>>,
    ) -> Self {
        Self {
            store,
            conversations,
            runtime: Handle::current(),
        }
    }

    /// The Agent while it is on the chat runtime. One that was stopped takes
    /// no message, and one in a terminal is listed by its session.
    async fn listed(&self, agent_id: &AgentIdV1) -> Result<Option<ChatAgent>, String> {
        let on_chat = match chat_runtime(&self.store, agent_id).await? {
            Some(ChatRuntime::Running(_) | ChatRuntime::Changing(_)) => true,
            Some(ChatRuntime::Stopped(_)) | None => false,
        };
        if !on_chat {
            return Ok(None);
        }
        let agent = self
            .store
            .agent(agent_id)
            .await
            .map_err(|error| error.to_string())?;
        Ok(agent.map(|agent| ChatAgent {
            agent_id: agent.agent_id.to_string(),
            backend_profile_id: LOCAL_PROFILE.to_string(),
            provider_id: agent.provider_id.as_str().to_string(),
            name: Some(agent.display_name),
        }))
    }

    async fn all(&self) -> Result<Vec<ChatAgent>, String> {
        let mut agents = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .store
                .agent_interactions(after.as_ref(), PAGE)
                .await
                .map_err(|error| error.to_string())?;
            for binding in &page {
                // One Agent whose records disagree for a moment does not take
                // the others away; it is listed again at the next read.
                if let Ok(Some(agent)) = self.listed(&binding.agent_id).await {
                    agents.push(agent);
                }
            }
            match page.last() {
                Some(last) if page.len() == PAGE => {
                    after = Some(last.interaction_session_id.clone());
                }
                _ => return Ok(agents),
            }
        }
    }
}

impl ChatAgents for BackendChats {
    fn list(&self) -> Result<Vec<ChatAgent>, String> {
        self.runtime
            .block_on(self.all())
            .map_err(|_| UNREADABLE.to_string())
    }

    fn find(&self, agent_id: &str) -> Result<Option<ChatAgent>, String> {
        let Ok(agent_id) = AgentIdV1::new(agent_id) else {
            return Ok(None);
        };
        self.runtime
            .block_on(self.listed(&agent_id))
            .map_err(|_| UNREADABLE.to_string())
    }
}

impl ChatBackend for BackendChats {
    fn request(
        &self,
        _profile_id: &str,
        operation: &str,
        body: Value,
    ) -> Result<Value, BackendFailure> {
        self.runtime
            .block_on(Box::pin(self.conversations.dispatch(operation, &body)))
            .unwrap_or(Err(
                crate::agent_conversation_api::AgentConversationApiErrorV1::RequestInvalid,
            ))
            .map_err(|error| failure(agent_conversation_api_error(error)))
    }

    fn subscribe(&self, _profile_id: &str, body: Value) -> Result<ChatChanges, BackendFailure> {
        let mut subscription = self
            .runtime
            .block_on(self.conversations.subscribe(&body))
            .map_err(|error| failure(agent_conversation_api_error(error)))?;
        // A change carries no text, so one that waits stands for all that
        // follow it.
        let (changed, changes) = mpsc::sync_channel(1);
        let forwarding = self.runtime.spawn(async move {
            while subscription.next().await.is_some() {
                let event = json!({ "kind": "event" });
                if let Err(mpsc::TrySendError::Disconnected(_)) = changed.try_send(event) {
                    return;
                }
            }
        });
        Ok(ChatChanges::new(changes, Forwarding(forwarding)))
    }
}

/// Ends the forwarding with the watch it serves.
struct Forwarding(JoinHandle<()>);

impl Drop for Forwarding {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn failure(error: BackendDispatchError) -> BackendFailure {
    BackendFailure {
        code: error.code,
        message: error.message,
    }
}
