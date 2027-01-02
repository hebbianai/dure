//! A phone reads and drives one chat-owned agent's conversation (#562).
//!
//! # Who decides what
//!
//! - **The backend** owns the timeline, the turns, the queue and the pending
//!   requests (`agent_conversation.*`). This module asks it exactly what the
//!   desktop's structured chat asks (`src/lib/ipc/dureAgentConversation.ts`),
//!   on the backend profile the agent is listed with.
//! - **Where a message goes** is the backend's decision
//!   (`agent_conversation.deliver_input`), as for `dure send` and the desktop
//!   chat: it steers the running turn, starts one when none runs, or waits in
//!   the conversation's queue. A backend without it gets the rule in
//!   `agent_chat_delivery`. It goes in 0.4.0.
//! - **This module** routes (this box, the agents its host lists),
//!   projects the timeline to what may cross to the phone
//!   (`dure_hub_protocol::agent_chat`), and names the backend ids after the
//!   phone's action id (`agent_chat_delivery::PressIds`), so a
//!   retried press finds what it already did instead of doing it twice.
//! - **A watch** ([`serve_watch`]) holds the same `agent_conversation`
//!   subscription the desktop's chat holds and tells the phone only *that*
//!   the conversation changed, coalesced ([`WatchPace`]); the phone reads the
//!   page again with `AgentChatTimelineV1`. No text rides the watch, so the
//!   projection above stays the only thing that crosses.

use super::agent_chat_context::context_usage;
pub use super::agent_chat_context::{ContextBackoff, SELECTION_CAPABILITY};
use super::agent_chat_delivery::{InputIds, Outcome, PressIds, delivered, recorded, settle};
use super::agent_chat_request::{permission_for_phone, reconnect_for_phone, takes_phone_allow};
use super::conversation::BoxRoute;
use super::host::ChatAgents;
use super::permission::{Asks, PhonePermission};
use super::server::ConnectionRegistration;
use super::shown_text::{shown_provider_words, shown_token};
use dure_app::{
    AgentClientMessageIdV1, AgentCloudChangesWaitingV1, AgentCloudRepositoryV1,
    AgentCloudResultStateV1, AgentCloudResultV1, AgentCompactionTriggerV1,
    AgentConversationSummaryV1, AgentDeletedMessageV1, AgentDeletedMessageWasV1,
    AgentInputOriginV1, AgentInputReceiptV1, AgentInteractionBindingV1, AgentNoticeKindV1,
    AgentNoticeV1, AgentPendingAnswerReceiptV1, AgentPendingAnswerStateV1,
    AgentPendingRequestKindV1, AgentPendingRequestV1, AgentSkippedHooksV1, AgentTimelineItemBodyV1,
    AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1, AgentTimelinePageV1,
    AgentTimelineReadV1, AgentTimelineTextKindV1, AgentTimelineToolStateV1,
    AgentTurnFailureCauseV1, AgentTurnFailureReasonV1, failed_turn_only_message, waiting_prompts,
    without_cut_notice,
};
use dure_hub_protocol::agent_chat::{
    AgentChatAddressWarning, AgentChatAnswer, AgentChatBranchSeenBy, AgentChatChangesPlace,
    AgentChatContext, AgentChatContextUsage, AgentChatDelivery, AgentChatItem, AgentChatItemNotice,
    AgentChatLatestFailure, AgentChatNoticePart, AgentChatNoticeRemote, AgentChatNoticeSender,
    AgentChatOption, AgentChatPending, AgentChatPendingKind, AgentChatQuestion, AgentChatQueued,
    AgentChatRefusal, AgentChatRefusalReason, AgentChatRole, AgentChatSkippedHook, AgentChatStatus,
    AgentChatTimeline, AgentChatToolState, AgentChatTurn, HUB_AGENT_CHAT_VERSION,
    HubAgentChatActionResult, HubAgentChatContextResult, HubAgentChatTimelineResult,
    HubAgentChatWatchEvent, MAX_AGENT_CHAT_ITEMS, MAX_AGENT_CHAT_LABEL_BYTES, encode_action,
    encode_context, encode_timeline, encode_watch_event, valid_action_id,
};
use dure_hub_protocol::conversation::normalize_agent_prompt;
use dure_hub_protocol::frame::FrameError;
use dure_hub_protocol::hello::{AlertText, HubRequest};
use dure_hub_protocol::watch::{self, Change, Changes, Ender, WatchPace};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// A failed backend request, by the backend's or the transport's code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendFailure {
    pub private_kinds: Option<Vec<String>>,
    pub code: String,
    pub message: String,
}

impl BackendFailure {
    /// The phone's wait ended before the request did. The code is the
    /// backend's own for a request it gave up on.
    pub fn deadline_exceeded() -> Self {
        Self {
            private_kinds: None,
            code: "backend_request_deadline_exceeded".to_string(),
            message: "The agent did not answer in time".to_string(),
        }
    }

    /// The agent is on a backend only the desktop app reaches, and the app was
    /// not asked: nothing was done.
    pub fn screen_unreachable() -> Self {
        Self {
            private_kinds: None,
            code: SCREEN_UNREACHABLE.to_string(),
            message: "This agent is reached only while Dure is open".to_string(),
        }
    }
}

const SCREEN_UNREACHABLE: &str = "screen_unreachable";

/// The operation that decides where a message goes.
const DELIVER_INPUT: &str = "agent_conversation.deliver_input";

/// How the app says it did not send a request: it does not know the
/// operation, or the backend does not declare it. It goes in 0.4.0.
const NOT_SENT: [&str; 2] = [
    "backend_transport_operation_unsupported",
    "backend_transport_capability_missing",
];

/// Optional information for a single backend request, outside its versioned body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatHint {
    Input(AgentInputOriginV1),
    Selection,
}

impl ChatHint {
    pub fn input_origin(self) -> Option<AgentInputOriginV1> {
        match self {
            Self::Input(origin) => Some(origin),
            Self::Selection => None,
        }
    }

    /// An older remote backend still serves the ordinary read.
    pub fn selection_capability(
        self,
        operation: &str,
        declared: &[String],
    ) -> Option<&'static str> {
        (self == Self::Selection
            && operation == "agent_conversation.read"
            && declared.iter().any(|name| name == SELECTION_CAPABILITY))
        .then_some(SELECTION_CAPABILITY)
    }
}

/// The side that carries one request to a backend profile and returns the
/// operation's result. The desktop's backend transport in the app; the
/// conversation service itself in the backend; a script in the tests.
///
/// Each waits no longer than `within` ([`BackendFailure::deadline_exceeded`]).
/// The hub answers a phone on a thread of its own, so a provider that never
/// answers must not hold it. A write that was started may still be done.
pub trait ChatBackend: Send + Sync {
    /// `ChatHint::Input` marks turn input as the person's own message (#2239): the
    /// writes of a phone's send carry it, and nothing else the hub asks. What `asks`
    /// writes is asked again right before the backend gets it.
    fn request(
        &self,
        profile_id: &str,
        operation: &str,
        body: Value,
        within: Duration,
        hint: Option<ChatHint>,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure>;
    /// Subscribe to one conversation (`agent_conversation.subscribe`), the
    /// way the desktop's chat subscribes.
    fn subscribe(
        &self,
        profile_id: &str,
        body: Value,
        within: Duration,
    ) -> Result<ChatChanges, BackendFailure>;
}

/// One open subscription to an agent's conversation. Each message is one the
/// backend transport delivers to the desktop's chat: an `event` (the
/// conversation changed, or must be read afresh) or the `error` that ends it.
/// Dropping it ends the subscription, and letting go of the subscription ends
/// the messages.
pub struct ChatChanges {
    events: Receiver<Value>,
    subscription: Arc<Mutex<Option<Box<dyn Send>>>>,
}

impl ChatChanges {
    /// `subscription` is held until this is dropped or ended.
    pub fn new(events: Receiver<Value>, subscription: impl Send + 'static) -> Self {
        Self {
            events,
            subscription: Arc::new(Mutex::new(Some(Box::new(subscription)))),
        }
    }

    /// Changes told by what `follow` starts. What it returns is held until
    /// this is dropped or ended.
    pub fn told<S: Send + 'static>(follow: impl FnOnce(ChangeTeller) -> S) -> Self {
        let (changed, changes) = sync_channel(1);
        Self::new(changes, follow(ChangeTeller(changed)))
    }
}

/// Tells a [`ChatChanges`] that the conversation changed. Dropping it ends it.
pub struct ChangeTeller(SyncSender<Value>);

impl ChangeTeller {
    /// A change carries no text, so one that waits stands for all that follow
    /// it. Returns whether anyone still listens.
    pub fn changed(&self) -> bool {
        !matches!(
            self.0.try_send(json!({ "kind": "event" })),
            Err(TrySendError::Disconnected(_))
        )
    }
}

