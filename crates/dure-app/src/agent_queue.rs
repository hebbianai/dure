//! Accepted future input belongs to the conversation, independently of its views.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    AgentClientMessageIdV1, AgentIdV1, AgentInputOriginV1, AgentInteractionSessionIdV1,
    AgentProviderRuntimeFenceV1, AgentStartTurnIntentV1, AgentTimelineCursorV1,
    AgentTurnEffectReceiptV1, AgentTurnIdV1, DomainStoreFuture,
};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentQueuedTurnStateV1 {
    Queued,
    Dispatched,
    Canceled,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentQueuedTurnRecordV1 {
    /// Admission input. Dispatch binds the same conversation's current
    /// runtime in the existing turn-effect transaction, retaining this
    /// receipt. Dure's notice says what its children's records hold: read
    /// while it waits, and written so when a turn takes it or it is
    /// withdrawn.
    pub intent: AgentStartTurnIntentV1,
    pub state: AgentQueuedTurnStateV1,
    pub timeline_cursor: AgentTimelineCursorV1,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentCancelQueuedTurnV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub client_message_id: AgentClientMessageIdV1,
    /// For Dure's waiting notice: the revision the person saw. A notice that
    /// changed since is not withdrawn (`agent_conversation.read.v8`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_revision: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentQueuedInputV1 {
    pub client_message_id: AgentClientMessageIdV1,
    pub sequence: i64,
    pub preview: String,
    /// Dure's notice this input is, in `agent_conversation.read.v8`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<crate::AgentNoticeV1>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentQueuedInputPageV1 {
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub inputs: Vec<AgentQueuedInputV1>,
    pub next_after: Option<i64>,
}

/// How many inputs wait in one conversation's queue, and since when the
/// oldest does (#4189).
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentQueuedInputWaitV1 {
    pub count: i64,
    pub since_ms: i64,
}

impl AgentQueuedInputPageV1 {
    /// The page as version `version` of the conversation read shows it:
    /// Dure's notice of a kind that version doesn't type is an input like any
    /// other, its text the preview.
    #[must_use]
    pub fn for_read(mut self, version: u16) -> Self {
        for input in &mut self.inputs {
            input.notice = input
                .notice
                .take()
                .and_then(|notice| notice.for_read(version));
        }
        self
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentQueueReadRequestV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub after_sequence: i64,
}

/// A queued input that a running turn claimed
/// ([`AgentQueuedTurnStore::claim_queued_agent_steer`]).
#[derive(Clone, Debug, PartialEq)]
pub struct AgentQueuedSteerV1 {
    pub effect: AgentTurnEffectReceiptV1,
    /// Whether someone sent the input: the person, or a client's request
    /// such as an agent's `dure send` ([`AgentQueuedInputRouteV1::Sent`]).
    /// The backend's own delivery has no sender to tell what became of it.
    pub sent: bool,
}

/// Read-only admission evidence; never grants provider execution authority.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentInputReceiptV1 {
    Queued { receipt: AgentQueuedTurnRecordV1 },
    Turn { receipt: AgentTurnEffectReceiptV1 },
}

impl AgentInputReceiptV1 {
    /// The input as the conversation keeps it.
    #[must_use]
    pub fn intent(&self) -> &AgentStartTurnIntentV1 {
        match self {
            Self::Queued { receipt } => &receipt.intent,
            Self::Turn { receipt } => &receipt.intent,
        }
    }
}

/// One input for a conversation, whose backend decides where it goes
/// (`agent_conversation.deliver_input`). Its message ID is the idempotency
/// key. It names no runtime: it goes to the one the conversation has.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentDeliverInputV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    /// The turn it starts, when it starts one. Sent again with its message
    /// ID: a refused start is told from a refused steer by it.
    pub turn_id: AgentTurnIdV1,
    pub client_message_id: AgentClientMessageIdV1,
    pub input: String,
    pub requested_at_ms: i64,
}

impl AgentDeliverInputV1 {
    #[must_use]
    pub fn on(self, runtime: AgentProviderRuntimeFenceV1) -> AgentStartTurnIntentV1 {
        AgentStartTurnIntentV1 {
            schema_version: self.schema_version,
            interaction_session_id: self.interaction_session_id,
            runtime,
            turn_id: self.turn_id,
            client_message_id: self.client_message_id,
            input: self.input,
            requested_at_ms: self.requested_at_ms,
        }
    }
}

/// The ID an input waits in the queue under after its provider refused it as
/// a steer: the conversation keeps that steer under the input's own ID. A
/// message whose provider ended before it did anything with it waits again
/// under the same ID, its cut turn kept under its own (#3633).
#[must_use]
pub fn refused_steer_queue_id(client_message_id: &str) -> String {
    format!("{client_message_id}{REFUSED_STEER_QUEUE_SUFFIX}")
}

