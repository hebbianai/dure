mod attention_response;

use crate::connection::{
    AcceptedRecord, BufferedRecordRead, TerminalInputWriterCapability, TerminalProjectionHandle,
    TerminalSurfaceDetachHandle,
};
use crate::{
    AttachReplay, ClientError, ConnectionOptions, ConnectionRecord, LocalAttachRole,
    LocalConnection, TerminalUpstreamHandles,
};
#[cfg(feature = "local-runtime")]
use crate::{LocalSessionCatalog, SessionClass, SessionFence, SessionSelector};
use hmux_runtime_contract::{TERMINAL_INPUT_INTENT_CAPABILITY, TERMINAL_STATE_BASE_PROTOCOL_MINOR};
use hmux_session_protocol::{
    AGENT_IDENTITY_PROJECTION_CAPABILITY, AGENT_PROMPT_CAPABILITY,
    AGENT_PROMPT_WHILE_WORKING_CAPABILITY, AgentPromptCapabilitySelection, DEFAULT_MAX_FRAME_BYTES,
    FrameBody, LEGACY_INITIAL_AGENT_PROMPT_CAPABILITY, MANAGED_AUTHORIZATION_GRANT_CAPABILITY,
    PROCESS_OBSERVED_AGENT_PROMPT_CAPABILITY, PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY,
    PROVIDER_CONVERSATION_IDENTITY_CAPABILITY, WORKING_DIRECTORY_FRAME_CAPABILITY,
};
#[cfg(feature = "local-runtime")]
use hmux_session_protocol::{AttachMode, select_managed_agent_prompt_capability};
use std::collections::VecDeque;
use std::fmt;
use std::time::{Duration, Instant};
use terminal_state_protocol::{
    AgentPromptInputIntent, AttentionResponseInputIntent, DraftGuardedInputIntent,
    ExistingConversationPromptTarget, FollowTail, FreshAgentPromptTarget, InputIntent,
    InputReceipt, InputRefusalReason, KeyInputIntent, MAX_AGENT_PROMPT_ADMISSION_WAIT_MS,
    MAX_DRAFT_GUARD_ADMISSION_WAIT_MS, MAX_VIEWPORT_FRAME_BYTES, PasteInputIntent,
    ProcessObservedFreshAgentPromptTarget, ResizeInputIntent, ResizeReceipt, RowTermination,
    ScrollRows, SetViewportRows, TerminalEvent, TerminalStateRecord, TextInputIntent,
    ViewportFrame, ViewportFrameAssembler, ViewportFrameAssembly, ViewportFrameProgress,
    ViewportIntent, WheelReceipt, agent_prompt_input_intent, decode_record, input_intent,
    input_receipt, terminal_state_record, viewport_intent,
};

const MAX_PENDING_SURFACE_EVENTS: usize = 64;
const MAX_BUFFERED_SURFACE_STEPS_PER_PASS: usize = 64;
const MAX_BUFFERED_SURFACE_PAYLOAD_BYTES_PER_PASS: usize =
    MAX_VIEWPORT_FRAME_BYTES + DEFAULT_MAX_FRAME_BYTES;
/// How long a prompt the person sends from elsewhere waits for their own
/// last Enter in the terminal to settle, at most. The Host settles an Enter
/// that began no turn once its prompt shows again for three seconds, and an
/// answer three seconds after its dialog closed; a turn the Enter began is
/// reported within moments.
const OWN_ENTER_WAIT: Duration = Duration::from_secs(6);
/// Bounds of `agent_prompt_receipt_margin`.
const AGENT_PROMPT_RECEIPT_MARGIN_MIN: Duration = Duration::from_millis(500);
const AGENT_PROMPT_RECEIPT_MARGIN_MAX: Duration = Duration::from_secs(1);
/// What a confirmed agent prompt or draft-guarded write keeps of its
/// caller's `timeout` for the Host's receipt; the Host waits the rest. The
/// Host refuses a write once its wait is spent, but the refusal still has
/// to reach the caller in time. A receipt that arrives after the caller gave
/// up turns a clean "not written" into "outcome unknown", which a sender
/// must not retry. A loaded Host (a busy machine, many sessions at once)
/// can take several hundred milliseconds to settle the provider's output,
/// decide and answer, so the margin grows with the wait: a quarter of the
/// timeout, at least 500 ms and at most 1 s.
#[must_use]
pub fn agent_prompt_receipt_margin(timeout: Duration) -> Duration {
    (timeout / 4).clamp(
        AGENT_PROMPT_RECEIPT_MARGIN_MIN,
        AGENT_PROMPT_RECEIPT_MARGIN_MAX,
    )
}

/// The Host's refusal of an agent prompt over the agent's own state.
const AGENT_PROMPT_RUNTIME_CHANGED: &str = "hmux_agent_prompt_runtime_changed";

/// Pause between definite draft refusals when the Host answered before the
/// caller's wait budget elapsed.
const DRAFT_GUARD_RETRY_INTERVAL: Duration = Duration::from_millis(250);

/// Final correlated receipts for one orchestration-level command input.
/// Ordinary text and submit remain separate semantic records all the way to
/// the Host. A draft-guarded input is one Host transaction, so its text and
/// submit share a single record and the receipt is marked atomic. There is
/// intentionally no controller generation because terminal input intents do
/// not acquire a controller lease.
#[derive(Clone, Eq, PartialEq)]
pub struct TerminalCommandInputReceipt {
    terminal_epoch: String,
    text: Option<InputReceipt>,
    submit: Option<InputReceipt>,
    atomic: bool,
    draft_guarded: bool,
}

impl fmt::Debug for TerminalCommandInputReceipt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TerminalCommandInputReceipt")
            .field("terminal_epoch", &self.terminal_epoch)
            .field(
                "text_record_id",
                &self
                    .text
                    .as_ref()
                    .map(|receipt| receipt.in_reply_to_record_id),
            )
            .field(
                "submit_record_id",
                &self
                    .submit
                    .as_ref()
                    .map(|receipt| receipt.in_reply_to_record_id),
            )
            .field("atomic", &self.atomic)
            .field("draft_guarded", &self.draft_guarded)
            .finish()
    }
}

impl TerminalCommandInputReceipt {
    #[must_use]
    pub fn terminal_epoch(&self) -> &str {
        &self.terminal_epoch
    }

    #[must_use]
    pub fn text(&self) -> Option<&InputReceipt> {
        self.text.as_ref()
    }

    #[must_use]
    pub fn submit(&self) -> Option<&InputReceipt> {
        self.submit.as_ref()
    }

    /// Whether text and submit were admitted and written as one
    /// draft-guarded Host transaction sharing a single record.
    #[must_use]
    pub fn atomic(&self) -> bool {
        self.atomic
    }

    /// Whether the Host draft guard admitted this write. A guarded request to
    /// a Host or relay without the guard is sent as ordinary input and reports
    /// `false`, so callers can tell the user the draft was not checked.
    #[must_use]
    pub fn draft_guarded(&self) -> bool {
        self.draft_guarded
    }
}

/// Failure posture for an ordered text-then-submit operation. Callers follow
/// `delivery_state` and never infer retry safety from `body_delivered == false`:
/// the first intent itself can have an unknown PTY outcome.
#[derive(Debug)]
pub struct TerminalCommandInputError {
    source: ClientError,
    body_delivered: bool,
}

impl TerminalCommandInputError {
    fn new(source: ClientError, body_delivered: bool) -> Self {
        Self {
            source,
            body_delivered,
        }
    }

    #[must_use]
    pub fn code(&self) -> &str {
        self.source.code()
    }

    #[must_use]
    pub fn body_delivered(&self) -> bool {
        self.body_delivered
    }

    /// Conservative retry posture projected from the semantic operation. A
    /// failed Host receipt can represent a partial PTY write, so only a final
    /// refusal is classified as definitely not written.
    #[must_use]
    pub fn delivery_state(&self) -> &'static str {
        if self.body_delivered {
            "body_written_submit_unknown"
        } else if matches!(
            self.source.code(),
            "hmux_terminal_input_outcome_unknown"
                | "hmux_terminal_input_failed"
                | "hmux_terminal_input_receipt_invalid"
        ) {
            "unknown"
        } else {
            "not_written"
        }
    }
}

impl fmt::Display for TerminalCommandInputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.source.fmt(formatter)
    }
}

impl std::error::Error for TerminalCommandInputError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// What became of a managed agent's first prompt sent with its hold
/// (`TerminalSurfaceAttachment::send_or_hold_fresh_agent_prompt_confirmed`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FreshAgentPromptDelivery {
    /// Written as the provider's first prompt.
    Written(TerminalAgentPromptReceipt),
    /// The start was still converging when the wait ended, so the Host keeps
    /// the prompt and writes it once the start converges, at most once. It
    /// must not be sent again.
    Held(TerminalAgentPromptHeld),
}

/// The Host's answer that it keeps a first prompt for its start.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TerminalAgentPromptHeld {
    terminal_epoch: String,
    record_id: u64,
}

impl TerminalAgentPromptHeld {
    #[must_use]
    pub fn terminal_epoch(&self) -> &str {
        &self.terminal_epoch
    }

    #[must_use]
    pub fn record_id(&self) -> u64 {
        self.record_id
    }
}

/// Final proof for one Host-atomic agent prompt operation.
#[derive(Clone, Eq, PartialEq)]
pub struct TerminalAgentPromptReceipt {
    terminal_epoch: String,
    input: InputReceipt,
    input_baseline_output_sequence: u64,
    agent_runtime_revision: Option<u64>,
}

impl fmt::Debug for TerminalAgentPromptReceipt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TerminalAgentPromptReceipt")
            .field("terminal_epoch", &self.terminal_epoch)
            .field("record_id", &self.input.in_reply_to_record_id)
            .field(
                "input_baseline_output_sequence",
                &self.input_baseline_output_sequence,
            )
            .field("agent_runtime_revision", &self.agent_runtime_revision)
            .finish()
    }
}

impl TerminalAgentPromptReceipt {
    #[must_use]
    pub fn terminal_epoch(&self) -> &str {
        &self.terminal_epoch
    }

    #[must_use]
    pub fn input(&self) -> &InputReceipt {
        &self.input
    }

    #[must_use]
    pub fn input_baseline_output_sequence(&self) -> u64 {
        self.input_baseline_output_sequence
    }

    #[must_use]
    pub fn admitted_agent_runtime_revision(&self) -> Option<u64> {
        self.agent_runtime_revision
    }
}

/// Retry posture for a single agent-prompt operation. Only failures that
/// happen before the terminal record starts writing, plus final Host refusals,
/// are definitely safe to retry.
#[derive(Debug)]
pub struct TerminalAgentPromptError {
    source: ClientError,
    outcome_unknown: bool,
}

impl TerminalAgentPromptError {
    fn new(source: ClientError) -> Self {
        let outcome_unknown = terminal_input_outcome_is_unknown(source.code());
        Self {
            source,
            outcome_unknown,
        }
    }

    fn not_written(source: ClientError) -> Self {
        Self {
            source,
            outcome_unknown: false,
        }
    }

    #[must_use]
    pub fn code(&self) -> &str {
        self.source.code()
    }

    #[must_use]
    pub fn delivery_state(&self) -> &'static str {
        if self.outcome_unknown {
            "unknown"
        } else {
            "not_written"
        }
    }
}

impl fmt::Display for TerminalAgentPromptError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.source.fmt(formatter)
    }
}

impl std::error::Error for TerminalAgentPromptError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// One complete viewport frame plus an exact logical-text projection.
#[derive(Clone)]
pub struct TerminalSurfaceFrame {
    record_id: u64,
    terminal_epoch: String,
    through_output_seq: u64,
    state_revision: u64,
    viewport: ViewportFrame,
    text: String,
}

impl fmt::Debug for TerminalSurfaceFrame {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TerminalSurfaceFrame")
            .field("record_id", &self.record_id)
            .field("terminal_epoch", &self.terminal_epoch)
            .field("through_output_seq", &self.through_output_seq)
            .field("state_revision", &self.state_revision)
            .field("projection_revision", &self.viewport.projection_revision)
            .field("text", &"<redacted>")
            .finish()
    }
}

impl TerminalSurfaceFrame {
    pub fn decode(encoded: &[u8]) -> Result<Self, ClientError> {
        let decoded = decode_record(encoded)?;
        Self::from_decoded(decoded)
    }

    fn from_decoded(decoded: terminal_state_protocol::DecodedRecord) -> Result<Self, ClientError> {
        let record = decoded.record;
        let Some(terminal_state_record::Body::ViewportFrame(viewport)) = record.body else {
            return Err(ClientError::transport(
                "hmux_terminal_viewport_frame_required",
                "terminal surface projection requires a complete viewport frame",
            ));
        };
        let text = project_text(&viewport)?;
        Ok(Self {
            record_id: decoded.metadata.record_id,
            terminal_epoch: record.terminal_epoch,
            through_output_seq: record.through_output_seq,
            state_revision: record.state_revision,
            viewport: *viewport,
            text,
        })
    }

    #[must_use]
    pub fn record_id(&self) -> u64 {
        self.record_id
    }

    #[must_use]
    pub fn terminal_epoch(&self) -> &str {
        &self.terminal_epoch
    }

    #[must_use]
    pub fn through_output_seq(&self) -> u64 {
        self.through_output_seq
    }

    #[must_use]
    pub fn state_revision(&self) -> u64 {
        self.state_revision
    }

    #[must_use]
    pub fn viewport(&self) -> &ViewportFrame {
        &self.viewport
    }

    /// Taken in the middle of a synchronized update (DEC mode 2026). Clients
    /// keep the picture before it until the update ends.
    fn is_unfinished(&self) -> bool {
        self.viewport
            .input_modes
            .as_ref()
            .is_some_and(|modes| modes.synchronized_output)
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    fn progress(&self) -> ViewportFrameProgress {
        ViewportFrameProgress {
            terminal_epoch: self.terminal_epoch.clone(),
            through_output_seq: self.through_output_seq,
            state_revision: self.state_revision,
            projection_revision: self.viewport.projection_revision,
            applied_intent_seq: self.viewport.applied_intent_seq,
        }
    }
}

/// Whether an attached surface only observes frames or may also write to the
/// terminal. Both use the observer attach mode; writable admission comes only
/// from the semantic input capability.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalSurfaceAccess {
    ReadOnly,
    Writer,
}

/// A correlated final binary outcome. There is intentionally no accepted,
/// revoked, or released state because semantic input has no controller lease.
#[derive(Clone, PartialEq)]
pub enum TerminalIntentReceipt {
    Input(InputReceipt),
    Resize(ResizeReceipt),
    Wheel(WheelReceipt),
}

