//! This backend's own chat agents, as its phone hub lists and drives them.
//!
//! The hub's chat module (`dure_phone_hub::agent_chat`) is the same in every
//! host. It asks the conversation service here directly, through the same
//! admission as the desktop's chat over the socket: a backend that is being
//! replaced changes nothing, and each request holds a slot and has a deadline.
//!
//! The list comes from this backend's records, not from what a screen
//! published, so it holds with the app closed and after a restart.

use crate::agent_conversation_activity::ended_cloud_turn_unconfirmed;
use crate::agent_conversation_api::{AgentConversationApiErrorV1, ReadForm};
use crate::agent_conversation_outcome::{ChatRuntime, chat_runtime};
use crate::refusal_record::Asked;
use crate::{
    BackendDispatchError, REQUEST_DEADLINE, ServiceState, WORKFLOW_REQUEST_DEADLINE,
    agent_conversation_api_error, child_result_notices, execution_result, request_execution,
};
use dure_app::{AgentIdV1, AgentRecordV1, DomainStore as _, DomainStoreErrorV1};
use dure_phone_hub::agent_chat::{
    BackendFailure, ChangeTeller, ChatBackend, ChatChanges, ChatHint,
};
use dure_phone_hub::host::{ChatAgents, LOCAL_PROFILE, ListedChats};
use dure_phone_hub::layout::{ChatAgent, SidebarLayout};
use dure_phone_hub::permission::{Asks, ENDED};
use dure_phone_hub::watched_rows::Rest;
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
    pub(super) resume_offset: std::sync::atomic::AtomicUsize,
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
            resume_offset: Default::default(),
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

    /// One request of a phone's: `work`, admitted as a client's over the socket
    /// is, with one of the phones' slots and the deadline `operation` has, no
    /// later than `within`. One that writes stops here when the phone's
    /// permission ended.
    pub(super) fn run<W>(
        &self,
        operation: &str,
        within: Duration,
        asks: Asks<'_>,
        work: impl FnOnce(Arc<ServiceState>) -> W,
    ) -> Result<Value, BackendFailure>
    where
        W: Future<Output = Result<Value, BackendDispatchError>> + Send + 'static,
    {
        self.run_full(operation, within, asks, work)
            .map_err(failure)
    }

    /// The same admission, retaining Run's refusal details and retry disposition.
    pub(super) fn run_full<W>(
        &self,
        operation: &str,
        within: Duration,
        asks: Asks<'_>,
        work: impl FnOnce(Arc<ServiceState>) -> W,
    ) -> Result<Value, BackendDispatchError>
    where
        W: Future<Output = Result<Value, BackendDispatchError>> + Send + 'static,
    {
        let (backend, permit) = self.admit(operation)?;
        let policy =
            request_execution::policy_for(operation, REQUEST_DEADLINE, WORKFLOW_REQUEST_DEADLINE)
                .within(within);
        let work = Box::pin(work(backend));
        if !asks.may_go_on() {
            return Err(BackendDispatchError::terminal("phone_not_paired").with_message(ENDED));
        }
        let started = std::time::Instant::now();
        let outcome = self.runtime.block_on(request_execution::execute(
            policy,
            permit,
            std::future::pending(),
            work,
        ));
        execution_result(operation, started.elapsed(), outcome)
    }

    pub(super) fn admit(
        &self,
        operation: &str,
    ) -> Result<(Arc<ServiceState>, tokio::sync::OwnedSemaphorePermit), BackendDispatchError> {
        let backend = self.backend.upgrade().ok_or_else(|| {
            BackendDispatchError::retry_same("recovering", "This computer's backend is closing")
        })?;
        let permit = backend.admit_request(operation, &self.slots)?;
        Ok((backend, permit))
    }

    /// Changes told by `follow`, which runs until it ends or nobody listens.
    pub(super) fn told<F>(&self, follow: impl FnOnce(ChangeTeller) -> F) -> ChatChanges
    where
        F: Future<Output = ()> + Send + 'static,
    {
        ChatChanges::told(|tell| Forwarding(self.runtime.spawn(follow(tell))))
    }

    pub(super) fn follow(&self, work: impl Future<Output = ()> + Send + 'static) -> Box<dyn Send> {
        Box::new(Forwarding(self.runtime.spawn(work)))
    }

    /// Wait for `work` for `within`. `None` when it did not end in time.
    pub(super) fn wait<T>(&self, within: Duration, work: impl Future<Output = T>) -> Option<T> {
        self.runtime
            .block_on(async { tokio::time::timeout(within, work).await })
            .ok()
    }

    pub(super) fn backend(&self) -> Result<Arc<ServiceState>, BackendFailure> {
        self.backend.upgrade().ok_or_else(|| BackendFailure {
            private_kinds: None,
            code: "recovering".to_string(),
            message: "This computer's backend is closing".to_string(),
        })
    }
}

