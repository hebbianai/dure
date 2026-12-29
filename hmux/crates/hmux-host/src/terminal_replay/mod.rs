mod agent_identity;
mod agent_progress;
mod agent_runtime;
mod approval_dialog;
mod brief_submit;
mod canonical_snapshot;
mod causal_reports;
mod choice_keys;
mod cli_editors;
mod cold_history;
mod cold_history_journal;
mod command_bridge_markers;
mod composite_viewport_source;
mod delta_retention;
mod draft_resolution;
mod draft_text;
mod dropped_prompt;
mod execution_location;
mod frame_tables;
mod ghostty_core;
mod ghostty_state_projection;
mod held_brief;
mod held_prompts;
mod history_find;
mod left_message;
mod line_reading;
mod osc_scanner;
mod person_enter;
mod person_wait;
mod process_load;
mod program_status;
mod provider_prompt;
mod queued_turn;
mod reported_prompt;
mod start_hold;
mod startup_editors;
mod synchronized_update;
mod terminal_core;
mod terminal_dialog;
mod terminal_history_transfer;
mod turn_origin;
mod turnless_submit;
mod unreported_end;
mod view_projection;
mod viewport_source;
mod working_directory;

use crate::local_protocol::{
    AGENT_STATE_REPORT_MAX_WORKING_TTL_MS, AgentIdentityProjection, AgentProvider,
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
    AgentRuntimeStateProjection, AgentRuntimeStateSource, ExecutionLocation,
    ExecutionLocationProjection, ExecutionLocationSource, OutputDelta, ProgramStatusState,
    ProviderConversationIdentityProjection, ProviderConversationIdentitySource, ReconnectCursor,
    RecoveredPresentation, ReplayGap, SessionFence, TerminalDefaultColors,
    WorkingDirectoryProjection,
};
pub use agent_identity::AgentIdentityObservation;
pub use agent_runtime::{
    AgentRuntimeObservation, AgentStateReportFold, AgentStateReportObservation, AttentionResponse,
    ControllerDraftEdit, DraftGuardScope, ProgramStatusRead, SubmitWrite,
};
use agent_runtime::{
    ControllerDraft, KeysSinceRaised, PendingControllerInput, ProviderStart, SubmittedInput,
};
pub use canonical_snapshot::TerminalProjections;
pub use draft_resolution::MAX_RESOLVABLE_DRAFT_CHARS;
pub use draft_text::DraftText;
pub use execution_location::ExecutionLocationObservation;
pub use held_brief::FreshPromptHold;
use held_prompts::HeldAgentPrompts;
pub use held_prompts::{AgentPromptKey, HeldAgentPrompt, HeldMessages};
pub use left_message::{DeferredPaste, PastePadding, SenderEditor};
pub use process_load::ProcessLoadObservation;
pub use program_status::ProgramStatusAdapter;
pub use provider_prompt::{
    ALWAYS_RULE_SETTLE, APPROVAL_ANSWER_DELAY, QuestionAnswers, QuestionWait,
};
use provider_prompt::{
    AlwaysRule, AnswerableSince, AskedRequest, ProviderPrompt, QuestionAnswering,
};
use reported_prompt::PromptRequest;
use start_hold::StartHold;
pub use start_hold::{ExpectedStart, StartEnd, StartObstacle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
pub use terminal_dialog::LIMIT_MENU_PERSON_QUIET;
use terminal_dialog::{SignInConfirmation, StartupDialogState};

const DEFAULT_WORKING_TTL_MS: u64 = 30_000;
/// A source-issued completion identity makes delivery retry-safe, so the Host
/// can wait through the provider's immediate successor-turn boundary before
/// publishing user-visible quiescence. Native goal runtimes commonly finish
/// one internal turn and submit the next within a few milliseconds.
const IDENTIFIED_TURN_COMPLETION_SETTLE_MS: u64 = 250;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct WorkingDeadline {
    expires_at: Instant,
    state_revision: u64,
}

/// The Host's clock now, in Unix milliseconds.
fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// When the end of a turn settles that nothing follows from `now` on.
fn turn_end_settles_at(now: Instant) -> Instant {
    now.checked_add(Duration::from_millis(IDENTIFIED_TURN_COMPLETION_SETTLE_MS))
        .unwrap_or(now)
}

/// A turn's reported end that waits to settle: an identified completion, or a
/// stop that proves only scheduled work is left (`proves_only_scheduled_work`).
#[derive(Clone, Debug, Eq, PartialEq)]
struct PendingTurnCompletion {
    expires_at: Instant,
    state_revision: Option<u64>,
    report: AgentStateReportObservation,
    /// See `ReportArrival::Settled`.
    counts_turn: bool,
    /// Whether prompts queued behind the turn hold the end (`queued_turn`).
    hold: queued_turn::TurnEndHold,
    /// Snapshotted when `!queued` so Turn 2 submits and retirements cannot
    /// collide with Turn 1's origin. `None` while a queued turn runs on.
    turn_by_person: Option<bool>,
}

/// How a provider report reaches the fold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReportArrival {
    /// As its reporter delivered it. A turn's end may then wait to settle
    /// (`PendingTurnCompletion`) and arrive again from there.
    Delivered,
    /// A turn's end whose wait to settle passed. A completion counts its turn
    /// unless a prompt was submitted over that turn
    /// (`submitted_over_completed_turn`).
    Settled {
        counts_turn: bool,
        turn_by_person: Option<bool>,
    },
}

impl ReportArrival {
    /// Whether `report` arriving this way counts a completed turn.
    fn counts_turn(self, report: &AgentStateReportObservation) -> bool {
        report.turn_completed
            && !matches!(
                self,
                Self::Settled {
                    counts_turn: false,
                    ..
                }
            )
    }

    fn settled_turn_by_person(self) -> Option<bool> {
        match self {
            Self::Delivered => None,
            Self::Settled { turn_by_person, .. } => turn_by_person,
        }
    }
}

/// The exact provider target of one Host-serialized prompt operation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentPromptTarget {
    FreshAgent,
    ProcessObservedFreshAgent {
        expected_provider_id: String,
    },
    ExistingConversation {
        expected_provider_id: String,
        expected_conversation_id: String,
        /// The sender's provider adapter declares that the provider's own
        /// prompt takes typed input while a turn runs, queueing it or
        /// steering the turn with it, as typing in its terminal does.
        accepts_input_while_working: bool,
        /// The prompt delivers a message from another agent or an
        /// automation, such as an inbox wake, whose sender knows the
        /// provider's limit lasts until this Unix millisecond; see
        /// `held_at_provider_limit`. `None` for the person's own input, the
        /// conversation owner's continuation, and a sender that does not
        /// know when the limit resets.
        limit_hold_until_unix_ms: Option<u64>,
    },
}

impl AgentPromptTarget {
    /// A first prompt to a new agent, which has one-shot authority.
    #[must_use]
    pub fn is_fresh(&self) -> bool {
        matches!(
            self,
            Self::FreshAgent | Self::ProcessObservedFreshAgent { .. }
        )
    }

    /// A fresh brief the provider's own report of its start admits: that
    /// provider reports the turns it starts, so its first report says
    /// whether keys pressed before it began one.
    fn started_by_report(&self) -> bool {
        matches!(self, Self::FreshAgent)
    }

    fn accepts_input_while_working(&self) -> bool {
        matches!(
            self,
            Self::ExistingConversation {
                accepts_input_while_working: true,
                ..
            }
        )
    }

    fn limit_hold_until_unix_ms(&self) -> Option<u64> {
        match self {
            Self::ExistingConversation {
                limit_hold_until_unix_ms,
                ..
            } => *limit_hold_until_unix_ms,
            Self::FreshAgent | Self::ProcessObservedFreshAgent { .. } => None,
        }
    }

    fn expected_provider_id(&self) -> Option<&str> {
        match self {
            Self::FreshAgent => None,
            Self::ProcessObservedFreshAgent {
                expected_provider_id,
            }
            | Self::ExistingConversation {
                expected_provider_id,
                ..
            } => Some(expected_provider_id),
        }
    }

    fn unresolved_authority(&self) -> AgentPromptAdmission {
        if self.is_fresh() {
            AgentPromptAdmission::Pending
        } else {
            AgentPromptAdmission::Refused
        }
    }
}

/// Host-owned readiness for an agent prompt. Pending: provider-event
/// authority can still converge, or the person's own last Enter can still
/// settle without them, for a sender that waits for it; every other
/// non-eligible state is a final refusal for the current attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentPromptAdmission {
    Pending,
    Eligible,
    Refused,
}

/// What the terminal itself shows about the provider's prompt, beside the
/// provider's own reports.
#[derive(Clone, Copy, Debug)]
struct TerminalPromptFacts {
    /// A bare Escape reached a provider-reported working turn; see
    /// `TerminalReplay::record_controller_interrupt_request`.
    interrupt_requested: bool,
    /// The program says through its own status (OSC 7501) that it works.
    program_working: bool,
    /// A dialog holds the terminal's keys; see
    /// `TerminalReplay::dialog_holds_keys`, or an expected first-run
    /// question may (`TerminalReplay::start_held`).
    dialog_open: bool,
    /// Key input reached the terminal since the current attention was
    /// raised: a person may have answered it there.
    attention_input_since_raised: bool,
    /// The Host's wall clock, for a hold its sender bounded in Unix time.
    now_unix_ms: u64,
}

/// Whether a message from another agent waits: the provider's last turn
/// stopped at its usage or rate limit, so the message would start a turn
/// that stops the same way, and the limit has not lifted. The sender's known
/// reset bounds the hold, and a person who typed into the terminal since the
/// limit (`/login`, `/model`, `/clear`, or a prompt of their own) may have
/// lifted it. A prompt whose sender declared no reset is never held.
fn held_at_provider_limit(
    target: &AgentPromptTarget,
    runtime: &AgentRuntimeStateProjection,
    terminal: TerminalPromptFacts,
) -> bool {
    target
        .limit_hold_until_unix_ms()
        .is_some_and(|until| terminal.now_unix_ms < until)
        && !terminal.attention_input_since_raised
        && runtime.is_settled_at_provider_limit()
}

fn runtime_agent_prompt_admission(
    target: &AgentPromptTarget,
    runtime: &AgentRuntimeStateProjection,
    required_source: AgentRuntimeStateSource,
    terminal: TerminalPromptFacts,
) -> AgentPromptAdmission {
    if runtime.source != required_source || runtime.lifecycle == AgentRuntimeLifecycle::Starting {
        return target.unresolved_authority();
    }
    // Background work after an ended turn keeps the session busy for idle
    // operations, but the provider's prompt itself accepts input. So does a
    // turn a person interrupted with Escape, which the provider never reports;
    // see `TerminalReplay::record_controller_interrupt_request`. A provider
    // whose prompt takes input during a turn accepts it while working too,
    // but only while the program itself says it is working: its provider
    // reports a dialog after drawing it, and some dialogs never, so silence
    // refuses. Its submit is then input submitted over that turn, as a
    // person's is.
    // Admission asks for ControllerInput on a fresh brief only for
    // Gemini's confirmed startup answer. The working estimate for that
    // Enter need not expire before the editor takes the brief.
    let prompt_accepts_input = runtime.activity == AgentRuntimeActivity::Waiting
        || (target.started_by_report()
            && required_source == AgentRuntimeStateSource::ControllerInput)
        || runtime.background_work
        || terminal.interrupt_requested
        || (target.accepts_input_while_working() && terminal.program_working);
    // A question or an approval would take the prompt as its answer. A failed
    // turn is over instead: the provider is back at its own prompt and does
    // not retry, so another message is how its conversation continues, just
    // as a provider error does not hold guarded input. A fresh agent's
    // one-shot brief still waits for a start that did not fail, and another
    // agent's message waits out a limit its sender knows has not reset
    // (`held_at_provider_limit`).
    let attention_admits_prompt = match runtime.attention {
        AgentRuntimeAttention::None => runtime.attention_id.is_none(),
        AgentRuntimeAttention::Error => {
            !target.is_fresh() && !held_at_provider_limit(target, runtime, terminal)
        }
        AgentRuntimeAttention::InputRequired | AgentRuntimeAttention::ApprovalRequired => false,
    };
    if runtime.lifecycle != AgentRuntimeLifecycle::Running {
        return AgentPromptAdmission::Refused;
    }
    // A startup gate, such as a sign-in the provider asks for before its
    // first turn, stops the start, not the brief: the gate ends once the
    // person passes it, and a fresh agent's brief waits for that as for a
    // start still converging.
    if !attention_admits_prompt && runtime.startup_gate.is_some() {
        return target.unresolved_authority();
    }
    if !attention_admits_prompt || !prompt_accepts_input {
        return AgentPromptAdmission::Refused;
    }
    // So would a dialog that holds the terminal's keys: one the program
    // itself reports open, whether or not its adapter reported it, or the
    // confirmation a provider shows after its sign-in, or a first-run
    // question that may still be on screen (`start_held`). A
    // fresh agent's one-shot brief waits for the person to close it, as for a
    // start still converging: a program may open one before its first turn
    // (Claude Code's auto-mode offer). A prompt to a running conversation
    // refuses, and its sender retries.
    if terminal.dialog_open {
        return target.unresolved_authority();
    }
    AgentPromptAdmission::Eligible
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderConversationIdentityObservation {
    pub provider_id: String,
    pub conversation_id: String,
    pub previous_conversation_id: Option<String>,
    pub source: ProviderConversationIdentitySource,
}

impl ProviderConversationIdentityObservation {
    #[must_use]
    pub fn new(
        provider_id: impl Into<String>,
        conversation_id: impl Into<String>,
        source: ProviderConversationIdentitySource,
    ) -> Self {
        Self {
            provider_id: provider_id.into(),
            conversation_id: conversation_id.into(),
            previous_conversation_id: None,
            source,
        }
    }
}
use crate::local_discovery::ColdHistoryStorage;
use cold_history::{
    ColdHistoryIdentity, ColdHistoryLimits, ColdHistoryProjectionSource, ColdHistoryStore,
    DurableColdHistoryAdoption, InMemoryColdHistoryJournal, adopt_durable_history,
};
use cold_history_journal::DurableColdHistoryJournal;
use delta_retention::DeltaRetention;
use ghostty_core::GhosttyCoreAdapter;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::ops::Deref;
use std::sync::atomic::{AtomicU64, Ordering};
use terminal_core::{
    TerminalCore, TerminalCoreCheckpoint, TerminalCoreCheckpointFormat, TerminalCoreEvent,
};
use terminal_history_transfer::TerminalHistoryTransfer;
use terminal_state_protocol::{
    ClipboardFormat, ClipboardWriteRequestEvent, TerminalEvent, TerminalStateRecord,
    terminal_event, terminal_state_record,
};
use view_projection::ViewportProjectionCache;
pub use view_projection::{
    CapturedViewportFrame, CapturedViewportSource, ViewProjection, ViewportCaptureRequest,
    ViewportIntentApplication, ViewportIntentDisposition, WheelIntentRoute, WheelPtySink,
};
pub use working_directory::WorkingDirectoryObservation;
use working_directory::valid_path;

const DEFAULT_SCROLLBACK_ROWS: usize = 4_096;
const DEFAULT_HISTORY_LOGICAL_LINES: usize = 20_000;
static NEXT_VIEWPORT_SOURCE_OWNER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TerminalCheckpointEncoding {
    LegacyAnsiRedrawV1,
    EngineNativeV1 { engine_fingerprint: String },
}

pub const TERMINAL_COLD_HISTORY_CHECKPOINT_SCHEMA_VERSION: u16 = 2;

/// Exact durable cold-root receipt fenced into the same presentation
/// checkpoint as the Ghostty hot snapshot.
///
/// Chunk bytes live beside the logical session discovery record. This small
/// receipt selects one committed prefix, so recovery never combines a newer
/// cold root with an older hot snapshot after a crash.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalColdHistoryCheckpoint {
    pub schema_version: u16,
    pub history_namespace: String,
    pub store_id: String,
    pub root_generation: u64,
    pub end_boundary_token: [u8; 16],
    pub end_logical_line_id: u64,
    pub root_digest: [u8; 32],
}

impl TerminalColdHistoryCheckpoint {
    pub(crate) fn validate(&self) -> Result<(), TerminalReplayError> {
        if self.schema_version != TERMINAL_COLD_HISTORY_CHECKPOINT_SCHEMA_VERSION
            || self.history_namespace.is_empty()
            || self.history_namespace.len() > 256
            || self.store_id.is_empty()
            || self.store_id.len() > 256
            || self.root_generation == 0
            || self.end_logical_line_id == 0
        {
            return Err(TerminalReplayError::InvalidRecoveredPresentation);
        }
        Ok(())
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct TerminalCheckpoint {
    pub fence: SessionFence,
    pub sequence_through: u64,
    pub state_revision: u64,
    pub rows: u16,
    pub columns: u16,
    pub encoding: TerminalCheckpointEncoding,
    pub payload: Vec<u8>,
    pub alternate_screen: bool,
    pub cursor_visible: bool,
    pub cold_history: Option<TerminalColdHistoryCheckpoint>,
}

impl fmt::Debug for TerminalCheckpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TerminalCheckpoint")
            .field("fence", &self.fence)
            .field("sequence_through", &self.sequence_through)
            .field("state_revision", &self.state_revision)
            .field("rows", &self.rows)
            .field("columns", &self.columns)
            .field("encoding", &self.encoding)
            .field("payload_len", &self.payload.len())
            .field("alternate_screen", &self.alternate_screen)
            .field("cursor_visible", &self.cursor_visible)
            .field("cold_history", &self.cold_history)
            .finish()
    }
}