impl Changes for ChatChanges {
    fn next(&self, wait: Duration) -> Change {
        match self.events.recv_timeout(wait) {
            Ok(message) if message.get("kind").and_then(Value::as_str) == Some("event") => {
                Change::Changed
            }
            Ok(_) | Err(RecvTimeoutError::Disconnected) => Change::Ended,
            Err(RecvTimeoutError::Timeout) => Change::Silent,
        }
    }

    /// It doesn't hold the subscription: that goes with the watch, also while
    /// the watch's connection is still there.
    fn ender(&self) -> Ender {
        let subscription = Arc::downgrade(&self.subscription);
        Box::new(move || {
            let held = subscription.upgrade().and_then(|subscription| {
                let mut held = subscription.lock().unwrap_or_else(PoisonError::into_inner);
                held.take()
            });
            drop(held);
        })
    }
}

/// One write the phone asks for, named by its press. A message's text is
/// already normalized (`normalize_agent_prompt`) when it gets here.
#[derive(Clone, Copy, Debug)]
pub enum ChatAction<'a> {
    Send {
        text: &'a str,
    },
    AlertSend {
        text: AlertText<&'a str>,
        interaction_session_id: &'a str,
    },
    Interrupt {
        turn_id: &'a str,
    },
    Answer {
        expected_interaction_session_id: Option<&'a str>,
        request_id: &'a str,
        answer: &'a AgentChatAnswer,
        shows_chat_diffs: bool,
    },
}

/// The side that answers the phone's chat requests.
pub trait AgentChatSink: Send + Sync {
    fn context(&self, agent_id: &str) -> AgentChatContext;
    fn timeline(
        &self,
        agent_id: &str,
        before: Option<u64>,
        limit: Option<u32>,
        shows_chat_diffs: bool,
        shows_chat_context: bool,
    ) -> HubAgentChatTimelineResult;
    fn act(
        &self,
        agent_id: &str,
        action_id: &str,
        action: ChatAction<'_>,
        permission: &PhonePermission,
    ) -> HubAgentChatActionResult;
    /// Subscribe to the agent's conversation for a watch.
    fn watch(&self, agent_id: &str) -> Result<ChatChanges, (AgentChatRefusal, String)>;
}

type Refusal = (AgentChatRefusal, String);

/// Whether this desktop serves chat for `route`'s box: only its own box, and
/// only with a sink.
fn admitted(
    sink: Option<&dyn AgentChatSink>,
    route: BoxRoute,
) -> Result<&dyn AgentChatSink, Refusal> {
    match route {
        BoxRoute::Remote => Err((
            AgentChatRefusal::RemoteUnsupported,
            "Chat for agents on remote hosts is not served yet".to_string(),
        )),
        BoxRoute::Unknown => Err((
            AgentChatRefusal::AgentNotFound,
            "This desktop serves no such agent".to_string(),
        )),
        BoxRoute::Local => sink.ok_or((
            AgentChatRefusal::Unavailable,
            "This desktop cannot serve agent chat".to_string(),
        )),
    }
}

/// What the phone's greeting says it can take. A phone from before a field
/// says nothing of it and gets the timeline it knows.
#[derive(Clone, Copy, Debug, Default)]
pub struct PhoneTakes {
    pub chat_diffs: bool,
    pub chat_context: bool,
    pub cloud_changes: bool,
    pub deleted_messages: bool,
    pub chat_alerts: bool,
}

/// Answer one chat request as its frame, or `None` for any other request.
///
/// Only this desktop's own box serves chat, and only with a sink. `route`
/// names a box the way `Attach` does.
pub fn answer_request(
    sink: Option<&dyn AgentChatSink>,
    route: impl Fn(&str) -> BoxRoute,
    request: &HubRequest,
    permission: &PhonePermission,
    takes: PhoneTakes,
) -> Option<Result<Vec<u8>, FrameError>> {
    answer_request_for_device(sink, route, request, permission, takes, "", None, None)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn answer_request_for_device(
    sink: Option<&dyn AgentChatSink>,
    route: impl Fn(&str) -> BoxRoute,
    request: &HubRequest,
    permission: &PhonePermission,
    takes: PhoneTakes,
    device_id: &str,
    notices: Option<&crate::notice::NoticeStore>,
    alert_wakes: Option<&dyn crate::alerts::AlertWakeObserver>,
) -> Option<Result<Vec<u8>, FrameError>> {
    let shows_chat_diffs = takes.chat_diffs;
    let admit = |box_id: &str| admitted(sink, route(box_id));
    struct ChatAnswerGuard<'a> {
        wakes: &'a dyn crate::alerts::AlertWakeObserver,
        device_id: &'a str,
        agent_id: &'a str,
        request_id: &'a str,
        finished: bool,
    }
    impl<'a> ChatAnswerGuard<'a> {
        fn begin(
            wakes: &'a dyn crate::alerts::AlertWakeObserver,
            device_id: &'a str,
            agent_id: &'a str,
            request_id: &'a str,
        ) -> Self {
            wakes.begin_chat_answer(device_id, agent_id, request_id);
            Self {
                wakes,
                device_id,
                agent_id,
                request_id,
                finished: false,
            }
        }
        fn finish(mut self, applied: bool) {
            self.finished = true;
            self.wakes
                .finish_chat_answer(self.device_id, self.agent_id, self.request_id, applied);
        }
    }
    impl Drop for ChatAnswerGuard<'_> {
        fn drop(&mut self) {
            if !self.finished {
                self.wakes.finish_chat_answer(
                    self.device_id,
                    self.agent_id,
                    self.request_id,
                    false,
                );
            }
        }
    }
    let act = |box_id: &str, agent_id: &str, action_id: &str, action: ChatAction<'_>| {
        let is_send = matches!(
            action,
            ChatAction::Send { .. } | ChatAction::AlertSend { .. }
        );
        let answered_request_id = match action {
            ChatAction::Answer { request_id, .. } => Some(request_id),
            _ => None,
        };
        let mut answer_guard = answered_request_id
            .filter(|_| !device_id.is_empty() && route(box_id) == BoxRoute::Local)
            .and_then(|request_id| {
                alert_wakes
                    .map(|wakes| ChatAnswerGuard::begin(wakes, device_id, agent_id, request_id))
            });
        let result = match admit(box_id) {
            Ok(_) if !valid_action_id(action_id) => HubAgentChatActionResult::refused(
                AgentChatRefusal::InvalidRequest,
                "The press has no valid name",
            ),
            Ok(sink) => sink.act(agent_id, action_id, action, permission),
            Err((code, detail)) => HubAgentChatActionResult::refused(code, detail),
        };
        if let Some(guard) = answer_guard.take() {
            guard.finish(result.state == dure_hub_protocol::agent_chat::AgentChatActionState::Done);
        }
        if is_send
            && matches!(
                result.state,
                dure_hub_protocol::agent_chat::AgentChatActionState::Done
                    | dure_hub_protocol::agent_chat::AgentChatActionState::Unknown
            )
            && let Some(notices) = notices
        {
            notices.activity().record_prompt(agent_id);
        }
        encode_action(&result)
    };
    Some(match request {
        HubRequest::AgentChatContextV1 { box_id, agent_id } => {
            let context = match admit(box_id) {
                Ok(sink) => sink.context(agent_id),
                Err((code, _)) => AgentChatContext::Refused { code },
            };
            encode_context(&HubAgentChatContextResult {
                hub_agent_chat_version: HUB_AGENT_CHAT_VERSION,
                context,
            })
        }
        HubRequest::AgentChatTimelineV1 {
            box_id,
            agent_id,
            before,
            limit,
            person_views,
        } => {
            let mut result = match admit(box_id) {
                Ok(sink) => sink.timeline(
                    agent_id,
                    *before,
                    *limit,
                    shows_chat_diffs,
                    takes.chat_context,
                ),
                Err((code, detail)) => HubAgentChatTimelineResult::refused(code, detail),
            };
            if let Some(timeline) = &mut result.timeline {
                timeline.items.retain(|item| match item {
                    AgentChatItem::CloudChanges { .. } => takes.cloud_changes,
                    AgentChatItem::MessageDeleted { .. } => takes.deleted_messages,
                    _ => true,
                });
            }
            if !takes.chat_alerts
                && let Some(timeline) = &mut result.timeline
            {
                timeline.interaction_session_id = None;
            }
            if before.is_none()
                && *person_views != Some(false)
                && result.outcome
                    == dure_hub_protocol::agent_chat::AgentChatTimelineOutcome::Timeline
                && let Some(notices) = notices
            {
                notices.activity().record_read(device_id, agent_id);
            }
            encode_timeline(&result)
        }
        // The same normalization the phone applied, so both sides agree on
        // the bytes and the limit; the refusal names the limit.
        HubRequest::AgentChatSendV1 {
            box_id,
            agent_id,
            action_id,
            text,
        }
        | HubRequest::AgentChatAlertSendV1 {
            box_id,
            agent_id,
            action_id,
            text: AlertText(text),
            ..
        } => match normalize_agent_prompt(text) {
            Ok(text) => act(
                box_id,
                agent_id,
                action_id,
                match request {
                    HubRequest::AgentChatAlertSendV1 {
                        interaction_session_id,
                        ..
                    } => ChatAction::AlertSend {
                        text: AlertText(&text),
                        interaction_session_id,
                    },
                    _ => ChatAction::Send { text: &text },
                },
            ),
            Err(error) => encode_action(&HubAgentChatActionResult::refused(
                AgentChatRefusal::InvalidRequest,
                error.to_string(),
            )),
        },
        HubRequest::AgentChatInterruptV1 {
            box_id,
            agent_id,
            action_id,
            turn_id,
        } => act(
            box_id,
            agent_id,
            action_id,
            ChatAction::Interrupt { turn_id },
        ),
        HubRequest::AgentChatAnswerV1 {
            box_id,
            agent_id,
            action_id,
            request_id,
            answer,
        } => act(
            box_id,
            agent_id,
            action_id,
            ChatAction::Answer {
                expected_interaction_session_id: None,
                request_id,
                answer,
                shows_chat_diffs,
            },
        ),
        HubRequest::AgentChatAlertAnswerV1 {
            box_id,
            agent_id,
            action_id,
            interaction_session_id,
            request_id,
            answer,
        } => act(
            box_id,
            agent_id,
            action_id,
            ChatAction::Answer {
                expected_interaction_session_id: Some(interaction_session_id),
                request_id,
                answer,
                shows_chat_diffs,
            },
        ),
        _ => return None,
    })
}