impl fmt::Debug for TerminalIntentReceipt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Input(receipt) => formatter
                .debug_struct("TerminalInputReceipt")
                .field("in_reply_to_record_id", &receipt.in_reply_to_record_id)
                .finish_non_exhaustive(),
            Self::Resize(receipt) => formatter
                .debug_struct("TerminalResizeReceipt")
                .field("in_reply_to_record_id", &receipt.in_reply_to_record_id)
                .finish_non_exhaustive(),
            Self::Wheel(receipt) => formatter
                .debug_struct("TerminalWheelReceipt")
                .field("in_reply_to_record_id", &receipt.in_reply_to_record_id)
                .finish_non_exhaustive(),
        }
    }
}

pub enum TerminalSurfaceEvent {
    Frame(Box<TerminalSurfaceFrame>),
    Event(TerminalEvent),
    Receipt(TerminalIntentReceipt),
    Control(Box<FrameBody>),
}

impl fmt::Debug for TerminalSurfaceEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Frame(frame) => formatter.debug_tuple("Frame").field(frame).finish(),
            Self::Event(event) => formatter
                .debug_struct("Event")
                .field("event_id", &event.event_id)
                .finish_non_exhaustive(),
            Self::Receipt(receipt) => formatter.debug_tuple("Receipt").field(receipt).finish(),
            Self::Control(body) => formatter.debug_tuple("Control").field(body).finish(),
        }
    }
}

/// How long a held frame waits before its hold is asked again whether it is
/// over.
const FRAME_HOLD_RECHECK: Duration = Duration::from_millis(200);

/// How long after its due time a frame taken in the middle of a synchronized
/// update still waits for the finished one, which the Host sends 33 ms later.
const UNFINISHED_FRAME_GRACE: Duration = Duration::from_millis(100);

/// How long [`TerminalSurfaceAttachment::read_held_delivery_record`] keeps a
/// frame for a newer one.
pub trait FrameHold {
    /// Asked once, when a frame's wait begins: when it goes at the latest. One
    /// taken in the middle of a synchronized update may go 100 ms later.
    fn due(&self) -> Instant;

    /// Asked again whenever a newer frame took its place, and a few times a
    /// second: whether somebody looks at the screen by now, so that the newest
    /// one goes at once.
    fn is_over(&self) -> bool {
        false
    }
}

/// One ephemeral terminal projection and its single underlying connection.
///
/// The leaf retains only the latest complete bounded frame. It has no history
/// cache, PTY handle, controller generation, or reconnectable projection id.
pub struct TerminalSurfaceAttachment {
    connection: LocalConnection,
    projection: TerminalProjectionHandle,
    input_writer: Option<TerminalInputWriterCapability>,
    current: TerminalSurfaceFrame,
    initial_agent_identity: Option<crate::AgentIdentityDescriptor>,
    initial_agent_runtime_state: Option<crate::AgentRuntimeStateDescriptor>,
    initial_provider_conversation_identity: Option<crate::ProviderConversationIdentityDescriptor>,
    initial_working_directory: Option<crate::WorkingDirectoryDescriptor>,
    initial_delivery_records: Vec<Vec<u8>>,
    pending_delivery_parts: Vec<Vec<u8>>,
    delivery_queue: VecDeque<TerminalSurfaceDelivery>,
    delivery_queue_bytes: usize,
    deferred_delivery_error: Option<ClientError>,
    /// The newest frame that [`Self::read_delivery_record_without_frames`]
    /// left out.
    skipped_frame: Option<TerminalDeliveryBatch>,
    read_mode: Option<TerminalSurfaceReadMode>,
    next_record_id: u64,
    next_viewport_intent_seq: u64,
    pending_events: VecDeque<TerminalSurfaceEvent>,
    viewport_frames: ViewportFrameAssembler,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TerminalSurfaceReadMode {
    Events,
    Delivery,
}

struct TerminalDeliveryBatch {
    records: VecDeque<Vec<u8>>,
    replaceable_viewport: bool,
}

enum TerminalSurfaceDelivery {
    Terminal(TerminalDeliveryBatch),
    Control(Box<FrameBody>),
}

impl TerminalSurfaceDelivery {
    fn is_replaceable_viewport(&self) -> bool {
        matches!(
            self,
            Self::Terminal(TerminalDeliveryBatch {
                replaceable_viewport: true,
                ..
            })
        )
    }

    fn is_exit(&self) -> bool {
        matches!(self, Self::Control(body) if matches!(body.as_ref(), FrameBody::Exit(_)))
    }

    fn accounted_bytes(&self) -> usize {
        match self {
            Self::Terminal(batch) => batch.records.iter().map(Vec::len).sum(),
            Self::Control(_) => DEFAULT_MAX_FRAME_BYTES,
        }
    }
}

impl fmt::Debug for TerminalSurfaceAttachment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TerminalSurfaceAttachment")
            .field("writer", &self.input_writer.is_some())
            .field("current", &self.current)
            .finish_non_exhaustive()
    }
}

impl TerminalSurfaceAttachment {
    /// Builds the only attach posture this leaf uses. A writable surface is
    /// still an observer and never asks for shared input or a controller lease.
    #[must_use]
    pub fn connection_options(
        access: TerminalSurfaceAccess,
        authorization_proof_reference: Option<String>,
    ) -> ConnectionOptions {
        Self::connection_options_with_capabilities(access, authorization_proof_reference, &[])
    }

    fn connection_options_with_capabilities(
        access: TerminalSurfaceAccess,
        authorization_proof_reference: Option<String>,
        additional_capabilities: &[&'static str],
    ) -> ConnectionOptions {
        let has_authorization_proof = authorization_proof_reference.is_some();
        let mut optional_capabilities = vec![
            AGENT_IDENTITY_PROJECTION_CAPABILITY,
            PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
            PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY,
            WORKING_DIRECTORY_FRAME_CAPABILITY,
        ];
        if has_authorization_proof {
            optional_capabilities.push(MANAGED_AUTHORIZATION_GRANT_CAPABILITY);
        }
        optional_capabilities.extend_from_slice(additional_capabilities);
        let options =
            ConnectionOptions::new(LocalAttachRole::Observer, authorization_proof_reference)
                .with_optional_capabilities(&optional_capabilities)
                .with_terminal_viewport_projection()
                .with_agent_runtime_state()
                .with_terminal_viewport_wheel()
                .with_terminal_viewport_multipart()
                .with_terminal_history_find();
        match access {
            TerminalSurfaceAccess::ReadOnly => options,
            TerminalSurfaceAccess::Writer => options
                .with_terminal_input_intents()
                .with_terminal_draft_guarded_keys_input()
                .with_terminal_draft_guarded_over_draft_input()
                .with_terminal_attention_response_input()
                .with_terminal_draft_resolution_input(),
        }
    }

    /// Builds the explicit attach posture for one Host-atomic agent prompt
    /// operation. A remote gateway may supply the local managed grant;
    /// direct local callers pass the grant they minted for this attachment.
    #[must_use]
    pub fn agent_prompt_connection_options(
        authorization_proof_reference: Option<String>,
    ) -> ConnectionOptions {
        Self::connection_options_with_capabilities(
            TerminalSurfaceAccess::ReadOnly,
            authorization_proof_reference,
            &[
                AGENT_PROMPT_CAPABILITY,
                PROCESS_OBSERVED_AGENT_PROMPT_CAPABILITY,
                AGENT_PROMPT_WHILE_WORKING_CAPABILITY,
                LEGACY_INITIAL_AGENT_PROMPT_CAPABILITY,
            ],
        )
    }

    /// Opens one exact local managed generation for an agent prompt while
    /// keeping discovery fencing and the one-use proof inside hmux-client.
    #[cfg(feature = "local-runtime")]
    pub fn connect_local_agent_prompt(
        catalog: &LocalSessionCatalog,
        expected: &SessionFence,
    ) -> Result<Self, ClientError> {
        Self::connect_local_agent_prompt_with_actor(catalog, expected, None)
    }

    /// Like [`Self::connect_local_agent_prompt`], declaring that the prompt is
    /// typed by the person (for example from the phone Chat tab, #3242).
    #[cfg(feature = "local-runtime")]
    pub fn connect_local_person_agent_prompt(
        catalog: &LocalSessionCatalog,
        expected: &SessionFence,
    ) -> Result<Self, ClientError> {
        Self::connect_local_agent_prompt_with_actor(
            catalog,
            expected,
            Some(hmux_session_protocol::InputActor::Person),
        )
    }

    #[cfg(feature = "local-runtime")]
    fn connect_local_agent_prompt_with_actor(
        catalog: &LocalSessionCatalog,
        expected: &SessionFence,
        actor: Option<hmux_session_protocol::InputActor>,
    ) -> Result<Self, ClientError> {
        let session = open_exact_local_managed(
            catalog,
            expected,
            "hmux_agent_prompt_requires_managed",
            "agent prompt input requires a managed session",
        )?;
        let selected_prompt = select_managed_agent_prompt_capability(
            AttachMode::Observer,
            true,
            &session.descriptor().capabilities,
            &session.descriptor().capabilities,
        );
        let proof = session.managed_attach_authorization_proof()?;
        let mut options =
            Self::agent_prompt_connection_options(Some(proof)).with_input_actor(actor);
        if selected_prompt == Some(AgentPromptCapabilitySelection::LegacyFresh) {
            options = options.with_legacy_agent_prompt_fallback();
        }
        let connection = session.connect_with_options(options)?;
        Self::from_connection(connection)
    }

    /// Answers the approval `attention_id` names on one exact local managed
    /// generation with `choice`, written as `keys` (W3C key and code pairs the
    /// provider's prompt takes for that choice). Refuses before writing
    /// (`hmux_attention_response_changed`) unless the attach seed shows that
    /// approval pending, offering `choice` and with its dialog on the
    /// terminal; the Host then rechecks all of it under its PTY writer. A Host
    /// that cannot say which dialog the terminal shows takes no answer from
    /// here. There is no retry.
    ///
    /// "Always allow" (`ApproveAlways`) names `always_rule`, the rule the
    /// person was shown it saves, and is offered only while the request's is
    /// that rule (`AgentApprovalRequest::always`); without one it is refused.
    /// The Host types its key only while the dialog has shown that rule for
    /// longer than this answer can wait.
    ///
    /// `admits` is the caller's own rule for the pending request, read on the
    /// attach that answers it. What it turns down is not written either
    /// (`hmux_attention_response_not_admitted`).
    #[cfg(feature = "local-runtime")]
    #[allow(clippy::too_many_arguments)]
    pub fn answer_local_approval(
        catalog: &LocalSessionCatalog,
        expected: &SessionFence,
        attention_id: &str,
        choice: hmux_session_protocol::AgentApprovalChoice,
        always_rule: Option<&str>,
        keys: &[(&str, &str)],
        timeout: Duration,
        admits: impl FnOnce(&hmux_session_protocol::AgentApprovalRequest) -> bool,
    ) -> Result<InputReceipt, ClientError> {
        Self::answer_local_attention(catalog, expected, attention_id, timeout, |runtime| {
            match offered_approval(runtime, attention_id, choice, always_rule).map(admits) {
                Some(true) => Ok(keys.to_vec()),
                Some(false) => Err(attention_response_not_admitted(
                    "the pending approval takes no such answer from here; nothing was written",
                )),
                None => Err(attention_response_changed()),
            }
        })
    }

    /// Answers the question `attention_id` names on one exact local managed
    /// generation by picking its option `option`, the one the person read
    /// under `question`, with that option's key among `option_keys` (the W3C
    /// key and code pairs the provider's dialog takes for its options, in
    /// their order). Refuses before writing (`hmux_attention_response_changed`)
    /// unless the attach seed shows that question pending and answerable from
    /// here (`AgentQuestionRequest::answerable_question`), asking `question`
    /// and offering `option`; the Host then rechecks under its PTY writer that
    /// the terminal shows that question's dialog whole and untouched, and that
    /// the key picks one of its options. An option `option_keys` has no key
    /// for is not written (`hmux_attention_response_not_admitted`), nor is one
    /// `admits`, the caller's own last look, turns down. There is no retry.
    #[cfg(feature = "local-runtime")]
    #[allow(clippy::too_many_arguments)]
    pub fn answer_local_question(
        catalog: &LocalSessionCatalog,
        expected: &SessionFence,
        attention_id: &str,
        question: &str,
        option: &str,
        option_keys: &[(&str, &str)],
        timeout: Duration,
        admits: impl FnOnce() -> bool,
    ) -> Result<InputReceipt, ClientError> {
        Self::answer_local_attention(catalog, expected, attention_id, timeout, |runtime| {
            let runtime = runtime
                .filter(|state| state.attention_id.as_deref() == Some(attention_id))
                .ok_or_else(attention_response_changed)?;
            let key = if runtime.input_reason == Some(crate::AgentInputReason::ResumeChoice) {
                // The Host recognizes this menu itself. A digit from a
                // provider-reported question would not answer it.
                if question != "Resume this long conversation?" || option != "Resume from summary" {
                    return Err(attention_response_changed());
                }
                ("Enter", "Enter")
            } else {
                let place = offered_option(Some(runtime), attention_id, question, option)
                    .ok_or_else(attention_response_changed)?;
                option_keys.get(place).copied().ok_or_else(|| {
                    attention_response_not_admitted(
                        "this question's dialog takes no answer from here; nothing was written",
                    )
                })?
            };
            if !admits() {
                return Err(attention_response_not_admitted(
                    "the pending question takes no such answer from here; nothing was written",
                ));
            }
            Ok(vec![key])
        })
    }

    /// Answers the attention `attention_id` names with the keys `answer`
    /// picks from the runtime state of the attach that writes them, or
    /// refuses with nothing written as `answer` says.
    #[cfg(feature = "local-runtime")]
    fn answer_local_attention<'k>(
        catalog: &LocalSessionCatalog,
        expected: &SessionFence,
        attention_id: &str,
        timeout: Duration,
        answer: impl FnOnce(
            Option<&crate::AgentRuntimeStateDescriptor>,
        ) -> Result<Vec<(&'k str, &'k str)>, ClientError>,
    ) -> Result<InputReceipt, ClientError> {
        let mut surface = Self::connect_local_attention_response(catalog, expected)?;
        let answered = answer(surface.initial_agent_runtime_state()).and_then(|keys| {
            surface.send_attention_response_confirmed(attention_id, &keys, timeout)
        });
        let _ = surface.detach();
        answered
    }