/// One atomically parsed PTY output batch plus terminal-generated replies.
///
/// `pty_replies` are input bytes generated by terminal semantics (for example
/// DA/DSR responses), not observer output. The runtime must move them to the
/// existing ordered PTY writer only after releasing the Host actor lock.
#[derive(Clone, PartialEq)]
pub struct IngestedTerminalOutput {
    pub delta: OutputDelta,
    pub pty_replies: Vec<u8>,
    pub pty_reply_overflow: bool,
    pub terminal_records: Vec<TerminalStateRecord>,
    pub terminal_event_overflow: bool,
    pub projection_changed: bool,
    pub presentation_degradation: Option<TerminalPresentationDegradation>,
    pub history_degradation: Option<TerminalReplayError>,
    /// Republished when the running program reported a new status in this
    /// read, or the draft a person may decide about changed on the screen.
    /// Broadcast after `delta`, which it observes.
    pub agent_runtime_state: Option<AgentRuntimeStateProjection>,
    /// The program reported or cleared a status in this read, or an
    /// unreported startup dialog opened or closed on the screen. Input
    /// admission reads it (`TerminalReplay::terminal_dialog_open`), so a
    /// write waiting for the person's terminal looks again.
    pub program_records_changed: bool,
}

impl fmt::Debug for IngestedTerminalOutput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IngestedTerminalOutput")
            .field("delta", &self.delta)
            .field("pty_replies_len", &self.pty_replies.len())
            .field("pty_reply_overflow", &self.pty_reply_overflow)
            .field("terminal_record_count", &self.terminal_records.len())
            .field("terminal_event_overflow", &self.terminal_event_overflow)
            .field("projection_changed", &self.projection_changed)
            .field("presentation_degradation", &self.presentation_degradation)
            .field("history_degradation", &self.history_degradation)
            .field("agent_runtime_state", &self.agent_runtime_state)
            .field("program_records_changed", &self.program_records_changed)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalPresentationDegradation {
    MutationObservation,
    MutationProjection,
}

impl Deref for IngestedTerminalOutput {
    type Target = OutputDelta;