/// The pace a chat-owned agent's watch is served at: a streamed answer is
/// told five times a second.
pub const WATCH_PACE: WatchPace = WatchPace {
    coalesce: Duration::from_millis(200),
    quiet: WatchPace::QUIET,
};

/// Serve one `AgentChatWatchV1` stream until the subscription ends or the
/// phone goes away. `route` names the request's box the way `Attach` does.
pub(crate) fn serve_watch(
    out: &mut impl Write,
    connection: Option<&ConnectionRegistration>,
    sink: Option<&dyn AgentChatSink>,
    route: BoxRoute,
    agent_id: &str,
    pace: WatchPace,
    contexts: Option<&dyn crate::agent_context::AgentContexts>,
) {
    match admitted(sink, route).and_then(|sink| sink.watch(agent_id)) {
        Ok(changes) => crate::agent_context::serve(
            connection,
            Box::new(changes),
            pace,
            contexts,
            crate::agent_context::Target::Chat(agent_id),
            |signal, agent_load| {
                watch::tell(
                    out,
                    encode_watch_event(&HubAgentChatWatchEvent {
                        agent_load,
                        ..HubAgentChatWatchEvent::signal(signal)
                    }),
                )
            },
        ),
        Err((code, detail)) => {
            let _ = watch::tell(
                out,
                encode_watch_event(&HubAgentChatWatchEvent::refused(code, detail)),
            );
        }
    }
}

/// The chat-owned agents this hub lists, served from their backend profile.
pub struct BackendAgentChats {
    pub agents: Arc<dyn ChatAgents>,
    pub backend: Arc<dyn ChatBackend>,
    /// The clock `requestedAtMs` is read from.
    pub now_ms: fn() -> i64,
    /// How long one phone request may take, with everything it asks
    /// (`roundtrip::ROUND_TRIP_DEADLINE`).
    pub deadline: Duration,
    pub context_backoff: ContextBackoff,
}

impl BackendAgentChats {
    /// One phone request, from now on.
    fn asked(&self) -> Asked<'_> {
        Asked {
            chats: self,
            until: Instant::now() + self.deadline,
            permission: None,
        }
    }
}

/// One phone request. Everything it asks shares one deadline, so the phone is
/// answered before it gives up on the connection.
struct Asked<'a> {
    chats: &'a BackendAgentChats,
    until: Instant,
    /// What its writes need ([`Asked::write_call`]). None where it only reads.
    permission: Option<&'a PhonePermission>,
}

/// The agent's binding and the profile its conversation lives on.
struct Bound {
    profile_id: String,
    binding: AgentInteractionBindingV1,
    /// The agent [ended](crate::layout::ChatAgent::ended).
    ended: bool,
}

impl Bound {
    fn reports_context(&self) -> bool {
        matches!(self.binding.provider_id.as_str(), "claude" | "codex")
    }
}

type ChatPage = (AgentTimelinePageV1, bool, Option<AgentChatContextUsage>);

/// The only operations a chat can ask for without write permission.
enum ChatRead {
    Inspect,
    Timeline {
        selection: bool,
    },
    /// Only for a backend without `deliver_input`. It goes in 0.4.0.
    InspectInput,
}