    /// Sends `prompt` once more after the Host refused it (`refused`) only
    /// because the provider has not reported its conversation since it
    /// started. Such a provider reports with its first turn, which this prompt
    /// is to begin, so waiting for the report never ends. The Host still knows
    /// the conversation the launch named, and the program says itself that it
    /// rests (`rests_before_its_first_report`, read on a new attach): then the
    /// prompt goes in as one draft-guarded write, which the Host keeps out
    /// while the person has unsent text or a question, an approval or a dialog
    /// is open. Everything else keeps `refused`, with nothing written. Only
    /// for Hosts of 0.3.68 and older: a newer one takes such a prompt itself.
    #[cfg(feature = "local-runtime")]
    pub fn send_local_agent_prompt_before_first_report(
        catalog: &LocalSessionCatalog,
        fence: &SessionFence,
        expected: &crate::ProviderConversationIdentitySeed,
        prompt: &str,
        refused: TerminalAgentPromptError,
        timeout: Duration,
    ) -> Result<TerminalAgentPromptReceipt, TerminalAgentPromptError> {
        if refused.code() != AGENT_PROMPT_RUNTIME_CHANGED {
            return Err(refused);
        }
        let attached = open_exact_local_managed(
            catalog,
            fence,
            "hmux_agent_prompt_requires_managed",
            "agent prompt input requires a managed session",
        )
        .and_then(|session| {
            session.connect_with_options(Self::connection_options(
                TerminalSurfaceAccess::Writer,
                None,
            ))
        })
        .and_then(Self::from_connection);
        let Ok(mut surface) = attached else {
            return Err(refused);
        };
        let admitted = rests_before_its_first_report(
            surface.initial_provider_conversation_identity(),
            surface.initial_agent_runtime_state(),
            expected,
        ) && surface.supports_draft_guarded_keys(&[]);
        let sent = if admitted {
            let terminal_epoch = surface.current.terminal_epoch.clone();
            surface
                .send_draft_guarded_confirmed(
                    DraftGuardedInputIntent {
                        utf8: prompt.as_bytes().to_vec(),
                        submit: true,
                        ..DraftGuardedInputIntent::default()
                    },
                    Duration::ZERO,
                    timeout,
                )
                .map_err(TerminalAgentPromptError::new)
                .and_then(|input| written_agent_prompt(terminal_epoch, input, None))
        } else {
            Err(refused)
        };
        let _ = surface.detach();
        sent
    }

    /// A best-effort key after a confirmed prompt. Reopen the exact generation
    /// and check its current conversation and program state. Guard the key
    /// under the Host writer too. Give the provider up to two seconds to
    /// process the paste and redraw an empty prompt.
    #[cfg(feature = "local-runtime")]
    pub fn send_local_working_key(
        catalog: &LocalSessionCatalog,
        fence: &SessionFence,
        expected: &crate::ProviderConversationIdentitySeed,
        key: (&str, &str, u32),
        timeout: Duration,
    ) -> Result<InputReceipt, ClientError> {
        let session = open_exact_local_managed(
            catalog,
            fence,
            "hmux_managed_key_requires_managed",
            "guarded key input requires a managed session",
        )?;
        let options = Self::connection_options_with_capabilities(
            TerminalSurfaceAccess::Writer,
            None,
            &[hmux_runtime_contract::TERMINAL_QUEUED_MESSAGE_KEY_CAPABILITY],
        );
        let mut surface = Self::from_connection(session.connect_with_options(options)?)?;
        let keys = vec![KeyInputIntent {
            key: key.0.to_owned(),
            code: key.1.to_owned(),
            modifiers: key.2,
            repeat: false,
        }];
        let result = if !surface.working_in(expected) {
            Err(ClientError::transport(
                "hmux_managed_key_not_admitted",
                "the expected conversation is not working",
            ))
        } else if !surface.supports_queued_message_key(&keys) {
            Err(ClientError::MissingCapability {
                capability: hmux_runtime_contract::TERMINAL_QUEUED_MESSAGE_KEY_CAPABILITY,
            })
        } else {
            surface
                .send_draft_guarded_keys_confirmed(keys, Duration::from_secs(2), timeout)
                .map_err(|error| error.source)
        };
        let _ = surface.detach();
        result
    }

    #[cfg(feature = "local-runtime")]
    pub(crate) fn supports_queued_message_key(&self, keys: &[KeyInputIntent]) -> bool {
        self.supports_draft_guarded_keys(keys)
            && self.selected_capabilities().iter().any(|capability| {
                capability == hmux_runtime_contract::TERMINAL_QUEUED_MESSAGE_KEY_CAPABILITY
            })
    }

    #[cfg(feature = "local-runtime")]
    fn working_in(&self, expected: &crate::ProviderConversationIdentitySeed) -> bool {
        self.initial_provider_conversation_identity()
            .is_some_and(|identity| {
                identity.source == crate::ProviderConversationIdentitySource::ProviderEvent
                    && identity.provider_id == expected.provider_id()
                    && identity.conversation_id == expected.conversation_id()
            })
            && self.initial_agent_runtime_state().is_some_and(|runtime| {
                runtime.lifecycle == crate::AgentRuntimeLifecycle::Running
                    && runtime.activity == crate::AgentRuntimeActivity::Working
                    && runtime.attention == crate::AgentRuntimeAttention::None
                    && runtime.attention_id.is_none()
                    && !runtime.background_work
                    && runtime.program_status.as_ref().is_some_and(|program| {
                        program.state == hmux_session_protocol::ProgramStatusState::Working
                    })
            })
    }

    /// Installs the complete viewport frame consumed during the real attach
    /// handshake. Dialing and relay identity remain outside this leaf.
    pub fn from_connection(connection: LocalConnection) -> Result<Self, ClientError> {
        let projection = connection.terminal_projection_handle()?;
        let input_writer = connection.terminal_input_writer_capability();
        if connection.attach_replay() != &AttachReplay::TerminalViewportFrame {
            return Err(ClientError::transport(
                "hmux_terminal_viewport_seed_required",
                "terminal surface attach requires one complete viewport seed",
            ));
        }
        let initial_agent_identity = connection
            .initial_terminal_state()
            .and_then(|initial| initial.agent_identity())
            .cloned()
            .map(crate::observer::project_agent_identity);
        let initial_agent_runtime_state = connection
            .initial_terminal_state()
            .and_then(|initial| initial.agent_runtime_state())
            .cloned()
            .map(crate::observer::project_agent_runtime_state)
            .transpose()?;
        let initial_provider_conversation_identity = connection
            .initial_terminal_state()
            .and_then(|initial| initial.provider_conversation_identity())
            .cloned()
            .map(crate::observer::project_provider_conversation_identity);
        let initial_working_directory = connection
            .initial_terminal_state()
            .and_then(|initial| initial.working_directory())
            .cloned()
            .map(crate::observer::project_working_directory_projection);
        let (current, viewport_frames, initial_delivery_records) = {
            let initial = connection.initial_terminal_state().ok_or_else(|| {
                ClientError::transport(
                    "hmux_terminal_viewport_seed_required",
                    "terminal surface attach has no viewport seed",
                )
            })?;
            let mut assembler = ViewportFrameAssembler::default();
            let mut current = None;
            let initial_delivery_records = initial.records().map(<[u8]>::to_vec).collect();
            for encoded in initial.records() {
                let decoded = decode_record(encoded)?;
                let complete = match assembler.push_downstream(decoded) {
                    ViewportFrameAssembly::Downstream(decoded) => Some(decoded),
                    ViewportFrameAssembly::Pending => None,
                    ViewportFrameAssembly::Complete(decoded) => Some(decoded),
                    ViewportFrameAssembly::ResyncRequired(_) => {
                        return Err(invalid_viewport_seed(
                            "terminal surface attach has an invalid viewport seed batch",
                        ));
                    }
                };
                if let Some(decoded) = complete {
                    if current.is_some() {
                        return Err(invalid_viewport_seed(
                            "terminal surface attach has more than one viewport seed",
                        ));
                    }
                    current = Some(TerminalSurfaceFrame::from_decoded(decoded)?);
                }
            }
            if assembler.discard_incomplete() {
                return Err(invalid_viewport_seed(
                    "terminal surface attach has an incomplete viewport seed batch",
                ));
            }
            let current = current.ok_or_else(|| {
                ClientError::transport(
                    "hmux_terminal_viewport_seed_required",
                    "terminal surface attach has no viewport seed",
                )
            })?;
            assembler.set_installed(current.progress());
            (current, assembler, initial_delivery_records)
        };
        let next_viewport_intent_seq = current
            .viewport
            .applied_intent_seq
            .checked_add(1)
            .ok_or_else(sequence_exhausted)?;
        Ok(Self {
            connection,
            projection,
            input_writer,
            current,
            initial_agent_identity,
            initial_agent_runtime_state,
            initial_provider_conversation_identity,
            initial_working_directory,
            initial_delivery_records,
            pending_delivery_parts: Vec::new(),
            delivery_queue: VecDeque::new(),
            delivery_queue_bytes: 0,
            deferred_delivery_error: None,
            skipped_frame: None,
            read_mode: None,
            next_record_id: 1,
            next_viewport_intent_seq,
            pending_events: VecDeque::new(),
            viewport_frames,
        })
    }

    #[must_use]
    pub fn current_frame(&self) -> &TerminalSurfaceFrame {
        &self.current
    }

    /// Host-owned runtime state captured in the same attach transaction as
    /// the initial viewport. It is absent for ordinary shells and older Hosts.
    #[must_use]
    pub fn initial_agent_runtime_state(&self) -> Option<&crate::AgentRuntimeStateDescriptor> {
        self.initial_agent_runtime_state.as_ref()
    }

    #[must_use]
    pub fn initial_agent_identity(&self) -> Option<&crate::AgentIdentityDescriptor> {
        self.initial_agent_identity.as_ref()
    }

    /// Host-owned identity captured in the same attach transaction as the
    /// initial viewport. It is absent for ordinary shells and older Hosts.
    #[must_use]
    pub fn initial_provider_conversation_identity(
        &self,
    ) -> Option<&crate::ProviderConversationIdentityDescriptor> {
        self.initial_provider_conversation_identity.as_ref()
    }

    /// Host-owned working directory captured in the same attach transaction as
    /// the initial viewport. It is absent for ordinary shells and older Hosts.
    #[must_use]
    pub fn initial_working_directory(&self) -> Option<&crate::WorkingDirectoryDescriptor> {
        self.initial_working_directory.as_ref()
    }

    #[must_use]
    pub fn selected_capabilities(&self) -> &[String] {
        &self.connection.hello_ack().selected_capabilities
    }

    /// Exact binary records that seeded this attachment after the complete
    /// viewport batch passed the high-level surface reducer.
    #[must_use]
    pub fn initial_delivery_records(&self) -> &[Vec<u8>] {
        &self.initial_delivery_records
    }

    /// Capability-bearing upstream handles minted by this exact attachment.
    #[must_use]
    pub fn upstream_handles(&self) -> TerminalUpstreamHandles {
        self.connection.terminal_upstream_handles()
    }

    /// Interrupts a blocked downstream read without adding a polling loop.
    pub fn interrupt_handle(&self) -> Result<crate::ConnectionInterrupt, ClientError> {
        self.connection.interrupt_handle()
    }

    /// Cloneable, attachment-scoped departure authority. This lets an adapter
    /// ask the Host to close a surface whose downstream read is currently
    /// blocked, without treating input or focus as lifecycle authority.
    #[must_use]
    pub fn detach_handle(&self) -> TerminalSurfaceDetachHandle {
        self.connection.terminal_surface_detach_handle()
    }

    /// Returns exact binary records only after their complete state transition
    /// has been accepted. Multipart viewport records are released together and
    /// remain independently reassemblable by the projection client.
    pub fn read_delivery_record(&mut self) -> Result<ConnectionRecord, ClientError> {
        self.read_delivery(None)
    }

    /// As [`Self::read_delivery_record`], for a screen nobody is looking at. A
    /// frame waits for as long as `hold` says, and newer frames replace it.
    /// Any other record ends the wait, so the order is unchanged and only
    /// pictures are ever late. The stream is read throughout, so the Host
    /// never sees a reader that fell behind.
    pub fn read_held_delivery_record(
        &mut self,
        hold: &impl FrameHold,
    ) -> Result<ConnectionRecord, ClientError> {
        self.read_delivery(Some(hold))
    }

    /// As [`Self::read_delivery_record`], for a consumer that presents no
    /// screen: every record but the frames, in order. The frames are still
    /// validated and applied to this surface. The newest one left out comes
    /// just before the exit: it is the session's last screen, and nobody can
    /// ask for it afterwards.
    pub fn read_delivery_record_without_frames(&mut self) -> Result<ConnectionRecord, ClientError> {
        self.select_read_mode(TerminalSurfaceReadMode::Delivery)?;
        loop {
            while self.front_is_unemitted_replaceable_viewport() {
                if let Some(delivery) = self.delivery_queue.pop_front() {
                    self.delivery_queue_bytes = self
                        .delivery_queue_bytes
                        .saturating_sub(delivery.accounted_bytes());
                    if let TerminalSurfaceDelivery::Terminal(mut frame) = delivery {
                        frame.replaceable_viewport = false;
                        self.skipped_frame = Some(frame);
                    }
                }
            }
            if self
                .delivery_queue
                .front()
                .is_some_and(TerminalSurfaceDelivery::is_exit)
                && let Some(frame) = self.skipped_frame.take()
            {
                let last_screen = TerminalSurfaceDelivery::Terminal(frame);
                self.delivery_queue_bytes += last_screen.accounted_bytes();
                self.delivery_queue.push_front(last_screen);
            }
            if let Some(record) = self.pop_staged_delivery_record() {
                return Ok(record);
            }
            if let Some(error) = self.deferred_delivery_error.take() {
                return Err(error);
            }
            self.stage_next_delivery_blocking()?;
        }
    }

    fn read_delivery(
        &mut self,
        hold: Option<&dyn FrameHold>,
    ) -> Result<ConnectionRecord, ClientError> {
        self.select_read_mode(TerminalSurfaceReadMode::Delivery)?;
        self.collapse_unemitted_viewport(hold)?;
        if let Some(record) = self.pop_staged_delivery_record() {
            return Ok(record);
        }
        if let Some(error) = self.deferred_delivery_error.take() {
            return Err(error);
        }

        self.stage_next_delivery_blocking()?;
        self.collapse_unemitted_viewport(hold)?;
        self.pop_staged_delivery_record().ok_or_else(|| {
            ClientError::transport(
                "hmux_terminal_surface_delivery_missing",
                "terminal surface completed a delivery read without staging a record",
            )
        })
    }

    /// Replaces an unemitted frame at the front with the newer ones already
    /// buffered, and when frames are held also with those that arrive before
    /// it is due.
    fn collapse_unemitted_viewport(
        &mut self,
        hold: Option<&dyn FrameHold>,
    ) -> Result<(), ClientError> {
        if !self.front_is_unemitted_replaceable_viewport() || self.deferred_delivery_error.is_some()
        {
            return Ok(());
        }
        self.collapse_complete_buffered_viewports(|_| true)?;
        let Some(hold) = hold else {
            return Ok(());
        };
        let due = hold.due();
        loop {
            // A thread that wakes after `due` has not read what arrived before
            // it. A record behind the frame still ends this, or a frame behind
            // that record would replace the due one and wait all over again.
            self.collapse_complete_buffered_viewports(Self::holds_only_a_replaceable_viewport)?;
            let goes_at = if self.current.is_unfinished() {
                due + UNFINISHED_FRAME_GRACE
            } else {
                due
            };
            let now = Instant::now();
            if now >= goes_at || !self.holds_only_a_replaceable_viewport() || hold.is_over() {
                return Ok(());
            }
            let asked_again = goes_at.min(now + FRAME_HOLD_RECHECK);
            let step = self.connection.read_record_step(Some(asked_again));
            self.absorb_step(step)?;
        }
    }

