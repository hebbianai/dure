//! This backend's own chat agents, as its phone hub lists and drives them.
//!
//! The hub's chat module (`dure_phone_hub::agent_chat`) is the same in every
//! host. It asks the conversation service here directly, through the same
//! admission as the desktop's chat over the socket: a backend that is being
//! replaced changes nothing, and each request holds a slot and has a deadline.
//!
//! The list comes from this backend's records, not from what a screen
//! published, so it holds with the app closed and after a restart.

use crate::agent_conversation_api::{AgentConversationApiErrorV1, ReadForm};
use crate::agent_conversation_outcome::{ChatRuntime, chat_runtime};
use crate::{
    BackendDispatchError, REQUEST_DEADLINE, ServiceState, WORKFLOW_REQUEST_DEADLINE,
    agent_conversation_api_error, child_result_notices, execution_result, request_execution,
};
use dure_app::{AgentIdV1, AgentRecordV1, DomainStore as _};
use dure_phone_hub::agent_chat::{BackendFailure, ChatBackend, ChatChanges};
use dure_phone_hub::host::{ChatAgents, LOCAL_PROFILE, ListedChats};
use dure_phone_hub::layout::{ChatAgent, SidebarLayout};
use serde_json::Value;
use std::future::Future;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

const UNREADABLE: &str = "This computer could not read its chat agents";

/// How many requests of phones run at once. A write goes on after its phone
/// stopped waiting, and one to a provider that never answers keeps its slot.
/// So phones have their own, and never use up the desktop's.
const SLOTS: usize = 8;

pub(super) struct BackendChats {
    /// Weak: the service owns the hub.
    backend: Weak<ServiceState>,
    slots: Arc<Semaphore>,
    /// The hub answers each phone on a thread of its own, which waits here.
    runtime: Handle,
    /// The read marks a list last read (`reads.rs`): a list whose read
    /// fails serves these, so its rows don't fall back to each phone's own
    /// record for a moment. A mark only rises, so they are never ahead.
    marks: std::sync::Mutex<Option<dure_phone_hub::agent_read::Marks>>,
}

impl BackendChats {
    /// On the runtime the caller runs on.
    pub(super) fn new(backend: Weak<ServiceState>) -> Self {
        Self {
            backend,
            slots: Arc::new(Semaphore::new(SLOTS)),
            runtime: Handle::current(),
            marks: std::sync::Mutex::default(),
        }
    }

    /// Keeps `read` as the marks last read and answers it, or answers the
    /// marks last read when `read` failed.
    pub(super) fn last_marks(
        &self,
        read: Option<dure_phone_hub::agent_read::Marks>,
    ) -> Option<dure_phone_hub::agent_read::Marks> {
        let mut last = self
            .marks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match read {
            Some(marks) => {
                *last = Some(marks.clone());
                Some(marks)
            }
            None => last.clone(),
        }
    }

    /// Wait for `work` for `within`. `None` when it did not end in time.
    pub(super) fn wait<T>(&self, within: Duration, work: impl Future<Output = T>) -> Option<T> {
        self.runtime
            .block_on(async { tokio::time::timeout(within, work).await })
            .ok()
    }

    pub(super) fn backend(&self) -> Result<Arc<ServiceState>, BackendFailure> {
        self.backend.upgrade().ok_or_else(|| BackendFailure {
            code: "recovering".to_string(),
            message: "This computer's backend is closing".to_string(),
        })
    }
}

/// Whether the Agent is on the chat runtime. One that was stopped takes no
/// message, and one in a terminal is listed by its session.
async fn on_chat(backend: &ServiceState, agent_id: &AgentIdV1) -> Result<bool, String> {
    Ok(match chat_runtime(&backend.store, agent_id).await? {
        Some(ChatRuntime::Running(_) | ChatRuntime::Changing(_)) => true,
        Some(ChatRuntime::Stopped(_)) | None => false,
    })
}