impl Asked<'_> {
    /// What is left of the wait. Nothing new is started once it is over.
    fn within(&self) -> Result<Duration, BackendFailure> {
        match self.until.saturating_duration_since(Instant::now()) {
            Duration::ZERO => Err(BackendFailure::deadline_exceeded()),
            within => Ok(within),
        }
    }

    /// Every write of the request goes through here, and asks whether it may right
    /// before it does.
    fn write_call(
        &self,
        profile_id: &str,
        operation: &str,
        body: Value,
        origin: Option<AgentInputOriginV1>,
    ) -> Result<Value, BackendFailure> {
        let ended = || BackendFailure {
            private_kinds: None,
            code: "phone_not_paired".into(),
            message: crate::permission::ENDED.into(),
        };
        let permission = self.permission.filter(|permission| permission.holds());
        let asks = Asks::Writes(permission.ok_or_else(ended)?);
        self.chats.backend.request(
            profile_id,
            operation,
            body,
            self.within()?,
            origin.map(ChatHint::Input),
            asks,
        )
    }

    /// A read.
    fn call(&self, profile_id: &str, read: ChatRead, body: Value) -> Result<Value, BackendFailure> {
        let operation = match read {
            ChatRead::Inspect => "agent_conversation.inspect",
            ChatRead::Timeline { .. } => "agent_conversation.read",
            ChatRead::InspectInput => "agent_conversation.inspect_input",
        };
        let hint =
            matches!(read, ChatRead::Timeline { selection: true }).then_some(ChatHint::Selection);
        let within = self.within()?;
        self.chats
            .backend
            .request(profile_id, operation, body, within, hint, Asks::Reads)
    }

    fn listed(&self, agent_id: &str) -> Result<crate::layout::ChatAgent, Refusal> {
        let within = self.within().map_err(read_refusal)?;
        let listed = self
            .chats
            .agents
            .find(agent_id, within)
            .map_err(|detail| (AgentChatRefusal::Unavailable, detail))?;
        listed.ok_or_else(not_listed)
    }

    fn bound(&self, agent_id: &str) -> Result<Bound, Refusal> {
        self.binding(self.listed(agent_id)?)
    }

    fn binding(&self, agent: crate::layout::ChatAgent) -> Result<Bound, Refusal> {
        let result = self
            .call(
                &agent.backend_profile_id,
                ChatRead::Inspect,
                json!({ "schemaVersion": 1, "agentId": agent.agent_id }),
            )
            .map_err(read_refusal)?;
        match result.get("binding") {
            None | Some(Value::Null) => Err((
                AgentChatRefusal::AgentNotFound,
                "This agent has no chat".to_string(),
            )),
            Some(binding) => serde_json::from_value::<AgentInteractionBindingV1>(binding.clone())
                .map(|binding| Bound {
                    profile_id: agent.backend_profile_id,
                    binding,
                    ended: agent.ended,
                })
                .map_err(|_| unreadable()),
        }
    }

    /// [`Self::bound`], for what the phone sends the agent. One that ended is
    /// refused as one this desktop doesn't list, before anything of it is
    /// kept: a message would wait in its conversation for nobody.
    fn takes_input(&self, agent_id: &str) -> Result<Bound, Refusal> {
        let bound = self.bound(agent_id)?;
        if bound.ended {
            return Err(not_listed());
        }
        Ok(bound)
    }

    /// One timeline page: the newest, or the one before `before`.
    fn page(
        &self,
        bound: &Bound,
        before: Option<u64>,
        limit: usize,
    ) -> Result<AgentTimelinePageV1, Refusal> {
        self.page_with_hints(bound, before, limit, false)
            .map(|(page, ..)| page)
    }

    /// Give the optional longer read half the remaining time. Only Chat
    /// needs the rest for a fallback page with messages and approvals.
    fn context_tail(&self, bound: &Bound) -> Option<ChatPage> {
        let backoff = &self.chats.context_backoff;
        let now = Instant::now();
        if !backoff.allows(&bound.profile_id, &bound.binding, now) {
            return None;
        }
        let probe = Asked {
            until: now + self.until.saturating_duration_since(now) / 2,
            ..*self
        };
        probe
            .page_with_hints(bound, None, MAX_AGENT_CHAT_ITEMS, true)
            .inspect_err(|_| backoff.failed(&bound.profile_id, &bound.binding, Instant::now()))
            .ok()
    }

    /// An older backend may omit either hint beside the page.
    fn page_with_hints(
        &self,
        bound: &Bound,
        before: Option<u64>,
        limit: usize,
        selection: bool,
    ) -> Result<ChatPage, Refusal> {
        let (direction, cursor) = match before {
            None => ("tail", Value::Null),
            Some(sequence) => (
                "before",
                json!({ "epoch": bound.binding.timeline_epoch, "sequence": sequence }),
            ),
        };
        let result = self
            .call(
                &bound.profile_id,
                ChatRead::Timeline { selection },
                json!({
                    "schemaVersion": 1,
                    "interactionSessionId": bound.binding.interaction_session_id,
                    "direction": direction,
                    "cursor": cursor,
                    "limit": limit,
                }),
            )
            .map_err(read_refusal)?;
        match field::<AgentTimelineReadV1>(&result, "read").ok_or_else(unreadable)? {
            AgentTimelineReadV1::Page { page } => {
                let cannot_stop = field(&result, "stops") == Some(false);
                let usage = if selection {
                    field(&result, "selection")
                        .and_then(|hint| context_usage(&bound.binding, &page, hint))
                } else {
                    None
                };
                Ok((*page, cannot_stop, usage))
            }
            AgentTimelineReadV1::Reset { .. } => Err((
                AgentChatRefusal::Unavailable,
                "The conversation was reset. Read it again".to_string(),
            )),
        }
    }

    /// What an interrupt or an answer is decided on: the agent's binding and
    /// its current page, with the running turn and the pending requests.
    fn current(&self, agent_id: &str) -> Result<(Bound, AgentTimelinePageV1), Refusal> {
        let bound = self.takes_input(agent_id)?;
        let page = self.page(&bound, None, 1)?;
        Ok((bound, page))
    }

    /// What the conversation keeps of the message written under `sent`, if
    /// anything. It goes in 0.4.0.
    fn kept(&self, bound: &Bound, sent: &InputIds) -> Result<Option<Outcome>, BackendFailure> {
        self.kept_in(
            &bound.profile_id,
            bound.binding.interaction_session_id.as_str(),
            sent,
            None,
        )
    }

    fn kept_in(
        &self,
        profile: &str,
        session: &str,
        sent: &InputIds,
        text: Option<&str>,
    ) -> Result<Option<Outcome>, BackendFailure> {
        let result = self.call(
            profile,
            ChatRead::InspectInput,
            json!({
                "schemaVersion": 1,
                "interactionSessionId": session,
                "clientMessageId": sent.client_message_id,
            }),
        )?;
        Ok(match result.get("input") {
            None | Some(Value::Null) => None,
            Some(input) => Some(
                serde_json::from_value::<AgentInputReceiptV1>(input.clone()).map_or(
                    Outcome::Uncertain,
                    |input| {
                        if input.intent().interaction_session_id.as_str() != session
                            || text.is_some_and(|text| input.intent().input != text)
                        {
                            return Outcome::Uncertain;
                        }
                        recorded(&input, sent)
                    },
                ),
            ),
        })
    }

    /// A lost receipt belongs to the original conversation, even if another
    /// one is on screen now. Only an unseen press needs a current binding.
    fn alert_send(
        &self,
        agent_id: &str,
        action_id: &str,
        session: &str,
        text: &str,
    ) -> Result<HubAgentChatActionResult, Refusal> {
        let agent = self.listed(agent_id)?;
        let ids = PressIds::of(action_id);
        for sent in [&ids.queued, &ids.direct] {
            match self.kept_in(&agent.backend_profile_id, session, sent, Some(text)) {
                Ok(Some(previous)) => return Ok(send_result(previous)),
                Ok(None) => {}
                Err(error) if error.code == "agent_conversation_not_found" => break,
                Err(error) => return Err(read_refusal(error)),
            }
        }
        let bound = self.binding(agent)?;
        if bound.ended {
            return Err(not_listed());
        }
        if bound.binding.interaction_session_id.as_str() != session {
            return Err((
                AgentChatRefusal::ConversationChanged,
                "The conversation changed".into(),
            ));
        }
        Ok(self.deliver_message(&bound, &ids, text))
    }

    /// Writes the message under `sent` as `write`, and what the backend's
    /// answer says became of it. It is the person's own message, typed on
    /// their paired phone, and every write of it says so. It goes in 0.4.0.
    fn write(
        &self,
        bound: &Bound,
        write: MessageWrite<'_>,
        sent: &InputIds,
        input: &str,
    ) -> Outcome {
        let intent = json!({
            "schemaVersion": 1,
            "interactionSessionId": bound.binding.interaction_session_id,
            "runtime": bound.binding.runtime,
            "turnId": write.turn_id(sent),
            "clientMessageId": sent.client_message_id,
            "input": input,
            "requestedAtMs": (self.chats.now_ms)(),
        });
        let person = Some(AgentInputOriginV1::Person);
        match self.write_call(&bound.profile_id, write.operation(), intent, person) {
            Ok(result) => serde_json::from_value::<AgentInputReceiptV1>(
                json!({ "kind": write.record_kind(), "receipt": result.get("receipt") }),
            )
            .map_or(Outcome::Uncertain, |receipt| recorded(&receipt, sent)),
            Err(failure) => Outcome::WriteFailed(failure),
        }
    }

    /// Sends a message to the backend, which decides where it goes. It is the
    /// person's own, typed on their paired phone. A press sent again names the
    /// same IDs, so the backend looks it up and delivers nothing twice.
    fn send_message(
        &self,
        bound: &Bound,
        action_id: &str,
        input: &str,
    ) -> HubAgentChatActionResult {
        let ids = PressIds::of(action_id);
        // A press made before the backend decided may have left a queued copy
        // under the phone's own second ID, which the backend does not look
        // under. It goes in 0.4.0.
        match self.kept(bound, &ids.queued) {
            Ok(Some(queued)) => return send_result(queued),
            Ok(None) => {}
            Err(failure) => return unread(failure),
        }
        self.deliver_message(bound, &ids, input)
    }

    fn deliver_message(
        &self,
        bound: &Bound,
        ids: &PressIds,
        input: &str,
    ) -> HubAgentChatActionResult {
        let session = &bound.binding.interaction_session_id;
        let body = json!({
            "schemaVersion": 1,
            "interactionSessionId": session,
            "turnId": ids.direct.turn_id,
            "clientMessageId": ids.direct.client_message_id,
            "input": input,
            "requestedAtMs": (self.chats.now_ms)(),
        });
        let person = Some(AgentInputOriginV1::Person);
        let outcome = match self.write_call(&bound.profile_id, DELIVER_INPUT, body, person) {
            Ok(answer) => delivered(&answer, session, &ids.direct, input),
            Err(failure) if NOT_SENT.contains(&failure.code.as_str()) => {
                return self.send_to_older_backend(bound, ids, input);
            }
            // Its ID names other text, so nothing was sent.
            Err(failure) if failure.code == "agent_conversation_conflict" => {
                let detail = failure_detail(&failure);
                return HubAgentChatActionResult::refused(AgentChatRefusal::Rejected, detail);
            }
            Err(failure) => Outcome::WriteFailed(failure),
        };
        send_result(outcome)
    }

    /// Sends a message by the turn-boundary rule ([`settle`]), for a backend
    /// without `deliver_input`. A retried press finds what the first one did:
    /// its first write, after [`Self::send_message`] found no queued copy.
    /// It goes in 0.4.0.
    fn send_to_older_backend(
        &self,
        bound: &Bound,
        ids: &PressIds,
        input: &str,
    ) -> HubAgentChatActionResult {
        let written = match self.kept(bound, &ids.direct) {
            Ok(Some(earlier)) => earlier,
            Ok(None) => {
                let page = match self.page(bound, None, 1) {
                    Ok(page) => page,
                    Err((code, detail)) => return HubAgentChatActionResult::refused(code, detail),
                };
                let first = match &page.active_turn {
                    None => MessageWrite::Start,
                    Some(active) => MessageWrite::Steer {
                        turn_id: active.turn_id.as_str(),
                    },
                };
                self.write(bound, first, &ids.direct, input)
            }
            Err(failure) => return unread(failure),
        };
        send_result(settle(
            written,
            // After a write, a record that cannot be read leaves it unconfirmed.
            || {
                self.kept(bound, &ids.direct)
                    .unwrap_or(Some(Outcome::Uncertain))
            },
            || self.write(bound, MessageWrite::Enqueue, &ids.queued, input),
        ))
    }

    fn interrupt_turn(
        &self,
        bound: &Bound,
        page: &AgentTimelinePageV1,
        action_id: &str,
        turn_id: &str,
    ) -> HubAgentChatActionResult {
        let Some(active) = &page.active_turn else {
            return HubAgentChatActionResult::refused(
                AgentChatRefusal::NotRunning,
                "No turn is running",
            );
        };
        if active.turn_id.as_str() != turn_id {
            return HubAgentChatActionResult::refused(
                AgentChatRefusal::TurnChanged,
                "Another turn is running now. Read the conversation again",
            );
        }
        self.write_call(
            &bound.profile_id,
            "agent_conversation.interrupt_turn",
            json!({
                "schemaVersion": 1,
                "interactionSessionId": bound.binding.interaction_session_id,
                "runtime": bound.binding.runtime,
                "turnId": active.turn_id,
                "clientMessageId": active.client_message_id,
                "interruptRequestId": format!("phone-interrupt-{action_id}"),
                "requestedAtMs": (self.chats.now_ms)(),
            }),
            None,
        )
        .map_or_else(
            |failure| write_failure(&failure),
            |_| HubAgentChatActionResult::done(None),
        )
    }

    fn answer_pending(
        &self,
        bound: &Bound,
        page: &AgentTimelinePageV1,
        action_id: &str,
        request_id: &str,
        answer: &AgentChatAnswer,
        shows_chat_diffs: bool,
    ) -> HubAgentChatActionResult {
        let Some(pending) = page
            .pending_requests
            .iter()
            .find(|pending| pending.request.request_id.as_str() == request_id)
        else {
            return HubAgentChatActionResult::refused(
                AgentChatRefusal::RequestNotFound,
                "The request is no longer waiting for an answer",
            );
        };
        let answer = match provider_answer(
            bound.binding.provider_id.as_str(),
            pending,
            answer,
            shows_chat_diffs,
        ) {
            Ok(answer) => answer,
            Err(refused) => return refused,
        };
        let body = json!({
            "schemaVersion": 1,
            "interactionSessionId": pending.interaction_session_id,
            "runtime": pending.runtime,
            "requestId": pending.request.request_id,
            "clientMessageId": pending.request.client_message_id,
            "idempotencyKey": format!("phone-answer-{action_id}"),
            "answer": answer,
            "requestedAtMs": (self.chats.now_ms)(),
        });
        match self.write_call(
            &bound.profile_id,
            "agent_conversation.answer_pending",
            body,
            None,
        ) {
            Ok(result) => {
                let receipt = field::<AgentPendingAnswerReceiptV1>(&result, "receipt");
                let effect = receipt
                    .as_ref()
                    .map_or(Effect::Unconfirmed, |receipt| match receipt.state {
                        AgentPendingAnswerStateV1::Succeeded => Effect::Done,
                        AgentPendingAnswerStateV1::Failed => Effect::Failed,
                        AgentPendingAnswerStateV1::Prepared
                        | AgentPendingAnswerStateV1::Uncertain => Effect::Unconfirmed,
                    });
                effect_result(
                    effect,
                    receipt
                        .as_ref()
                        .and_then(|receipt| receipt.provider_receipt.as_ref()),
                    None,
                )
            }
            Err(failure) => write_failure(&failure),
        }
    }
}