    /// Only a frame with nothing behind it waits for a newer one.
    fn holds_only_a_replaceable_viewport(&self) -> bool {
        self.delivery_queue.len() == 1
            && self.front_is_unemitted_replaceable_viewport()
            && self.deferred_delivery_error.is_none()
    }

    fn stage_next_delivery_blocking(&mut self) -> Result<(), ClientError> {
        loop {
            let record = match self.connection.read_accepted_record(None) {
                Ok(record) => record,
                Err(error) if self.viewport_frames.discard_incomplete() => {
                    self.pending_delivery_parts.clear();
                    return Err(invalid_viewport_batch(format!(
                        "viewport frame batch was interrupted by transport loss: {error}"
                    )));
                }
                Err(error) => return Err(error),
            };
            if self.stage_delivery_record(record)? {
                return Ok(());
            }
        }
    }

    /// Stages complete buffered records for as long as `may_continue` allows.
    fn collapse_complete_buffered_viewports(
        &mut self,
        may_continue: impl Fn(&Self) -> bool,
    ) -> Result<(), ClientError> {
        // This is a monotonic work budget, not retained queue memory. The
        // already-staged candidate is deliberately excluded so one complete
        // newer near-limit multipart batch can still replace it atomically.
        let mut consumed_payload_bytes = 0_usize;
        for _ in 0..MAX_BUFFERED_SURFACE_STEPS_PER_PASS {
            if !may_continue(self)
                || consumed_payload_bytes
                    > MAX_BUFFERED_SURFACE_PAYLOAD_BYTES_PER_PASS - DEFAULT_MAX_FRAME_BYTES
            {
                return Ok(());
            }
            let step = self.connection.read_record_step(None);
            let Some(payload_bytes) = self.absorb_step(step)? else {
                return Ok(());
            };
            consumed_payload_bytes = consumed_payload_bytes.saturating_add(payload_bytes);
        }
        Ok(())
    }

    /// Stages what one reader step released behind an unemitted frame. Returns
    /// the payload bytes it consumed, or `None` once there is nothing more to
    /// collapse. A stream error waits until the staged records are delivered.
    fn absorb_step(
        &mut self,
        step: Result<BufferedRecordRead, ClientError>,
    ) -> Result<Option<usize>, ClientError> {
        let (record, payload_bytes) = match step {
            Ok(BufferedRecordRead::NotReady) => return Ok(None),
            Ok(BufferedRecordRead::Ready(record)) => (Some(record), 0),
            Ok(BufferedRecordRead::Consumed {
                record,
                payload_bytes,
            }) => {
                debug_assert!(payload_bytes <= DEFAULT_MAX_FRAME_BYTES);
                (record, payload_bytes)
            }
            Err(error) if self.viewport_frames.discard_incomplete() => {
                self.pending_delivery_parts.clear();
                self.deferred_delivery_error = Some(invalid_viewport_batch(format!(
                    "viewport frame batch was interrupted by transport loss: {error}"
                )));
                return Ok(None);
            }
            Err(error) if error.code() == "hmux_transport_interrupted" => return Err(error),
            Err(error) => {
                self.deferred_delivery_error = Some(error);
                return Ok(None);
            }
        };
        let Some(record) = record else {
            return Ok(Some(payload_bytes));
        };
        if let Err(error) = self.stage_delivery_record(record) {
            self.deferred_delivery_error = Some(error);
            return Ok(None);
        }
        let exited = self
            .delivery_queue
            .back()
            .is_some_and(TerminalSurfaceDelivery::is_exit);
        Ok((!exited).then_some(payload_bytes))
    }

    /// Returns true once one complete logical delivery has been staged.
    fn stage_delivery_record(&mut self, record: AcceptedRecord) -> Result<bool, ClientError> {
        let event = self.project_accepted_record(record, true)?;
        match event {
            None => Ok(false),
            Some(TerminalSurfaceEvent::Control(body)) => {
                self.delivery_queue
                    .push_back(TerminalSurfaceDelivery::Control(body));
                self.delivery_queue_bytes = self
                    .delivery_queue_bytes
                    .saturating_add(DEFAULT_MAX_FRAME_BYTES);
                Ok(true)
            }
            Some(_) => Ok(true),
        }
    }

    fn pop_staged_delivery_record(&mut self) -> Option<ConnectionRecord> {
        if matches!(
            self.delivery_queue.front(),
            Some(TerminalSurfaceDelivery::Control(_))
        ) {
            let Some(TerminalSurfaceDelivery::Control(body)) = self.delivery_queue.pop_front()
            else {
                unreachable!("the delivery queue front was checked as control")
            };
            self.delivery_queue_bytes = self
                .delivery_queue_bytes
                .saturating_sub(DEFAULT_MAX_FRAME_BYTES);
            return Some(ConnectionRecord::Control(body));
        }

        let batch = match self.delivery_queue.front_mut() {
            Some(TerminalSurfaceDelivery::Terminal(batch)) => batch,
            Some(TerminalSurfaceDelivery::Control(_)) => unreachable!(),
            None => return None,
        };
        let record = batch.records.pop_front()?;
        batch.replaceable_viewport = false;
        self.delivery_queue_bytes = self.delivery_queue_bytes.saturating_sub(record.len());
        if batch.records.is_empty() {
            self.delivery_queue.pop_front();
        }
        Some(ConnectionRecord::TerminalState(record))
    }

    fn front_is_unemitted_replaceable_viewport(&self) -> bool {
        self.delivery_queue
            .front()
            .is_some_and(TerminalSurfaceDelivery::is_replaceable_viewport)
    }

    fn stage_terminal_delivery(&mut self, records: Vec<Vec<u8>>, replaceable_viewport: bool) {
        let record_bytes = records.iter().map(Vec::len).sum::<usize>();
        if replaceable_viewport {
            let replacement_floor = self
                .delivery_queue
                .iter()
                .enumerate()
                .filter_map(|(index, delivery)| delivery.is_exit().then_some(index + 1))
                .next_back()
                .unwrap_or(0);
            let bytes_before = self.delivery_queue_bytes;
            let mut retained_bytes = 0;
            let mut index = 0;
            self.delivery_queue.retain(|delivery| {
                let keep = index < replacement_floor || !delivery.is_replaceable_viewport();
                if keep {
                    retained_bytes += delivery.accounted_bytes();
                }
                index += 1;
                keep
            });
            debug_assert!(retained_bytes <= bytes_before);
            self.delivery_queue_bytes = retained_bytes;
        }
        self.delivery_queue
            .push_back(TerminalSurfaceDelivery::Terminal(TerminalDeliveryBatch {
                records: records.into(),
                replaceable_viewport,
            }));
        self.delivery_queue_bytes = self.delivery_queue_bytes.saturating_add(record_bytes);
    }

    #[cfg(test)]
    fn buffered_delivery_bytes(&self) -> usize {
        self.pending_delivery_parts
            .iter()
            .map(Vec::len)
            .fold(self.delivery_queue_bytes, usize::saturating_add)
    }

    #[cfg(test)]
    pub(crate) fn buffered_delivery_usage_for_test(&self) -> (usize, usize) {
        (self.delivery_queue.len(), self.buffered_delivery_bytes())
    }

    pub fn read_event(&mut self) -> Result<TerminalSurfaceEvent, ClientError> {
        self.select_read_mode(TerminalSurfaceReadMode::Events)?;
        if let Some(event) = self.pending_events.pop_front() {
            return Ok(event);
        }
        self.read_next_event()
    }

    /// Returns the next control record (agent state, identity, exit), for a
    /// consumer that follows the session but presents no viewport. Every
    /// terminal record before it is still validated and applied to this
    /// surface, so semantic state is released in the same order a presenting
    /// consumer sees; none of those records is returned.
    pub fn read_control_record(&mut self) -> Result<Box<FrameBody>, ClientError> {
        loop {
            if let TerminalSurfaceEvent::Control(body) = self.read_event()? {
                return Ok(body);
            }
        }
    }

    /// Reads the next event under one absolute deadline for both the first
    /// byte and completion of every frame needed to produce that event. An
    /// error can discard an incomplete multipart viewport, so callers reattach
    /// instead of retrying this surface after failure.
    pub fn read_event_before(
        &mut self,
        deadline: Instant,
    ) -> Result<TerminalSurfaceEvent, ClientError> {
        self.select_read_mode(TerminalSurfaceReadMode::Events)?;
        if let Some(event) = self.pending_events.pop_front() {
            return Ok(event);
        }
        self.read_next_event_before(deadline)
    }

    fn read_next_event(&mut self) -> Result<TerminalSurfaceEvent, ClientError> {
        self.select_read_mode(TerminalSurfaceReadMode::Events)?;
        self.read_next_event_mode(false, None)
    }

    fn read_next_event_before(
        &mut self,
        deadline: Instant,
    ) -> Result<TerminalSurfaceEvent, ClientError> {
        self.select_read_mode(TerminalSurfaceReadMode::Events)?;
        self.read_next_event_mode(false, Some(deadline))
    }

    fn select_read_mode(&mut self, mode: TerminalSurfaceReadMode) -> Result<(), ClientError> {
        if self.read_mode.is_some_and(|selected| selected != mode) {
            return Err(ClientError::transport(
                "hmux_terminal_surface_delivery_mode_changed",
                "terminal surface cannot mix high-level reads with binary delivery",
            ));
        }
        self.read_mode = Some(mode);
        Ok(())
    }

    fn read_next_event_mode(
        &mut self,
        capture_delivery: bool,
        deadline: Option<Instant>,
    ) -> Result<TerminalSurfaceEvent, ClientError> {
        loop {
            let record = match self.connection.read_accepted_record(deadline) {
                Ok(record) => record,
                Err(error) if self.viewport_frames.discard_incomplete() => {
                    self.pending_delivery_parts.clear();
                    return Err(invalid_viewport_batch(format!(
                        "viewport frame batch was interrupted by transport loss: {error}"
                    )));
                }
                Err(error) => return Err(error),
            };
            if let Some(event) = self.project_accepted_record(record, capture_delivery)? {
                return Ok(event);
            }
        }
    }

    pub fn send_text_confirmed(
        &mut self,
        text: String,
        timeout: Duration,
    ) -> Result<InputReceipt, ClientError> {
        let receipt = self.send_intent_confirmed(
            move |_| InputIntent {
                intent: Some(input_intent::Intent::Text(TextInputIntent {
                    utf8: text.into_bytes(),
                })),
            },
            ReceiptKind::Input,
            timeout,
        )?;
        let TerminalIntentReceipt::Input(receipt) = receipt else {
            unreachable!("input receipt kind is fixed before the write")
        };
        Ok(receipt)
    }

    fn send_paste_before(
        &mut self,
        text: String,
        deadline: Instant,
    ) -> Result<InputReceipt, ClientError> {
        let receipt = self.send_intent_before(
            move |_| InputIntent {
                intent: Some(input_intent::Intent::Paste(PasteInputIntent {
                    utf8: text.into_bytes(),
                })),
            },
            ReceiptKind::Input,
            deadline,
        )?;
        let TerminalIntentReceipt::Input(receipt) = receipt else {
            unreachable!("input receipt kind is fixed before the write")
        };
        Ok(receipt)
    }

    pub fn send_key_confirmed(
        &mut self,
        key: String,
        code: String,
        modifiers: u32,
        repeat: bool,
        timeout: Duration,
    ) -> Result<InputReceipt, ClientError> {
        let receipt = self.send_intent_confirmed(
            move |_| InputIntent {
                intent: Some(input_intent::Intent::Key(KeyInputIntent {
                    key,
                    code,
                    modifiers,
                    repeat,
                })),
            },
            ReceiptKind::Input,
            timeout,
        )?;
        let TerminalIntentReceipt::Input(receipt) = receipt else {
            unreachable!("input receipt kind is fixed before the write")
        };
        Ok(receipt)
    }

    fn send_key_before(
        &mut self,
        key: String,
        code: String,
        modifiers: u32,
        repeat: bool,
        deadline: Instant,
    ) -> Result<InputReceipt, ClientError> {
        let receipt = self.send_intent_before(
            move |_| InputIntent {
                intent: Some(input_intent::Intent::Key(KeyInputIntent {
                    key,
                    code,
                    modifiers,
                    repeat,
                })),
            },
            ReceiptKind::Input,
            deadline,
        )?;
        let TerminalIntentReceipt::Input(receipt) = receipt else {
            unreachable!("input receipt kind is fixed before the write")
        };
        Ok(receipt)
    }

    pub fn send_paste_confirmed(
        &mut self,
        text: String,
        timeout: Duration,
    ) -> Result<InputReceipt, ClientError> {
        let receipt = self.send_intent_confirmed(
            move |_| InputIntent {
                intent: Some(input_intent::Intent::Paste(PasteInputIntent {
                    utf8: text.into_bytes(),
                })),
            },
            ReceiptKind::Input,
            timeout,
        )?;
        let TerminalIntentReceipt::Input(receipt) = receipt else {
            unreachable!("input receipt kind is fixed before the write")
        };
        Ok(receipt)
    }

    /// Sends external command text as paste followed, when requested, by one
    /// semantic Enter key on the same attachment. The Host encodes paste using
    /// the application's terminal mode, so read coalescing cannot turn submit
    /// into part of a bracketed paste. Receipts prove PTY writes, not acceptance.
    pub fn send_command_input_confirmed(
        &mut self,
        text: String,
        submit: bool,
        timeout: Duration,
    ) -> Result<TerminalCommandInputReceipt, TerminalCommandInputError> {
        validate_timeout(timeout).map_err(|error| TerminalCommandInputError::new(error, false))?;
        let deadline = Instant::now().checked_add(timeout).ok_or_else(|| {
            TerminalCommandInputError::new(
                ClientError::transport(
                    "hmux_terminal_command_input_deadline_invalid",
                    "terminal command input deadline overflowed",
                ),
                false,
            )
        })?;
        self.send_command_input_before(text, submit, deadline)
    }

    /// Sends automated command text as one draft-guarded Host transaction.
    /// The Host writes body plus optional submit only while no unsubmitted
    /// controller draft is pending, waiting up to `draft_wait` for a person to
    /// submit theirs. A definite draft refusal is retried within that budget,
    /// so a Host that refuses without waiting behaves the same way. A Host or
    /// relay that predates the guard (a session started before it shipped)
    /// receives ordinary paste-then-Enter input, as before the guard existed;
    /// the receipt reports `draft_guarded() == false` so callers can say so.
    pub fn send_draft_guarded_command_input_confirmed(
        &mut self,
        text: String,
        submit: bool,
        draft_wait: Duration,
        timeout: Duration,
    ) -> Result<TerminalCommandInputReceipt, TerminalCommandInputError> {
        self.send_guarded_command_input_confirmed(text, submit, false, draft_wait, timeout)
    }