    fn deref(&self) -> &Self::Target {
        &self.delta
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TerminalReplayLimits {
    pub max_rows: u16,
    pub max_columns: u16,
    pub max_cells: usize,
    pub max_delta_bytes: usize,
    pub max_retained_bytes: usize,
    pub max_retained_records: usize,
    pub max_snapshot_bytes: usize,
    pub max_checkpoint_bytes: usize,
    pub max_history_logical_lines: usize,
    pub max_cold_history_bytes: usize,
    pub max_history_transfer_offer_bytes: usize,
    pub max_pending_history_transfer_bytes: usize,
    pub max_working_directory_bytes: usize,
    pub max_execution_target_bytes: usize,
}

impl Default for TerminalReplayLimits {
    fn default() -> Self {
        Self {
            max_rows: 512,
            max_columns: 1024,
            max_cells: 256 * 1024,
            max_delta_bytes: 64 * 1024,
            max_retained_bytes: 4 * 1024 * 1024,
            max_retained_records: 4096,
            max_snapshot_bytes: 768 * 1024,
            max_checkpoint_bytes: 7 * 1024 * 1024,
            max_history_logical_lines: DEFAULT_HISTORY_LOGICAL_LINES,
            max_cold_history_bytes: 512 * 1024 * 1024,
            max_history_transfer_offer_bytes: 4 * 1024 * 1024,
            max_pending_history_transfer_bytes: 8 * 1024 * 1024,
            max_working_directory_bytes: 4096,
            max_execution_target_bytes: 512,
        }
    }
}

pub struct TerminalReplay {
    fence: SessionFence,
    terminal: Box<dyn TerminalCore>,
    viewport_projection_cache: ViewportProjectionCache,
    next_view_projection_id: u64,
    viewport_source_owner: u64,
    history_transfer: TerminalHistoryTransfer,
    terminal_state_revision: u64,
    terminal_event_id: u64,
    command_bridge_markers: command_bridge_markers::CommandBridgeMarkers,
    output_seq: u64,
    retained: DeltaRetention,
    /// A resize is ordered before the next PTY bytes. Carry the new grid once
    /// with that delta so every observer can resize its parser before applying
    /// the provider redraw, without broadcasting a full screen snapshot.
    pending_output_geometry: Option<(u16, u16)>,
    working_directory: Option<WorkingDirectoryProjection>,
    execution_location: Option<ExecutionLocationProjection>,
    agent_identity: Option<AgentIdentityProjection>,
    launch_requires_editor: bool,
    // What providers, controllers and the process lifecycle reported: the
    // projection the observation folds read and write. It never holds the
    // attention the Host raises itself (see `person_wait`).
    agent_runtime_state: Option<AgentRuntimeStateProjection>,
    // `agent_runtime_state` as published, with a person-wait the Host raises
    // over it: a dialog the program reports open, or prompts the person's
    // unsent text holds (see `person_wait`). Snapshots, quiescence, stop
    // boundaries and key-input tracking read this one; prompt admission and
    // attention responses read the observed one.
    published_agent_runtime_state: Option<AgentRuntimeStateProjection>,
    // When a provider attention last cleared: a dialog the program still
    // reports then waits its grace again (see `terminal_dialog`).
    provider_attention_cleared_at: Option<Instant>,
    // A CLI without a status report has kept its controls on screen since then.
    drawn_dialog: Option<terminal_dialog::DrawnDialog>,
    agent_runtime_changed_at: Option<Instant>,
    agent_progress: agent_progress::ProgressTracker,
    program_status: program_status::ProgramStatus,
    synchronized_update: synchronized_update::SynchronizedUpdate,
    /// When the Host last read output of the program.
    last_output_at: Option<Instant>,
    // A compaction keeps the underlying turn and prevents idle stops.
    compaction: Option<agent_runtime::Compaction>,
    working_deadline: Option<WorkingDeadline>,
    pending_turn_completion: Option<PendingTurnCompletion>,
    accepted_turn_completions: causal_reports::RecentTurns,
    report_causality: Option<crate::local_protocol::AgentStateReportCausality>,
    /// What the latest reports, in order or overtaken, said of the provider's
    /// own turn; see `own_turn_reported_since`.
    own_turn_reports: causal_reports::OwnTurnReports,
    /// See `submitted_over_completed_turn`.
    submitted_over_turn: Option<causal_reports::SubmittedOverTurn>,
    /// A prompt was submitted and no turn began since that would run it. A
    /// turn's end acknowledges a submit for prompt admission, but does not
    /// show that the provider read it; see `proves_only_scheduled_work`.
    prompt_unread: bool,
    /// A prompt was submitted into the running turn while the program said
    /// `working`, so the turn's end waits for the one that runs it
    /// (`queued_turn`).
    prompts_queued: bool,
    /// Tracks whether the active and most recently completed turns were
    /// submitted solely by the person at an interactive terminal (#3242).
    turn_origin: turn_origin::TurnOrigin,
    /// The turns a report began; see `completes_unannounced_turn`.
    begun_turns: causal_reports::RecentTurns,
    provider_conversation_identity: Option<ProviderConversationIdentityProjection>,
    /// Highest causal source sequence accepted for a conversation identity
    /// report, including idle announcements (`causal_identity_matches`) that
    /// leave `report_causality` untouched.
    conversation_identity_sequence: Option<u64>,
    /// The agent may be in another conversation than the one the launch named,
    /// so the launch's word no longer counts (`rests_before_its_first_report`).
    /// The provider named another one, in a report that is refused as a whole
    /// but for this; or something was submitted at the prompt, by the person or
    /// a sender, where a command opens another one that a provider may not
    /// report before its first turn there. A message begins the turn that
    /// brings the provider's report, so it needs the launch's word only once.
    launch_conversation_in_doubt: bool,
    process_load: Option<ProcessLoadObservation>,
    recovered_presentation: Option<RecoveredPresentation>,
    recovered_history_boundary: Option<RecoveredHistoryBoundary>,
    // Input delivery and provider activity are independent. A submitted input
    // awaits a provider observation (the person's answer to a dialog the
    // program reported open, also the program's rest); an unsubmitted draft
    // must survive it.
    pending_controller_input: PendingControllerInput,
    // How the program stood when the submit above arrived: an Enter after
    // which it still rests and shows its empty prompt started no turn, and a
    // fresh brief's Enter that came before it rested may never have been
    // read. See `turnless_submit` and `brief_submit`.
    submit_note: Option<turnless_submit::SubmitNote>,
    // The last message a sender submitted, while its Enter may have left it on
    // the line. See `left_message`.
    sent_message: Option<left_message::SentMessage>,
    // Outlives the sender hold. A stalled program may still read this paste.
    unseen_paste: Option<left_message::UnseenPaste>,
    person_enter: Option<person_enter::PersonEnter>,
    // The Host's estimate of the draft-capable controller input accepted
    // after the last accepted submit. Unlike `pending_controller_input`, this
    // fact does not wait for provider acknowledgement and is cleared by any
    // submit, so a draft-guarded write can tell a person's unsubmitted text
    // from a turn that is merely awaiting its provider report.
    unsubmitted_controller_draft: ControllerDraft,
    // Changes with every change to the draft above, so a person's decision
    // about the draft they saw (`held_prompts.draft`) lands on that draft
    // or nowhere. Unique within the Host process (`next_draft_revision`);
    // the record's terminal epoch fences other Hosts. See
    // `draft_resolution_admitted`.
    draft_revision: u64,
    // A key the Host does not follow reached the line since its last counted
    // edit: Escape, Ctrl+C or another key that inserts nothing, which some
    // line editors act on (a vim-mode motion, a clear). Dure then neither
    // shows nor resolves the draft until the person edits it again.
    draft_unfollowed_key: bool,
    // Where the draft's line started on the screen, and what the screen
    // shows of it once the program drew the last key: the draft a person
    // may decide about when the Host could not count it (see
    // `line_reading`).
    line_view: line_reading::LineView,
    // Agent prompts that unsent input refused. Presentation-only: it never
    // admits or refuses anything itself, and the draft above releases it.
    // Once due it raises a person-wait (see `held_prompts`).
    held_agent_prompts: HeldAgentPrompts,
    // A fresh prompt is one-shot within a terminal epoch. The first actual
    // non-empty PTY prefix consumes it through the common controller-input
    // fold; read-only preparation never changes this fact.
    fresh_agent_prompt_consumed: bool,
    /// How far the provider's start has progressed in this terminal epoch.
    provider_start: ProviderStart,
    /// The launch packet can name the provider even when its launcher
    /// isn't recognized as an agent and no startup hook was installed.
    launch_provider: Option<AgentProvider>,
    /// A SessionStart can confirm the launch identity before Gemini loads
    /// the resumed chat. Preserve the launch fact across that confirmation.
    gemini_resume: Option<line_reading::GeminiResume>,
    /// The provider reported a turn in this terminal epoch, or a key reached
    /// the terminal that may have answered a question it asks as it starts
    /// (`start_question_takes`): a submit, Escape, Ctrl+C or another key that
    /// inserts nothing, or an answer a dialog took.
    past_start_question: bool,
    /// Input reached the PTY during startup. A provider that reports its
    /// turns settles this when its start finishes. One only its process
    /// shows may have taken the input as its first turn unseen
    /// (`AgentPromptTarget::started_by_report`).
    input_before_provider_start: bool,
    /// A fresh brief its sender left with the Host, by its text; see
    /// `held_brief`.
    held_fresh_prompt: Option<held_brief::HeldBrief>,
    /// What became of the last brief left with the Host in this epoch; see
    /// `held_brief`.
    left_brief: Option<held_brief::LeftBrief>,
    /// Writes of a fresh brief that wait for the agent's start or are being
    /// written; see `held_brief`.
    awaited_fresh_prompts: usize,
    // A bare Escape reached a provider-reported working turn. Host-owned and
    // not on the wire: it widens agent prompt admission while the projection
    // stays `working`, and every later typed runtime observation, applied
    // provider report or accepted submit clears it. See
    // `record_controller_interrupt_request`.
    interrupt_requested: bool,
    // The key input that reached the PTY after the current attention was
    // raised: a person may already have answered it in the terminal. Host-owned
    // and not on the wire: a new attention identity clears it. See
    // `attention_response_admitted`.
    keys_since_raised: KeysSinceRaised,
    // The attention those keys count for: the provider's own, also while a
    // wait the Host raised stands over it (`person_wait`).
    keys_counted_for: Option<String>,
    // The provider limit the running turn began at, while the provider may have
    // dropped its prompt there. Host-owned and not on the wire. See
    // `dropped_prompt`.
    limit_behind_prompt: Option<dropped_prompt::LimitBehindPrompt>,
    // Since when the program rests beside a turn the provider reports working.
    // Host-owned and not on the wire. See `unreported_end`.
    rest_beside_turn: Option<program_status::ShownSince>,
    // Since when the raised approval's dialog takes an answer from outside
    // the terminal, for the attention it is raised as. Host-owned and not on
    // the wire. See `attention_response_waits`.
    answerable_since: Option<AnswerableSince>,
    // The rule the raised approval's dialog showed for "Always allow", for
    // the attention it is raised as. Host-owned; surfaces see it on the
    // approval's request. See `answerable_always`.
    always_rule: Option<AlwaysRule>,
    // The question or approval prompt the provider last reported: waiting for
    // the program to show it, open, left once its dialog closed, or closed.
    // Host-owned and not on the wire: it follows the attention episode like
    // the projected startup gate, except that a completed turn closes it.
    // The projection keeps that episode's attention through the completion
    // unless it may be answered (`attention_may_be_answered`), but the turn
    // could only end once its prompt was answered or dismissed.
    // See `provider_prompt`.
    provider_prompt: ProviderPrompt,
    // The hook that waits for the answers to that question.
    question_answering: QuestionAnswering,
    // The provider's last reported turn end left background work, running
    // or scheduled (`work_left_by_turn`). Host-owned and not on the wire.
    // Unlike the projected `background_work` it outlives the turns after
    // that end until one of them reports its own: a turn the person
    // interrupts reports none, and the work stands (`at_rest`).
    turn_left_work: bool,
    // The last turn ended without the provider's report, so work may still
    // run that nothing names. Host-owned and not on the wire: the next turn
    // the provider reports completed says what is left. See `unreported_end`.
    may_have_left_work: bool,
    // The confirmation the provider shows once it signed in, which its
    // program status does not report as a dialog. Host-owned and not on the
    // wire: while it holds the keys (`terminal_dialog_open`), the published
    // projection raises it as a terminal dialog unless a provider attention
    // stands. See `SignInConfirmation`.
    sign_in_confirmation: SignInConfirmation,
    // A full-screen startup dialog drawn without OSC 7501 `blocked` (such as
    // Codex's model migration menu). Host-owned and not on the wire. See
    // `StartupDialogState`.
    startup_dialog: StartupDialogState,
    // Latched once this agent run is past startup (OSC 7501 non-blocked,
    // completed turn, or a provider-reported working turn) so late output
    // neither scans the screen nor false-positives on quoted text.
    past_startup_dialog: bool,
    // Set by `stop_reading_output` once PTY output is no longer applied, so
    // later metadata polls never rescan a frozen screen.
    output_stopped: bool,
    // When a person's key last reached the PTY while the usage-limit menu was
    // open, and when a guarded dismiss Escape last reached the PTY. Host-owned
    // and not on the wire. See `terminal_dialog::dismiss_limit_menu_admitted_at`.
    last_limit_menu_key_at: Option<Instant>,
    last_limit_menu_dismiss_at: Option<Instant>,
    // The start the runtime expects its provider to report. Host-owned and
    // not on the wire: once due, the published projection raises it as the
    // person's wait. See `start_hold`.
    start_hold: StartHold,
    limits: TerminalReplayLimits,
}

struct RecoveredHistoryBoundary {
    projection_cold: ColdHistoryProjectionSource,
    checkpoint_cold: Option<TerminalColdHistoryCheckpoint>,
}

pub(crate) struct PreparedTerminalResize {
    rows: u16,
    columns: u16,
    terminal_state_revision: u64,
    changed: bool,
}

pub(crate) struct TerminalColdHistoryAdoption(DurableColdHistoryAdoption);

impl TerminalColdHistoryAdoption {
    pub(crate) fn checkpoint(&self) -> &TerminalColdHistoryCheckpoint {
        self.0.checkpoint()
    }
}

enum ColdHistoryPersistence {
    InMemory,
    Durable {
        journal: DurableColdHistoryJournal,
        selected: Option<TerminalColdHistoryCheckpoint>,
    },
}

impl TerminalReplay {
    pub(crate) fn adopt_durable_checkpoint(
        discovery_root: &std::path::Path,
        checkpoint: &TerminalCheckpoint,
        target_store_id: &str,
        limits: &TerminalReplayLimits,
    ) -> Result<Option<TerminalColdHistoryAdoption>, TerminalReplayError> {
        validate_fence(&checkpoint.fence)?;
        validate_limits(limits)?;
        if let Some(source) = &checkpoint.cold_history {
            source.validate()?;
        }
        let Some(source) = retained_cold_history(checkpoint, limits.max_history_logical_lines)
        else {
            return Ok(None);
        };
        adopt_durable_history(
            discovery_root,
            source,
            target_store_id,
            ColdHistoryLimits {
                maximum_logical_lines: limits.max_history_logical_lines,
                maximum_bytes: limits.max_cold_history_bytes,
                maximum_offer_bytes: limits.max_history_transfer_offer_bytes,
            },
        )
        .map(TerminalColdHistoryAdoption)
        .map(Some)
    }

    pub fn prevalidate_durable_checkpoint(
        discovery_root: &std::path::Path,
        checkpoint: &TerminalCheckpoint,
        limits: &TerminalReplayLimits,
    ) -> Result<(), TerminalReplayError> {
        validate_fence(&checkpoint.fence)?;
        validate_limits(limits)?;
        validate_dimensions(checkpoint.rows, checkpoint.columns, limits)?;
        // Prove the engine-native hot state before touching the source
        // lifecycle. This restoration is isolated and never becomes a second
        // terminal authority.
        let _hot = restore_terminal_core(
            checkpoint,
            &checkpoint.fence.terminal_epoch,
            limits.max_history_logical_lines,
        )?;
        if let Some(selected) = &checkpoint.cold_history {
            selected.validate()?;
        }
        if let Some(selected) = retained_cold_history(checkpoint, limits.max_history_logical_lines)
        {
            let storage = ColdHistoryStorage::inspect(
                discovery_root.to_path_buf(),
                &selected.history_namespace,
                &selected.store_id,
            )
            .map_err(|_| TerminalReplayError::ColdHistoryJournalUnavailable)?;
            let journal = DurableColdHistoryJournal::new(storage);
            let cold_limits = ColdHistoryLimits {
                maximum_logical_lines: limits.max_history_logical_lines,
                maximum_bytes: limits.max_cold_history_bytes,
                maximum_offer_bytes: limits.max_history_transfer_offer_bytes,
            };
            let _cold = ColdHistoryStore::open_durable(
                ColdHistoryIdentity::new(&selected.history_namespace, &selected.store_id),
                &checkpoint.fence.terminal_epoch,
                cold_limits,
                journal,
                Some(selected),
            )?;
        }
        Ok(())
    }

    pub fn new(
        fence: SessionFence,
        rows: u16,
        columns: u16,
        limits: TerminalReplayLimits,
    ) -> Result<Self, TerminalReplayError> {
        Self::new_with_default_colors(
            fence,
            rows,
            columns,
            limits,
            TerminalDefaultColors::default(),
        )
    }

    /// Accepts legacy creation hints for wire compatibility without injecting
    /// presentation colors into the terminal core.
    pub fn new_with_default_colors(
        fence: SessionFence,
        rows: u16,
        columns: u16,
        limits: TerminalReplayLimits,
        terminal_default_colors: TerminalDefaultColors,
    ) -> Result<Self, TerminalReplayError> {
        terminal_default_colors
            .validate()
            .map_err(|_| TerminalReplayError::InvalidTerminalDefaultColors)?;
        Self::new_with_persistence(
            fence,
            rows,
            columns,
            limits,
            ColdHistoryPersistence::InMemory,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_cold_history_storage(
        fence: SessionFence,
        rows: u16,
        columns: u16,
        limits: TerminalReplayLimits,
        storage: ColdHistoryStorage,
        recovered: Option<&TerminalCheckpoint>,
    ) -> Result<Self, TerminalReplayError> {
        Self::new_with_cold_history_storage_and_default_colors(
            fence,
            rows,
            columns,
            limits,
            storage,
            recovered,
            TerminalDefaultColors::default(),
        )
    }

    pub(crate) fn new_with_cold_history_storage_and_default_colors(
        fence: SessionFence,
        rows: u16,
        columns: u16,
        limits: TerminalReplayLimits,
        storage: ColdHistoryStorage,
        recovered: Option<&TerminalCheckpoint>,
        terminal_default_colors: TerminalDefaultColors,
    ) -> Result<Self, TerminalReplayError> {
        terminal_default_colors
            .validate()
            .map_err(|_| TerminalReplayError::InvalidTerminalDefaultColors)?;
        if let Some(selected) = recovered.and_then(|checkpoint| checkpoint.cold_history.as_ref()) {
            selected.validate()?;
        }
        let selected = recovered.and_then(|checkpoint| {
            retained_cold_history(checkpoint, limits.max_history_logical_lines).cloned()
        });
        let (history_namespace, store_id) = selected.as_ref().map_or_else(
            || (fence.terminal_epoch.as_str(), "cold-v1"),
            |checkpoint| {
                (
                    checkpoint.history_namespace.as_str(),
                    checkpoint.store_id.as_str(),
                )
            },
        );
        let storage = storage
            .bind(history_namespace, store_id)
            .map_err(|_| TerminalReplayError::ColdHistoryJournalUnavailable)?;
        Self::new_with_persistence(
            fence,
            rows,
            columns,
            limits,
            ColdHistoryPersistence::Durable {
                journal: DurableColdHistoryJournal::new(storage),
                selected,
            },
        )
    }

    fn new_with_persistence(
        fence: SessionFence,
        rows: u16,
        columns: u16,
        limits: TerminalReplayLimits,
        persistence: ColdHistoryPersistence,
    ) -> Result<Self, TerminalReplayError> {
        validate_fence(&fence)?;
        validate_limits(&limits)?;
        validate_dimensions(rows, columns, &limits)?;
        let terminal = create_terminal_core(
            rows,
            columns,
            &fence.terminal_epoch,
            limits.max_history_logical_lines,
        )?;
        let viewport_source_owner = NEXT_VIEWPORT_SOURCE_OWNER
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                current.checked_add(1)
            })
            .map_err(|_| TerminalReplayError::TerminalStateRevisionExhausted)?;
        let selected = match &persistence {
            ColdHistoryPersistence::InMemory => None,
            ColdHistoryPersistence::Durable { selected, .. } => selected.as_ref(),
        };
        let identity = selected.map_or_else(
            || ColdHistoryIdentity::new(&fence.terminal_epoch, "cold-v1"),
            |checkpoint| {
                ColdHistoryIdentity::new(&checkpoint.history_namespace, &checkpoint.store_id)
            },
        );
        let cold_limits = ColdHistoryLimits {
            maximum_logical_lines: limits.max_history_logical_lines,
            maximum_bytes: limits.max_cold_history_bytes,
            maximum_offer_bytes: limits.max_history_transfer_offer_bytes,
        };
        let cold_store = match persistence {
            ColdHistoryPersistence::InMemory => ColdHistoryStore::open(
                identity,
                &fence.terminal_epoch,
                cold_limits,
                InMemoryColdHistoryJournal::default(),
            )?,
            ColdHistoryPersistence::Durable { journal, selected } => {
                ColdHistoryStore::open_durable(
                    identity,
                    &fence.terminal_epoch,
                    cold_limits,
                    journal,
                    selected.as_ref(),
                )?
            }
        };
        let history_transfer =
            TerminalHistoryTransfer::new(cold_store, limits.max_pending_history_transfer_bytes)?;
        Ok(Self {
            fence,
            terminal,
            viewport_projection_cache: ViewportProjectionCache::new(),
            next_view_projection_id: 1,
            viewport_source_owner,
            history_transfer,
            terminal_state_revision: 1,
            terminal_event_id: 0,
            command_bridge_markers: command_bridge_markers::CommandBridgeMarkers::default(),
            output_seq: 0,
            retained: DeltaRetention::new(limits.max_retained_records, limits.max_retained_bytes),
            pending_output_geometry: None,
            working_directory: None,
            execution_location: None,
            agent_identity: None,
            launch_requires_editor: false,
            agent_runtime_state: None,
            published_agent_runtime_state: None,
            provider_attention_cleared_at: None,
            drawn_dialog: None,
            agent_runtime_changed_at: None,
            agent_progress: Default::default(),
            program_status: Default::default(),
            synchronized_update: Default::default(),
            last_output_at: None,
            compaction: None,
            working_deadline: None,
            pending_turn_completion: None,
            accepted_turn_completions: Default::default(),
            report_causality: None,
            own_turn_reports: Default::default(),
            submitted_over_turn: None,
            prompt_unread: false,
            prompts_queued: false,
            turn_origin: Default::default(),
            begun_turns: Default::default(),
            provider_conversation_identity: None,
            conversation_identity_sequence: None,
            launch_conversation_in_doubt: false,
            process_load: None,
            recovered_presentation: None,
            recovered_history_boundary: None,
            pending_controller_input: PendingControllerInput::None,
            submit_note: None,
            sent_message: None,
            unseen_paste: None,
            person_enter: None,
            unsubmitted_controller_draft: ControllerDraft::Empty,
            draft_revision: 0,
            draft_unfollowed_key: false,
            line_view: line_reading::LineView::default(),
            held_agent_prompts: HeldAgentPrompts::default(),
            fresh_agent_prompt_consumed: false,
            provider_start: ProviderStart::Unreported,
            launch_provider: None,
            gemini_resume: None,
            past_start_question: false,
            input_before_provider_start: false,
            held_fresh_prompt: None,
            left_brief: None,
            awaited_fresh_prompts: 0,
            interrupt_requested: false,
            keys_since_raised: KeysSinceRaised::default(),
            keys_counted_for: None,
            limit_behind_prompt: None,
            rest_beside_turn: None,
            answerable_since: None,
            always_rule: None,
            provider_prompt: ProviderPrompt::default(),
            question_answering: QuestionAnswering::default(),
            turn_left_work: false,
            may_have_left_work: false,
            sign_in_confirmation: SignInConfirmation::Closed,
            startup_dialog: StartupDialogState::Closed,
            past_startup_dialog: false,
            output_stopped: false,
            last_limit_menu_key_at: None,
            last_limit_menu_dismiss_at: None,
            start_hold: StartHold::default(),
            limits,
        })
    }

    #[must_use]
    pub fn fence(&self) -> &SessionFence {
        &self.fence
    }

    #[must_use]
    pub fn current_output_seq(&self) -> u64 {
        self.output_seq
    }

    #[must_use]
    pub fn earliest_retained_output_seq(&self) -> u64 {
        self.retained.earliest_sequence(self.output_seq)
    }

    /// Monotonic Host-local terminal observation revision. Unlike output
    /// sequence, this also advances for an output-free geometry mutation.
    #[must_use]
    pub fn current_terminal_state_revision(&self) -> u64 {
        self.terminal_state_revision
    }

    /// The Host applies no more of the terminal's output: what the program
    /// last reported about itself no longer says what it shows, and nothing
    /// will correct it.
    pub fn stop_reading_output(&mut self) {
        self.output_stopped = true;
        self.program_status.clear();
        self.startup_dialog = StartupDialogState::Closed;
    }

    /// Sequences and parses one complete PTY read. Callers serialize access to
    /// this object at the PTY ownership boundary, which makes a snapshot at N
    /// and the following live delta at N+1 one indivisible ordering contract.
    pub fn ingest_output(
        &mut self,
        bytes: &[u8],
    ) -> Result<IngestedTerminalOutput, TerminalReplayError> {
        self.ingest_output_at(bytes, Instant::now())
    }

    fn ingest_output_at(
        &mut self,
        bytes: &[u8],
        received_at: Instant,
    ) -> Result<IngestedTerminalOutput, TerminalReplayError> {
        if bytes.is_empty() {
            return Err(TerminalReplayError::EmptyOutput);
        }
        if bytes.len() > self.limits.max_delta_bytes {
            return Err(TerminalReplayError::DeltaTooLarge {
                actual: bytes.len(),
                maximum: self.limits.max_delta_bytes,
            });
        }
        let mut successor_terminal = if self.recovered_history_boundary.is_some() {
            let (rows, columns) = self.terminal.size();
            let cold_history = self.history_transfer.checkpoint_receipt()?;
            Some(create_terminal_core_after_recovered_history(
                rows,
                columns,
                &self.fence.terminal_epoch,
                self.limits.max_history_logical_lines,
                cold_history.as_ref(),
            )?)
        } else {
            None
        };
        let crossed_recovered_boundary = successor_terminal.is_some();
        let mut history_degradation = if crossed_recovered_boundary {
            None
        } else {
            self.admit_history_or_degrade(bytes.len())
        };
        let output_seq = self
            .output_seq
            .checked_add(1)
            .ok_or(TerminalReplayError::SequenceExhausted)?;
        let terminal_state_revision = self
            .terminal_state_revision
            .checked_add(1)
            .ok_or(TerminalReplayError::TerminalStateRevisionExhausted)?;
        let core_write = match successor_terminal.as_mut() {
            Some(terminal) => terminal.process(bytes)?,
            None => self.terminal.process(bytes)?,
        };
        if let Some(terminal) = successor_terminal {
            self.terminal = terminal;
            self.recovered_history_boundary = None;
        }
        if history_degradation.is_none() {
            history_degradation = self.drain_history_transfers_after_mutation();
        }
        let presentation_changed = core_write.projection_changed || crossed_recovered_boundary;
        let mut terminal_events = core_write
            .events
            .into_iter()
            .filter_map(|event| match event {
                TerminalCoreEvent::ClipboardWrite(content)
                    if std::str::from_utf8(&content).is_ok() =>
                {
                    Some(terminal_event::Event::ClipboardWriteRequest(
                        ClipboardWriteRequestEvent {
                            format: ClipboardFormat::Utf8Text as i32,
                            content,
                        },
                    ))
                }
                TerminalCoreEvent::ClipboardWrite(_) => None,
            })
            .collect::<Vec<_>>();
        let (markers, marker_overflow) = self.command_bridge_markers.ingest(bytes);
        terminal_events.extend(markers.into_iter().enumerate().map(|(index, label)| {
            terminal_event::Event::ExecutionMarker(terminal_state_protocol::ExecutionMarkerEvent {
                marker_id: format!("command-bridge-{output_seq}-{index}"),
                kind: terminal_state_protocol::MarkerKind::Command as i32,
                label,
            })
        }));
        let program_status = self.program_status.ingest(bytes, received_at);
        let sync_was_open = self.synchronized_update.is_open();
        self.synchronized_update.ingest(bytes);
        self.last_output_at = Some(received_at);
        let state_changed = presentation_changed || !terminal_events.is_empty();
        if state_changed {
            self.terminal_state_revision = terminal_state_revision;
        }
        let delta = OutputDelta {
            terminal_epoch: self.fence.terminal_epoch.clone(),
            output_seq,
            bytes: bytes.to_vec(),
            rows: self.pending_output_geometry.map(|geometry| geometry.0),
            columns: self.pending_output_geometry.map(|geometry| geometry.1),
            working_directory: None,
            execution_location: self.execution_location.clone(),
            agent_identity: None,
        };
        self.pending_output_geometry = None;
        self.output_seq = output_seq;
        self.retained.push(delta.clone());
        if presentation_changed {
            self.line_view.program_drew();
        }
        let dialog_changed = self.follow_drawn_dialog(received_at);
        let startup_dialog_changed =
            self.follow_startup_dialog(presentation_changed || sync_was_open);
        if startup_dialog_changed && !self.startup_dialog_open() {
            self.held_brief_start_moved(received_at);
        }
        self.read_sent_message_line(received_at);
        self.follow_startup_editor(received_at);
        let line_changed = self.read_person_line(received_at);
        self.follow_answerable_dialog(received_at, false);
        let agent_runtime_state = if program_status.records_changed {
            self.program_status_changed(program_status.dialog_closed, received_at)?
        } else if dialog_changed
            || startup_dialog_changed
            || line_changed
            || self.offered_dialog_appears(received_at)
            || self.limit_menu_changed()
        {
            self.republish_presentation(received_at)?
        } else {
            None
        };
        let terminal_records = terminal_events
            .into_iter()
            .map(|event| {
                self.terminal_event_id = self
                    .terminal_event_id
                    .checked_add(1)
                    .ok_or(TerminalReplayError::TerminalEventSequenceExhausted)?;
                Ok(TerminalStateRecord {
                    schema_minor: u32::from(terminal_state_protocol::PROTOCOL_MINOR),
                    terminal_epoch: self.fence.terminal_epoch.clone(),
                    through_output_seq: output_seq,
                    state_revision: self.terminal_state_revision,
                    body: Some(terminal_state_record::Body::Event(TerminalEvent {
                        event_id: self.terminal_event_id,
                        event: Some(event),
                    })),
                })
            })
            .collect::<Result<Vec<_>, TerminalReplayError>>()?;
        // The engine's replies for this whole read follow the support reply.
        // A program sends its device-attributes query after the probe, so the
        // probe is answered first even when both arrive in one read.
        let mut pty_replies = program_status.probe_reply;
        pty_replies.extend_from_slice(&core_write.pty_replies);
        Ok(IngestedTerminalOutput {
            delta,
            pty_replies,
            pty_reply_overflow: core_write.pty_reply_overflow,
            terminal_records,
            terminal_event_overflow: core_write.event_overflow || marker_overflow,
            projection_changed: presentation_changed,
            presentation_degradation: core_write.presentation_degradation,
            history_degradation,
            agent_runtime_state,
            program_records_changed: program_status.records_changed || startup_dialog_changed,
        })
    }

    fn admit_history_or_degrade(&mut self, incoming_bytes: usize) -> Option<TerminalReplayError> {
        match self
            .history_transfer
            .ensure_history_capacity(self.terminal.history_transfer_source(), incoming_bytes)
        {
            Ok(()) => None,
            Err(error) => {
                self.history_transfer
                    .abandon(self.terminal.history_transfer_source());
                Some(error)
            }
        }
    }

    pub(crate) fn reconcile_terminal_history(&mut self) -> Result<bool, TerminalReplayError> {
        if self.recovered_history_boundary.is_some() {
            return Ok(true);
        }
        self.history_transfer
            .reconcile_pending(self.terminal.history_transfer_source())
    }

    fn drain_history_transfers_after_mutation(&mut self) -> Option<TerminalReplayError> {
        for _ in 0..64 {
            match self
                .history_transfer
                .drive_after_mutation(self.terminal.history_transfer_source())
            {
                terminal_history_transfer::HistoryTransferProgress::Committed(_) => continue,
                terminal_history_transfer::HistoryTransferProgress::Idle
                | terminal_history_transfer::HistoryTransferProgress::Backpressured { .. } => {
                    return None;
                }
                terminal_history_transfer::HistoryTransferProgress::Degraded(error) => {
                    self.history_transfer
                        .abandon(self.terminal.history_transfer_source());
                    return Some(error);
                }
            }
        }
        None
    }

    pub fn observe_working_directory(
        &mut self,
        observation: WorkingDirectoryObservation,
    ) -> Result<bool, TerminalReplayError> {
        self.validate_working_directory(&observation.path)?;
        Ok(self
            .apply_working_directory(observation, self.output_seq)?
            .is_some())
    }

    pub fn observe_execution_location(
        &mut self,
        observation: ExecutionLocationObservation,
    ) -> Result<bool, TerminalReplayError> {
        self.validate_execution_location(&observation.location)?;
        let projection = ExecutionLocationProjection {
            terminal_epoch: self.fence.terminal_epoch.clone(),
            observed_through_output_seq: self.output_seq,
            location: observation.location,
            source: ExecutionLocationSource::ProcessInspection,
        };
        // Semantic change only — the observation fence (observed_through_output_seq)
        // advances with every output delta, so a whole-projection compare flags a
        // streaming session as "changed" on every 750ms identity poll and the
        // runtime identity loop then broadcasts a full screen snapshot per poll
        // (up to ~700KiB, full clear+rewrite in every subscriber). Mirror the
        // working-directory/agent-identity discipline: compare what the location
        // MEANS, keep the fence as bookkeeping.
        let changed = self.execution_location.as_ref().is_none_or(|current| {
            current.location != projection.location || current.source != projection.source
        });
        self.execution_location = Some(projection);
        Ok(changed)
    }

    /// Keeps the latest load reading. Load is pulled with snapshots, never
    /// broadcast, so a reading changing every window costs no subscriber
    /// traffic.
    pub fn observe_process_load(&mut self, observation: ProcessLoadObservation) {
        self.process_load = Some(observation);
    }

    pub fn observe_agent_identity(
        &mut self,
        observation: AgentIdentityObservation,
    ) -> Result<bool, TerminalReplayError> {
        let projection = AgentIdentityProjection {
            terminal_epoch: self.fence.terminal_epoch.clone(),
            observed_through_output_seq: self.output_seq,
            agent: observation.agent,
            source: observation.source,
        };
        let changed = self.agent_identity.as_ref().is_none_or(|current| {
            current.agent != projection.agent || current.source != projection.source
        });
        if let Some(current_until) = observation
            .current_until
            .filter(|_| projection.agent.is_none())
        {
            self.program_status.seen_without_agent(current_until);
        }
        if self.current_agent_provider() != observation.agent {
            self.drawn_dialog = None;
            self.line_view.startup = Default::default();
        }
        self.launch_requires_editor = observation.requires_editor;
        self.agent_identity = Some(projection);
        self.follow_startup_dialog(true);
        Ok(changed)
    }

    /// The terminal's provider is the agent itself: its first and only
    /// program, so every program status reported here is that agent's.
    pub fn observe_direct_agent_launch(&mut self) {
        self.program_status.direct_launch();
    }

    /// The managed terminal starts this provider through a shell. Its first
    /// program status can precede the first sighting of that provider.
    pub(crate) fn observe_managed_shell_launch(&mut self, provider: AgentProvider) {
        self.program_status.managed_shell(provider);
    }

    #[must_use]
    pub fn current_agent_provider(&self) -> Option<AgentProvider> {
        self.agent_identity
            .as_ref()
            .and_then(|identity| identity.agent)
    }

    #[must_use]
    pub fn has_agent_runtime_state(&self) -> bool {
        self.agent_runtime_state.is_some()
    }

    /// The published projection, as every observer receives it.
    #[must_use]
    pub fn agent_runtime_state(&self) -> Option<&AgentRuntimeStateProjection> {
        self.published_agent_runtime_state.as_ref()
    }

    pub fn observe_provider_conversation_identity(
        &mut self,
        observation: ProviderConversationIdentityObservation,
    ) -> Result<Option<ProviderConversationIdentityProjection>, TerminalReplayError> {
        if !valid_opaque_identity(&observation.provider_id)
            || !valid_opaque_identity(&observation.conversation_id)
            || observation
                .previous_conversation_id
                .as_ref()
                .is_some_and(|previous| {
                    !valid_opaque_identity(previous)
                        || previous == &observation.conversation_id
                        || observation.source != ProviderConversationIdentitySource::ProviderEvent
                })
        {
            return Err(TerminalReplayError::InvalidProviderConversationIdentity);
        }
        if let Some(current) = self.provider_conversation_identity.as_ref() {
            if current.provider_id == observation.provider_id
                && current.conversation_id == observation.conversation_id
            {
                if current.source == ProviderConversationIdentitySource::LaunchRequest
                    && observation.source == ProviderConversationIdentitySource::ProviderEvent
                {
                    let projection = ProviderConversationIdentityProjection {
                        fence: self.fence.clone(),
                        revision: current
                            .revision
                            .checked_add(1)
                            .ok_or(TerminalReplayError::StateRevisionExhausted)?,
                        observed_through_output_seq: self.output_seq,
                        provider_id: observation.provider_id,
                        conversation_id: observation.conversation_id,
                        source: ProviderConversationIdentitySource::ProviderEvent,
                    };
                    self.provider_conversation_identity = Some(projection.clone());
                    return Ok(Some(projection));
                }
                return Ok(None);
            }
            if current.provider_id != observation.provider_id
                || observation.previous_conversation_id.as_deref()
                    != Some(current.conversation_id.as_str())
            {
                self.launch_conversation_in_doubt |= current.provider_id == observation.provider_id
                    && observation.source == ProviderConversationIdentitySource::ProviderEvent;
                return Err(TerminalReplayError::ProviderConversationIdentityConflict);
            }
        } else if observation.previous_conversation_id.is_some() {
            return Err(TerminalReplayError::ProviderConversationIdentityConflict);
        }
        let projection = ProviderConversationIdentityProjection {
            fence: self.fence.clone(),
            revision: self
                .provider_conversation_identity
                .as_ref()
                .map_or(Ok(1), |current| {
                    current
                        .revision
                        .checked_add(1)
                        .ok_or(TerminalReplayError::StateRevisionExhausted)
                })?,
            observed_through_output_seq: self.output_seq,
            provider_id: observation.provider_id,
            conversation_id: observation.conversation_id,
            source: observation.source,
        };
        if self.provider_conversation_identity.is_some() {
            // Even a confirmed change of conversation cannot transfer the
            // launch brief to the new one.
            self.launch_conversation_in_doubt |= self.is_gemini();
            self.finish_compaction();
        }
        if projection.source == ProviderConversationIdentitySource::LaunchRequest
            && projection.provider_id == AgentProvider::Gemini.as_str()
        {
            self.gemini_resume = Some(line_reading::GeminiResume::default());
        }
        self.provider_conversation_identity = Some(projection.clone());
        self.follow_startup_dialog(true);
        Ok(Some(projection))
    }

    #[must_use]
    pub fn provider_conversation_identity(
        &self,
    ) -> Option<&ProviderConversationIdentityProjection> {
        self.provider_conversation_identity.as_ref()
    }

    #[must_use]
    pub fn screen_contents(&self) -> String {
        self.terminal.screen_contents()
    }

    pub fn encode_structured_input(
        &mut self,
        intent: &terminal_state_protocol::InputIntent,
    ) -> Result<Vec<u8>, TerminalReplayError> {
        if let Some(terminal_state_protocol::input_intent::Intent::DraftResolution(resolution)) =
            &intent.intent
        {
            return self.encode_draft_resolution(resolution);
        }
        self.terminal.encode_input(intent)
    }

    fn terminal_prompt_facts(&self) -> TerminalPromptFacts {
        TerminalPromptFacts {
            interrupt_requested: self.interrupt_requested,
            program_working: self.program_state() == Some(ProgramStatusState::Working),
            dialog_open: self.dialog_holds_keys() || self.start_held() || self.editor_holds_input(),
            attention_input_since_raised: self.keys_since_raised.any(),
            now_unix_ms: unix_ms_now(),
        }
    }

    /// Whether this prompt is a message from another agent that waits out
    /// the provider's limit now; see `held_at_provider_limit`. Its sender is
    /// told so instead of that the runtime changed. Input of the person's
    /// that stands at the prompt is named first, as it is without a limit,
    /// so the prompts a draft holds stay counted against that draft.
    #[must_use]
    pub fn holds_agent_prompt(&self, target: &AgentPromptTarget) -> bool {
        !self.person_input_holds_prompt()
            && self.agent_runtime_state.as_ref().is_some_and(|runtime| {
                held_at_provider_limit(target, runtime, self.terminal_prompt_facts())
            })
    }

    /// Reads the observed projection, not the published one: a dialog the
    /// program reports open already decides admission through its `blocked`
    /// record (a fresh brief waits, a prompt to a running conversation
    /// refuses), and the wait raised over it must not turn that wait into a
    /// refusal. Both carry the same revision.
    #[must_use]
    pub fn agent_prompt_admission(&self, target: &AgentPromptTarget) -> AgentPromptAdmission {
        self.agent_prompt_admission_at(target, Instant::now())
    }

    fn working_prompt(&self) -> bool {
        self.program_state() == Some(ProgramStatusState::Working)
            && self.agent_runtime_state.as_ref().is_some_and(|runtime| {
                runtime.activity == AgentRuntimeActivity::Working
                    && runtime.attention == AgentRuntimeAttention::None
                    && !runtime.background_work
            })
    }

    fn agent_prompt_admission_at(
        &self,
        target: &AgentPromptTarget,
        now: Instant,
    ) -> AgentPromptAdmission {
        if self.fresh_prompt_spent(target) {
            return AgentPromptAdmission::Refused;
        }
        // Only another targeted prompt may join an admitted queue. An
        // ordinary Enter, a draft (even after a queued prompt), or a
        // program no longer working retains the ordinary hold. The exact
        // provider, conversation and dialog checks below always apply.
        let joins_queue = target.accepts_input_while_working()
            && self.pending_controller_input
                == PendingControllerInput::Submitted(SubmittedInput::QueuedPrompt)
            && !self.person_enter_holds_keys()
            && !self.message_left_on_line()
            && self.working_prompt();
        if self.person_input_holds_prompt() && !joins_queue {
            // While the program reports a dialog, the person's keys answer it,
            // and its rest settles a bare Enter that did; keys at a startup
            // gate answer the gate, keys at a first-run question answer it,
            // and keys before the provider's start report what it shows
            // before its prompt, which that report settles. A fresh brief
            // waits through each instead of giving up its one attempt. A
            // prompt to the conversation waits through the person's own
            // Enter while something other than the person may end its wait
            // and nothing else would refuse it: its sender says how long it
            // may (`own_enter_wait_ms`), and one that may not is refused, as
            // anything else refuses it.
            let waits = if target.is_fresh() {
                self.dialog_holds_keys()
                    || self.start_held()
                    || self.agent_startup_gate().is_some()
                    || (self.provider_start != ProviderStart::Ready && target.started_by_report())
            } else {
                self.only_their_enter_holds_prompt(target.accepts_input_while_working(), now)
                    && self.admission_past_the_person(target) == AgentPromptAdmission::Eligible
            };
            return if waits {
                AgentPromptAdmission::Pending
            } else {
                AgentPromptAdmission::Refused
            };
        }
        let admission = self.admission_past_the_person(target);
        // A hook can report the conversation while a trust dialog still
        // owns the keys. Even then, recheck the editor at the write.
        if admission == AgentPromptAdmission::Eligible
            && self.launch_requires_editor
            && matches!(target, AgentPromptTarget::ProcessObservedFreshAgent { .. })
            && (matches!(
                self.program_state(),
                Some(ProgramStatusState::Working | ProgramStatusState::Blocked)
            ) || self
                .current_agent_provider()
                .is_none_or(|agent| !self.shows_startup_editor(agent)))
        {
            return AgentPromptAdmission::Pending;
        }
        // A held or in-flight fresh brief owns the terminal reservation before
        // any other agent prompt, so an inbox wake that becomes eligible on
        // the same report waits for the brief instead of spending its one
        // attempt. Nor does a prompt go in before the program has taken the
        // message sent before it (`left_message`).
        if admission == AgentPromptAdmission::Eligible
            && (self.sender_editor_pending()
                || (!target.is_fresh()
                    && (self.fresh_prompt_on_its_way(now) || self.sent_message_untaken(now))))
        {
            return AgentPromptAdmission::Pending;
        }
        admission
    }

    fn is_gemini(&self) -> bool {
        self.paste_editor() == Some(left_message::PasteEditor::Gemini)
    }

    /// The admission of a prompt that no input of the person's holds back:
    /// it goes to the conversation and the provider state the Host knows.
    fn admission_past_the_person(&self, target: &AgentPromptTarget) -> AgentPromptAdmission {
        if target.started_by_report() && self.launch_conversation_in_doubt && self.is_gemini() {
            return AgentPromptAdmission::Refused;
        }
        // Gemini removes its input prompt while loading history, even
        // for a brief whose authority comes from the process alone.
        if target.is_fresh()
            && (target.started_by_report() || self.is_gemini())
            && self.startup_editor_pending()
        {
            return AgentPromptAdmission::Pending;
        }
        // A launch may seed a resumed conversation (for example after an
        // account change). It is still the first typed prompt. Never bypass
        // a provider's own identity or a change of conversation.
        if self
            .provider_conversation_identity
            .as_ref()
            .is_none_or(|identity| {
                self.launch_requires_editor
                    && !self.launch_conversation_in_doubt
                    && identity.source == ProviderConversationIdentitySource::LaunchRequest
                    && Some(identity.provider_id.as_str()) == target.expected_provider_id()
            })
        {
            if let AgentPromptTarget::ProcessObservedFreshAgent {
                expected_provider_id,
            } = target
            {
                let Some(agent) = self.current_agent_provider() else {
                    return AgentPromptAdmission::Pending;
                };
                if agent.as_str() != expected_provider_id {
                    return AgentPromptAdmission::Pending;
                }
                let Some(runtime) = self.agent_runtime_state.as_ref() else {
                    return AgentPromptAdmission::Pending;
                };
                return runtime_agent_prompt_admission(
                    target,
                    runtime,
                    AgentRuntimeStateSource::ProcessLifecycle,
                    self.terminal_prompt_facts(),
                );
            }
        }
        if target.started_by_report() {
            // With hooks disabled, a matching process and a settled editor
            // admit only the first brief. A seeded resume has the same
            // authority as a new launch until the provider speaks for itself.
            if (self.provider_conversation_identity.is_none() || self.gemini_launch_identity())
                && self.provider_start == ProviderStart::Ready
                && self.current_agent_provider() == Some(AgentProvider::Gemini)
                && let Some(runtime) = self.agent_runtime_state.as_ref()
                && (runtime.source == AgentRuntimeStateSource::ProcessLifecycle
                    || (runtime.source == AgentRuntimeStateSource::ControllerInput
                        && self.input_before_provider_start
                        && self.past_start_question))
            {
                return runtime_agent_prompt_admission(
                    target,
                    runtime,
                    runtime.source,
                    self.terminal_prompt_facts(),
                );
            }
        }
        let Some(identity) = self.provider_conversation_identity.as_ref() else {
            // A provider may persist its first conversation only after input.
            // Its fenced readiness report can admit fresh input without
            // claiming that a resumable conversation already exists.
            return match (target, self.agent_runtime_state.as_ref()) {
                (AgentPromptTarget::FreshAgent, Some(runtime)) => runtime_agent_prompt_admission(
                    target,
                    runtime,
                    AgentRuntimeStateSource::ProviderEvent,
                    self.terminal_prompt_facts(),
                ),
                _ => target.unresolved_authority(),
            };
        };
        let reported = identity.source == ProviderConversationIdentitySource::ProviderEvent;
        if !reported && !self.takes_a_prompt_before_its_first_report(target) {
            return target.unresolved_authority();
        }
        if target
            .expected_provider_id()
            .is_some_and(|expected| identity.provider_id != expected)
            || matches!(
                target,
                AgentPromptTarget::ExistingConversation {
                    expected_conversation_id,
                    ..
                } if identity.conversation_id.as_str() != expected_conversation_id.as_str()
            )
        {
            return AgentPromptAdmission::Refused;
        }
        let Some(runtime) = self.agent_runtime_state.as_ref() else {
            return target.unresolved_authority();
        };
        runtime_agent_prompt_admission(
            target,
            runtime,
            if reported {
                AgentRuntimeStateSource::ProviderEvent
            } else {
                runtime.source
            },
            self.terminal_prompt_facts(),
        )
    }

    fn gemini_launch_identity(&self) -> bool {
        self.provider_conversation_identity
            .as_ref()
            .is_some_and(|identity| {
                identity.source == ProviderConversationIdentitySource::LaunchRequest
                    && identity.provider_id == AgentProvider::Gemini.as_str()
            })
    }

    /// Whether a prompt to the conversation the launch named may go in though
    /// the provider has reported nothing since it started. Some report only
    /// with their first turn, which the prompt is to begin, so waiting for
    /// that report never ends. The program's own status then has to say that
    /// it rests at its prompt: one that says nothing may show a sign-in or a
    /// question to trust its folder. An Enter that answered such a question
    /// counts as work until its lease ends. Once the agent may be in another
    /// conversation, only the provider's report says which
    /// (`launch_conversation_in_doubt`). A resumed Cline can start without
    /// hooks. Its one process-observed brief also needs the empty editor
    /// checked above, the named process and the normal runtime admission.
    fn takes_a_prompt_before_its_first_report(&self, target: &AgentPromptTarget) -> bool {
        if target.is_fresh() {
            return target.expected_provider_id() == Some(AgentProvider::Cline.as_str())
                && !self.launch_conversation_in_doubt
                && self.current_agent_provider() == Some(AgentProvider::Cline)
                && self.agent_runtime_state.as_ref().is_some_and(|runtime| {
                    runtime.source == AgentRuntimeStateSource::ProcessLifecycle
                });
        }
        self.rests_before_its_first_report()
    }

    /// Whether the program says that it rests at its prompt while the provider
    /// has reported nothing since it started, and nothing was submitted there.
    pub(super) fn rests_before_its_first_report(&self) -> bool {
        !self.launch_conversation_in_doubt
            && matches!(
                self.program_state(),
                Some(ProgramStatusState::Idle | ProgramStatusState::Done)
            )
            && self.agent_runtime_state.as_ref().is_some_and(|runtime| {
                runtime.activity == AgentRuntimeActivity::Waiting
                    && matches!(
                        runtime.source,
                        AgentRuntimeStateSource::ProcessLifecycle
                            | AgentRuntimeStateSource::ControllerInput
                    )
            })
    }

    /// Prepares the exact provider target under the caller's serialized PTY
    /// mutation lock. This is intentionally read-only: the exact written
    /// prefix is the sole authority that consumes fresh-prompt or idle-turn
    /// state, so a proven zero-byte writer failure remains retryable.
    #[must_use]
    pub fn prepare_agent_prompt(&self, target: &AgentPromptTarget) -> Option<u64> {
        if self.agent_prompt_admission(target) != AgentPromptAdmission::Eligible {
            return None;
        }
        self.agent_runtime_state
            .as_ref()
            .map(|state| state.revision)
    }

    /// Folds one external agent state report as a `provider_event`
    /// observation, applying the provider-authority rules that cannot be
    /// expressed as a plain observation: exited epochs drop the report before
    /// any observation exists, lifecycle is never changed by a report, a
    /// question or approval stands as the program shows it where it can
    /// (`read_beside_the_program`), a `none` attention preserves the current
    /// attention episode unless the turn ended and it may be answered,
    /// background work alone never ends a limit or a sign-in, a provider
    /// that comes to rest without a turn's end runs on what the last turn's
    /// end left (`at_rest`), and `turn_completed` bypasses no-op suppression so
    /// completion counts always reach subscribers.
    pub fn apply_agent_state_report(
        &mut self,
        report: AgentStateReportObservation,
    ) -> Result<AgentStateReportFold, TerminalReplayError> {
        self.apply_agent_state_report_at(report, Instant::now())
    }

    fn apply_agent_state_report_at(
        &mut self,
        report: AgentStateReportObservation,
        now: Instant,
    ) -> Result<AgentStateReportFold, TerminalReplayError> {
        self.apply_arriving_agent_state_report(report, now, ReportArrival::Delivered)
    }

    fn apply_arriving_agent_state_report(
        &mut self,
        report: AgentStateReportObservation,
        now: Instant,
        arrival: ReportArrival,
    ) -> Result<AgentStateReportFold, TerminalReplayError> {
        let delivered = arrival == ReportArrival::Delivered;
        if !self.agent_state_report_observation_matches(report.expected_observation.as_ref()) {
            return Ok(AgentStateReportFold::NoOp);
        }
        if !self.signs_in_before_start(&report) {
            self.provider_reported_past_start();
        }
        if report.names_resumed_turn() {
            return self.follow_resumed_turn(&report, now);
        }
        if (report.attention != AgentRuntimeAttention::None
            && report.activity != AgentRuntimeActivity::Waiting)
            || (report.background_work
                && (report.attention != AgentRuntimeAttention::None || report.turn_completed))
        {
            return Err(TerminalReplayError::InvalidAgentRuntimeState);
        }
        if delivered && !self.causal_report_matches(&report)? {
            return self.fold_overtaken_report(report, now);
        }
        if self
            .agent_runtime_state
            .as_ref()
            .is_some_and(|current| current.lifecycle == AgentRuntimeLifecycle::Exited)
        {
            return Ok(AgentStateReportFold::DroppedExited);
        }
        if report
            .turn_completion_id
            .as_ref()
            .is_some_and(|completion_id| self.accepted_turn_completions.contains(completion_id))
        {
            return Ok(AgentStateReportFold::NoOp);
        }
        self.observe_compaction(&report, now);
        if report.compaction.is_some() && report.activity == AgentRuntimeActivity::Waiting {
            // Hook boundaries carry no turn evidence. Retain the original
            // work id and working lease, even for SessionStart.
            self.remember_report_causality(&report);
            return self.publish_compaction(now);
        }
        // Taken as delivered: the program says the same within milliseconds,
        // long before an identified completion settles.
        let review_ended = if delivered {
            self.follow_open_review(&report, now)?
        } else {
            None
        };
        if self.signs_in_at_no_gate(&report) {
            return self.open_sign_in_confirmation(&report, now, arrival);
        }
        if delivered && report.turn_completed {
            if let Some(completion_id) = report.turn_completion_id.as_ref() {
                if let Some(pending) = self.pending_turn_completion.as_mut().filter(|pending| {
                    pending.report.turn_completion_id.as_ref() == Some(completion_id)
                }) {
                    // A delivery retry acknowledges the same candidate without
                    // extending its deadline or double-counting it. So does
                    // the same turn's next end, which ends what went on.
                    pending.hold.work_ended();
                    return Ok(AgentStateReportFold::NoOp);
                }
                let submitted_over = self.submitted_over_completed_turn(&report);
                let acknowledges_input = self.completion_acknowledges_input(&report);
                let input_projection =
                    if acknowledges_input && self.pending_controller_input.is_submitted() {
                        self.agent_runtime_state
                            .clone()
                            .map(|current| {
                                self.fold_agent_runtime_observation(
                                    AgentRuntimeObservation::of(&current),
                                    false,
                                    true,
                                    now,
                                )
                            })
                            .transpose()?
                            .flatten()
                    } else {
                        None
                    };
                // A distinct later completion supersedes the candidate. Retire
                // its identity so a delayed retry cannot resurrect it after
                // this newer boundary has been observed.
                self.retire_pending_turn_completion();
                self.limit_behind_prompt = None;
                self.remember_report_causality(&report);
                self.remember_turn_end(&report);
                // The provider itself reports how the turn ended.
                self.interrupt_requested = false;
                let mut report = report;
                if submitted_over.is_some() {
                    self.submitted_over_turn = None;
                }
                let counts_turn = !submitted_over.is_some_and(SubmittedInput::may_be_a_prompt);
                if !counts_turn {
                    // An uncounted completion is not an accepted one either:
                    // the turn the prompt starts may carry the same identity.
                    report.turn_completion_id = None;
                }
                let queued = self.take_queued_prompts(&report);
                self.settle_turn_end(report, counts_turn, queued, now);
                self.line_view.startup.started = true;
                let released = acknowledges_input && self.acknowledge_provider_report(true, true);
                // A completed turn is past any question or approval it
                // asked, and any confirmation. Its projected gate ends when
                // the completion settles.
                self.provider_prompt = ProviderPrompt::default();
                self.sign_in_confirmation = SignInConfirmation::Closed;
                // Its approval's dialog takes no answer from outside any more.
                let input_projection =
                    if released || self.compaction_changed() || self.offered_dialog_changes(now) {
                        self.republish_presentation(now)?.or(input_projection)
                    } else {
                        input_projection
                    };
                return Ok(input_projection
                    .or(review_ended)
                    .map_or(AgentStateReportFold::NoOp, |projection| {
                        AgentStateReportFold::Applied(Box::new(projection))
                    }));
            }
        }
        // What the report says once it is read beside the program's dialog.
        // It is folded as that; whatever says which report arrived, such as
        // its order and the input it acknowledges, keeps reading `report`.
        let (seen, prompt_shown) = self.read_beside_the_program(&report, now);
        // Reports never change lifecycle. Without a prior observation the
        // provider is emitting events, so the epoch is observably running.
        let lifecycle = self
            .agent_runtime_state
            .as_ref()
            .map_or(AgentRuntimeLifecycle::Running, |current| current.lifecycle);
        // A waiting report without attention does not clear a current
        // attention episode: providers whose idle notifications carry no
        // attention detail must not churn or duplicate attention identities.
        // A working report legitimately ends the episode because non-none
        // attention always implies waiting. Background work alone does not
        // end a limit or a sign-in: a subagent's tool call, or a stop that
        // leaves tasks running, cannot get past the login that stopped the
        // foreground, so the episode stands, waiting, as an idle report keeps
        // it. After any other failure that work still runs and is busy work,
        // and an approval or a question may be its own, which its next
        // report answers.
        let ends_past_stop = self.ends_past_a_stopped_turn(&report);
        let activity = if seen.reports_only_background_work()
            && self.stopped_on_its_login()
            && !ends_past_stop
        {
            AgentRuntimeActivity::Waiting
        } else {
            seen.projected_activity()
        };
        // The provider moved past the gate it is stopped at: that ends the
        // episode an idle report would keep. A sign-in at no gate changes
        // nothing here (`signs_in_at_no_gate`).
        let resolves_gate = self.resolves_current_startup_gate(&report);
        // So does the end of a turn, counted or not, once what it asked may
        // be answered, or when it went past what stopped the turn before.
        // Without a sign of that a completion keeps the episode, as any idle
        // report does.
        let ends_past_episode =
            report.turn_completed && (self.attention_may_be_answered() || ends_past_stop);
        let attention = match (activity, seen.attention) {
            (AgentRuntimeActivity::Waiting, AgentRuntimeAttention::None)
                if resolves_gate || ends_past_episode =>
            {
                AgentRuntimeAttention::None
            }
            (AgentRuntimeActivity::Waiting, AgentRuntimeAttention::None) => self
                .agent_runtime_state
                .as_ref()
                .map_or(AgentRuntimeAttention::None, |current| current.attention),
            (_, attention) => attention,
        };
        // An ended turn's report grants a ready prompt. Background work seen
        // later keeps that grant but never makes one: it cannot tell whether
        // a foreground turn started meanwhile. It is projected only beside
        // working, so a standing episode does not carry it.
        let background_work = activity == AgentRuntimeActivity::Working
            && seen.background_work
            && (seen.activity == AgentRuntimeActivity::Waiting
                || self
                    .agent_runtime_state
                    .as_ref()
                    .is_some_and(|current| current.background_work));
        // The gate belongs to the attention episode it arrived with: a
        // waiting report without attention keeps both, as it keeps the
        // attention above, and every other report ends both.
        let keeps_attention_episode = activity == AgentRuntimeActivity::Waiting
            && seen.attention == AgentRuntimeAttention::None
            && !report.turn_completed
            && !resolves_gate;
        let startup_gate = report.startup_gate.or(self
            .agent_startup_gate()
            .filter(|_| keeps_attention_episode));
        // A provider that comes to rest without a turn's end, signed in or
        // back at its prompt after an interrupt, runs on what the last turn's
        // end left.
        let (activity, background_work) = if activity == AgentRuntimeActivity::Waiting
            && attention == AgentRuntimeAttention::None
            && !report.turn_completed
        {
            self.at_rest()
        } else {
            (activity, background_work)
        };
        let observation = AgentRuntimeObservation {
            background_work,
            // Published once it settled, never as delivered; see
            // `proves_only_scheduled_work`.
            scheduled_only: background_work && report.scheduled_only && !delivered,
            turn_failure: report.turn_failure,
            startup_gate,
            ..AgentRuntimeObservation::new(
                lifecycle,
                activity,
                attention,
                AgentRuntimeStateSource::ProviderEvent,
            )
        };
        let completion_id = report.turn_completion_id.clone();
        let proves_only_scheduled_work = delivered && self.proves_only_scheduled_work(&report);
        let ends_turn = self.ends_turn(&report);
        let limit_behind_prompt = self.limit_behind(&report);
        // An ordered start can settle a startup answer, but only a later
        // report can show that the provider took up a submitted prompt.
        let start_over_prompt = report.is_ordered_start()
            && self
                .pending_controller_input
                .unacknowledged_submit()
                .is_some_and(SubmittedInput::may_be_a_prompt);
        let acknowledges_input = delivered
            && report.expected_observation.is_none()
            && !start_over_prompt
            && (!report.background_work || report.activity != AgentRuntimeActivity::Working);
        let reports_turn =
            report.activity == AgentRuntimeActivity::Working || report.turn_completed;
        let report_only_names_a_gate = report.startup_gate.is_some() && !reports_turn;
        let previous_progress = self.agent_progress.clone();
        self.observe_progress(report.progress.as_ref(), now)?;
        // A sign-in leaves its confirmation on screen. Set before the fold
        // publishes, so the wait the person has left reads as that dialog at
        // once and no sender writes into it. Background work says nothing of
        // the foreground: a subagent's tool call, or a stop that leaves tasks
        // running, does not show the provider past the confirmation. Only a
        // foreground report that moves on, a completed turn, or the person's
        // answer settling closes it. The end of a turn closed it when it was
        // delivered; one open by the time that end settles is newer.
        let previous_sign_in_confirmation = self.sign_in_confirmation;
        let previous_startup_dialog = self.startup_dialog;
        let previous_past_startup_dialog = self.past_startup_dialog;
        self.sign_in_confirmation = if report.resolved_startup_gate.is_some()
            && lifecycle == AgentRuntimeLifecycle::Running
        {
            SignInConfirmation::Open
        } else if keeps_attention_episode || report.reports_only_background_work() || !delivered {
            previous_sign_in_confirmation
        } else {
            SignInConfirmation::Closed
        };
        // Where the program decides, a prompt it shows no request for has
        // none.
        let asked = match seen.request() {
            None if prompt_shown.is_none() || seen.attention == AgentRuntimeAttention::None => {
                AskedRequest::Continued
            }
            request => AskedRequest::Is(request),
        };
        let projection = self
            .fold_agent_runtime_observation_with_request(
                observation,
                asked,
                arrival.counts_turn(&report) || (delivered && self.finishes_held_turn(&report)),
                acknowledges_input,
                arrival.settled_turn_by_person(),
                now,
            )
            .inspect_err(|_| {
                self.agent_progress = previous_progress;
                self.sign_in_confirmation = previous_sign_in_confirmation;
                self.startup_dialog = previous_startup_dialog;
                self.past_startup_dialog = previous_past_startup_dialog;
            })?;
        self.limit_behind_prompt = limit_behind_prompt;
        // The end of a turn takes the prompts queued into it.
        let queued_behind = delivered && self.take_queued_prompts(&report);
        // A later report supersedes a pending candidate, even when its
        // activity is unchanged, unless it tells of the work that follows a
        // held end (`queued_turn`). Retire only after the fallible fold
        // succeeds, and before the report can say that the candidate's turn
        // goes on.
        if !self.held_end_outlives(&report) {
            self.retire_pending_turn_completion();
        } else if let Some(pending) = self.pending_turn_completion.as_mut() {
            pending.hold.work_reported(
                report.activity == AgentRuntimeActivity::Working && !report.background_work,
            );
        }
        if delivered {
            self.remember_report_causality(&report);
            // Even a turn that cannot acknowledge newer input proves the
            // provider is past startup.
            self.line_view.startup.started |= reports_turn;
        }
        self.remember_turn_end(&report);
        // Where the program shows the provider's prompts, it decides. Else a
        // question or approval opens one, the episode's idle reports keep it,
        // and every other report, a completion included, means the provider
        // moved past it.
        match prompt_shown {
            Some(prompt) => self.provider_prompt = prompt,
            None => self
                .provider_prompt
                .follow_report(&report, keeps_attention_episode),
        }
        // A turn that leaves background work running has not ended for its
        // prompts: that work may still ask.
        if ends_turn {
            self.provider_prompt.turn_ended();
        }
        // The report says what the turn did after an Escape the Host saw,
        // even when it leaves the projection unchanged (a later tool call).
        self.interrupt_requested = false;
        // A snapshot-fenced read or delayed settlement cannot acknowledge input
        // accepted since the original observation. Only a new semantic event can.
        let released = acknowledges_input
            && self.acknowledge_provider_report(reports_turn, !report_only_names_a_gate);
        // Only now does the Host follow the prompt the report shows, so only
        // now can it say whether its dialog takes an answer.
        let projection =
            if released || self.compaction_changed() || self.offered_dialog_changes(now) {
                self.republish_presentation(now)?.or(projection)
            } else {
                projection
            };
        if projection.is_some() {
            if let Some(completion_id) = completion_id {
                self.accepted_turn_completions.remember(&completion_id);
            }
        }
        self.working_deadline = if activity == AgentRuntimeActivity::Working {
            let ttl_ms = report
                .working_ttl_ms
                .unwrap_or(DEFAULT_WORKING_TTL_MS)
                .min(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
            let expires_at = now
                .checked_add(Duration::from_millis(ttl_ms))
                .unwrap_or(now);
            self.agent_runtime_state
                .as_ref()
                .map(|current| WorkingDeadline {
                    expires_at,
                    state_revision: current.revision,
                })
        } else {
            None
        };
        if proves_only_scheduled_work {
            self.settle_turn_end(report, false, queued_behind, now);
        }
        Ok(match projection {
            Some(projection) => AgentStateReportFold::Applied(Box::new(projection)),
            None => AgentStateReportFold::NoOp,
        })
    }

    /// Expires transient controller observations without inventing semantic completion.
    /// This never inspects terminal output. A single Host-owned deadline is
    /// revision-fenced so refreshed observations and every later typed state
    /// win without spawning stale timer mutations. The same poll raises a
    /// person-wait once it is due: a dialog the program has reported open
    /// for its grace, or prompts the person's input has held for theirs (see
    /// `person_wait`).
    pub fn expire_agent_runtime_state(
        &mut self,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        self.refresh_start_obstacle(now);
        self.expire_dialog_repaint(now);
        // Bound a lost end, without expiring the turn or its working lease.
        self.advance_compaction(now);
        // A held end waits for the program (`queued_turn`), while the rest of
        // the Host's time-based steps go on.
        if let Some(pending) = self
            .pending_turn_completion
            .as_ref()
            .filter(|pending| !pending.hold.waits_for_program())
        {
            if now < pending.expires_at {
                // While completion settles, its shorter deadline owns the
                // state. An older working lease must not publish waiting first.
                return Ok(None);
            }
            return self.fold_settled_turn_end(now);
        }
        // An answered confirmation of a sign-in ends with its grace, and
        // whatever publishes next shows that.
        self.settle_sign_in_confirmation(now);
        self.settle_startup_dialog(now);
        if let Some(projection) = self.expire_progress(now)? {
            return Ok(Some(projection));
        }
        // The person's line read once the program drew the last key, which
        // may end a draft whose keys put nothing there, or whose text the
        // program took off the line; the program back at its empty prompt
        // may end a person's hold on the keys after their Enter, and the wait
        // of an Enter that started no turn, and shows that it took a sender's
        // message. A dialog the program reports open,
        // or prompts the person's input holds, is raised once its grace is up. A
        // prompt the provider dropped at its limit leaves the agent there, and
        // a turn whose end it never reports ends as its program rests.
        self.read_person_line(now);
        self.end_counted_draft_gone_from_line(now);
        self.settle_person_enter(now);
        self.settle_turnless_submit(now);
        if self.is_gemini() || self.starting_editor().is_some() {
            self.follow_startup_editor(now);
        }
        self.settle_sent_message(now);
        if let Some(projection) = self.hold_left_message(now)? {
            return Ok(Some(projection));
        }
        if let Some(projection) = self.settle_dropped_prompt(now)? {
            return Ok(Some(projection));
        }
        // Identity can arrive after the program first reports its work.
        if let Some(started) = self.follow_program_work(now)? {
            return Ok(Some(started));
        }
        let controller_rest = self.controller_rest(now);
        if let Some(projection) = self.settle_unreported_end(now, controller_rest)? {
            return Ok(Some(projection));
        }
        if let Some(projection) = self.republish_presentation(now)? {
            return Ok(Some(projection));
        }
        // A confirmed turn keeps its lease through silence, retries and
        // the settling interval, even when rest first arrives after expiry.
        if controller_rest.is_some() {
            return Ok(None);
        }
        let Some(deadline) = self.working_deadline.filter(|due| now >= due.expires_at) else {
            return Ok(None);
        };
        let Some(current) = self.agent_runtime_state.as_ref() else {
            self.working_deadline = None;
            return Ok(None);
        };
        let source = current.source;
        // Silence cannot complete a provider task or release its descendants.
        // Retain the last confirmed state until a typed report or process exit.
        if current.revision != deadline.state_revision
            || current.lifecycle != AgentRuntimeLifecycle::Running
            || current.activity != AgentRuntimeActivity::Working
            || source == AgentRuntimeStateSource::ProviderEvent
            || source == AgentRuntimeStateSource::OrchestrationEvent
        {
            self.working_deadline = None;
            return Ok(None);
        }
        let observation = AgentRuntimeObservation::new(
            AgentRuntimeLifecycle::Running,
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            source,
        );
        let projection = self.fold_agent_runtime_observation(observation, false, false, now)?;
        self.working_deadline = None;
        Ok(projection)
    }

    /// Applies the two semantic facts carried by one wire report as one
    /// transaction. A late failure (for example revision exhaustion) restores
    /// every field touched by either fold so no unbroadcast partial projection
    /// can survive.
    pub fn apply_agent_state_report_with_identity(
        &mut self,
        report: AgentStateReportObservation,
        conversation_identity: Option<ProviderConversationIdentityObservation>,
    ) -> Result<
        (
            AgentStateReportFold,
            Option<ProviderConversationIdentityProjection>,
            bool,
        ),
        TerminalReplayError,
    > {
        self.apply_agent_state_report_with_identity_at(
            report,
            conversation_identity,
            Instant::now(),
        )
    }

    fn apply_agent_state_report_with_identity_at(
        &mut self,
        report: AgentStateReportObservation,
        conversation_identity: Option<ProviderConversationIdentityObservation>,
        now: Instant,
    ) -> Result<
        (
            AgentStateReportFold,
            Option<ProviderConversationIdentityProjection>,
            bool,
        ),
        TerminalReplayError,
    > {
        let reported_conversation_identity = conversation_identity.is_some();
        let observation_matches =
            self.agent_state_report_observation_matches(report.expected_observation.as_ref());
        let exited = self
            .agent_runtime_state
            .as_ref()
            .is_some_and(|current| current.lifecycle == AgentRuntimeLifecycle::Exited);
        if !observation_matches || !self.causal_report_matches(&report)? {
            let identity_sequence = (observation_matches
                && !exited
                && conversation_identity.is_some()
                && self.causal_identity_matches(&report))
            .then(|| report.causality.as_ref().map(|incoming| incoming.sequence))
            .flatten();
            let mut fold = if observation_matches {
                self.fold_overtaken_report(report, now)?
            } else {
                AgentStateReportFold::NoOp
            };
            let (conversation_projection, identity_changed) = if let (
                Some(sequence),
                Some(identity),
            ) =
                (identity_sequence, conversation_identity)
            {
                let changed = self.observe_provider_conversation_identity(identity)?;
                if changed.is_some()
                    && let Some(state) = self.republish_presentation(now)?
                {
                    fold = AgentStateReportFold::Applied(Box::new(state));
                }
                self.conversation_identity_sequence =
                    self.conversation_identity_sequence.max(Some(sequence));
                (
                    self.provider_conversation_identity.clone(),
                    changed.is_some(),
                )
            } else {
                (
                    reported_conversation_identity
                        .then(|| self.provider_conversation_identity.clone())
                        .flatten(),
                    false,
                )
            };
            return Ok((fold, conversation_projection, identity_changed));
        }
        if report
            .turn_completion_id
            .as_ref()
            .is_some_and(|completion_id| self.accepted_turn_completions.contains(completion_id))
        {
            return Ok((
                AgentStateReportFold::NoOp,
                reported_conversation_identity
                    .then(|| self.provider_conversation_identity.clone())
                    .flatten(),
                false,
            ));
        }
        let previous_progress = self.agent_progress.clone();
        let previous_agent_runtime_state = self.agent_runtime_state.clone();
        let previous_published_agent_runtime_state = self.published_agent_runtime_state.clone();
        let previous_provider_attention_cleared_at = self.provider_attention_cleared_at;
        let previous_keys_since_raised = self.keys_since_raised;
        let previous_keys_counted_for = self.keys_counted_for.clone();
        let previous_limit_behind_prompt = self.limit_behind_prompt.clone();
        let previous_agent_runtime_changed_at = self.agent_runtime_changed_at;
        let previous_controller_input = self.pending_controller_input;
        let previous_unseen_paste = self.unseen_paste;
        let previous_person_enter = self.person_enter.clone();
        let previous_interrupt_requested = self.interrupt_requested;
        let previous_compaction = self.compaction;
        let previous_working_deadline = self.working_deadline;
        let previous_pending_turn_completion = self.pending_turn_completion.clone();
        let previous_accepted_turn_completions = self.accepted_turn_completions.clone();
        let previous_report_causality = self.report_causality.clone();
        let previous_own_turn_reports = self.own_turn_reports;
        let previous_submitted_over_turn = self.submitted_over_turn.clone();
        let previous_prompt_unread = self.prompt_unread;
        let previous_prompts_queued = self.prompts_queued;
        let previous_turn_origin = self.turn_origin;
        let previous_begun_turns = self.begun_turns.clone();
        let previous_sign_in_confirmation = self.sign_in_confirmation;
        let previous_startup_dialog = self.startup_dialog;
        let previous_past_startup_dialog = self.past_startup_dialog;
        // A newer report may retire a pending completion before its fallible
        // state fold. Snapshot the bounded identity index with the projections
        // so a late failure cannot leave a partial duplicate-suppression write.
        let previous_conversation_identity = self.provider_conversation_identity.clone();
        let previous_conversation_identity_sequence = self.conversation_identity_sequence;
        let result = (|| {
            let changed_conversation_projection = conversation_identity
                .map(|identity| self.observe_provider_conversation_identity(identity))
                .transpose()?
                .flatten();
            if reported_conversation_identity && let Some(incoming) = &report.causality {
                self.conversation_identity_sequence = self
                    .conversation_identity_sequence
                    .max(Some(incoming.sequence));
            }
            let conversation_projection = reported_conversation_identity
                .then(|| self.provider_conversation_identity.clone())
                .flatten();
            let state_fold = self.apply_agent_state_report_at(report, now)?;
            Ok((
                state_fold,
                conversation_projection,
                changed_conversation_projection.is_some(),
            ))
        })();
        if result.is_err() {
            self.agent_progress = previous_progress;
            self.agent_runtime_state = previous_agent_runtime_state;
            self.published_agent_runtime_state = previous_published_agent_runtime_state;
            self.provider_attention_cleared_at = previous_provider_attention_cleared_at;
            self.keys_since_raised = previous_keys_since_raised;
            self.keys_counted_for = previous_keys_counted_for;
            self.limit_behind_prompt = previous_limit_behind_prompt;
            self.agent_runtime_changed_at = previous_agent_runtime_changed_at;
            self.pending_controller_input = previous_controller_input;
            self.unseen_paste = previous_unseen_paste;
            self.person_enter = previous_person_enter;
            self.interrupt_requested = previous_interrupt_requested;
            self.compaction = previous_compaction;
            self.working_deadline = previous_working_deadline;
            self.pending_turn_completion = previous_pending_turn_completion;
            self.accepted_turn_completions = previous_accepted_turn_completions;
            self.report_causality = previous_report_causality;
            self.own_turn_reports = previous_own_turn_reports;
            self.submitted_over_turn = previous_submitted_over_turn;
            self.prompt_unread = previous_prompt_unread;
            self.prompts_queued = previous_prompts_queued;
            self.turn_origin = previous_turn_origin;
            self.begun_turns = previous_begun_turns;
            self.sign_in_confirmation = previous_sign_in_confirmation;
            self.startup_dialog = previous_startup_dialog;
            self.past_startup_dialog = previous_past_startup_dialog;
            self.provider_conversation_identity = previous_conversation_identity;
            self.conversation_identity_sequence = previous_conversation_identity_sequence;
        }
        result
    }

    /// Holds a turn's reported end through the provider's immediate
    /// successor-turn boundary, or, `queued`, until the prompts queued behind
    /// it have run (`queued_turn`). The observation fence authorized
    /// admission; terminal output drawn meanwhile is presentation, not a
    /// second authority over how the turn ended.
    fn settle_turn_end(
        &mut self,
        report: AgentStateReportObservation,
        counts_turn: bool,
        queued: bool,
        now: Instant,
    ) {
        let turn_by_person =
            (counts_turn && !queued).then(|| self.turn_origin.take_for_completion());
        self.pending_turn_completion = Some(PendingTurnCompletion {
            expires_at: turn_end_settles_at(now),
            state_revision: self
                .agent_runtime_state
                .as_ref()
                .map(|current| current.revision),
            report: AgentStateReportObservation {
                expected_observation: None,
                ..report
            },
            counts_turn,
            hold: queued_turn::TurnEndHold::of(queued),
            turn_by_person,
        });
    }

    /// Folds the pending end of a turn once its wait to settle passed. Any
    /// state folded since supersedes an ordinary one; only a later report
    /// supersedes one that was held (`queued_turn`). A held end whose turn
    /// the provider reported going on, with no end of that work reported,
    /// counts that turn and leaves the agent as it is: the work was
    /// interrupted, which its provider reports no more than any other
    /// interrupt (`record_controller_interrupt_request`).
    fn fold_settled_turn_end(
        &mut self,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let Some(pending) = self.pending_turn_completion.take() else {
            return Ok(None);
        };
        if !pending.hold.was_held()
            && self
                .agent_runtime_state
                .as_ref()
                .map(|current| current.revision)
                != pending.state_revision
        {
            if let Some(completion_id) = pending.report.turn_completion_id {
                self.accepted_turn_completions.remember(&completion_id);
            }
            return Ok(None);
        }
        if pending.hold.went_on() {
            let Some(current) = &self.agent_runtime_state else {
                return Ok(None);
            };
            let current = AgentRuntimeObservation::of(current);
            let counts_turn = pending.report.turn_completed;
            return self.fold_agent_runtime_observation(current, counts_turn, false, now);
        }
        match self.apply_arriving_agent_state_report(
            pending.report,
            now,
            ReportArrival::Settled {
                counts_turn: pending.counts_turn,
                turn_by_person: pending.turn_by_person,
            },
        )? {
            AgentStateReportFold::Applied(projection) => Ok(Some(*projection)),
            AgentStateReportFold::NoOp | AgentStateReportFold::DroppedExited => Ok(None),
        }
    }

    fn retire_pending_turn_completion(&mut self) {
        let Some(pending) = self.pending_turn_completion.take() else {
            return;
        };
        if let Some(completion_id) = pending.report.turn_completion_id {
            self.accepted_turn_completions.remember(&completion_id);
        }
    }

    fn agent_state_report_observation_matches(
        &self,
        expected: Option<&crate::local_protocol::AgentStateReportObservationFence>,
    ) -> bool {
        expected.is_none_or(|expected| {
            expected.terminal_epoch == self.fence.terminal_epoch
                && expected.output_sequence == self.output_seq
                && self
                    .agent_runtime_state
                    .as_ref()
                    .is_some_and(|current| current.revision == expected.runtime_revision)
        })
    }

    fn fold_agent_runtime_observation(
        &mut self,
        observation: AgentRuntimeObservation,
        turn_completed: bool,
        acknowledges_input: bool,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        self.fold_agent_runtime_observation_with_request(
            observation,
            AskedRequest::Continued,
            turn_completed,
            acknowledges_input,
            None,
            now,
        )
    }

    /// Folds one observation, with what is known of the request it asks. A
    /// request that replaces a pending one, or leaves none, is a new prompt,
    /// so it gets a new attention identity and an answer prepared for the old
    /// one refuses.
    fn fold_agent_runtime_observation_with_request(
        &mut self,
        observation: AgentRuntimeObservation,
        asked: AskedRequest,
        turn_completed: bool,
        acknowledges_input: bool,
        settled_turn_by_person: Option<bool>,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let progress = self.agent_progress.projection(&observation);
        let continued = self
            .agent_runtime_state
            .as_ref()
            .filter(|current| current.attention == observation.attention);
        // A failure belongs to the error episode it arrived with: the
        // episode's idle reports keep it, and any other attention or a new
        // turn ends both.
        let turn_failure = match observation.attention {
            AgentRuntimeAttention::Error => observation
                .turn_failure
                .or_else(|| continued.and_then(|current| current.turn_failure)),
            _ => None,
        };
        // A gate rides only beside the input request it arrived with.
        let startup_gate = match observation.attention {
            AgentRuntimeAttention::InputRequired => observation.startup_gate,
            _ => None,
        };
        // Each request a provider reports is its own prompt, even one that
        // reads the same as the last (the same command run twice). Only a
        // report without content, such as the provider's own notice of the
        // prompt it already described, continues the pending one.
        let replaces_request = matches!(asked, AskedRequest::Is(_))
            && continued.is_some_and(|current| PromptRequest::of_projection(current).is_some());
        // A request rides only beside the attention it asks for, and a
        // question not beside a gate, which is its own prompt.
        let request = match asked {
            AskedRequest::Is(request) => request,
            AskedRequest::Continued => continued.and_then(PromptRequest::of_projection),
        }
        .filter(|request| request.attention() == observation.attention && startup_gate.is_none());
        let (approval_request, question_request) = PromptRequest::projected(request);
        let unchanged = self.agent_runtime_state.as_ref().is_some_and(|current| {
            current.lifecycle == observation.lifecycle
                && current.activity == observation.activity
                && current.attention == observation.attention
                && current.source == observation.source
                && current.background_work == observation.background_work
                && current.scheduled_only == observation.scheduled_only
                && current.progress == progress
                && current.approval_request == approval_request
                && current.question_request == question_request
                && current.turn_failure == turn_failure
                && current.startup_gate == startup_gate
                && !replaces_request
        });
        // A new input acknowledgement ends the old semantic idle epoch even
        // when activity is waiting on both sides. Advance before clearing the
        // pending input so revision exhaustion cannot revalidate an old fence.
        let input_acknowledged = acknowledges_input && self.pending_controller_input.is_submitted();
        if unchanged && !turn_completed && !input_acknowledged {
            return Ok(None);
        }

        let revision = self
            .agent_runtime_state
            .as_ref()
            .map_or(Some(1), |current| current.revision.checked_add(1))
            .ok_or(TerminalReplayError::StateRevisionExhausted)?;
        let attention_id = match observation.attention {
            AgentRuntimeAttention::None => None,
            _ => self
                .agent_runtime_state
                .as_ref()
                // A gate is its own prompt: a sign-in raised after a question
                // on the same input request is a new attention, not the
                // question continued.
                .filter(|current| {
                    current.attention == observation.attention
                        && current.startup_gate == startup_gate
                        && !replaces_request
                })
                .and_then(|current| current.attention_id.clone())
                .or_else(|| Some(format!("attention-{revision}"))),
        };
        let turn_completed_count = self
            .agent_runtime_state
            .as_ref()
            .map_or(0, |current| current.turn_completed_count)
            .saturating_add(u64::from(turn_completed));
        let was_foreground_working =
            turn_origin::is_foreground_working(self.agent_runtime_state.as_ref());
        let agent_started = observation.lifecycle == AgentRuntimeLifecycle::Running
            && self
                .agent_runtime_state
                .as_ref()
                .is_none_or(|current| current.lifecycle != AgentRuntimeLifecycle::Running);
        let restarted_from_exit = agent_started
            && self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|current| current.lifecycle == AgentRuntimeLifecycle::Exited);
        if restarted_from_exit {
            self.turn_origin.clear_current();
        }
        let last_turn_by_person = self.turn_origin.observe(
            was_foreground_working,
            &observation,
            turn_completed,
            settled_turn_by_person,
        ) && turn_completed_count > 0;
        self.person_enter_follows(&observation, turn_completed, acknowledges_input);
        self.release_unheld_prompts();
        // A program's status describes the agent that reported it, as the
        // prompt it drew is its own.
        if observation.lifecycle == AgentRuntimeLifecycle::Exited {
            self.program_status.clear();
            self.close_startup_dialog();
            self.line_view.agent_exited();
            self.sent_message = None;
            self.unseen_paste = None;
            self.forget_queued_prompts();
            self.turn_origin.clear_current();
        } else if agent_started {
            self.line_view.startup = Default::default();
            if restarted_from_exit {
                self.forget_exited_agents_brief();
                self.past_startup_dialog = false;
            }
            self.program_status
                .agent_started(now, self.current_agent_provider());
            self.forget_queued_prompts();
            self.start_hold_agent_started(now);
        }
        if turn_completed
            || (observation.source == AgentRuntimeStateSource::ProviderEvent
                && observation.activity == AgentRuntimeActivity::Working)
        {
            self.past_startup_dialog = true;
            self.close_startup_dialog();
        }
        let projection = AgentRuntimeStateProjection {
            progress,
            terminal_epoch: self.fence.terminal_epoch.clone(),
            revision,
            observed_through_output_seq: self.output_seq,
            lifecycle: observation.lifecycle,
            activity: observation.activity,
            attention: observation.attention,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            attention_id,
            source: observation.source,
            turn_completed_count,
            last_turn_by_person,
            program_status: self.program_status_projection(observation.lifecycle),
            background_work: observation.background_work,
            scheduled_only: observation.scheduled_only,
            approval_request,
            question_request,
            held_prompts: self.held_prompts_projection(observation.lifecycle, now),
            turn_failure,
            startup_gate,
            // Providers never give one; see `terminal_dialog`.
            input_reason: None,
            fresh_prompt: self.fresh_prompt_projection(observation.lifecycle),
            limit_menu_since_unix_ms: None,
        };
        self.follow_provider_attention(&projection, now);
        self.agent_runtime_state = Some(projection);
        self.agent_runtime_changed_at = Some(now);
        Ok(self.publish_agent_runtime_state(now))
    }

    pub(crate) fn prepare_resize(
        &mut self,
        rows: u16,
        columns: u16,
    ) -> Result<PreparedTerminalResize, TerminalReplayError> {
        validate_dimensions(rows, columns, &self.limits)?;
        let changed = self.terminal.size() != (rows, columns);
        let terminal_state_revision = if changed {
            self.terminal_state_revision
                .checked_add(1)
                .ok_or(TerminalReplayError::TerminalStateRevisionExhausted)?
        } else {
            self.terminal_state_revision
        };
        Ok(PreparedTerminalResize {
            rows,
            columns,
            terminal_state_revision,
            changed,
        })
    }

    pub fn resize(&mut self, rows: u16, columns: u16) -> Result<(), TerminalReplayError> {
        let prepared = self.prepare_resize(rows, columns)?;
        self.commit_resize(prepared).map(|_| ())
    }

    pub(crate) fn commit_resize(
        &mut self,
        prepared: PreparedTerminalResize,
    ) -> Result<Option<TerminalPresentationDegradation>, TerminalReplayError> {
        if !prepared.changed {
            return Ok(None);
        }
        let mutation = self.terminal.resize(prepared.rows, prepared.columns)?;
        self.drawn_dialog = None;
        self.terminal_state_revision = prepared.terminal_state_revision;
        self.pending_output_geometry = Some((prepared.rows, prepared.columns));
        Ok(mutation.presentation_degradation)
    }

    pub fn checkpoint(&mut self) -> Result<TerminalCheckpoint, TerminalReplayError> {
        self.reconcile_terminal_history()?;
        let TerminalCoreCheckpoint {
            format,
            engine_fingerprint,
            rows,
            columns,
            bytes,
        } = self.terminal.checkpoint(self.limits.max_checkpoint_bytes)?;
        let encoding = match format {
            TerminalCoreCheckpointFormat::EngineNativeV1 => {
                TerminalCheckpointEncoding::EngineNativeV1 {
                    engine_fingerprint: engine_fingerprint
                        .ok_or(TerminalReplayError::InvalidRecoveredPresentation)?,
                }
            }
        };
        let cold_history = match self.recovered_history_boundary.as_ref() {
            Some(boundary) => boundary.checkpoint_cold.clone(),
            None => self.history_transfer.checkpoint_receipt()?,
        };
        Ok(TerminalCheckpoint {
            fence: self.fence.clone(),
            sequence_through: self.output_seq,
            state_revision: self.terminal_state_revision,
            rows,
            columns,
            encoding,
            payload: bytes,
            alternate_screen: self.terminal.alternate_screen(),
            cursor_visible: self.terminal.cursor_visible(),
            cold_history,
        })
    }

    /// Seeds presentation from one exact predecessor before successor output
    /// sequence 1. The bytes are parsed into canonical screen state but never
    /// enter delta retention or advance `output_seq`.
    pub fn restore_presentation(
        &mut self,
        recovered: RecoveredPresentation,
        rows: u16,
        columns: u16,
        repaint_bytes: &[u8],
    ) -> Result<(), TerminalReplayError> {
        self.restore_checkpoint(
            recovered.clone(),
            TerminalCheckpoint {
                fence: recovered.source_fence.clone(),
                sequence_through: recovered.sequence_through,
                state_revision: 1,
                rows,
                columns,
                encoding: TerminalCheckpointEncoding::LegacyAnsiRedrawV1,
                payload: repaint_bytes.to_vec(),
                alternate_screen: false,
                cursor_visible: true,
                cold_history: None,
            },
        )
    }

    fn prepare_recovered_history_boundary(
        &self,
        checkpoint: &TerminalCheckpoint,
    ) -> Result<(TerminalHistoryTransfer, RecoveredHistoryBoundary), TerminalReplayError> {
        let checkpoint_cold =
            retained_cold_history(checkpoint, self.limits.max_history_logical_lines).cloned();
        let projection_cold = self.history_transfer.store().capture_projection_source()?;
        let mut sealing_terminal = restore_terminal_core_with_hot_reserve(
            checkpoint,
            &self.fence.terminal_epoch,
            self.limits.max_history_logical_lines,
            1,
        )?;
        sealing_terminal.seal_primary_screen_as_history()?;
        let mut transaction = self
            .history_transfer
            .store()
            .begin_append_transaction(&self.fence.terminal_epoch, checkpoint_cold.as_ref())?;
        let source = sealing_terminal.history_transfer_source();
        while let Some(offer) = source.next_history_transfer_offer()? {
            let acknowledgement = transaction.stage(offer)?;
            source.acknowledge_history_transfer(&acknowledgement)?;
        }
        if source.retained_pending_history_bytes()? != 0 {
            return Err(TerminalReplayError::ColdHistoryInvariant);
        }
        let sealed_history = self.history_transfer.with_store(transaction.commit()?)?;
        if sealed_history.checkpoint_receipt()?.is_none() {
            return Err(TerminalReplayError::ColdHistoryInvariant);
        }
        Ok((
            sealed_history,
            RecoveredHistoryBoundary {
                projection_cold,
                checkpoint_cold,
            },
        ))
    }

    pub fn restore_checkpoint(
        &mut self,
        recovered: RecoveredPresentation,
        checkpoint: TerminalCheckpoint,
    ) -> Result<(), TerminalReplayError> {
        let inherited_cold_history =
            retained_cold_history(&checkpoint, self.limits.max_history_logical_lines).is_some();
        let result = self.restore_checkpoint_inner(recovered, checkpoint);
        if result.is_err() && inherited_cold_history {
            // The selected archive and restored hot state are one presentation
            // transaction. Keeping only the archive after a failed restore
            // would combine predecessor logical ids with a fresh terminal.
            self.history_transfer
                .abandon(self.terminal.history_transfer_source());
        }
        result
    }

    fn restore_checkpoint_inner(
        &mut self,
        recovered: RecoveredPresentation,
        checkpoint: TerminalCheckpoint,
    ) -> Result<(), TerminalReplayError> {
        validate_fence(&recovered.source_fence)?;
        if self.output_seq != 0
            || self.recovered_presentation.is_some()
            || recovered.captured_unix_ms == 0
            || recovered.source_fence.workspace_id != self.fence.workspace_id
            || recovered.source_fence.runner_principal != self.fence.runner_principal
            || recovered.source_fence.terminal_epoch == self.fence.terminal_epoch
        {
            return Err(TerminalReplayError::InvalidRecoveredPresentation);
        }
        if checkpoint.fence != recovered.source_fence
            || checkpoint.sequence_through != recovered.sequence_through
        {
            return Err(TerminalReplayError::InvalidRecoveredPresentation);
        }
        validate_dimensions(checkpoint.rows, checkpoint.columns, &self.limits)?;
        if checkpoint.payload.is_empty()
            || checkpoint.payload.len() > self.limits.max_checkpoint_bytes
        {
            return Err(TerminalReplayError::InvalidRecoveredPresentation);
        }
        if let Some(cold_history) = &checkpoint.cold_history {
            cold_history.validate()?;
            if !matches!(
                &checkpoint.encoding,
                TerminalCheckpointEncoding::EngineNativeV1 { .. }
            ) {
                return Err(TerminalReplayError::InvalidRecoveredPresentation);
            }
        }

        let target_dimensions = self.terminal.size();
        if self.history_transfer.checkpoint_receipt()?.as_ref()
            != retained_cold_history(&checkpoint, self.limits.max_history_logical_lines)
        {
            return Err(TerminalReplayError::InvalidRecoveredPresentation);
        }
        let terminal_state_revision = self
            .terminal_state_revision
            .checked_add(1)
            .ok_or(TerminalReplayError::TerminalStateRevisionExhausted)?;
        let mut terminal = restore_terminal_core(
            &checkpoint,
            &self.fence.terminal_epoch,
            self.limits.max_history_logical_lines,
        )?;
        let pending_output_geometry = if target_dimensions != (checkpoint.rows, checkpoint.columns)
        {
            terminal.resize(target_dimensions.0, target_dimensions.1)?;
            Some(target_dimensions)
        } else {
            self.pending_output_geometry
        };
        let (history_transfer, recovered_history_boundary) =
            self.prepare_recovered_history_boundary(&checkpoint)?;
        // The replacement is fully constructed at the current presentation
        // geometry before any actor-owned state changes. From this point on no
        // operation is fallible, so observers can see only the predecessor or
        // the complete replacement at one new state revision.
        self.terminal = terminal;
        self.terminal_state_revision = terminal_state_revision;
        self.pending_output_geometry = pending_output_geometry;
        self.recovered_presentation = Some(recovered);
        self.history_transfer = history_transfer;
        self.recovered_history_boundary = Some(recovered_history_boundary);
        Ok(())
    }

    pub(crate) fn activate_durable_history(&self) -> Result<(), TerminalReplayError> {
        self.history_transfer.activate_selected_root()
    }

    pub fn replay_after(
        &self,
        cursor: &ReconnectCursor,
    ) -> Result<ReplayResult, TerminalReplayError> {
        if cursor.terminal_epoch != self.fence.terminal_epoch {
            return Err(TerminalReplayError::TerminalEpochMismatch);
        }
        if cursor.after_output_seq > self.output_seq {
            return Err(TerminalReplayError::CursorAhead {
                requested: cursor.after_output_seq,
                current: self.output_seq,
            });
        }
        Ok(self
            .retained
            .replay_after(cursor, &self.fence.terminal_epoch, self.output_seq))
    }
}

fn restore_terminal_core(
    checkpoint: &TerminalCheckpoint,
    terminal_epoch: &str,
    maximum_history_logical_lines: usize,
) -> Result<Box<dyn TerminalCore>, TerminalReplayError> {
    restore_terminal_core_with_hot_reserve(
        checkpoint,
        terminal_epoch,
        maximum_history_logical_lines,
        DEFAULT_SCROLLBACK_ROWS.min(maximum_history_logical_lines),
    )
}

fn restore_terminal_core_with_hot_reserve(
    checkpoint: &TerminalCheckpoint,
    terminal_epoch: &str,
    maximum_history_logical_lines: usize,
    hot_reserve_rows: usize,
) -> Result<Box<dyn TerminalCore>, TerminalReplayError> {
    match &checkpoint.encoding {
        TerminalCheckpointEncoding::LegacyAnsiRedrawV1 => {
            let mut terminal = create_terminal_core_with_hot_reserve(
                checkpoint.rows,
                checkpoint.columns,
                terminal_epoch,
                maximum_history_logical_lines,
                hot_reserve_rows,
            )?;
            terminal.process(&checkpoint.payload)?;
            Ok(terminal)
        }
        TerminalCheckpointEncoding::EngineNativeV1 { engine_fingerprint } => {
            const FINGERPRINT: &str = "libghostty-vt:47147324cee9d12b537f0ea204bf16449d706b3a";
            if engine_fingerprint != FINGERPRINT {
                return Err(TerminalReplayError::InvalidRecoveredPresentation);
            }
            Ok(Box::new(GhosttyCoreAdapter::from_snapshot(
                &checkpoint.payload,
                hot_reserve_rows,
                terminal_epoch,
                retained_cold_history(checkpoint, maximum_history_logical_lines),
            )?))
        }
    }
}

fn create_terminal_core_after_recovered_history(
    rows: u16,
    columns: u16,
    terminal_epoch: &str,
    maximum_history_logical_lines: usize,
    cold_history: Option<&TerminalColdHistoryCheckpoint>,
) -> Result<Box<dyn TerminalCore>, TerminalReplayError> {
    Ok(Box::new(GhosttyCoreAdapter::new_with_cold_history(
        rows,
        columns,
        DEFAULT_SCROLLBACK_ROWS.min(maximum_history_logical_lines),
        maximum_history_logical_lines,
        terminal_epoch,
        cold_history,
    )?))
}

fn create_terminal_core(
    rows: u16,
    columns: u16,
    terminal_epoch: &str,
    maximum_history_logical_lines: usize,
) -> Result<Box<dyn TerminalCore>, TerminalReplayError> {
    create_terminal_core_with_hot_reserve(
        rows,
        columns,
        terminal_epoch,
        maximum_history_logical_lines,
        DEFAULT_SCROLLBACK_ROWS.min(maximum_history_logical_lines),
    )
}

fn create_terminal_core_with_hot_reserve(
    rows: u16,
    columns: u16,
    terminal_epoch: &str,
    maximum_history_logical_lines: usize,
    hot_reserve_rows: usize,
) -> Result<Box<dyn TerminalCore>, TerminalReplayError> {
    Ok(Box::new(GhosttyCoreAdapter::new(
        rows,
        columns,
        hot_reserve_rows,
        maximum_history_logical_lines,
        terminal_epoch,
    )?))
}

/// Selects only the prefix that fits the current Host retention authority.
/// Logical line ids start at one and remain contiguous across cold PAGEs, so
/// the end anchor minus one is the retained logical-line count.
fn retained_cold_history(
    checkpoint: &TerminalCheckpoint,
    maximum_history_logical_lines: usize,
) -> Option<&TerminalColdHistoryCheckpoint> {
    let maximum = u64::try_from(maximum_history_logical_lines).unwrap_or(u64::MAX);
    checkpoint
        .cold_history
        .as_ref()
        .filter(|cold| cold.end_logical_line_id.saturating_sub(1) <= maximum)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReplayResult {
    Deltas(Vec<OutputDelta>),
    Gap(ReplayGap),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TerminalReplayError {
    InvalidFence {
        field: &'static str,
    },
    InvalidLimit {
        field: &'static str,
    },
    InvalidDimensions {
        rows: u16,
        columns: u16,
    },
    EmptyOutput,
    DeltaTooLarge {
        actual: usize,
        maximum: usize,
    },
    SnapshotLimitTooSmall {
        minimum: usize,
        actual: usize,
    },
    SequenceExhausted,
    TerminalStateRevisionExhausted,
    TerminalEventSequenceExhausted,
    StateRevisionExhausted,
    TerminalEpochMismatch,
    CursorAhead {
        requested: u64,
        current: u64,
    },
    InvalidWorkingDirectory,
    InvalidExecutionLocation,
    InvalidAgentRuntimeState,
    InvalidProviderConversationIdentity,
    ProviderConversationIdentityConflict,
    InvalidRecoveredPresentation,
    InvalidStructuredProjection {
        reason: &'static str,
    },
    InvalidStructuredInput,
    InvalidTerminalDefaultColors,
    ColdHistoryInvariant,
    ColdHistoryJournalUnavailable,
    ColdHistoryRecoveryRequired,
    ColdHistoryRetentionRequired,
    ColdHistoryOfferRequiresContinuation,
    ColdHistoryProjectionBudgetExceeded,
    ViewportCaptureBudgetExceeded {
        actual: usize,
        maximum: usize,
    },
    ColdHistoryCellWidthExceedsColumns {
        display_width: u32,
        columns: u16,
    },
    HistoryStorageBackpressure {
        pending_bytes: usize,
        maximum_pending_bytes: usize,
    },
    TerminalEngineFailure {
        operation: &'static str,
        code: i32,
    },
}

impl fmt::Display for TerminalReplayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFence { field } => {
                write!(formatter, "session fence field {field} is invalid")
            }
            Self::InvalidLimit { field } => {
                write!(formatter, "terminal replay limit {field} is invalid")
            }
            Self::InvalidDimensions { rows, columns } => {
                write!(
                    formatter,
                    "terminal dimensions {rows}x{columns} exceed configured bounds"
                )
            }
            Self::EmptyOutput => write!(formatter, "empty PTY reads are not sequenced"),
            Self::DeltaTooLarge { actual, maximum } => {
                write!(
                    formatter,
                    "output delta length {actual} exceeds maximum {maximum}"
                )
            }
            Self::SnapshotLimitTooSmall { minimum, actual } => write!(
                formatter,
                "snapshot limit {actual} is smaller than safe redraw prefix {minimum}"
            ),
            Self::SequenceExhausted => write!(formatter, "terminal output sequence is exhausted"),
            Self::TerminalStateRevisionExhausted => {
                write!(formatter, "terminal state revision is exhausted")
            }
            Self::TerminalEventSequenceExhausted => {
                write!(formatter, "terminal event sequence is exhausted")
            }
            Self::StateRevisionExhausted => {
                write!(formatter, "agent runtime state revision is exhausted")
            }
            Self::TerminalEpochMismatch => {
                write!(formatter, "replay cursor belongs to another terminal epoch")
            }
            Self::CursorAhead { requested, current } => write!(
                formatter,
                "replay cursor {requested} is ahead of current output sequence {current}"
            ),
            Self::InvalidWorkingDirectory => {
                write!(
                    formatter,
                    "working directory projection is invalid or exceeds its limit"
                )
            }
            Self::InvalidExecutionLocation => {
                write!(formatter, "execution location projection is invalid")
            }
            Self::InvalidAgentRuntimeState => {
                write!(formatter, "agent runtime state observation is inconsistent")
            }
            Self::InvalidProviderConversationIdentity => {
                write!(formatter, "provider conversation identity is invalid")
            }
            Self::ProviderConversationIdentityConflict => {
                write!(
                    formatter,
                    "provider conversation identity conflicts with the current provider epoch"
                )
            }
            Self::InvalidRecoveredPresentation => {
                write!(formatter, "recovered terminal presentation is inconsistent")
            }
            Self::InvalidStructuredProjection { reason } => {
                write!(
                    formatter,
                    "structured terminal projection is inconsistent: {reason}"
                )
            }
            Self::InvalidStructuredInput => {
                write!(formatter, "structured terminal input is invalid")
            }
            Self::InvalidTerminalDefaultColors => {
                write!(formatter, "terminal default colors are invalid")
            }
            Self::ColdHistoryInvariant => {
                write!(formatter, "cold terminal history is inconsistent")
            }
            Self::ColdHistoryJournalUnavailable => {
                write!(formatter, "cold terminal history journal is unavailable")
            }
            Self::ColdHistoryRecoveryRequired => {
                write!(formatter, "cold terminal history requires journal recovery")
            }
            Self::ColdHistoryRetentionRequired => {
                write!(
                    formatter,
                    "cold terminal history requires explicit compaction"
                )
            }
            Self::ColdHistoryOfferRequiresContinuation => {
                write!(
                    formatter,
                    "cold terminal history offer ended inside a logical line"
                )
            }
            Self::ColdHistoryProjectionBudgetExceeded => {
                write!(
                    formatter,
                    "cold terminal history projection exceeded its work budget"
                )
            }
            Self::ViewportCaptureBudgetExceeded { actual, maximum } => write!(
                formatter,
                "terminal viewport capture requires {actual} bytes, maximum is {maximum}"
            ),
            Self::ColdHistoryCellWidthExceedsColumns {
                display_width,
                columns,
            } => write!(
                formatter,
                "cold terminal history cell width {display_width} exceeds {columns} columns"
            ),
            Self::HistoryStorageBackpressure {
                pending_bytes,
                maximum_pending_bytes,
            } => write!(
                formatter,
                "terminal history storage is backpressured at {pending_bytes} bytes (maximum {maximum_pending_bytes})"
            ),
            Self::TerminalEngineFailure { operation, code } => {
                write!(
                    formatter,
                    "terminal engine {operation} failed with code {code}"
                )
            }
        }
    }
}

fn valid_opaque_identity(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'+' | b'-')
        })
}