impl AgentChatSink for BackendAgentChats {
    fn context(&self, agent_id: &str) -> AgentChatContext {
        let asked = self.asked();
        let bound = match asked.bound(agent_id) {
            Ok(bound) if bound.binding.agent_id.as_str() == agent_id => bound,
            Ok(_) => {
                return AgentChatContext::Refused {
                    code: AgentChatRefusal::AgentNotFound,
                };
            }
            Err((code, _)) => return AgentChatContext::Refused { code },
        };
        let context_usage = if bound.reports_context() {
            asked.context_tail(&bound).and_then(|(_, _, usage)| usage)
        } else {
            None
        };
        AgentChatContext::Reading {
            provider_id: bound.binding.provider_id.as_str().to_owned(),
            context_usage,
        }
    }

    fn timeline(
        &self,
        agent_id: &str,
        before: Option<u64>,
        limit: Option<u32>,
        shows_chat_diffs: bool,
        shows_chat_context: bool,
    ) -> HubAgentChatTimelineResult {
        let limit = limit
            .and_then(|limit| usize::try_from(limit).ok())
            .map_or(MAX_AGENT_CHAT_ITEMS, |limit| {
                limit.clamp(1, MAX_AGENT_CHAT_ITEMS)
            });
        let asked = self.asked();
        let read = asked.bound(agent_id).and_then(|bound| {
            // Only Chat's newest page (AGENT_CHAT_PAGE) needs the longer
            // tail. Home cards and alerts ask for just one or eight rows.
            let context = shows_chat_context
                && before.is_none()
                && limit >= 60
                && bound.binding.agent_id.as_str() == agent_id
                && bound.reports_context();
            let (page, cannot_stop, usage) = if context && limit < MAX_AGENT_CHAT_ITEMS {
                match asked.context_tail(&bound) {
                    Some(tail) => tail,
                    None => asked.page_with_hints(&bound, before, limit, false)?,
                }
            } else {
                asked.page_with_hints(&bound, before, limit, context)?
            };
            Ok((bound, page, cannot_stop, usage))
        });
        match read {
            Ok((bound, mut page, cannot_stop, usage)) => {
                if page.rows.len() > limit {
                    page.rows.drain(..page.rows.len() - limit);
                    page.has_more = true;
                }
                // Only the newest page holds the row that ends a prompt's
                // wait; an older one could show a message as held after its
                // agent took it up.
                let held = match before {
                    None => waiting_prompts(&page.rows, page.active_turn.as_ref()),
                    Some(_) => BTreeSet::new(),
                };
                let mut timeline = project(&bound.binding, page, &held, shows_chat_diffs);
                timeline.context_usage = usage;
                if let Some(turn) = &mut timeline.turn {
                    turn.cannot_stop = cannot_stop;
                }
                if bound.ended {
                    timeline = for_reading(timeline);
                }
                HubAgentChatTimelineResult::timeline(timeline)
            }
            Err((code, detail)) => HubAgentChatTimelineResult::refused(code, detail),
        }
    }

    fn act(
        &self,
        agent_id: &str,
        action_id: &str,
        action: ChatAction<'_>,
        permission: &PhonePermission,
    ) -> HubAgentChatActionResult {
        let mut asked = self.asked();
        asked.permission = Some(permission);
        let refused = |(code, detail): Refusal| HubAgentChatActionResult::refused(code, detail);
        match action {
            // A message needs no page: the backend decides where it goes.
            ChatAction::Send { text } => asked
                .takes_input(agent_id)
                .map_or_else(refused, |bound| asked.send_message(&bound, action_id, text)),
            ChatAction::AlertSend {
                text,
                interaction_session_id,
            } => asked
                .alert_send(agent_id, action_id, interaction_session_id, text.0)
                .unwrap_or_else(refused),
            ChatAction::Interrupt { turn_id } => asked
                .current(agent_id)
                .map_or_else(refused, |(bound, page)| {
                    asked.interrupt_turn(&bound, &page, action_id, turn_id)
                }),
            ChatAction::Answer {
                expected_interaction_session_id,
                request_id,
                answer,
                shows_chat_diffs,
            } => asked
                .current(agent_id)
                .map_or_else(refused, |(bound, page)| {
                    if expected_interaction_session_id
                        .is_some_and(|id| id != bound.binding.interaction_session_id.as_str())
                    {
                        return HubAgentChatActionResult::refused(
                            AgentChatRefusal::RequestNotFound,
                            "The conversation changed",
                        );
                    }
                    asked.answer_pending(
                        &bound,
                        &page,
                        action_id,
                        request_id,
                        answer,
                        shows_chat_diffs,
                    )
                }),
        }
    }

    fn watch(&self, agent_id: &str) -> Result<ChatChanges, Refusal> {
        let asked = self.asked();
        let bound = asked.bound(agent_id)?;
        let within = asked.within().map_err(read_refusal)?;
        self.backend
            .subscribe(
                &bound.profile_id,
                json!({
                    "schemaVersion": 1,
                    "interactionSessionId": bound.binding.interaction_session_id,
                    "direction": "tail",
                    "cursor": null,
                    "limit": 1,
                }),
                within,
            )
            .map_err(read_refusal)
    }
}

/// What a phone that predates `AgentChatRefusalReason` reads when the computer
/// does not take its Allow, after "The agent did not take it:". A newer phone
/// says it in its own words.
const ANSWER_ON_COMPUTER: &str = "Answer this on the computer.";

fn not_listed() -> Refusal {
    (
        AgentChatRefusal::AgentNotFound,
        "This desktop lists no such chat agent".to_string(),
    )
}