async fn all(backend: &ServiceState) -> ListedChats {
    let Ok(possible) = backend.store.possible_chat_agents().await else {
        return unread();
    };
    let mut listed = ListedChats::default();
    for agent in possible {
        match on_chat(backend, &agent.agent_id).await {
            Ok(true) => listed.agents.push(chat_agent(agent)),
            Ok(false) => {}
            // The others are still listed, and the phone is told that this
            // list may be short.
            Err(_) => listed.unread = Some(UNREADABLE.to_string()),
        }
    }
    listed
}

async fn one(backend: &ServiceState, agent_id: &AgentIdV1) -> Result<Option<ChatAgent>, String> {
    if !on_chat(backend, agent_id).await? {
        return Ok(None);
    }
    let agent = backend.store.agent(agent_id).await;
    Ok(agent.map_err(|error| error.to_string())?.map(chat_agent))
}

fn unread() -> ListedChats {
    ListedChats {
        agents: Vec::new(),
        unread: Some(UNREADABLE.to_string()),
    }
}

fn chat_agent(agent: AgentRecordV1) -> ChatAgent {
    ChatAgent {
        runs_on: None,
        agent_id: agent.agent_id.to_string(),
        backend_profile_id: LOCAL_PROFILE.to_string(),
        provider_id: agent.provider_id.as_str().to_string(),
        name: Some(agent.display_name),
    }
}

impl ChatAgents for BackendChats {
    fn list(&self, _layout: &SidebarLayout, within: Duration) -> ListedChats {
        let Ok(backend) = self.backend() else {
            return unread();
        };
        self.wait(within, all(&backend)).unwrap_or_else(unread)
    }

    fn find(&self, agent_id: &str, within: Duration) -> Result<Option<ChatAgent>, String> {
        let Ok(agent_id) = AgentIdV1::new(agent_id) else {
            return Ok(None);
        };
        let backend = self.backend().map_err(|failure| failure.message)?;
        self.wait(within, one(&backend, &agent_id))
            .unwrap_or_else(|| Err(String::new()))
            .map_err(|_| UNREADABLE.to_string())
    }
}

impl ChatBackend for BackendChats {
    fn request(
        &self,
        _profile_id: &str,
        operation: &str,
        body: Value,
        within: Duration,
        origin: Option<dure_app::AgentInputOriginV1>,
        asks: dure_phone_hub::permission::Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        let backend = self.backend()?;
        let permit = backend
            .admit_request(operation, &self.slots)
            .map_err(failure)?;
        let policy =
            request_execution::policy_for(operation, REQUEST_DEADLINE, WORKFLOW_REQUEST_DEADLINE)
                .within(within);
        let operation = operation.to_string();
        let work = Box::pin(async move {
            // The phone reads Dure's notices typed (#2012, #1799); an older
            // phone draws each as the message it was. Its own sends are the
            // person's (#2239), which the hub says.
            child_result_notices::serve(&backend, &operation, &body, ReadForm::V9, origin)
                .await
                .unwrap_or(Err(AgentConversationApiErrorV1::RequestInvalid))
                .map_err(agent_conversation_api_error)
        });
        if !asks.may_go_on() {
            return Err(BackendFailure {
                code: "phone_not_paired".into(),
                message: dure_phone_hub::permission::ENDED.into(),
            });
        }
        let outcome = self.runtime.block_on(request_execution::execute(
            policy,
            permit,
            std::future::pending(),
            work,
        ));
        execution_result(outcome).map_err(failure)
    }

    fn subscribe(
        &self,
        _profile_id: &str,
        body: Value,
        within: Duration,
    ) -> Result<ChatChanges, BackendFailure> {
        let backend = self.backend()?;
        let mut subscription = self
            .wait(within, backend.agent_conversations.subscribe(&body))
            .ok_or_else(BackendFailure::deadline_exceeded)?
            .map_err(|error| failure(agent_conversation_api_error(error)))?;
        Ok(ChatChanges::told(|tell| {
            Forwarding(self.runtime.spawn(async move {
                while subscription.next().await.is_some() && tell.changed() {}
            }))
        }))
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