fn validate_agent_runtime_observation(
    observation: AgentRuntimeObservation,
) -> Result<(), TerminalReplayError> {
    let attention_is_none = observation.attention == AgentRuntimeAttention::None;
    let attention_matches_activity = attention_is_none
        || observation.activity == crate::local_protocol::AgentRuntimeActivity::Waiting;
    let exit_is_consistent = observation.lifecycle
        != crate::local_protocol::AgentRuntimeLifecycle::Exited
        || (observation.activity == crate::local_protocol::AgentRuntimeActivity::Waiting
            && attention_is_none);
    let background_is_busy = !observation.background_work
        || (observation.lifecycle == crate::local_protocol::AgentRuntimeLifecycle::Running
            && observation.activity == crate::local_protocol::AgentRuntimeActivity::Working);
    if attention_matches_activity && exit_is_consistent && background_is_busy {
        Ok(())
    } else {
        Err(TerminalReplayError::InvalidAgentRuntimeState)
    }
}

impl TerminalReplayError {
    /// Bounded snake_case class token for receipts and diagnostics. Clients
    /// and journals match on it, so it is never prose and never localized.
    pub fn class_token(&self) -> &'static str {
        match self {
            Self::InvalidFence { .. } => "invalid_fence",
            Self::InvalidLimit { .. } => "invalid_limit",
            Self::InvalidDimensions { .. } => "invalid_dimensions",
            Self::EmptyOutput => "empty_output",
            Self::DeltaTooLarge { .. } => "delta_too_large",
            Self::SnapshotLimitTooSmall { .. } => "snapshot_limit_too_small",
            Self::SequenceExhausted => "sequence_exhausted",
            Self::TerminalStateRevisionExhausted => "terminal_state_revision_exhausted",
            Self::TerminalEventSequenceExhausted => "terminal_event_sequence_exhausted",
            Self::StateRevisionExhausted => "state_revision_exhausted",
            Self::TerminalEpochMismatch => "terminal_epoch_mismatch",
            Self::CursorAhead { .. } => "cursor_ahead",
            Self::InvalidWorkingDirectory => "invalid_working_directory",
            Self::InvalidExecutionLocation => "invalid_execution_location",
            Self::InvalidAgentRuntimeState => "invalid_agent_runtime_state",
            Self::InvalidProviderConversationIdentity => "invalid_provider_conversation_identity",
            Self::ProviderConversationIdentityConflict => "provider_conversation_identity_conflict",
            Self::InvalidRecoveredPresentation => "invalid_recovered_presentation",
            Self::InvalidStructuredProjection { .. } => "invalid_structured_projection",
            Self::InvalidStructuredInput => "invalid_structured_input",
            Self::InvalidTerminalDefaultColors => "invalid_terminal_default_colors",
            Self::ColdHistoryInvariant => "cold_history_invariant",
            Self::ColdHistoryJournalUnavailable => "cold_history_journal_unavailable",
            Self::ColdHistoryRecoveryRequired => "cold_history_recovery_required",
            Self::ColdHistoryRetentionRequired => "cold_history_retention_required",
            Self::ColdHistoryOfferRequiresContinuation => {
                "cold_history_offer_requires_continuation"
            }
            Self::ColdHistoryProjectionBudgetExceeded => "cold_history_projection_budget_exceeded",
            Self::ViewportCaptureBudgetExceeded { .. } => "viewport_capture_budget_exceeded",
            Self::ColdHistoryCellWidthExceedsColumns { .. } => {
                "cold_history_cell_width_exceeds_columns"
            }
            Self::HistoryStorageBackpressure { .. } => "history_storage_backpressure",
            Self::TerminalEngineFailure { .. } => "terminal_engine_failure",
        }
    }
}