    /// Sends automated command text as one guarded Host transaction over the
    /// person's unsubmitted draft (`dure send --ignore-draft`): its text joins
    /// that draft and its submit sends both. It still waits, up to
    /// `draft_wait`, while an open question or approval prompt, a dialog the
    /// program reports, a first-run question, what the person's last Enter may
    /// have opened or a brief on its way holds the keys, and refuses with
    /// nothing written when that does not clear. A Host or relay without writes
    /// over the draft receives ordinary input, as such a send did before them;
    /// the receipt reports `draft_guarded() == false`.
    pub fn send_over_draft_command_input_confirmed(
        &mut self,
        text: String,
        submit: bool,
        draft_wait: Duration,
        timeout: Duration,
    ) -> Result<TerminalCommandInputReceipt, TerminalCommandInputError> {
        self.send_guarded_command_input_confirmed(text, submit, true, draft_wait, timeout)
    }

    fn send_guarded_command_input_confirmed(
        &mut self,
        text: String,
        submit: bool,
        over_draft: bool,
        draft_wait: Duration,
        timeout: Duration,
    ) -> Result<TerminalCommandInputReceipt, TerminalCommandInputError> {
        let not_written = |error| TerminalCommandInputError::new(error, false);
        validate_timeout(timeout).map_err(not_written)?;
        if text.is_empty() && !submit {
            return Err(not_written(ClientError::transport(
                "hmux_terminal_command_input_empty",
                "terminal command input requires text, submit, or both",
            )));
        }
        let write = hmux_runtime_contract::DraftGuardExtensions {
            keys: false,
            over_draft,
        };
        if !self.input_writer.as_ref().is_some_and(|writer| {
            writer
                .draft_guarded_input()
                .missing_capability(write)
                .is_none()
        }) {
            // Nothing has been written yet, so ordinary input cannot duplicate
            // a guarded attempt.
            return self.send_command_input_confirmed(text, submit, timeout);
        }
        let terminal_epoch = self.current.terminal_epoch.clone();
        let has_text = !text.is_empty();
        let input = self
            .send_draft_guarded_confirmed(
                DraftGuardedInputIntent {
                    utf8: text.into_bytes(),
                    submit,
                    over_draft,
                    ..DraftGuardedInputIntent::default()
                },
                draft_wait,
                timeout,
            )
            .map_err(not_written)?;
        Ok(TerminalCommandInputReceipt {
            terminal_epoch,
            text: has_text.then(|| input.clone()),
            submit: submit.then_some(input),
            atomic: true,
            draft_guarded: true,
        })
    }

    /// Whether this session's Host can write `keys` as one draft-guarded
    /// write (`send_draft_guarded_keys_confirmed`). That takes guarded keys,
    /// except for a lone Enter, which is the guarded submit and needs only the
    /// text guard. A Host or relay without them writes keys only as typed.
    #[must_use]
    pub fn supports_draft_guarded_keys(&self, keys: &[KeyInputIntent]) -> bool {
        let write = hmux_runtime_contract::DraftGuardExtensions {
            keys: !split_guarded_submit(keys).0.is_empty(),
            over_draft: false,
        };
        self.input_writer.as_ref().is_some_and(|writer| {
            writer
                .draft_guarded_input()
                .missing_capability(write)
                .is_none()
        })
    }

    /// Sends named keys as one draft-guarded Host transaction, each encoded
    /// from the terminal's current keyboard mode. The Host admits them as it
    /// admits guarded command text: only while the terminal holds no
    /// unsubmitted draft, open question or approval prompt, or dialog its
    /// program reports, waiting up to `draft_wait` for those to clear. So a
    /// batch that ends in Enter never answers what only the person should.
    /// An Escape may only end the batch (see the protocol's validation). A
    /// Host that cannot write these keys guarded refuses before anything is
    /// sent (`hmux_capability_missing`); callers check
    /// `supports_draft_guarded_keys` first.
    pub fn send_draft_guarded_keys_confirmed(
        &mut self,
        keys: Vec<KeyInputIntent>,
        draft_wait: Duration,
        timeout: Duration,
    ) -> Result<InputReceipt, TerminalCommandInputError> {
        let not_written = |error| TerminalCommandInputError::new(error, false);
        if keys.is_empty() {
            return Err(not_written(ClientError::transport(
                "hmux_terminal_command_input_empty",
                "draft-guarded keys require at least one key",
            )));
        }
        let (keys, submit) = split_guarded_submit(&keys);
        self.send_draft_guarded_confirmed(
            DraftGuardedInputIntent {
                keys: keys.to_vec(),
                submit,
                ..DraftGuardedInputIntent::default()
            },
            draft_wait,
            timeout,
        )
        .map_err(not_written)
    }

