//! Accepted future input belongs to the conversation, independently of its views.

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
/// a steer: the conversation keeps that steer under the input's own ID.
#[must_use]
pub fn refused_steer_queue_id(client_message_id: &str) -> String {
    format!("{client_message_id}-queued")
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

/// Why a queued input has not started a turn yet, computed from the same
/// readiness gate `prepare_queued_agent_turn` enforces (#1135).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentQueueHoldReasonV1 {
    #[serde(rename_all = "camelCase")]
    ActiveTurn { turn_id: AgentTurnIdV1 },
    #[serde(rename_all = "camelCase")]
    PendingInteraction { count: u64 },
    #[serde(rename_all = "camelCase")]
    EarlierQueuedInputs { count: u64 },
}

/// Whether the provider has taken up a delivered prompt, read from the newest
/// `prompt_state` evidence row for that client message ID (#1135).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentInputTakeUpV1 {
    Waiting,
    Started,
    Canceled,
    Unknown,
}

/// Enriched read of one input (`agent_conversation.inspect_input`): the kept
/// receipt, why a queued input is still waiting, and whether the provider has
/// taken up a delivered prompt (#1135).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentInputInspectionV1 {
    pub input: Option<AgentInputReceiptV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_reason: Option<AgentQueueHoldReasonV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub take_up: Option<AgentInputTakeUpV1>,
}

/// Outcome of `enqueue_agent_turn_with_hold_reason`: the durable queued-turn
/// receipt and why it is currently held in the queue, if anything holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentEnqueuedTurnV1 {
    pub receipt: AgentQueuedTurnRecordV1,
    pub hold_reason: Option<AgentQueueHoldReasonV1>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentInputReadRequestV1 {
    pub schema_version: u16,
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub client_message_id: AgentClientMessageIdV1,
}

pub trait AgentQueuedTurnStore: Send + Sync {
    fn inspect_agent_input<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        message: &'a AgentClientMessageIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentInputReceiptV1>>;

    fn inspect_agent_input_details<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        message: &'a AgentClientMessageIdV1,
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
    ) -> DomainStoreFuture<'a, AgentQueuedTurnRecordV1>;

    /// As [`Self::enqueue_agent_turn_from`], also reporting why the queued
    /// input has not started a turn yet in the same transaction (#1135).
    fn enqueue_agent_turn_with_hold_reason<'a>(
        &'a self,
        intent: &'a AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
        notice: Option<&'a crate::AgentNoticeV1>,
    ) -> DomainStoreFuture<'a, AgentEnqueuedTurnV1>;

    fn cancel_queued_agent_turn<'a>(
        &'a self,
        request: &'a AgentCancelQueuedTurnV1,
        canceled_at_ms: i64,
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

    /// Atomically claims the oldest input and prepares its existing turn effect.
    /// A replay never obtains permission to execute that effect again.
    fn prepare_queued_agent_turn<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
        dispatched_at_ms: i64,
    ) -> DomainStoreFuture<'a, Option<AgentTurnEffectReceiptV1>>;

    /// Claims the oldest queued person input that can join the running turn.
    /// Input already refused as a steer waits for a new turn.
    /// The claim and steering intent commit together.
    fn prepare_queued_agent_steer<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
        dispatched_at_ms: i64,
    ) -> DomainStoreFuture<'a, Option<AgentTurnEffectReceiptV1>>;
}