impl std::error::Error for TerminalReplayError {}

fn validate_fence(fence: &SessionFence) -> Result<(), TerminalReplayError> {
    for (field, value) in [
        ("workspace_id", fence.workspace_id.as_str()),
        ("session_id", fence.session_id.as_str()),
        ("runner_principal", fence.runner_principal.as_str()),
        ("runner_instance", fence.runner_instance.as_str()),
        ("host_instance_id", fence.host_instance_id.as_str()),
        ("terminal_epoch", fence.terminal_epoch.as_str()),
    ] {
        if value.is_empty() || value.len() > 256 {
            return Err(TerminalReplayError::InvalidFence { field });
        }
    }
    Ok(())
}

fn validate_limits(limits: &TerminalReplayLimits) -> Result<(), TerminalReplayError> {
    for (field, value) in [
        ("max_rows", usize::from(limits.max_rows)),
        ("max_columns", usize::from(limits.max_columns)),
        ("max_cells", limits.max_cells),
        ("max_delta_bytes", limits.max_delta_bytes),
        ("max_retained_bytes", limits.max_retained_bytes),
        ("max_retained_records", limits.max_retained_records),
        ("max_snapshot_bytes", limits.max_snapshot_bytes),
        ("max_checkpoint_bytes", limits.max_checkpoint_bytes),
        (
            "max_history_logical_lines",
            limits.max_history_logical_lines,
        ),
        ("max_cold_history_bytes", limits.max_cold_history_bytes),
        (
            "max_history_transfer_offer_bytes",
            limits.max_history_transfer_offer_bytes,
        ),
        (
            "max_pending_history_transfer_bytes",
            limits.max_pending_history_transfer_bytes,
        ),
        (
            "max_working_directory_bytes",
            limits.max_working_directory_bytes,
        ),
        (
            "max_execution_target_bytes",
            limits.max_execution_target_bytes,
        ),
    ] {
        if value == 0 {
            return Err(TerminalReplayError::InvalidLimit { field });
        }
    }
    Ok(())
}