/// The ID of the input that waits, or waited, under the second ID
/// `client_message_id`; `None` for an ID that is not a second one.
#[must_use]
pub fn refused_steer_original_id(client_message_id: &str) -> Option<&str> {
    client_message_id.strip_suffix(REFUSED_STEER_QUEUE_SUFFIX)
}

/// What a second ID ends in. The store's queries and the rule the desktop
/// chat and `dure transcript` read
/// (`cli/lib/contracts/agent-input-shown-once.mjs`) write it out; the rule
/// they share with the phone hub is [`crate::input_shown_once`].
const REFUSED_STEER_QUEUE_SUFFIX: &str = "-queued";

/// The common prefix of all resends of one edited Work message.
#[must_use]
pub fn edited_input_prefix(original: &str) -> String {
    format!("{original}-edited-")
}

/// Whether `client_message_id` is an edit of the input `original`: a Work
/// message its person took back from the queue and sent again. The desktop
/// makes the ID (`editedInputIdScope` in `workMessageDraft.ts`).
#[must_use]
pub fn is_edited_input_of(client_message_id: &str, original: &str) -> bool {
    client_message_id.starts_with(&edited_input_prefix(original))
}

/// Where the backend delivered one input.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentInputDeliveryV1 {
    /// It started a turn.
    Started,
    /// It joined the running turn.
    Steered,
    /// It waits in the conversation's queue, or a turn took it from there.
    Queued,
    /// It waits in the queue for its provider, which the backend starts again.
    Relaunching,
    /// The provider refused the turn it started, with the provider's receipt.
    Refused,
    /// It was withdrawn from the queue before a turn took it.
    Withdrawn,
    /// The provider was asked and has not confirmed it. Asking again under
    /// the same ID looks it up and sends nothing.
    Unconfirmed,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentInputReadRequestV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub client_message_id: AgentClientMessageIdV1,
}

/// The route by which input reaches a conversation's queue. The backend names
/// it; nothing in the input's ID or text does.
#[derive(Clone, Copy, Debug)]
pub enum AgentQueuedInputRouteV1<'a> {
    /// A client's request to this conversation, such as an agent's
    /// `dure send`. It joins a running turn that can take it, also one that
    /// carries the person's message (#4189).
    Sent,
    /// The backend's own delivery: inbox messages, child results, schedules,
    /// and Dure's notice when it is one. It waits while a turn carries the
    /// person's message (#3568).
    Backend(Option<&'a crate::AgentNoticeV1>),
    /// What has to be read before all that waits: the backend's question for
    /// the answer of a cloud turn it lost, which the rest was sent behind
    /// (#4436), and the handover to the provider an agent moved to (#2857).
    First(&'a crate::AgentNoticeV1),
}

/// What has to happen before one input can run. No conversation content
/// or provider payload belongs in a wait.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentInputWaitV1 {
    Turn,
    Question,
    Permission,
    Earlier { count: i64 },
    NotTakenUp,
}

pub struct AgentInputInspectionV1 {
    pub input: Option<AgentInputReceiptV1>,
    pub wait: Option<AgentInputWaitV1>,
}

/// Live facts the queue cannot infer from its rows. A quiet turn is one
/// the runtime permits the queue to probe for a new start. A conversation
/// whose provider isn't running has none: its turn and its requests can be
/// left over from that provider, so no input waits for them.
#[derive(Default)]
pub struct AgentQueueRuntimeV1 {
    pub steers: bool,
    pub quiet: Option<crate::AgentTimelineActiveTurnV1>,
}

pub type AgentQueueRuntimeRead<'a> =
    dyn Fn(&crate::AgentInteractionBindingV1) -> Option<AgentQueueRuntimeV1> + Sync + 'a;