/// What a direct chat request may do with an Agent.
enum Reach {
    /// It takes messages, also one that is dormant and wakes on the next.
    Chat,
    /// It was stopped with its last turn in a cloud unconfirmed (#4607): its
    /// conversation is read, and it takes nothing.
    Reading,
}

async fn reach_on_chat(
    backend: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<Option<Reach>, String> {
    let store = &backend.store;
    let binding = match chat_runtime(store, agent_id).await? {
        Some(
            ChatRuntime::Running(_)
            | ChatRuntime::Changing(_)
            | ChatRuntime::RepairRequired(_)
            | ChatRuntime::Dormant { .. },
        ) => return Ok(Some(Reach::Chat)),
        Some(ChatRuntime::Stopped(binding)) => binding,
        None => return Ok(None),
    };
    // An Agent that ran on this computer costs no read of its conversation.
    let failed = |error: DomainStoreErrorV1| error.to_string();
    let reads = store.agent_runs_in_cloud(agent_id).await.map_err(failed)?
        && ended_cloud_turn_unconfirmed(store, &binding)
            .await
            .map_err(failed)?
        && !store
            .removable_agents(&[agent_id.as_str()])
            .await
            .map_err(failed)?
            .is_empty()
        && store
            .scheduled_spawn_for_agent(agent_id)
            .await
            .map_err(failed)?
            .is_none();
    Ok(reads.then_some(Reach::Reading))
}

/// The chat agents the phone lists. One that was stopped is not among them,
/// unless nobody knows how its last turn in a cloud ended ([`ended`]), nor one
/// a schedule started that sleeps, so sleeping scheduled runs do not flood the
/// mobile Work list (#3595). Any other that rests is, and says since when
/// (#3928): a message wakes it.
async fn all(backend: &ServiceState) -> ListedChats {
    let Ok(possible) = backend.store.possible_chat_agents().await else {
        return unread();
    };
    let mut listed = ListedChats::default();
    // Listed unless a schedule started them.
    let mut resting = Vec::new();
    // The store names no stopped agent here.
    let told: Vec<_> = backend
        .phone_hub
        .unconfirmed_cloud_turns()
        .into_iter()
        .filter(|id| !possible.iter().any(|agent| agent.agent_id.as_str() == id))
        .collect();
    for agent in possible {
        match chat_runtime(&backend.store, &agent.agent_id).await {
            Ok(Some(
                ChatRuntime::Running(_) | ChatRuntime::Changing(_) | ChatRuntime::RepairRequired(_),
            )) => listed.agents.push(chat_agent(agent)),
            Ok(Some(ChatRuntime::Dormant {
                resting_since_ms: Some(since_ms),
                after_failure,
                ..
            })) => resting.push(ChatAgent {
                rest: u64::try_from(since_ms).ok().map(|since_ms| Rest {
                    since_ms,
                    after_failure: after_failure.is_some(),
                    at_limit: after_failure
                        .and_then(|failure| failure.reason)
                        .is_some_and(crate::limit_stop::is_limit),
                }),
                ..chat_agent(agent)
            }),
            Ok(Some(ChatRuntime::Stopped(_) | ChatRuntime::Dormant { .. }) | None) => {}
            // The others are still listed, and the phone is told that this
            // list may be short.
            Err(_) => listed.unread = Some(UNREADABLE.to_string()),
        }
    }
    match ended(backend, &told).await {
        Ok((ended, read)) => {
            resting.extend(ended);
            if !read {
                listed.unread = Some(UNREADABLE.to_string());
            }
        }
        Err(_) => listed.unread = Some(UNREADABLE.to_string()),
    }
    if resting.is_empty() {
        return listed;
    }
    match backend.store.scheduled_agents().await {
        Ok(scheduled) => listed.agents.extend(resting.into_iter().filter(|agent| {
            !scheduled
                .iter()
                .any(|scheduled| scheduled.as_str() == agent.agent_id)
        })),
        Err(_) => listed.unread = Some(UNREADABLE.to_string()),
    }
    listed
}

/// The agents of `told` that were stopped, not removed, and whether each could
/// be read. `told` are the ones whose last turn in a cloud the hub's feed read
/// as unconfirmed, so no list reads a conversation, and other stopped agents
/// cost it nothing. The next list after a feed starts, or reads that a turn was
/// settled, follows it.
async fn ended(
    backend: &ServiceState,
    told: &[String],
) -> Result<(Vec<ChatAgent>, bool), DomainStoreErrorV1> {
    if told.is_empty() {
        return Ok((Vec::new(), true));
    }
    let told: Vec<_> = told.iter().map(String::as_str).collect();
    let (mut ended, mut read) = (Vec::new(), true);
    // A removed agent's turn stays unconfirmed too.
    for agent_id in backend.store.removable_agents(&told).await? {
        let Ok(agent_id) = AgentIdV1::new(agent_id) else {
            continue;
        };
        match chat_runtime(&backend.store, &agent_id).await {
            Ok(Some(ChatRuntime::Stopped(_))) => {}
            Ok(_) => continue,
            Err(_) => {
                read = false;
                continue;
            }
        }
        match backend.store.agent(&agent_id).await {
            Ok(agent) => ended.extend(agent.map(ended_agent)),
            Err(_) => read = false,
        }
    }
    ended.sort_by(|left, right| left.agent_id.cmp(&right.agent_id));
    Ok((ended, read))
}

async fn one(backend: &ServiceState, agent_id: &AgentIdV1) -> Result<Option<ChatAgent>, String> {
    let as_listed = match reach_on_chat(backend, agent_id).await? {
        Some(Reach::Chat) => chat_agent,
        Some(Reach::Reading) => ended_agent,
        None => return Ok(None),
    };
    let agent = backend.store.agent(agent_id).await;
    Ok(agent.map_err(|error| error.to_string())?.map(as_listed))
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
        rest: None,
        ended: false,
    }
}