    /// Writes one draft-guarded intent within `timeout`, waiting up to
    /// `draft_wait` for the person. A definite draft refusal is retried
    /// within that budget, so a Host that refuses without waiting behaves the
    /// same way. Every error is a definite non-write unless its code says the
    /// outcome is unknown.
    fn send_draft_guarded_confirmed(
        &mut self,
        intent: DraftGuardedInputIntent,
        draft_wait: Duration,
        timeout: Duration,
    ) -> Result<InputReceipt, ClientError> {
        validate_timeout(timeout)?;
        let now = Instant::now();
        let overflow = || {
            ClientError::transport(
                "hmux_terminal_command_input_deadline_invalid",
                "terminal command input deadline overflowed",
            )
        };
        let deadline = now.checked_add(timeout).ok_or_else(overflow)?;
        let wait_deadline = now
            .checked_add(
                draft_wait.min(timeout.saturating_sub(agent_prompt_receipt_margin(timeout))),
            )
            .ok_or_else(overflow)?;
        // The first attempt asks the Host for the caller's whole wait; a retry
        // asks only for what remains of it.
        let mut attempt_at = now;
        loop {
            let admission_wait =
                wait_deadline
                    .saturating_duration_since(attempt_at)
                    .min(Duration::from_millis(u64::from(
                        MAX_DRAFT_GUARD_ADMISSION_WAIT_MS,
                    )));
            let attempt = DraftGuardedInputIntent {
                admission_wait_ms: u32::try_from(admission_wait.as_millis())
                    .map_err(|_| overflow())?,
                ..intent.clone()
            };
            let receipt = self.send_intent_before(
                move |_| InputIntent {
                    intent: Some(input_intent::Intent::DraftGuarded(attempt)),
                },
                ReceiptKind::Input,
                deadline,
            )?;
            let TerminalIntentReceipt::Input(input) = receipt else {
                unreachable!("draft-guarded input always expects an input receipt")
            };
            match require_written_draft_guarded_input(input) {
                Ok(input) => return Ok(input),
                // Each refusal is a definite non-write, so retrying cannot
                // duplicate delivery.
                Err(error)
                    if error.code() == "hmux_input_draft_pending"
                        && Instant::now() + DRAFT_GUARD_RETRY_INTERVAL < wait_deadline =>
                {
                    std::thread::sleep(DRAFT_GUARD_RETRY_INTERVAL);
                    attempt_at = Instant::now();
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Delivers a fresh managed-agent prompt as one capability-gated Host
    /// operation. The Host encodes body plus submit and admits the one-shot
    /// write only from provider-event state inside its serialized PTY transaction.
    pub fn send_fresh_agent_prompt_confirmed(
        &mut self,
        prompt: String,
        timeout: Duration,
    ) -> Result<TerminalAgentPromptReceipt, TerminalAgentPromptError> {
        self.send_fresh_agent_prompt_target_confirmed(
            prompt,
            agent_prompt_input_intent::Target::FreshAgent(FreshAgentPromptTarget {}),
            timeout,
        )
    }

    /// Delivers the first prompt to a provider whose conversation identity is
    /// created by that prompt. The Host binds eligibility to its immutable
    /// launch provider and a matching process observation.
    pub fn send_process_observed_fresh_agent_prompt_confirmed(
        &mut self,
        prompt: String,
        timeout: Duration,
    ) -> Result<TerminalAgentPromptReceipt, TerminalAgentPromptError> {
        let target = if self.input_writer.as_ref().is_some_and(|writer| {
            writer.agent_prompt_selection() == Some(AgentPromptCapabilitySelection::Targeted)
                && !writer.supports_process_observed_agent_prompt()
        }) {
            agent_prompt_input_intent::Target::FreshAgent(FreshAgentPromptTarget {})
        } else {
            agent_prompt_input_intent::Target::ProcessObservedFreshAgent(
                ProcessObservedFreshAgentPromptTarget {},
            )
        };
        self.send_fresh_agent_prompt_target_confirmed(prompt, target, timeout)
    }

    /// Delivers the first prompt of a managed agent whose provider reports
    /// its own start, as [`Self::send_fresh_agent_prompt_confirmed`] does,
    /// and leaves it with the Host when that start has not converged within
    /// the wait: behind a dialog the program reports open, a startup gate, or
    /// a provider that has not reported itself ready yet. The Host then
    /// writes it once the start converges, at most once, and never into a
    /// dialog ([`FreshAgentPromptDelivery::Held`]). A Host that predates the
    /// hold refuses at the end of the wait instead.
    ///
    /// Only the provider-event start is offered: a brief admitted on the
    /// agent's process alone could reach a dialog the provider never reports,
    /// so it keeps its bounded wait.
    pub fn send_or_hold_fresh_agent_prompt_confirmed(
        &mut self,
        prompt: String,
        timeout: Duration,
    ) -> Result<FreshAgentPromptDelivery, TerminalAgentPromptError> {
        self.send_or_hold_fresh_agent_prompt_within(prompt, MAX_FRESH_ADMISSION_WAIT, timeout)
    }

    /// [`Self::send_or_hold_fresh_agent_prompt_confirmed`] for a sender that
    /// gives the start at most `start_wait` before the Host keeps the prompt,
    /// and waits for the Host's answer within `timeout` all the same. A
    /// sender with little time for a start still reads a refusal that way,
    /// however long the Host takes to give it.
    pub fn send_or_hold_fresh_agent_prompt_within(
        &mut self,
        prompt: String,
        start_wait: Duration,
        timeout: Duration,
    ) -> Result<FreshAgentPromptDelivery, TerminalAgentPromptError> {
        let target = agent_prompt_input_intent::Target::FreshAgent(FreshAgentPromptTarget {});
        let admission_wait_ms =
            admission_wait_within(timeout, start_wait.min(MAX_FRESH_ADMISSION_WAIT))?;
        let (terminal_epoch, input, selection) =
            self.send_agent_prompt_intent(prompt, target, admission_wait_ms, true, timeout)?;
        if let Some(input_receipt::Outcome::Refused(refused)) = input.outcome.as_ref() {
            if refused.reason == InputRefusalReason::FreshPromptHeld as i32 {
                return Ok(FreshAgentPromptDelivery::Held(TerminalAgentPromptHeld {
                    terminal_epoch,
                    record_id: input.in_reply_to_record_id,
                }));
            }
        }
        written_agent_prompt(terminal_epoch, input, selection)
            .map(FreshAgentPromptDelivery::Written)
    }

    fn send_fresh_agent_prompt_target_confirmed(
        &mut self,
        prompt: String,
        target: agent_prompt_input_intent::Target,
        timeout: Duration,
    ) -> Result<TerminalAgentPromptReceipt, TerminalAgentPromptError> {
        let admission_wait_ms = admission_wait_within(timeout, MAX_FRESH_ADMISSION_WAIT)?;
        self.send_agent_prompt_target_confirmed(prompt, target, admission_wait_ms, timeout)
    }

    /// A prompt to the conversation the provider reported, admitted only at
    /// its ready prompt.
    pub fn send_existing_idle_agent_prompt_confirmed(
        &mut self,
        prompt: String,
        expected: &crate::ProviderConversationIdentitySeed,
        timeout: Duration,
    ) -> Result<TerminalAgentPromptReceipt, TerminalAgentPromptError> {
        let target = self.existing_conversation_target(expected, false);
        self.send_existing_conversation_prompt_confirmed(prompt, target, timeout)
    }

    /// A message from another agent or an automation, such as an inbox wake,
    /// to the conversation the provider reported. It is admitted at its
    /// ready prompt, and during a turn like the person's own prompt when the
    /// provider takes input while it works (`accepts_input_while_working`,
    /// see [`Self::send_existing_agent_prompt_confirmed`]). When the sender
    /// knows that the provider's limit lasts until `limit_resets_at_unix_ms`,
    /// the Host holds the message until then (`hmux_input_held_at_limit`)
    /// while the provider's last turn stopped at that limit, so it is not
    /// spent on a turn that would stop the same way. Without a known reset,
    /// or on a Host that predates the hold, it is not held.
    pub fn send_existing_agent_message_confirmed(
        &mut self,
        prompt: String,
        expected: &crate::ProviderConversationIdentitySeed,
        accepts_input_while_working: bool,
        limit_resets_at_unix_ms: Option<u64>,
        held_messages: Option<&crate::HeldMessages>,
        timeout: Duration,
    ) -> Result<TerminalAgentPromptReceipt, TerminalAgentPromptError> {
        let target = ExistingConversationPromptTarget {
            limit_hold_until_unix_ms: limit_resets_at_unix_ms.unwrap_or(0),
            held_messages: held_messages.map(held_messages_wire),
            ..self.existing_conversation_target(expected, accepts_input_while_working)
        };
        self.send_existing_conversation_prompt_confirmed(prompt, target, timeout)
    }

    /// A prompt the person sends to the conversation the provider reported
    /// from elsewhere than its terminal. When the provider's adapter declares
    /// that its prompt takes typed input while a turn runs
    /// (`accepts_input_while_working`) and the Host negotiated
    /// `agent_prompt_while_working_v1`, the Host also admits it during the
    /// turn while the program reports itself working, as typing in the
    /// terminal would; otherwise only at a ready prompt. Where all that holds
    /// it back is the person's own last Enter in the terminal, the Host keeps
    /// it until that Enter settles, within `timeout` (`OWN_ENTER_WAIT`);
    /// an older Host refuses it at once.
    pub fn send_existing_agent_prompt_confirmed(
        &mut self,
        prompt: String,
        expected: &crate::ProviderConversationIdentitySeed,
        accepts_input_while_working: bool,
        timeout: Duration,
    ) -> Result<TerminalAgentPromptReceipt, TerminalAgentPromptError> {
        let target = ExistingConversationPromptTarget {
            own_enter_wait_ms: admission_wait_within(timeout, OWN_ENTER_WAIT)?,
            ..self.existing_conversation_target(expected, accepts_input_while_working)
        };
        self.send_existing_conversation_prompt_confirmed(prompt, target, timeout)
    }

    /// The exact conversation a prompt continues. The adapter's declaration
    /// that the provider takes input while a turn runs reaches only a Host
    /// that negotiated `agent_prompt_while_working_v1`; an older Host admits
    /// the prompt at a ready prompt only.
    fn existing_conversation_target(
        &self,
        expected: &crate::ProviderConversationIdentitySeed,
        accepts_input_while_working: bool,
    ) -> ExistingConversationPromptTarget {
        ExistingConversationPromptTarget {
            expected_provider_id: expected.provider_id().to_string(),
            expected_conversation_id: expected.conversation_id().to_string(),
            accepts_input_while_working: accepts_input_while_working
                && self.input_writer.as_ref().is_some_and(
                    TerminalInputWriterCapability::supports_agent_prompt_while_working,
                ),
            ..ExistingConversationPromptTarget::default()
        }
    }

    fn send_existing_conversation_prompt_confirmed(
        &mut self,
        prompt: String,
        target: ExistingConversationPromptTarget,
        timeout: Duration,
    ) -> Result<TerminalAgentPromptReceipt, TerminalAgentPromptError> {
        self.send_agent_prompt_target_confirmed(
            prompt,
            agent_prompt_input_intent::Target::ExistingConversation(target),
            0,
            timeout,
        )
    }

    fn send_agent_prompt_target_confirmed(
        &mut self,
        prompt: String,
        target: agent_prompt_input_intent::Target,
        admission_wait_ms: u32,
        timeout: Duration,
    ) -> Result<TerminalAgentPromptReceipt, TerminalAgentPromptError> {
        let (terminal_epoch, input, selection) =
            self.send_agent_prompt_intent(prompt, target, admission_wait_ms, false, timeout)?;
        written_agent_prompt(terminal_epoch, input, selection)
    }

    /// Sends one agent prompt intent and returns the Host's input receipt,
    /// with the terminal epoch and capability selection it was sent under.
    fn send_agent_prompt_intent(
        &mut self,
        prompt: String,
        target: agent_prompt_input_intent::Target,
        admission_wait_ms: u32,
        hold_until_admitted: bool,
        timeout: Duration,
    ) -> Result<
        (String, InputReceipt, Option<AgentPromptCapabilitySelection>),
        TerminalAgentPromptError,
    > {
        validate_timeout(timeout).map_err(TerminalAgentPromptError::not_written)?;
        let agent_prompt_selection = self
            .input_writer
            .as_ref()
            .and_then(TerminalInputWriterCapability::agent_prompt_selection);
        let capability_available = matches!(
            (&target, agent_prompt_selection),
            (agent_prompt_input_intent::Target::FreshAgent(_), Some(_))
                | (
                    agent_prompt_input_intent::Target::ProcessObservedFreshAgent(_),
                    Some(AgentPromptCapabilitySelection::Targeted),
                )
                | (
                    agent_prompt_input_intent::Target::ExistingConversation(_),
                    Some(AgentPromptCapabilitySelection::Targeted),
                )
        );
        if !capability_available {
            return Err(TerminalAgentPromptError::not_written(
                ClientError::MissingCapability {
                    capability: AGENT_PROMPT_CAPABILITY,
                },
            ));
        }
        let deadline = Instant::now().checked_add(timeout).ok_or_else(|| {
            TerminalAgentPromptError::not_written(ClientError::transport(
                "hmux_agent_prompt_deadline_invalid",
                "agent prompt deadline overflowed",
            ))
        })?;
        let terminal_epoch = self.current.terminal_epoch.clone();
        let receipt = self
            .send_intent_before(
                move |_| InputIntent {
                    intent: Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
                        utf8: prompt.into_bytes(),
                        admission_wait_ms,
                        hold_until_admitted,
                        target: Some(target),
                    })),
                },
                ReceiptKind::Input,
                deadline,
            )
            .map_err(TerminalAgentPromptError::new)?;
        let TerminalIntentReceipt::Input(input) = receipt else {
            unreachable!("agent prompt always expects an input receipt")
        };
        Ok((terminal_epoch, input, agent_prompt_selection))
    }

    fn send_command_input_before(
        &mut self,
        text: String,
        submit: bool,
        deadline: Instant,
    ) -> Result<TerminalCommandInputReceipt, TerminalCommandInputError> {
        if text.is_empty() && !submit {
            return Err(TerminalCommandInputError::new(
                ClientError::transport(
                    "hmux_terminal_command_input_empty",
                    "terminal command input requires text, submit, or both",
                ),
                false,
            ));
        }

        if Instant::now() >= deadline {
            return Err(TerminalCommandInputError::new(
                command_input_not_started_timeout(),
                false,
            ));
        }
        let terminal_epoch = self.current.terminal_epoch.clone();
        let text = if text.is_empty() {
            None
        } else {
            let receipt = self
                .send_paste_before(text, deadline)
                .map_err(|error| TerminalCommandInputError::new(error, false))?;
            Some(
                require_written_input(receipt)
                    .map_err(|error| TerminalCommandInputError::new(error, false))?,
            )
        };

        let submit = if submit {
            let receipt = self
                .send_key_before("Enter".to_string(), "Enter".to_string(), 0, false, deadline)
                .map_err(|error| TerminalCommandInputError::new(error, text.is_some()))?;
            Some(
                require_written_input(receipt)
                    .map_err(|error| TerminalCommandInputError::new(error, text.is_some()))?,
            )
        } else {
            None
        };

        Ok(TerminalCommandInputReceipt {
            terminal_epoch,
            text,
            submit,
            atomic: false,
            draft_guarded: false,
        })
    }

    pub fn send_resize_confirmed(
        &mut self,
        columns: u32,
        rows: u32,
        timeout: Duration,
    ) -> Result<ResizeReceipt, ClientError> {
        let receipt = self.send_intent_confirmed(
            move |geometry_generation| InputIntent {
                intent: Some(input_intent::Intent::Resize(ResizeInputIntent {
                    columns,
                    rows,
                    geometry_generation,
                })),
            },
            ReceiptKind::Resize,
            timeout,
        )?;
        let TerminalIntentReceipt::Resize(receipt) = receipt else {
            unreachable!("resize receipt kind is fixed before the write")
        };
        Ok(receipt)
    }

    pub fn scroll_rows_confirmed(
        &mut self,
        rows: i32,
        timeout: Duration,
    ) -> Result<TerminalSurfaceFrame, ClientError> {
        self.send_viewport_confirmed(
            viewport_intent::Intent::ScrollRows(ScrollRows { rows }),
            timeout,
        )
    }

    pub fn follow_tail_confirmed(
        &mut self,
        timeout: Duration,
    ) -> Result<TerminalSurfaceFrame, ClientError> {
        self.send_viewport_confirmed(viewport_intent::Intent::FollowTail(FollowTail {}), timeout)
    }

    pub fn set_viewport_rows_confirmed(
        &mut self,
        rows: u32,
        timeout: Duration,
    ) -> Result<TerminalSurfaceFrame, ClientError> {
        self.send_viewport_confirmed(
            viewport_intent::Intent::SetViewportRows(SetViewportRows { rows }),
            timeout,
        )
    }

    pub fn detach(mut self) -> Result<(), ClientError> {
        self.connection.detach("terminal_surface_detach")
    }

    /// Detaches this exact surface and waits for Host-side registration
    /// cleanup before returning. A local adapter uses this completion proof
    /// when the next WebView generation must not overlap the old geometry
    /// proposal.
    pub fn detach_confirmed(mut self, timeout: Duration) -> Result<(), ClientError> {
        self.connection
            .detach_confirmed("terminal_surface_detach", timeout)
    }

    fn project_accepted_record(
        &mut self,
        record: AcceptedRecord,
        capture_delivery: bool,
    ) -> Result<Option<TerminalSurfaceEvent>, ClientError> {
        match record {
            AcceptedRecord::Control(body) => {
                if self.viewport_frames.discard_incomplete() {
                    self.pending_delivery_parts.clear();
                    return Err(invalid_viewport_batch(
                        "viewport frame batch was interrupted by a control record",
                    ));
                }
                if let FrameBody::AgentRuntimeState(state) = body.as_ref() {
                    drop(crate::observer::project_agent_runtime_state(state.clone())?);
                }
                Ok(Some(TerminalSurfaceEvent::Control(body)))
            }
            AcceptedRecord::TerminalState { encoded, decoded } => {
                let multipart = matches!(
                    decoded.record.body.as_ref(),
                    Some(terminal_state_record::Body::ViewportFramePart(_))
                );
                let mut delivery_record = Some(encoded);
                if capture_delivery && multipart {
                    self.pending_delivery_parts.push(
                        delivery_record
                            .take()
                            .expect("the decoded delivery record is still owned here"),
                    );
                }
                let mut direct_delivery = None;
                let mut complete_multipart_delivery = false;
                let decoded = match self.viewport_frames.push_downstream(*decoded) {
                    ViewportFrameAssembly::Downstream(decoded) => {
                        if capture_delivery {
                            direct_delivery = delivery_record.take();
                        }
                        decoded
                    }
                    ViewportFrameAssembly::Pending => return Ok(None),
                    ViewportFrameAssembly::Complete(decoded) => {
                        complete_multipart_delivery = capture_delivery;
                        decoded
                    }
                    ViewportFrameAssembly::ResyncRequired(reason) => {
                        self.pending_delivery_parts.clear();
                        return Err(invalid_viewport_batch(reason));
                    }
                };
                let completed_delivery = complete_multipart_delivery
                    .then(|| self.pending_delivery_parts.drain(..).collect::<Vec<_>>());
                let event = match decoded.record.body.as_ref() {
                    Some(terminal_state_record::Body::ViewportFrame(_)) => {
                        let frame = TerminalSurfaceFrame::from_decoded(decoded)?;
                        self.install_frame(&frame)?;
                        self.connection
                            .accept_complete_terminal_viewport(&frame.progress())?;
                        TerminalSurfaceEvent::Frame(Box::new(frame))
                    }
                    Some(terminal_state_record::Body::Event(event)) => {
                        TerminalSurfaceEvent::Event(event.clone())
                    }
                    Some(terminal_state_record::Body::InputReceipt(receipt)) => {
                        TerminalSurfaceEvent::Receipt(TerminalIntentReceipt::Input(receipt.clone()))
                    }
                    Some(terminal_state_record::Body::ResizeReceipt(receipt)) => {
                        TerminalSurfaceEvent::Receipt(TerminalIntentReceipt::Resize(*receipt))
                    }
                    Some(terminal_state_record::Body::WheelReceipt(receipt)) => {
                        TerminalSurfaceEvent::Receipt(TerminalIntentReceipt::Wheel(*receipt))
                    }
                    _ => {
                        self.pending_delivery_parts.clear();
                        return Err(ClientError::transport(
                            "hmux_terminal_surface_record_invalid",
                            "terminal surface received a non-viewport terminal record",
                        ));
                    }
                };
                let replaceable_viewport = matches!(&event, TerminalSurfaceEvent::Frame(_));
                if let Some(records) = direct_delivery.map(|record| vec![record]) {
                    self.stage_terminal_delivery(records, replaceable_viewport);
                } else if let Some(records) = completed_delivery {
                    self.stage_terminal_delivery(records, replaceable_viewport);
                }
                Ok(Some(event))
            }
        }
    }

    fn send_intent_confirmed(
        &mut self,
        intent: impl FnOnce(u64) -> InputIntent,
        receipt_kind: ReceiptKind,
        timeout: Duration,
    ) -> Result<TerminalIntentReceipt, ClientError> {
        validate_timeout(timeout)?;
        let deadline = Instant::now().checked_add(timeout).ok_or_else(|| {
            ClientError::transport(
                "hmux_terminal_input_deadline_invalid",
                "terminal input deadline overflowed",
            )
        })?;
        self.send_intent_before(intent, receipt_kind, deadline)
    }

    fn send_intent_before(
        &mut self,
        intent: impl FnOnce(u64) -> InputIntent,
        receipt_kind: ReceiptKind,
        deadline: Instant,
    ) -> Result<TerminalIntentReceipt, ClientError> {
        self.select_read_mode(TerminalSurfaceReadMode::Events)?;
        let writer = self
            .input_writer
            .clone()
            .ok_or(ClientError::MissingCapability {
                capability: TERMINAL_INPUT_INTENT_CAPABILITY,
            })?;
        let record_id = self.take_record_id()?;
        let record = self.input_record(intent(record_id));
        if let Err(error) = writer.send_input_before(record_id, &record, deadline) {
            if error.is_write_not_started() {
                return Err(error);
            }
            return Err(self.outcome_unknown(receipt_kind, error));
        }
        loop {
            if Instant::now() >= deadline {
                return Err(self.outcome_unknown(
                    receipt_kind,
                    "the final binary receipt did not arrive before the deadline",
                ));
            }
            let event = self
                .read_next_event_before(deadline)
                .map_err(|error| self.outcome_unknown(receipt_kind, error))?;
            match event {
                TerminalSurfaceEvent::Frame(_) => {}
                TerminalSurfaceEvent::Event(event) => self
                    .defer_surface_event(TerminalSurfaceEvent::Event(event))
                    .map_err(|error| self.outcome_unknown(receipt_kind, error))?,
                TerminalSurfaceEvent::Receipt(receipt)
                    if receipt_kind.matches(&receipt, record_id) =>
                {
                    return Ok(receipt);
                }
                TerminalSurfaceEvent::Receipt(_) => {
                    return Err(self.outcome_unknown(
                        receipt_kind,
                        "the Host returned an uncorrelated terminal intent receipt",
                    ));
                }
                TerminalSurfaceEvent::Control(body) => {
                    if !self
                        .defer_live_control(body)
                        .map_err(|error| self.outcome_unknown(receipt_kind, error))?
                    {
                        return Err(self.outcome_unknown(
                            receipt_kind,
                            "the terminal connection ended before the final binary receipt",
                        ));
                    }
                }
            }
        }
    }

    fn send_viewport_confirmed(
        &mut self,
        intent: viewport_intent::Intent,
        timeout: Duration,
    ) -> Result<TerminalSurfaceFrame, ClientError> {
        validate_timeout(timeout)?;
        self.select_read_mode(TerminalSurfaceReadMode::Events)?;
        let record_id = self.take_record_id()?;
        let intent_seq = self.next_viewport_intent_seq;
        let record = TerminalStateRecord {
            schema_minor: u32::from(TERMINAL_STATE_BASE_PROTOCOL_MINOR),
            terminal_epoch: self.current.terminal_epoch.clone(),
            through_output_seq: self.current.through_output_seq,
            state_revision: self.current.state_revision,
            body: Some(terminal_state_record::Body::ViewportIntent(
                ViewportIntent {
                    observed_projection_revision: self.current.viewport.projection_revision,
                    intent_seq,
                    intent: Some(intent),
                },
            )),
        };
        self.projection
            .send_viewport_intent(record_id, &record)
            .map_err(|error| self.viewport_outcome_unknown(error))?;
        self.next_viewport_intent_seq = intent_seq.checked_add(1).ok_or_else(sequence_exhausted)?;
        let deadline = Instant::now() + timeout;
        loop {
            if Instant::now() >= deadline {
                return Err(self.viewport_outcome_unknown(
                    "the viewport acknowledgement did not arrive before the deadline",
                ));
            }
            match self
                .read_next_event_before(deadline)
                .map_err(|error| self.viewport_outcome_unknown(error))?
            {
                TerminalSurfaceEvent::Frame(frame)
                    if frame.viewport.applied_intent_seq >= intent_seq =>
                {
                    return Ok(*frame);
                }
                TerminalSurfaceEvent::Frame(_) => {}
                TerminalSurfaceEvent::Event(event) => self
                    .defer_surface_event(TerminalSurfaceEvent::Event(event))
                    .map_err(|error| self.viewport_outcome_unknown(error))?,
                TerminalSurfaceEvent::Receipt(_) => {
                    return Err(self.viewport_outcome_unknown(
                        "an unrelated terminal receipt crossed a viewport acknowledgement",
                    ));
                }
                TerminalSurfaceEvent::Control(body) => {
                    if !self
                        .defer_live_control(body)
                        .map_err(|error| self.viewport_outcome_unknown(error))?
                    {
                        return Err(self.viewport_outcome_unknown(
                            "the terminal connection ended before the viewport acknowledgement",
                        ));
                    }
                }
            }
        }
    }

    fn input_record(&self, intent: InputIntent) -> TerminalStateRecord {
        TerminalStateRecord {
            schema_minor: u32::from(TERMINAL_STATE_BASE_PROTOCOL_MINOR),
            terminal_epoch: self.current.terminal_epoch.clone(),
            through_output_seq: self.current.through_output_seq,
            state_revision: self.current.state_revision,
            body: Some(terminal_state_record::Body::InputIntent(intent)),
        }
    }

    fn install_frame(&mut self, frame: &TerminalSurfaceFrame) -> Result<(), ClientError> {
        if frame.terminal_epoch != self.current.terminal_epoch
            || frame.viewport.projection_revision <= self.current.viewport.projection_revision
            || frame.state_revision < self.current.state_revision
            || frame.through_output_seq < self.current.through_output_seq
            || frame.viewport.applied_intent_seq < self.current.viewport.applied_intent_seq
        {
            return Err(ClientError::transport(
                "hmux_terminal_viewport_progress_invalid",
                "terminal viewport frame moved a projection high-water backward",
            ));
        }
        self.next_viewport_intent_seq = self.next_viewport_intent_seq.max(
            frame
                .viewport
                .applied_intent_seq
                .checked_add(1)
                .ok_or_else(sequence_exhausted)?,
        );
        self.current = frame.clone();
        self.viewport_frames.set_installed(frame.progress());
        Ok(())
    }

    fn defer_live_control(&mut self, body: Box<FrameBody>) -> Result<bool, ClientError> {
        if matches!(body.as_ref(), FrameBody::Exit(_)) {
            return Ok(false);
        }
        self.defer_surface_event(TerminalSurfaceEvent::Control(body))?;
        Ok(true)
    }

    fn defer_surface_event(&mut self, event: TerminalSurfaceEvent) -> Result<(), ClientError> {
        if self.pending_events.len() >= MAX_PENDING_SURFACE_EVENTS {
            return Err(ClientError::transport(
                "terminal_surface_event_backlog",
                "terminal surface event backlog exceeded its bound",
            ));
        }
        self.pending_events.push_back(event);
        Ok(())
    }

    fn take_record_id(&mut self) -> Result<u64, ClientError> {
        let record_id = self.next_record_id;
        self.next_record_id = record_id.checked_add(1).ok_or_else(sequence_exhausted)?;
        Ok(record_id)
    }

    fn outcome_unknown(&self, kind: ReceiptKind, error: impl fmt::Display) -> ClientError {
        self.connection.shutdown();
        ClientError::transport(
            kind.outcome_unknown_code(),
            format!("terminal intent outcome is unknown; it must not be retried: {error}"),
        )
    }

    fn viewport_outcome_unknown(&self, error: impl fmt::Display) -> ClientError {
        self.connection.shutdown();
        ClientError::transport(
            "hmux_terminal_viewport_outcome_unknown",
            format!("terminal viewport outcome is unknown: {error}"),
        )
    }
}

#[derive(Clone, Copy)]
enum ReceiptKind {
    Input,
    Resize,
}

impl ReceiptKind {
    fn matches(self, receipt: &TerminalIntentReceipt, record_id: u64) -> bool {
        match (self, receipt) {
            (Self::Input, TerminalIntentReceipt::Input(receipt)) => {
                receipt.in_reply_to_record_id == record_id
            }
            (Self::Resize, TerminalIntentReceipt::Resize(receipt)) => {
                receipt.in_reply_to_record_id == record_id
            }
            _ => false,
        }
    }