pub trait AgentQueuedTurnStore: Send + Sync {
    fn inspect_agent_input<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        message: &'a AgentClientMessageIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentInputReceiptV1>> {
        Box::pin(async move {
            Ok(self
                .inspect_agent_input_with_wait(session, message, None)
                .await?
                .input)
        })
    }

    /// Read the receipt and, only when requested, its wait in one snapshot.
    fn inspect_agent_input_with_wait<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        message: &'a AgentClientMessageIdV1,
        runtime: Option<&'a AgentQueueRuntimeRead<'a>>,
    ) -> DomainStoreFuture<'a, AgentInputInspectionV1>;

    /// Queues input for a later turn. The person's own message (`origin`)
    /// is marked when it is queued, and counts as theirs once a turn takes
    /// it.
    fn enqueue_agent_turn<'a>(
        &'a self,
        intent: &'a AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
    ) -> DomainStoreFuture<'a, AgentQueuedTurnRecordV1> {
        self.enqueue_agent_turn_from(intent, origin, None)
    }

    /// As [`Self::enqueue_agent_turn`], for input that came by `route`.
    fn queue_agent_input<'a>(
        &'a self,
        intent: &'a AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
        route: AgentQueuedInputRouteV1<'a>,
    ) -> DomainStoreFuture<'a, AgentQueuedTurnRecordV1>;

    /// As [`Self::enqueue_agent_turn`], for input that is Dure's `notice`:
    /// a message a link gave the conversation from an agent on another
    /// backend (#1799), or a switch's continuation (#2790). It waits as that
    /// notice, which a turn that takes it records. Only the backend's own
    /// delivery names one.
    fn enqueue_agent_turn_from<'a>(
        &'a self,
        intent: &'a AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
        notice: Option<&'a crate::AgentNoticeV1>,
    ) -> DomainStoreFuture<'a, AgentQueuedTurnRecordV1> {
        self.queue_agent_input(intent, origin, AgentQueuedInputRouteV1::Backend(notice))
    }

    fn cancel_queued_agent_turn<'a>(
        &'a self,
        request: &'a AgentCancelQueuedTurnV1,
        canceled_at_ms: i64,
    ) -> DomainStoreFuture<'a, AgentQueuedTurnRecordV1> {
        // A caller without runtime knowledge must preserve a current reservation.
        self.cancel_queued_agent_turn_unless(request, canceled_at_ms, &|_| true)
    }

    /// Check the live provider only for an input reserved on the current
    /// runtime, inside the same write transaction as withdrawal.
    fn cancel_queued_agent_turn_unless<'a>(
        &'a self,
        request: &'a AgentCancelQueuedTurnV1,
        canceled_at_ms: i64,
        awaiting: &'a (dyn Fn(&crate::AgentInteractionBindingV1) -> bool + Sync),
    ) -> DomainStoreFuture<'a, AgentQueuedTurnRecordV1>;

    fn read_queued_agent_turns<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        after_sequence: i64,
    ) -> DomainStoreFuture<'a, AgentQueuedInputPageV1>;

    fn has_queued_agent_turns<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
    ) -> DomainStoreFuture<'a, bool>;

    fn agents_with_queued_turns(&self) -> DomainStoreFuture<'_, Vec<AgentIdV1>>;

    /// What waits in the queue of each of `sessions`, read at once for a
    /// listing. A conversation in which nothing waits is left out.
    fn queued_input_waits<'a>(
        &'a self,
        sessions: &'a [AgentInteractionSessionIdV1],
    ) -> DomainStoreFuture<'a, BTreeMap<AgentInteractionSessionIdV1, AgentQueuedInputWaitV1>>;

    /// Takes the handover of a move that left the Agent at rest out of the
    /// queue when it comes next, and records it in the timeline without a
    /// turn: a move alone starts no work. The next turn's provider is given it
    /// ([`crate::AgentTimelineStore::unread_handovers`]). Whether one was taken.
    fn take_resting_handover<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
        at_ms: i64,
    ) -> DomainStoreFuture<'a, bool>;

    /// Atomically claims the oldest input and prepares its existing turn effect.
    /// A replay never obtains permission to execute that effect again.
    fn prepare_queued_agent_turn<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
        dispatched_at_ms: i64,
    ) -> DomainStoreFuture<'a, Option<AgentTurnEffectReceiptV1>> {
        self.prepare_queued_agent_turn_with_admission(
            session,
            runtime,
            dispatched_at_ms,
            false,
            None,
        )
    }

    fn prepare_queued_agent_turn_with_admission<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
        dispatched_at_ms: i64,
        defer: bool,
        quiet: Option<&'a crate::AgentTimelineActiveTurnV1>,
    ) -> DomainStoreFuture<'a, Option<AgentTurnEffectReceiptV1>>;

    /// Earliest retry of a clean refusal in the currently running turn.
    fn next_queued_steer_retry_at_ms<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
    ) -> DomainStoreFuture<'a, Option<i64>>;

    /// As [`Self::claim_queued_agent_steer`], for a caller that needs only
    /// the claim's effect.
    fn prepare_queued_agent_steer<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
        dispatched_at_ms: i64,
    ) -> DomainStoreFuture<'a, Option<AgentTurnEffectReceiptV1>> {
        Box::pin(async move {
            let claimed = self.claim_queued_agent_steer(session, runtime, dispatched_at_ms);
            Ok(claimed.await?.map(|steer| steer.effect))
        })
    }

    /// Claims the oldest queued input that can join the running turn. One
    /// that carries the person's message takes the person's input, then what
    /// was sent to the agent ([`AgentQueuedInputRouteV1::Sent`]), and no
    /// other. Clean refusals pause before another offer to this turn.
    /// The claim and steering intent commit together.
    fn claim_queued_agent_steer<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
        dispatched_at_ms: i64,
    ) -> DomainStoreFuture<'a, Option<AgentQueuedSteerV1>>;
}