fn ended_agent(agent: AgentRecordV1) -> ChatAgent {
    ChatAgent {
        ended: true,
        ..chat_agent(agent)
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
        hint: Option<ChatHint>,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        let asked = operation.to_string();
        self.run(operation, within, asks, |backend| async move {
            // The phone reads Dure's notices typed (#2012, #1799, #2790),
            // each kind it doesn't know by its summary; an older phone draws
            // each as the message it was. Its own sends are the person's
            // (#2239), which the hub says.
            let origin = hint.and_then(ChatHint::input_origin);
            let mut form = ReadForm::V10;
            form.selection = hint
                .and_then(|hint| {
                    hint.selection_capability(&asked, crate::control_plane_capabilities())
                })
                .is_some();
            let send = Asked::of(&asked, &body, origin.as_ref());
            let mut answer = child_result_notices::serve(&backend, &asked, &body, form, origin)
                .await
                .unwrap_or(Err(AgentConversationApiErrorV1::RequestInvalid))
                .map_err(agent_conversation_api_error);
            // Between providers the ordinary queue says "relaunching".
            // During a handover the request ahead of this message owns
            // that restart. Report the existing queue receipt to both
            // generations of phone without trying delivery a second time.
            if asked == crate::agent_conversation_api::DELIVER_INPUT_OPERATION
                && let Ok(receipt) = &mut answer
                && receipt["delivery"] == "relaunching"
                && let Ok(session) = serde_json::from_value(body["interactionSessionId"].clone())
                && let Ok(Some(binding)) = backend.agent_conversations.binding(&session).await
                && let Ok(Some(job)) = backend.store.context_action(&binding.agent_id).await
                && job.chat.as_ref() == Some(&session)
                && !matches!(
                    job.step,
                    dure_app_sqlite::ContextStep::Failed(_)
                        | dure_app_sqlite::ContextStep::Uncertain(_)
                        | dure_app_sqlite::ContextStep::Draining
                )
            {
                receipt["delivery"] = serde_json::json!(dure_app::AgentInputDeliveryV1::Queued);
            }
            if let Some(send) = send {
                send.answered(&backend, &answer);
            }
            answer
        })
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
        Ok(self.told(|tell| async move {
            while subscription.next().await.is_some() && tell.changed() {}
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

pub(super) fn failure(error: BackendDispatchError) -> BackendFailure {
    BackendFailure {
        private_kinds: error
            .details
            .and_then(|v| serde_json::from_value(v["private_kinds"].clone()).ok()),
        code: error.code,
        message: error.message,
    }
}