/// The conversation of an agent that ended: without the turn, the requests
/// and the message to send again that its records may still hold, which no
/// agent is there to go on with. A phone offers a button for each.
fn for_reading(timeline: AgentChatTimeline) -> AgentChatTimeline {
    AgentChatTimeline {
        turn: None,
        live_text: None,
        pending: Vec::new(),
        latest_failure: timeline
            .latest_failure
            .map(|failure| AgentChatLatestFailure {
                user_input: None,
                ..failure
            }),
        ..timeline
    }
}

/// The answer in the shape the desktop's pending card sends.
fn provider_answer(
    provider_id: &str,
    pending: &AgentPendingRequestV1,
    answer: &AgentChatAnswer,
    shows_chat_diffs: bool,
) -> Result<Value, HubAgentChatActionResult> {
    let invalid = |detail: &str| {
        Err(HubAgentChatActionResult::refused(
            AgentChatRefusal::InvalidRequest,
            detail,
        ))
    };
    match (&pending.request.kind, answer) {
        (AgentPendingRequestKindV1::Permission, AgentChatAnswer::Permission { allow, shown }) => {
            let payload = &pending.request.payload;
            if *allow && !takes_phone_allow(shows_chat_diffs, provider_id, payload, shown.as_ref())
            {
                return Err(HubAgentChatActionResult::refused(
                    AgentChatRefusal::Rejected,
                    ANSWER_ON_COMPUTER,
                )
                .because(AgentChatRefusalReason::AnswerOnComputer));
            }
            Ok(json!({ "decision": if *allow { "allow" } else { "deny" } }))
        }
        (AgentPendingRequestKindV1::Question, AgentChatAnswer::Question { answers }) => {
            let Some(questions) = questions(&pending.request.payload) else {
                return invalid("This question can be answered on the desktop only");
            };
            if questions.iter().any(|question| {
                answers
                    .get(&question.id)
                    .is_none_or(|answer| answer.trim().is_empty())
            }) || answers
                .keys()
                .any(|id| !questions.iter().any(|question| &question.id == id))
            {
                return invalid("Answer every question, and only those asked");
            }
            Ok(json!({ "answers": answers }))
        }
        (AgentPendingRequestKindV1::Question, AgentChatAnswer::Reconnect { reconnected })
            if reconnect_for_phone(&pending.request.payload).is_some() =>
        {
            Ok(json!({ "decision": if *reconnected { "allow" } else { "deny" } }))
        }
        _ => invalid("The answer does not fit the request"),
    }
}

/// The timeline as it may cross to the phone. `held` names the prompts its
/// agent has not taken up yet (`dure_app::waiting_prompts`).
fn project(
    binding: &AgentInteractionBindingV1,
    page: AgentTimelinePageV1,
    held: &BTreeSet<AgentClientMessageIdV1>,
    shows_chat_diffs: bool,
) -> AgentChatTimeline {
    let sequence = |value: i64| u64::try_from(value).unwrap_or(0);
    let older = page
        .has_more
        .then(|| page.rows.first().map(|row| sequence(row.cursor.sequence)))
        .flatten();
    // Input the journal holds under two IDs crosses once. The phone has no
    // line for a turn whose message Dure queued again (#3633), so that turn's
    // failure stays here with its message: the phone shows the message among
    // the queued ones, then in the turn that runs it. A copy that left the
    // queue unsent shows nowhere else, and both cross again. Where the copy
    // is Dure's notice of the cut with the message inside it, the notice's
    // words are the agent's: the message crosses alone. A person's message
    // whose steer its provider refused stays out of the turn it joined.
    //
    // This is one page, which may end before the row that says what became
    // of a copy: `input_shown_once_on_page` reads it as such.
    let once = dure_app::input_shown_once_on_page(
        &page.rows,
        page.queued_inputs
            .inputs
            .iter()
            .map(|input| &input.client_message_id),
    );
    // The store's latest failure, by the row the phone shows it as: none
    // while that row stays here. A phone offers to send the message again
    // whenever it is given one, so it gets the message only while that would
    // repeat nothing the agent did, and never while anything waits in the
    // queue, whatever failed, as the desktop holds its Retry then: the
    // message would run after what was queued later, and a copy of the
    // message itself would give it to the agent twice. The turn is read as
    // the phone shows it, as the desktop reads its own: a follow-up the
    // turn's provider refused as a steer is not in it.
    let latest_failure = page.latest_failure.as_ref().and_then(|failure| {
        page.rows
            .iter()
            .find(|row| row.item.item_id == failure.item_id)
            .filter(|row| !once.queued_again.contains(&row.item.item_id))
            .map(|row| {
                // The store says whether a message of the person's began the
                // turn, and names the newest that the turn took, which can
                // be a follow-up steered into it. The page names the one
                // that opened it.
                let user_input = failure
                    .user_input
                    .as_ref()
                    .filter(|_| page.queued_inputs.inputs.is_empty())
                    .and_then(|_| {
                        failed_turn_only_message(
                            &page.rows,
                            &page.live_text,
                            &failure.item_id,
                            &once,
                        )
                    });
                // Messages that one notice of a cut gave again were sent
                // apart, each with what Dure wrote around it: they are not
                // sent again as one.
                let user_input =
                    user_input.and_then(|input| {
                        match dure_app::cut_notice_messages(input).as_slice() {
                            [message] => Some((*message).to_owned()),
                            _ => None,
                        }
                    });
                AgentChatLatestFailure {
                    sequence: sequence(row.cursor.sequence),
                    user_input,
                }
            })
    });
    let mut items: Vec<AgentChatItem> = Vec::new();
    // A tool call's later rows report its later state; the phone shows one row
    // per call, where it started.
    let mut tools: HashMap<String, usize> = HashMap::new();
    for row in page.rows {
        if once.leaves_out(&row) || once.queued_again.contains(&row.item.item_id) {
            continue;
        }
        let at = sequence(row.cursor.sequence);
        // A summary and a person's message name their prompt, so the phone
        // can draw a typed `/compact` as its summary's row across the pages
        // it holds, as the desktop does.
        let prompt = row.item.client_message_id.as_ref().map(ToString::to_string);
        // A phone reads SessionExited as "The agent stopped." Only this
        // turn's client ended. Keep lifecycle detail on the backend.
        if let Some(lost) = row.item.codex_cloud_client_exit(&binding.provider_id) {
            items.push(AgentChatItem::Error {
                sequence: at,
                message: lost.line(),
                code: None,
                client_message_id: prompt,
            });
            continue;
        }
        if let Some(summary) = AgentConversationSummaryV1::read(&row.item.body) {
            items.push(AgentChatItem::ConversationSummary {
                sequence: at,
                text: summary.markdown,
                truncated: false,
                automatic: summary.trigger == Some(AgentCompactionTriggerV1::Auto),
                command: summary.command,
                client_message_id: prompt,
                at_ms: u64::try_from(row.item.created_at_ms)
                    .ok()
                    .filter(|at_ms| *at_ms > 0),
            });
            continue;
        }
        // The newest of these says what is true now, so one that names no hook
        // crosses as well: it takes the row before it away.
        if let Some(skipped) = AgentSkippedHooksV1::read(&row.item.body) {
            items.push(AgentChatItem::SkippedHooks {
                sequence: at,
                count: u64::try_from(skipped.count).unwrap_or(u64::MAX),
                hooks: skipped
                    .hooks
                    .into_iter()
                    .map(|hook| AgentChatSkippedHook {
                        event: hook.event,
                        source: hook.source.as_str().to_owned(),
                        reason: hook.reason.as_str().to_owned(),
                    })
                    .collect(),
            });
            continue;
        }
        if let Some(changes) = cloud_changes(at, &row.item.body) {
            items.push(changes);
            continue;
        }
        if let Some(deleted) = AgentDeletedMessageV1::read(&row.item.body) {
            items.extend(deleted_message(at, deleted));
            continue;
        }
        // What the provider reported about a failed turn crosses as its
        // class, status and required version only, each a word drawn as
        // written.
        if let Some(cause) = AgentTurnFailureCauseV1::read(&row.item.body) {
            items.push(AgentChatItem::TurnFailureCause {
                sequence: at,
                client_message_id: prompt,
                error: cause.error.and_then(shown_token),
                status: cause.status,
                required_runtime_version: cause.required_runtime_version.and_then(shown_token),
            });
            continue;
        }
        match row.item.body {
            AgentTimelineItemBodyV1::Message { role, markdown } => {
                if markdown.trim().is_empty() {
                    continue;
                }
                let (role, text) = match role {
                    AgentTimelineMessageRoleV1::User => (
                        AgentChatRole::User,
                        without_cut_notice(&markdown).into_owned(),
                    ),
                    AgentTimelineMessageRoleV1::Assistant => (AgentChatRole::Agent, markdown),
                };
                items.push(AgentChatItem::Message {
                    sequence: at,
                    held: role == AgentChatRole::User
                        && row
                            .item
                            .client_message_id
                            .as_ref()
                            .is_some_and(|id| held.contains(id)),
                    client_message_id: prompt.filter(|_| role == AgentChatRole::User),
                    role,
                    text,
                    truncated: false,
                    notice: None,
                });
            }
            // Dure's notice (#2012, #1799): the phone draws the desktop's
            // notice row, and an older phone the message it was.
            AgentTimelineItemBodyV1::Notice { notice, markdown } => {
                if markdown.trim().is_empty() {
                    continue;
                }
                items.push(AgentChatItem::Message {
                    sequence: at,
                    held: row
                        .item
                        .client_message_id
                        .as_ref()
                        .is_some_and(|id| held.contains(id)),
                    client_message_id: prompt,
                    role: AgentChatRole::User,
                    text: markdown,
                    truncated: false,
                    notice: chat_notice(&notice),
                });
            }
            AgentTimelineItemBodyV1::Tool {
                tool_call_id,
                name,
                state,
                ..
            } => {
                let state = tool_state(&state);
                if let Some(AgentChatItem::Tool { state: shown, .. }) = tools
                    .get(&tool_call_id)
                    .and_then(|index| items.get_mut(*index))
                {
                    *shown = state;
                    continue;
                }
                tools.insert(tool_call_id, items.len());
                items.push(AgentChatItem::Tool {
                    sequence: at,
                    name,
                    state,
                });
            }
            AgentTimelineItemBodyV1::Lifecycle { state, detail } => {
                let state = match state {
                    AgentTimelineLifecycleStateV1::TurnFailed => AgentChatStatus::TurnFailed,
                    AgentTimelineLifecycleStateV1::TurnCanceled => AgentChatStatus::TurnCanceled,
                    AgentTimelineLifecycleStateV1::SessionFailed => AgentChatStatus::SessionFailed,
                    AgentTimelineLifecycleStateV1::SessionExited => AgentChatStatus::SessionExited,
                    _ => continue,
                };
                // Only a reason of the shared vocabulary crosses, never prose.
                let reason = detail
                    .as_deref()
                    .filter(|_| state == AgentChatStatus::TurnFailed)
                    .and_then(AgentTurnFailureReasonV1::from_token)
                    .map(|reason| reason.as_token().to_string());
                items.push(AgentChatItem::Status {
                    sequence: at,
                    state,
                    reason,
                    client_message_id: prompt,
                });
            }
            AgentTimelineItemBodyV1::Error { code, message } => {
                // A provider's words that could carry a credential or a path
                // stay here; the phone says Dure's sentence for the reason.
                let Some(message) = shown_provider_words(message) else {
                    continue;
                };
                items.push(AgentChatItem::Error {
                    sequence: at,
                    message,
                    code: shown_token(code),
                    client_message_id: prompt,
                });
            }
            // Reasoning, plans, tool inputs, answers already given and the
            // provider's other evidence stay on the desktop.
            _ => {}
        }
    }
    let turn = page.active_turn.as_ref().map(|turn| AgentChatTurn {
        turn_id: turn.turn_id.to_string(),
        held: held.contains(&turn.client_message_id),
        cannot_stop: false,
    });
    let live_text = page.active_turn.as_ref().and_then(|_| {
        page.live_text
            .iter()
            .filter(|head| {
                head.kind == AgentTimelineTextKindV1::Assistant && !head.text.trim().is_empty()
            })
            .max_by_key(|head| head.updated_at_ms)
            .map(|head| head.text.clone())
    });
    AgentChatTimeline {
        interaction_session_id: Some(binding.interaction_session_id.as_str().to_owned()),
        provider_id: binding.provider_id.as_str().to_string(),
        context_usage: None,
        items,
        older,
        history_complete: binding.history_complete,
        latest: sequence(page.final_cursor.sequence),
        turn,
        latest_failure,
        live_text,
        pending: page
            .pending_requests
            .iter()
            .map(|pending| {
                pending_for_phone(binding.provider_id.as_str(), pending, shows_chat_diffs)
            })
            .collect(),
        queued: page
            .queued_inputs
            .inputs
            .into_iter()
            .map(|input| AgentChatQueued {
                preview: input.preview,
                notice: input.notice.as_ref().and_then(chat_notice),
            })
            .collect(),
    }
}