impl TerminalReplay {
    fn validate_execution_location(
        &self,
        location: &ExecutionLocation,
    ) -> Result<(), TerminalReplayError> {
        match location {
            ExecutionLocation::Local => Ok(()),
            ExecutionLocation::Ssh { target }
                if !target.is_empty()
                    && target.len() <= self.limits.max_execution_target_bytes
                    && target.trim() == target
                    && !target
                        .chars()
                        .any(|character| character.is_control() || character.is_whitespace()) =>
            {
                Ok(())
            }
            ExecutionLocation::Ssh { .. } => Err(TerminalReplayError::InvalidExecutionLocation),
        }
    }

    fn validate_working_directory(&self, path: &str) -> Result<(), TerminalReplayError> {
        if valid_path(path, self.limits.max_working_directory_bytes) {
            Ok(())
        } else {
            Err(TerminalReplayError::InvalidWorkingDirectory)
        }
    }

    fn apply_working_directory(
        &mut self,
        observation: WorkingDirectoryObservation,
        observed_through_output_seq: u64,
    ) -> Result<Option<WorkingDirectoryProjection>, TerminalReplayError> {
        self.validate_working_directory(&observation.path)?;
        let projection = WorkingDirectoryProjection {
            terminal_epoch: self.fence.terminal_epoch.clone(),
            observed_through_output_seq,
            path: observation.path,
            source: observation.source,
        };
        let changed = self.working_directory.as_ref().is_none_or(|current| {
            current.path != projection.path || current.source != projection.source
        });
        self.working_directory = Some(projection.clone());
        Ok(changed.then_some(projection))
    }
}

fn validate_dimensions(
    rows: u16,
    columns: u16,
    limits: &TerminalReplayLimits,
) -> Result<(), TerminalReplayError> {
    if rows == 0
        || columns == 0
        || rows > limits.max_rows
        || columns > limits.max_columns
        || usize::from(rows) * usize::from(columns) > limits.max_cells
    {
        return Err(TerminalReplayError::InvalidDimensions { rows, columns });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