    fn outcome_unknown_code(self) -> &'static str {
        match self {
            Self::Input => "hmux_terminal_input_outcome_unknown",
            Self::Resize => "hmux_terminal_resize_outcome_unknown",
        }
    }
}

fn validate_timeout(timeout: Duration) -> Result<(), ClientError> {
    if timeout.is_zero() {
        return Err(ClientError::transport(
            "hmux_terminal_intent_timeout_invalid",
            "terminal intent receipt timeout must be greater than zero",
        ));
    }
    Ok(())
}

fn command_input_not_started_timeout() -> ClientError {
    ClientError::transport(
        "hmux_terminal_command_input_not_started",
        "terminal command input deadline elapsed before any input was written",
    )
}

/// The Host's bounded failure class behind a catch-all reason, when present.
fn detail_suffix(detail: Option<&str>) -> String {
    detail
        .map(|detail| format!(", {detail}"))
        .unwrap_or_default()
}

fn require_written_input(receipt: InputReceipt) -> Result<InputReceipt, ClientError> {
    match receipt.outcome {
        Some(input_receipt::Outcome::WrittenToPty(_)) => Ok(receipt),
        Some(input_receipt::Outcome::Refused(refused)) => Err(ClientError::transport(
            "hmux_terminal_input_refused",
            format!(
                "Hmux Host refused semantic terminal input ({}{})",
                refused.reason,
                detail_suffix(refused.detail.as_deref())
            ),
        )),
        Some(input_receipt::Outcome::Failed(failed)) => Err(ClientError::transport(
            "hmux_terminal_input_failed",
            format!(
                "Hmux Host failed semantic terminal input ({})",
                failed.reason
            ),
        )),
        // Only answers are handed over, and those are not written.
        Some(input_receipt::Outcome::AnswersHandedOver(_)) | None => Err(ClientError::transport(
            "hmux_terminal_input_receipt_invalid",
            "Hmux Host returned a semantic input receipt without a final outcome",
        )),
    }
}

/// Opens one exact local managed generation, refusing a session that is not
/// managed or whose generation moved, before any proof is minted.
#[cfg(feature = "local-runtime")]
fn open_exact_local_managed(
    catalog: &LocalSessionCatalog,
    expected: &SessionFence,
    unmanaged_code: &'static str,
    unmanaged_message: &'static str,
) -> Result<crate::LocalSession, ClientError> {
    let session = catalog.open(&SessionSelector::new(
        &expected.session_id,
        Some(expected.workspace_id.clone()),
    ))?;
    if session.descriptor().session_class != SessionClass::Managed {
        return Err(ClientError::transport(unmanaged_code, unmanaged_message));
    }
    if !session.descriptor().matches_fence(expected) {
        return Err(ClientError::transport(
            "hmux_expected_generation_mismatch",
            "managed session generation changed before exact input",
        ));
    }
    Ok(session)
}

/// Whether the agent rests at its prompt on `expected` though its provider
/// has reported nothing since it started: the launch named that conversation,
/// the process runs with nothing to attend to, and the program's own status
/// says that it rests. A program that says nothing may show a sign-in or a
/// question to trust its folder, so silence is not rest. Nothing was
/// submitted since the start either (`ProcessLifecycle`): an Enter may have
/// opened another conversation, and the Host drops the provider's report of
/// one the launch did not name, without a word to this client.
#[cfg(feature = "local-runtime")]
fn rests_before_its_first_report(
    identity: Option<&crate::ProviderConversationIdentityDescriptor>,
    runtime: Option<&crate::AgentRuntimeStateDescriptor>,
    expected: &crate::ProviderConversationIdentitySeed,
) -> bool {
    use hmux_session_protocol::ProgramStatusState;
    identity.is_some_and(|identity| {
        identity.source == crate::ProviderConversationIdentitySource::LaunchRequest
            && identity.provider_id == expected.provider_id()
            && identity.conversation_id == expected.conversation_id()
    }) && runtime.is_some_and(|runtime| {
        runtime.source == crate::AgentRuntimeStateSource::ProcessLifecycle
            && runtime.lifecycle == crate::AgentRuntimeLifecycle::Running
            && runtime.activity == crate::AgentRuntimeActivity::Waiting
            && runtime.attention == crate::AgentRuntimeAttention::None
            && runtime.program_status.as_ref().is_some_and(|program| {
                matches!(
                    program.state,
                    ProgramStatusState::Idle | ProgramStatusState::Done
                )
            })
    })
}

/// The approval the runtime state names as `attention_id`, when it offers
/// `choice` with its dialog on the terminal
/// (`AgentApprovalRequest::offered_choices`).
fn offered_approval<'a>(
    runtime: Option<&'a crate::AgentRuntimeStateDescriptor>,
    attention_id: &str,
    choice: hmux_session_protocol::AgentApprovalChoice,
    always_rule: Option<&str>,
) -> Option<&'a hmux_session_protocol::AgentApprovalRequest> {
    runtime
        .filter(|runtime| runtime.attention_id.as_deref() == Some(attention_id))?
        .approval_request
        .as_deref()
        .filter(|request| request.offers(choice))
        .filter(|request| {
            choice != hmux_session_protocol::AgentApprovalChoice::ApproveAlways
                || always_rule.is_some_and(|shown| {
                    request
                        .always
                        .as_ref()
                        .is_some_and(|always| always.rule == shown)
                })
        })
}

/// The place of `option` among the options of the question the runtime
/// state names as `attention_id`, while that question is answerable from
/// here (`AgentQuestionRequest::answerable_question`) and asks `question`.
fn offered_option(
    runtime: Option<&crate::AgentRuntimeStateDescriptor>,
    attention_id: &str,
    question: &str,
    option: &str,
) -> Option<usize> {
    let asked = runtime
        .filter(|runtime| runtime.attention_id.as_deref() == Some(attention_id))?
        .question_request
        .as_deref()?
        .answerable_question()
        .filter(|asked| asked.question == question)?;
    asked
        .options
        .iter()
        .position(|offered| offered.label == option)
}

fn attention_response_changed() -> ClientError {
    ClientError::transport(
        "hmux_attention_response_changed",
        "the attention was already answered or replaced; nothing was written",
    )
}

/// The caller's own rule turns the answer down: nothing was written.
fn attention_response_not_admitted(message: &'static str) -> ClientError {
    ClientError::transport("hmux_attention_response_not_admitted", message)
}

/// Guarded keys as the guarded write carries them: a plain Enter that ends
/// them is its submit, which the Host encodes to the same bytes. So a lone
/// Enter is a guarded submit that needs only the text guard.
fn split_guarded_submit(keys: &[KeyInputIntent]) -> (&[KeyInputIntent], bool) {
    match keys.split_last() {
        Some((last, rest))
            if last.key == "Enter"
                && (last.code.is_empty() || last.code == "Enter")
                && last.modifiers == 0
                && !last.repeat =>
        {
            (rest, true)
        }
        _ => (keys, false),
    }
}

/// A draft refusal is a definite not-written outcome with its own stable
/// code, so the sender can retry after the person submits. A Host also
/// refuses this way while the provider shows an open question or approval
/// prompt, the program reports a dialog of its own open, or what the person's
/// last Enter opened may still be on screen; the message names them all,
/// since the wire reason cannot tell them apart and an older Host only knows
/// the draft.
fn require_written_draft_guarded_input(receipt: InputReceipt) -> Result<InputReceipt, ClientError> {
    let draft_pending = matches!(
        receipt.outcome.as_ref(),
        Some(input_receipt::Outcome::Refused(refused))
            if refused.reason == InputRefusalReason::UnsubmittedDraft as i32
    );
    if draft_pending {
        return Err(ClientError::transport(
            "hmux_input_draft_pending",
            "the target terminal is waiting for its user: unsubmitted typed input, an open \
             question or approval prompt or other dialog, or what their last Enter may have \
             opened; nothing was written",
        ));
    }
    require_written_input(receipt)
}

/// A ready-prompt target for the exact conversation, declaring nothing else.
/// The wire form of the distinct messages an inbox wake's sender counted
/// behind it. A count past the wire's range reads as its largest value.
fn held_messages_wire(held: &crate::HeldMessages) -> terminal_state_protocol::HeldMessages {
    use terminal_state_protocol::held_messages_sender::Sender;
    let wire = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
    terminal_state_protocol::HeldMessages {
        count: wire(held.count),
        senders: held
            .senders
            .iter()
            .map(|sender| terminal_state_protocol::HeldMessagesSender {
                sender: match (&sender.agent_id, &sender.label) {
                    (Some(agent_id), _) => Some(Sender::AgentId(agent_id.clone())),
                    (None, Some(label)) => Some(Sender::Label(label.clone())),
                    (None, None) if sender.decision_answer => Some(Sender::DecisionAnswer(
                        terminal_state_protocol::HeldDecisionAnswer {},
                    )),
                    (None, None) => None,
                },
                messages: wire(sender.messages),
            })
            .collect(),
    }
}

/// An agent message the Host held because the provider's last turn stopped
/// at its usage or rate limit before the reset its sender declared: a
/// definite not-written outcome with its own stable code, so the sender can
/// say why and send again once the limit resets or the conversation
/// continues. Only a sender that declared the hold receives it.
fn refuse_held_at_provider_limit(receipt: &InputReceipt) -> Result<(), ClientError> {
    match receipt.outcome.as_ref() {
        Some(input_receipt::Outcome::Refused(refused))
            if refused.reason == InputRefusalReason::ProviderLimit as i32 =>
        {
            Err(ClientError::transport(
                "hmux_input_held_at_limit",
                "the target agent's last turn stopped at its provider's usage or rate limit, so \
                 messages from other agents wait until the limit resets or its conversation \
                 continues; nothing was written",
            ))
        }
        _ => Ok(()),
    }
}

/// A fresh prompt's wait for its start: as long as the Host allows.
const MAX_FRESH_ADMISSION_WAIT: Duration =
    Duration::from_millis(MAX_AGENT_PROMPT_ADMISSION_WAIT_MS as u64);

/// The Host's wait for a prompt's admission within the sender's `timeout`,
/// leaving the receipt its margin, and at most `longest`.
fn admission_wait_within(
    timeout: Duration,
    longest: Duration,
) -> Result<u32, TerminalAgentPromptError> {
    let admission_wait = timeout
        .saturating_sub(agent_prompt_receipt_margin(timeout))
        .min(longest);
    admission_wait.as_millis().try_into().map_err(|_| {
        TerminalAgentPromptError::not_written(ClientError::transport(
            "hmux_agent_prompt_deadline_invalid",
            "agent prompt admission wait overflowed",
        ))
    })
}