/// A row that says the person deleted a message (#5097), as it crosses. It
/// names the message for a phone that says so in its place. The row in the
/// message's place crosses first as that message without its words, to every
/// phone: the turn the message opened still begins there, so neither the
/// chat nor an alert takes the answer before it for that turn's, and a phone
/// from before the fact draws no message without words. That row names the
/// message too: the row where the delete happened can stand before it, on an
/// earlier page, when a cloud's agent was handed the message before its row
/// was written.
fn deleted_message(
    sequence: u64,
    deleted: AgentDeletedMessageV1,
) -> impl Iterator<Item = AgentChatItem> {
    let client_message_id = deleted.client_message_id.to_string();
    let message = (deleted.was == Some(AgentDeletedMessageWasV1::Message)).then(|| {
        AgentChatItem::Message {
            sequence,
            role: AgentChatRole::User,
            text: String::new(),
            truncated: false,
            // Nothing stands under a deleted message.
            held: false,
            client_message_id: Some(client_message_id.clone()),
            notice: None,
        }
    });
    message.into_iter().chain([AgentChatItem::MessageDeleted {
        sequence,
        client_message_id,
        unconfirmed: deleted.was == Some(AgentDeletedMessageWasV1::Unconfirmed),
    }])
}

fn branch_seen_by(repository: AgentCloudRepositoryV1) -> AgentChatBranchSeenBy {
    match repository {
        AgentCloudRepositoryV1::Private => AgentChatBranchSeenBy::Private,
        AgentCloudRepositoryV1::Internal => AgentChatBranchSeenBy::Internal,
        AgentCloudRepositoryV1::Public => AgentChatBranchSeenBy::Public,
        AgentCloudRepositoryV1::Unknown => AgentChatBranchSeenBy::Unknown,
    }
}

/// Where a cloud agent's turn left its changes, from what the backend kept in
/// that turn. `None` for any other body, and for a branch name too long to
/// cross whole: a cut one would name another branch.
fn cloud_changes(sequence: u64, body: &AgentTimelineItemBodyV1) -> Option<AgentChatItem> {
    let waiting = AgentCloudChangesWaitingV1::read(body);
    let (place, branch, seen_by, address_warning) = if let Some(waiting) = waiting {
        (
            AgentChatChangesPlace::Waiting,
            waiting.branch,
            Some(branch_seen_by(waiting.repository)),
            None,
        )
    } else {
        let result = AgentCloudResultV1::read(body)?;
        let place = match result.state {
            AgentCloudResultStateV1::Here => AgentChatChangesPlace::Here,
            AgentCloudResultStateV1::NotFetched => AgentChatChangesPlace::NotFetched,
            AgentCloudResultStateV1::Different => AgentChatChangesPlace::Different,
            AgentCloudResultStateV1::CheckedOut => AgentChatChangesPlace::CheckedOut,
            AgentCloudResultStateV1::OwnCommits => AgentChatChangesPlace::OwnCommits,
        };
        let warning = result.address_warning.and_then(|warning| {
            AgentChatAddressWarning::new(
                branch_seen_by(warning.repository),
                warning.count as u64,
                warning.commits,
            )
        });
        (place, result.branch, None, warning)
    };
    (branch.len() <= MAX_AGENT_CHAT_LABEL_BYTES).then_some(AgentChatItem::CloudChanges {
        sequence,
        place,
        branch,
        seen_by,
        address_warning,
    })
}

fn tool_state(state: &AgentTimelineToolStateV1) -> AgentChatToolState {
    match state {
        AgentTimelineToolStateV1::Running => AgentChatToolState::Running,
        AgentTimelineToolStateV1::Completed => AgentChatToolState::Completed,
        AgentTimelineToolStateV1::Failed => AgentChatToolState::Failed,
        AgentTimelineToolStateV1::Canceled => AgentChatToolState::Canceled,
    }
}

pub(super) fn text_field(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_string)
}

/// A pending request with what the person is asked: a permission and what it
/// asks to run, or a question and its choices.
fn pending_for_phone(
    provider_id: &str,
    pending: &AgentPendingRequestV1,
    shows_chat_diffs: bool,
) -> AgentChatPending {
    let payload = &pending.request.payload;
    let kind = match pending.request.kind {
        AgentPendingRequestKindV1::Permission => {
            permission_for_phone(shows_chat_diffs, provider_id, payload)
        }
        AgentPendingRequestKindV1::Question => match questions(payload) {
            Some(questions) => AgentChatPendingKind::Question { questions },
            None => reconnect_for_phone(payload).unwrap_or(AgentChatPendingKind::Unknown),
        },
    };
    AgentChatPending {
        request_id: pending.request.request_id.to_string(),
        kind,
    }
}

/// The provider-normalized questions, read the way the desktop's card reads
/// them (`cli/lib/contracts/agent-pending-presentation.mjs`).
fn questions(payload: &Value) -> Option<Vec<AgentChatQuestion>> {
    let listed = payload.pointer("/input/questions")?.as_array()?;
    if listed.is_empty() {
        return None;
    }
    listed
        .iter()
        .map(|question| {
            let text = text_field(question.get("question"))?;
            let options = question
                .get("options")?
                .as_array()?
                .iter()
                .map(|option| {
                    Some(AgentChatOption {
                        label: text_field(option.get("label"))?,
                        description: text_field(option.get("description")),
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            let flag = |name: &str| question.get(name).and_then(Value::as_bool) == Some(true);
            Some(AgentChatQuestion {
                id: text_field(question.get("id")).unwrap_or_else(|| text.clone()),
                header: text_field(question.get("header")),
                multi_select: flag("multiSelect"),
                allow_other: flag("allowOther") || options.is_empty(),
                is_secret: flag("isSecret"),
                question: text,
                options,
            })
        })
        .collect()
}

/// One field of a backend result, in its domain type.
fn field<T: serde::de::DeserializeOwned>(result: &Value, name: &str) -> Option<T> {
    result
        .get(name)
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
}

/// Where a write the backend answered ended up, whatever its receipt type.
enum Effect {
    Done,
    Failed,
    /// Prepared, uncertain, or a receipt this desktop could not read.
    Unconfirmed,
}

fn effect_result(
    effect: Effect,
    provider_receipt: Option<&Value>,
    delivery: Option<AgentChatDelivery>,
) -> HubAgentChatActionResult {
    match effect {
        Effect::Done => HubAgentChatActionResult::done(delivery),
        Effect::Failed => HubAgentChatActionResult::refused(
            AgentChatRefusal::Rejected,
            provider_detail(provider_receipt),
        ),
        Effect::Unconfirmed => HubAgentChatActionResult::unknown(
            "Delivery could not be confirmed. Read the conversation before trying again",
        ),
    }
}

/// One write of a message, for a backend without `deliver_input`.
/// It goes in 0.4.0.
#[derive(Clone, Copy)]
enum MessageWrite<'a> {
    /// A new turn, while none runs.
    Start,
    /// Into the running turn, which the provider takes up at its next step.
    Steer { turn_id: &'a str },
    /// Into the conversation's queue, which starts it once no turn runs.
    Enqueue,
}

impl<'a> MessageWrite<'a> {
    fn operation(self) -> &'static str {
        match self {
            Self::Start => "agent_conversation.start_turn",
            Self::Steer { .. } => "agent_conversation.steer_turn",
            Self::Enqueue => "agent_conversation.enqueue_turn",
        }
    }

    /// The kind of record its answer carries (`AgentInputReceiptV1`).
    fn record_kind(self) -> &'static str {
        match self {
            Self::Start | Self::Steer { .. } => "turn",
            Self::Enqueue => "queued",
        }
    }

    /// The turn it names: the running one for a steer, the one it starts
    /// otherwise.
    fn turn_id<'s>(self, sent: &'s InputIds) -> &'s str
    where
        'a: 's,
    {
        match self {
            Self::Steer { turn_id } => turn_id,
            Self::Start | Self::Enqueue => &sent.turn_id,
        }
    }
}

/// A message's outcome as the phone hears it.
fn send_result(outcome: Outcome) -> HubAgentChatActionResult {
    match outcome {
        Outcome::Delivered(delivery) => effect_result(Effect::Done, None, Some(delivery)),
        Outcome::Failed {
            provider_receipt, ..
        } => effect_result(Effect::Failed, provider_receipt.as_ref(), None),
        Outcome::Uncertain => effect_result(Effect::Unconfirmed, None, None),
        Outcome::WriteFailed(failure) => write_failure(&failure),
    }
}

/// What the provider said when it failed, as the desktop shows it.
fn provider_detail(receipt: Option<&Value>) -> String {
    let code = receipt.and_then(|receipt| text_field(receipt.get("errorCode")));
    let detail = receipt.and_then(|receipt| text_field(receipt.get("errorDetail")));
    match (code, detail) {
        (Some(code), Some(detail)) => format!("{code}: {detail}"),
        (None, Some(detail)) => detail,
        (Some(code), None) => code,
        (None, None) => "The agent did not take it".to_string(),
    }
}

fn unreadable() -> Refusal {
    (
        AgentChatRefusal::Unavailable,
        "The desktop could not read its backend's answer".to_string(),
    )
}

/// The backend's own refusals: nothing was done.
fn backend_refusal(code: &str) -> Option<AgentChatRefusal> {
    match code {
        "agent_conversation_not_found" => Some(AgentChatRefusal::AgentNotFound),
        "agent_conversation_request_invalid" => Some(AgentChatRefusal::InvalidRequest),
        "agent_conversation_runtime_unavailable" => Some(AgentChatRefusal::RuntimeUnavailable),
        // Refused before anything was done: the backend is handing over to its
        // replacement or has no room, the project's redaction rules can't be
        // read, or no screen was there to ask. The same press may be sent again.
        "recovering" | "backend_busy" | "project_redaction_unreadable" | SCREEN_UNREACHABLE => {
            Some(AgentChatRefusal::Unavailable)
        }
        "cloud_task_private"
        | "agent_conversation_provider_failed"
        | "agent_conversation_steer_unsupported" => Some(AgentChatRefusal::Rejected),
        _ => None,
    }
}

fn failure_detail(failure: &BackendFailure) -> String {
    if failure.code == "cloud_task_private" {
        return failure.message.clone();
    }
    format!("{} ({})", failure.message, failure.code)
}

/// A press whose read failed before it wrote anything: it did nothing.
fn unread(failure: BackendFailure) -> HubAgentChatActionResult {
    let (code, detail) = read_refusal(failure);
    HubAgentChatActionResult::refused(code, detail)
}

/// A read that failed. Nothing was changed, so every failure is a refusal.
fn read_refusal(failure: BackendFailure) -> Refusal {
    (
        backend_refusal(&failure.code).unwrap_or(AgentChatRefusal::Unavailable),
        failure_detail(&failure),
    )
}

/// A write that failed. The backend's own refusals did nothing; anything else
/// — the transport broke, a conflict with an earlier attempt — may have.
fn write_failure(failure: &BackendFailure) -> HubAgentChatActionResult {
    match backend_refusal(&failure.code) {
        Some(code) => {
            let mut result = HubAgentChatActionResult::refused(code, failure_detail(failure));
            result.private_kinds = failure.private_kinds.clone();
            result
        }
        None => HubAgentChatActionResult::unknown(format!(
            "The desktop could not confirm it ({}). Read the conversation before trying again",
            failure.code
        )),
    }
}

#[cfg(test)]
#[path = "agent_chat_tests.rs"]
mod tests;

/// The phone words child outcomes, remote senders and moves in its own
/// language. Other notices keep their summary. None for a remote message
/// without its sender or a later notice without the summary a v10 read
/// gives each.
fn chat_notice(notice: &AgentNoticeV1) -> Option<AgentChatItemNotice> {
    Some(match notice.kind {
        AgentNoticeKindV1::ChildResults => AgentChatItemNotice::ChildResults {
            parts: notice
                .parts
                .iter()
                .map(|part| AgentChatNoticePart {
                    name: part.name.clone(),
                    outcome: serde_json::to_value(part.outcome)
                        .ok()
                        .and_then(|token| token.as_str().map(str::to_owned))
                        .unwrap_or_default(),
                })
                .collect(),
        },
        AgentNoticeKindV1::RemoteMessage => {
            let sender = notice.sender.as_ref()?;
            AgentChatItemNotice::RemoteMessage {
                sender: AgentChatNoticeSender {
                    label: sender.label.clone(),
                    remote: sender.remote.as_ref().map(|remote| AgentChatNoticeRemote {
                        profile_id: remote.profile_id.clone(),
                        agent_id: remote.agent_id.clone(),
                        name: remote.name.clone(),
                    }),
                },
            }
        }
        AgentNoticeKindV1::AccountMove => {
            let stopped_by = notice.stopped_by.map(|reason| reason.as_token().to_owned());
            let summary = notice.summary.clone()?;
            match &notice.provider {
                Some(provider) => AgentChatItemNotice::ProviderMove {
                    provider: provider.as_str().to_owned(),
                    stopped_by,
                    summary,
                },
                None => AgentChatItemNotice::AccountMove {
                    stopped_by,
                    summary,
                },
            }
        }
        AgentNoticeKindV1::LostAnswer | AgentNoticeKindV1::CutTurn | AgentNoticeKindV1::Unknown => {
            AgentChatItemNotice::Other {
                summary: notice.summary.clone()?,
            }
        }
    })
}