/// The proof of a written agent prompt, or why it was not written.
fn written_agent_prompt(
    terminal_epoch: String,
    input: InputReceipt,
    selection: Option<AgentPromptCapabilitySelection>,
) -> Result<TerminalAgentPromptReceipt, TerminalAgentPromptError> {
    let (input_baseline_output_sequence, agent_runtime_revision) =
        require_written_agent_prompt(&input, selection).map_err(TerminalAgentPromptError::new)?;
    Ok(TerminalAgentPromptReceipt {
        terminal_epoch,
        input,
        input_baseline_output_sequence,
        agent_runtime_revision,
    })
}

fn require_written_agent_prompt(
    receipt: &InputReceipt,
    selection: Option<AgentPromptCapabilitySelection>,
) -> Result<(u64, Option<u64>), ClientError> {
    refuse_held_at_provider_limit(receipt)?;
    match receipt.outcome.as_ref() {
        Some(input_receipt::Outcome::WrittenToPty(written)) => {
            let input_baseline_output_sequence =
                written.input_baseline_output_sequence.ok_or_else(|| {
                    ClientError::transport(
                        "hmux_agent_prompt_receipt_invalid",
                        "Hmux Host omitted the agent prompt output high-water",
                    )
                })?;
            let agent_runtime_revision = written.agent_runtime_revision;
            if selection == Some(AgentPromptCapabilitySelection::Targeted)
                && agent_runtime_revision.is_none()
            {
                return Err(ClientError::transport(
                    "hmux_agent_prompt_receipt_invalid",
                    "Hmux Host omitted the admitted agent runtime revision",
                ));
            }
            Ok((input_baseline_output_sequence, agent_runtime_revision))
        }
        Some(input_receipt::Outcome::Refused(refused))
            if refused.reason == InputRefusalReason::AgentRuntimeChanged as i32 =>
        {
            Err(ClientError::transport(
                AGENT_PROMPT_RUNTIME_CHANGED,
                "the Host refused the agent prompt because the provider runtime changed",
            ))
        }
        Some(input_receipt::Outcome::Refused(refused))
            if refused.reason == InputRefusalReason::UnsubmittedDraft as i32 =>
        {
            Err(ClientError::transport(
                "hmux_input_draft_pending",
                "the target terminal has unsubmitted input from its user; nothing was written",
            ))
        }
        Some(input_receipt::Outcome::Refused(refused)) => Err(ClientError::transport(
            "hmux_agent_prompt_refused",
            format!(
                "Hmux Host refused the agent prompt ({}{})",
                refused.reason,
                detail_suffix(refused.detail.as_deref())
            ),
        )),
        Some(input_receipt::Outcome::Failed(failed)) => Err(ClientError::transport(
            "hmux_agent_prompt_failed",
            format!("Hmux Host failed the agent prompt ({})", failed.reason),
        )),
        Some(input_receipt::Outcome::AnswersHandedOver(_)) | None => Err(ClientError::transport(
            "hmux_agent_prompt_receipt_invalid",
            "Hmux Host returned an agent prompt receipt without a final outcome",
        )),
    }
}

fn terminal_input_outcome_is_unknown(code: &str) -> bool {
    matches!(
        code,
        "hmux_terminal_input_outcome_unknown"
            | "hmux_terminal_input_failed"
            | "hmux_terminal_input_receipt_invalid"
            | "hmux_agent_prompt_failed"
            | "hmux_agent_prompt_receipt_invalid"
    )
}

fn invalid_viewport_seed(message: impl Into<String>) -> ClientError {
    ClientError::transport("hmux_terminal_viewport_seed_invalid", message)
}

fn invalid_viewport_batch(message: impl Into<String>) -> ClientError {
    ClientError::transport("terminal_viewport_frame_parts_invalid", message)
}

fn sequence_exhausted() -> ClientError {
    ClientError::transport(
        "hmux_terminal_surface_sequence_exhausted",
        "terminal surface sequence is exhausted; reattach",
    )
}

fn project_text(viewport: &ViewportFrame) -> Result<String, ClientError> {
    let tables = viewport.tables.as_ref().ok_or_else(|| {
        ClientError::transport(
            "hmux_terminal_viewport_tables_missing",
            "terminal viewport frame has no frame-local tables",
        )
    })?;
    let mut text = String::new();
    for row in &viewport.rows {
        for cell in &row.cells {
            let grapheme = &tables.graphemes[cell.grapheme_index as usize];
            let style = &tables.styles[cell.style_index as usize];
            if style.flags & (1 << 5) != 0 {
                for _ in 0..grapheme.display_width {
                    text.push(' ');
                }
            } else {
                text.push_str(&grapheme.text);
            }
        }
        if RowTermination::try_from(row.termination) == Ok(RowTermination::HardBreak) {
            text.push('\n');
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_answer_names_the_pending_approval_and_an_offered_choice() {
        use super::offered_approval;
        let approval_offered = |runtime: Option<&_>, attention_id: &str, choice| {
            offered_approval(runtime, attention_id, choice, None).is_some()
        };
        use hmux_session_protocol::{
            AgentApprovalAlways, AgentApprovalChoice, AgentApprovalRequest,
        };
        let mut pending = crate::AgentRuntimeStateDescriptor {
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: "4".into(),
            observed_through_output_seq: "9".into(),
            lifecycle: crate::AgentRuntimeLifecycle::Running,
            activity: crate::AgentRuntimeActivity::Waiting,
            attention: crate::AgentRuntimeAttention::ApprovalRequired,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            attention_id: Some("attention-4".into()),
            source: crate::AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: "1".into(),
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            approval_request: Some(Box::new(AgentApprovalRequest {
                tool_name: "Bash".into(),
                summary: "ls".into(),
                choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
                dialog: None,
                dialog_name: Some("approve Bash: ls".into()),
                whole: true,
                always: None,
                reason: None,
            })),
            question_request: None,
            held_prompts: None,
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        };
        assert!(approval_offered(
            Some(&pending),
            "attention-4",
            AgentApprovalChoice::Approve
        ));
        assert!(!approval_offered(
            Some(&pending),
            "attention-4",
            AgentApprovalChoice::ApproveAlways
        ));
        assert!(!approval_offered(
            Some(&pending),
            "attention-3",
            AgentApprovalChoice::Approve
        ));
        // "Always allow" beside the rule it saves, for an answer that names
        // that rule and no other.
        pending.approval_request.as_mut().unwrap().always = Some(AgentApprovalAlways {
            rule: "Bash(ls *)".into(),
        });
        let always = AgentApprovalChoice::ApproveAlways;
        let shown = |rule| offered_approval(Some(&pending), "attention-4", always, rule).is_some();
        assert!(shown(Some("Bash(ls *)")));
        assert!(!shown(Some("Bash(ls)")));
        assert!(!shown(None));
        // A Host that does not say the request's dialog is on the terminal.
        pending.approval_request.as_mut().unwrap().dialog_name = None;
        for choice in [
            AgentApprovalChoice::Approve,
            AgentApprovalChoice::ApproveAlways,
            AgentApprovalChoice::Deny,
        ] {
            assert!(!approval_offered(Some(&pending), "attention-4", choice));
        }
        pending.approval_request = None;
        assert!(!approval_offered(
            Some(&pending),
            "attention-4",
            AgentApprovalChoice::Approve
        ));
        assert!(!approval_offered(
            None,
            "attention-4",
            AgentApprovalChoice::Approve
        ));
    }

    #[test]
    fn an_answer_names_the_pending_question_and_one_of_its_options() {
        use super::offered_option;
        use hmux_session_protocol::{AgentQuestion, AgentQuestionOption, AgentQuestionRequest};
        let question = AgentQuestion {
            header: "Database".into(),
            question: "Which database?".into(),
            options: ["PostgreSQL", "SQLite"]
                .map(|label| AgentQuestionOption {
                    label: label.into(),
                    description: String::new(),
                })
                .into(),
            multi_select: false,
            other_answer: true,
        };
        let mut pending = crate::AgentRuntimeStateDescriptor {
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: "4".into(),
            observed_through_output_seq: "9".into(),
            lifecycle: crate::AgentRuntimeLifecycle::Running,
            activity: crate::AgentRuntimeActivity::Waiting,
            attention: crate::AgentRuntimeAttention::InputRequired,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            attention_id: Some("attention-4".into()),
            source: crate::AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: "1".into(),
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            approval_request: None,
            question_request: Some(Box::new(AgentQuestionRequest {
                questions: vec![question.clone()],
                dialog_name: Some("answer: Which database? (PostgreSQL · SQLite)".into()),
                ..Default::default()
            })),
            held_prompts: None,
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        };
        let offered = |runtime: Option<&_>, attention_id, asked, option| {
            offered_option(runtime, attention_id, asked, option)
        };
        let which = "Which database?";
        assert_eq!(
            offered(Some(&pending), "attention-4", which, "PostgreSQL"),
            Some(0)
        );
        assert_eq!(
            offered(Some(&pending), "attention-4", which, "SQLite"),
            Some(1)
        );
        assert_eq!(offered(Some(&pending), "attention-4", which, "MySQL"), None);
        assert_eq!(
            offered(Some(&pending), "attention-4", "Which?", "SQLite"),
            None
        );
        assert_eq!(
            offered(Some(&pending), "attention-3", which, "SQLite"),
            None
        );
        assert_eq!(offered(None, "attention-4", which, "SQLite"), None);
        // One that takes several options, beside a second question, or
        // without its dialog on the terminal, is answered there.
        let request = pending.question_request.as_mut().unwrap();
        request.questions[0].multi_select = true;
        assert_eq!(
            offered(Some(&pending), "attention-4", which, "SQLite"),
            None
        );
        let request = pending.question_request.as_mut().unwrap();
        request.questions[0].multi_select = false;
        request.questions.push(AgentQuestion {
            question: "And?".into(),
            ..question
        });
        assert_eq!(
            offered(Some(&pending), "attention-4", which, "SQLite"),
            None
        );
        let request = pending.question_request.as_mut().unwrap();
        request.questions.pop();
        request.dialog_name = None;
        assert_eq!(
            offered(Some(&pending), "attention-4", which, "SQLite"),
            None
        );
    }

    use super::*;
    use terminal_state_protocol::{
        BufferId, CellStyle, Grapheme, InputModes, MouseEncoding, MouseTrackingMode,
        RowTermination, TerminalCell, TerminalColorOverrides, TerminalRow, TerminalStateRecord,
        TerminalTables, UnderlineKind, UnicodeWidthProfile, ViewportAnchorStatus, encode_record,
        terminal_state_record,
    };

    fn complete_frame_record() -> TerminalStateRecord {
        TerminalStateRecord {
            schema_minor: 4,
            terminal_epoch: "terminal-surface-red".into(),
            through_output_seq: 23,
            state_revision: 11,
            body: Some(terminal_state_record::Body::ViewportFrame(Box::new(
                ViewportFrame {
                    projection_revision: 7,
                    damage_base_projection_revision: 0,
                    canonical_columns: 4,
                    viewport_rows: 2,
                    active_buffer: BufferId::Normal as i32,
                    rows: vec![
                        TerminalRow {
                            row_id: 1,
                            continues_from_previous: false,
                            cells: vec![TerminalCell {
                                grapheme_index: 0,
                                style_index: 0,
                            }],
                            termination: RowTermination::SoftWrap as i32,
                            logical_line_id: 1,
                            logical_cell_offset: 0,
                            logical_cell_span: 2,
                        },
                        TerminalRow {
                            row_id: 2,
                            continues_from_previous: true,
                            cells: vec![TerminalCell {
                                grapheme_index: 1,
                                style_index: 0,
                            }],
                            termination: RowTermination::HardBreak as i32,
                            logical_line_id: 1,
                            logical_cell_offset: 2,
                            logical_cell_span: 2,
                        },
                    ],
                    tables: Some(TerminalTables {
                        graphemes: vec![
                            Grapheme {
                                text: "한".into(),
                                display_width: 2,
                            },
                            Grapheme {
                                text: "글".into(),
                                display_width: 2,
                            },
                        ],
                        styles: vec![CellStyle {
                            underline: UnderlineKind::None as i32,
                            ..CellStyle::default()
                        }],
                        hyperlinks: Vec::new(),
                    }),
                    cursor: None,
                    input_modes: Some(InputModes {
                        mouse_tracking: MouseTrackingMode::None as i32,
                        mouse_encoding: MouseEncoding::Default as i32,
                        ..InputModes::default()
                    }),
                    color_overrides: Some(TerminalColorOverrides::default()),
                    unicode_width: Some(UnicodeWidthProfile {
                        unicode_version: "test".into(),
                        ambiguous_width: 1,
                        emoji_width: 2,
                    }),
                    through_event_id: 3,
                    title: "surface".into(),
                    working_directory_uri: "file:///tmp".into(),
                    follow_tail: true,
                    has_more_before: true,
                    has_more_after: false,
                    changed_row_indices: Vec::new(),
                    applied_intent_seq: 1,
                    anchor_status: ViewportAnchorStatus::FollowTail as i32,
                    rows_from_tail: Some(0),
                    input_output_timing: None,
                    find: None,
                    content_reduced: false,
                    exit_tail: None,
                },
            ))),
        }
    }

    #[test]
    fn complete_frame_projects_stable_text_without_splitting_a_soft_wrap() {
        let encoded = encode_record(41, &complete_frame_record()).unwrap();
        let frame = TerminalSurfaceFrame::decode(&encoded).unwrap();

        assert_eq!(frame.text(), "한글\n");
        assert_eq!(frame.record_id(), 41);
        assert_eq!(frame.terminal_epoch(), "terminal-surface-red");
        assert_eq!(frame.through_output_seq(), 23);
        assert_eq!(frame.viewport().title, "surface");
    }

    #[test]
    fn invisible_cells_project_as_display_width_spaces() {
        let mut record = complete_frame_record();
        let Some(terminal_state_record::Body::ViewportFrame(frame)) = record.body.as_mut() else {
            unreachable!()
        };
        frame.tables.as_mut().unwrap().styles[0].flags = 1 << 5;

        let encoded = encode_record(42, &record).unwrap();
        let frame = TerminalSurfaceFrame::decode(&encoded).unwrap();
        assert_eq!(frame.text(), "    \n");
    }

    /// The receipt keeps room for a loaded Host at any budget, and never
    /// more than a second of a long one.
    #[test]
    fn the_receipt_margin_grows_with_the_wait_within_its_bounds() {
        use super::agent_prompt_receipt_margin;
        use std::time::Duration;
        let margin = |ms| agent_prompt_receipt_margin(Duration::from_millis(ms));
        assert_eq!(margin(0), Duration::from_millis(500));
        assert_eq!(margin(1_500), Duration::from_millis(500));
        assert_eq!(margin(3_000), Duration::from_millis(750));
        assert_eq!(margin(4_000), Duration::from_secs(1));
        assert_eq!(margin(30_000), Duration::from_secs(1));
    }
}
