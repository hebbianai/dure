use super::left_message::PasteEditor;
use super::line_reading::{Editor, LineAnchor, PromptFrame};
use super::terminal_dialog::SignInConfirmation;
use super::turnless_submit::SubmitWaitEnd;
use super::{
    AgentProvider, DEFAULT_WORKING_TTL_MS, DraftText, ReportArrival, TerminalReplay,
    TerminalReplayError, WorkingDeadline, validate_agent_runtime_observation,
};
use std::time::{Duration, Instant};

use crate::local_protocol::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
    AgentRuntimeStateProjection, AgentRuntimeStateSource, AgentStartupGate,
    AgentStateReportObservationFence, AgentTurnFailure, ProgramStatusState,
};

/// A startup report can arrive while a first-run dialog still owns the
/// keys. Until the editor appears, an Enter answers startup just as it does
/// before the report. A person's own text still spends the brief.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ProviderStart {
    Unreported,
    AwaitingEditor(Instant),
    Ready,
}

/// The editor can flash before folder trust. Allow two one-second editor
/// settling intervals after both SessionStart and a finished nonblank
/// screen. A question, queue or draft has no such time limit.
const GEMINI_START_GRACE: Duration = Duration::from_secs(2);

/// With hooks disabled we have no report to start the shorter grace.
/// Count only from a finished, nonblank screen. Process startup alone
/// can take longer than this under load, with no editor to take a brief.
const GEMINI_SILENT_START_GRACE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AgentRuntimeObservation {
    pub lifecycle: AgentRuntimeLifecycle,
    pub activity: AgentRuntimeActivity,
    pub attention: AgentRuntimeAttention,
    pub source: AgentRuntimeStateSource,
    /// Working only because of background work after the provider's turn
    /// ended; its prompt accepts input.
    pub background_work: bool,
    /// That background work is only prompts scheduled to run later; nothing
    /// runs.
    pub scheduled_only: bool,
    /// Why the provider's turn ended on an API error, beside `error`. An
    /// observation without one continues the failure of the error episode
    /// it continues.
    pub turn_failure: Option<AgentTurnFailure>,
    /// The gate the provider is stopped at, such as its sign-in, beside
    /// `input_required`. The report fold decides whether a report continues
    /// the current gate, so this is the episode's gate, not the report's.
    pub startup_gate: Option<AgentStartupGate>,
}

impl AgentRuntimeObservation {
    #[must_use]
    pub const fn new(
        lifecycle: AgentRuntimeLifecycle,
        activity: AgentRuntimeActivity,
        attention: AgentRuntimeAttention,
        source: AgentRuntimeStateSource,
    ) -> Self {
        Self {
            lifecycle,
            activity,
            attention,
            source,
            background_work: false,
            scheduled_only: false,
            turn_failure: None,
            startup_gate: None,
        }
    }

    /// The same observation of an existing projection, so a republish keeps
    /// every Host fact it does not change.
    #[must_use]
    pub(super) fn of(current: &AgentRuntimeStateProjection) -> Self {
        Self {
            background_work: current.background_work,
            scheduled_only: current.scheduled_only,
            turn_failure: current.turn_failure,
            startup_gate: current.startup_gate,
            ..Self::new(
                current.lifecycle,
                current.activity,
                current.attention,
                current.source,
            )
        }
    }

    #[must_use]
    pub const fn working(source: AgentRuntimeStateSource) -> Self {
        Self::new(
            AgentRuntimeLifecycle::Running,
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            source,
        )
    }

    #[must_use]
    pub const fn waiting(source: AgentRuntimeStateSource) -> Self {
        Self::new(
            AgentRuntimeLifecycle::Running,
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            source,
        )
    }

    #[must_use]
    pub const fn exited() -> Self {
        Self::new(
            AgentRuntimeLifecycle::Exited,
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            AgentRuntimeStateSource::ProcessLifecycle,
        )
    }
}

/// One externally delivered agent state report, before the Host folds it into
/// a `provider_event` observation. Reports carry no lifecycle: the Host keeps
/// its current lifecycle so a report can never resurrect an exited provider.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentStateReportObservation {
    pub progress: Option<crate::local_protocol::AgentProgressReport>,
    pub activity: AgentRuntimeActivity,
    pub attention: AgentRuntimeAttention,
    pub turn_completed: bool,
    pub turn_completion_id: Option<String>,
    pub causality: Option<crate::local_protocol::AgentStateReportCausality>,
    pub working_ttl_ms: Option<u64>,
    pub expected_observation: Option<AgentStateReportObservationFence>,
    /// Background work the provider started is in flight; see
    /// `AgentStateReport::background_work`.
    pub background_work: bool,
    /// Only prompts scheduled to run later are pending; see
    /// `AgentStateReport::scheduled_only`.
    pub scheduled_only: bool,
    /// The prompt the provider is stopped at, such as its sign-in; see
    /// `AgentStateReport::startup_gate`.
    pub startup_gate: Option<AgentStartupGate>,
    /// What the provider asks the person to approve; see
    /// `AgentStateReport::approval_request`.
    pub approval_request: Option<crate::local_protocol::AgentApprovalRequest>,
    /// What the provider asks the person with a question of its own; see
    /// `AgentStateReport::question_request`.
    pub question_request: Option<crate::local_protocol::AgentQuestionRequest>,
    /// Why the provider's turn ended on an API error; see
    /// `AgentStateReport::turn_failure`.
    pub turn_failure: Option<AgentTurnFailure>,
    /// The startup gate the provider moved past without a turn; see
    /// `AgentStateReport::resolved_startup_gate`.
    pub resolved_startup_gate: Option<AgentStartupGate>,
    /// An optional compaction signal, independent of turn completion.
    pub compaction: Option<crate::local_protocol::AgentCompaction>,
}

impl AgentStateReportObservation {
    /// Background work keeps the session busy whatever the foreground does,
    /// so the Host folds every background report as working.
    pub(super) fn projected_activity(&self) -> AgentRuntimeActivity {
        if self.background_work {
            AgentRuntimeActivity::Working
        } else {
            self.activity
        }
    }

    /// The report only names the turn that the conversation this session
    /// resumed had ended with (`program_status::open_review`): no turn ended
    /// here.
    pub(super) fn names_resumed_turn(&self) -> bool {
        self.turn_completion_id.is_some() && !self.turn_completed
    }

    /// The report ends the foreground's turn, whether or not background work
    /// it started runs on (`work_left_by_turn`).
    pub(super) fn ends_foreground_turn(&self) -> bool {
        self.work_left_by_turn().is_some()
    }

    /// The report describes background work alone: a subagent's tool call,
    /// or a stop that leaves tasks running. It says nothing of the
    /// foreground, so it never moves the provider past what the foreground
    /// is stopped at.
    pub(super) fn reports_only_background_work(&self) -> bool {
        self.background_work && !self.turn_completed
    }

    /// The report says the provider's own turn works, not only its
    /// background work: a turn that began, a step of it, or a turn its Stop
    /// hook kept going.
    pub(super) fn reports_own_turn_work(&self) -> bool {
        self.activity == AgentRuntimeActivity::Working && !self.background_work
    }

    /// The report says the provider's own turn stopped: it ended, beside the
    /// work it left or not, failed, or stopped at a gate such as its sign-in.
    /// A question or approval does not say so: a background agent asks under
    /// the provider's name, and the turn that asked goes on once it is
    /// answered. Nor does a rest that names none of those, which a provider
    /// that orders its reports cannot end a turn with
    /// (`causal_report_matches`).
    pub(super) fn stops_own_turn(&self) -> bool {
        self.ends_foreground_turn() || self.turn_failure.is_some() || self.startup_gate.is_some()
    }

    /// What the report says the provider's turn left as it ended: background
    /// work beside its ready prompt, or nothing once the turn completed.
    /// None for a report that ends no turn, or one that failed: its provider
    /// says nothing of that work.
    pub(super) fn work_left_by_turn(&self) -> Option<bool> {
        if self.turn_completed {
            Some(false)
        } else if self.background_work && self.activity == AgentRuntimeActivity::Waiting {
            Some(true)
        } else {
            None
        }
    }
}

/// Fold outcome for one agent state report. `Applied` carries the projection
/// to broadcast; `NoOp` means the report matched current state and produced no
/// new revision; `DroppedExited` means the provider epoch had already exited
/// and the report was discarded before any observation was constructed.
/// The projection is boxed: it is broadcast once, and the two empty outcomes
/// should not carry its size.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentStateReportFold {
    Applied(Box<AgentRuntimeStateProjection>),
    NoOp,
    DroppedExited,
}

/// The edge belongs to the same provider as the turn, but can arrive at rest.
#[derive(Clone, Copy, Debug)]
pub(super) struct Compaction {
    began: Instant,
    since_ms: Option<u64>,
    line: CompactionLine,
    checked: Option<u64>,
    holds_submit: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CompactionLine {
    Unseen,
    Visible,
    MissingOnce,
    Escaped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PendingControllerInput {
    None,
    /// Draft-capable input was accepted. When it followed a submit nothing
    /// has acknowledged yet, erasing the draft again returns to that
    /// submit's wait instead of admitting a prompt into the new turn.
    Draft {
        after_unacknowledged_submit: Option<SubmittedInput>,
    },
    Submitted(SubmittedInput),
}

/// The write that carried an accepted Enter, as far as the Host can tell.
///
/// Ordinary input is unguarded. It is what a person types in an attached
/// terminal, but `hmux send-keys` and a `dure send` or `dure enter` that
/// falls back from its draft guard write it too; the Host cannot
/// tell them apart. Only input written through an admission check is known
/// to be a sender's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SubmitWrite {
    /// Ordinary input whose write put no text into the line before its
    /// Enter, as a key pressed on its own does.
    OrdinaryEnter,
    /// Ordinary input whose write also carried text before its Enter.
    OrdinaryText,
    /// Input admitted for a sender: an agent prompt to a conversation (a
    /// Work detail send, an inbox wake) or a draft-guarded write. Its Enter
    /// may be lost as a brief's while the program still starts
    /// (`brief_submit`).
    Admitted,
    /// Input admitted for a sender whose write put no text into the line
    /// before its Enter, as `dure enter` does.
    AdmittedEnter,
    /// A targeted prompt for a provider that queues successive messages
    /// during a single step without reporting each submit.
    Queueable,
    /// A fresh agent's brief, admitted for its sender. If the program came to
    /// its prompt only after it, its Enter may never have been read
    /// (`brief_submit`).
    Brief,
    /// The Host's own Enter, written for the sender of a brief whose Enter the
    /// program never read (`brief_submit`), or of a message its Enter left on
    /// the line (`left_message`).
    Resubmit,
}

/// What of the person's hold on the terminal a draft-guarded write waits for
/// (`TerminalReplay::input_reserved_within`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DraftGuardScope {
    /// All of it, their unsubmitted draft included.
    #[default]
    Whole,
    /// The provider's queue key. All the usual guards apply, and the
    /// working program must still have the sender's submit outstanding.
    QueuedPrompt,
    /// All but their unsubmitted draft, which the write's text joins and its
    /// submit sends with it (`over_draft`): an open question or approval
    /// prompt, a dialog, a first-run question or a brief on its way still
    /// holds the write.
    OverDraft,
}

/// Whether the Host applied the program's readable output before deciding on
/// a write, so the dialog it sees reported open (or closed) is the one the
/// write's keys reached. Keys that answer a dialog keep a fresh brief's
/// authority only when `Settled`: the dialog may have closed with its rest
/// still unread otherwise. The Unix Host settles a write while it sees a
/// dialog. The Windows Host can not, and takes a dialog the program reports
/// as `Settled` once the program is quiet
/// (`TerminalReplay::read_without_settling`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgramStatusRead {
    Settled,
    Unsettled,
}

/// The person's answer to an attention, from outside the terminal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttentionResponse {
    /// The attention they read.
    pub expected_attention_id: String,
    /// The key to write (W3C `KeyboardEvent` `key`), if it is a single one
    /// pressed alone. An approval takes no other.
    pub key: Option<String>,
    /// When it reached the Host. An option that saves a rule takes it only
    /// for the rule that had settled on the dialog by then
    /// (`answerable_always`), so a rule drawn while it waits is never the
    /// one it saves.
    pub arrived_at: Instant,
}

/// The key input that reached the PTY since an attention was raised.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct KeysSinceRaised {
    pressed: u32,
    /// How many of them were a bare Escape.
    escapes: u32,
}

impl KeysSinceRaised {
    pub(super) fn any(self) -> bool {
        self.pressed > 0
    }

    /// Nothing but Escape was pressed, and once.
    fn one_escape(self) -> bool {
        self.pressed == 1 && self.escapes == 1
    }
}

/// How long the program must have written nothing before a key for its dialog,
/// an approval's answer or the person's own, on a read that is not settled
/// (`TerminalReplay::output_applied`).
const ANSWER_QUIET: Duration = Duration::from_millis(250);

/// What an accepted Enter answered, which decides what proves it was taken
/// up. Ordered by how much that takes: a later submit never shortens the
/// wait of an earlier one nothing has acknowledged.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum SubmittedInput {
    /// A dialog that held the terminal's keys (`terminal_dialog_open`): one
    /// the program itself reported open (OSC 7501 `blocked`) or a provider's
    /// confirmation after its sign-in, answered by an ordinary Enter that
    /// submits no text the Host counted, as choosing an option does, or by a
    /// character the dialog surely took (`DialogKey::MayAnswer`), as a
    /// question the provider asks as it starts takes a digit. The
    /// answer may start no turn, so no provider report need follow it: the
    /// program reporting itself back at rest acknowledges it as well, and a
    /// confirmation's close does.
    DialogAnswer,
    /// An ordinary Enter after keys the Host could not count, such as an
    /// arrow choosing an option, pressed while a dialog holds the keys after
    /// an earlier answer nothing has acknowledged. Had that dialog already
    /// closed, the keys may have recalled a prompt the Enter sent, so it
    /// waits as a prompt does. But the program read it in a dialog it
    /// reported open, as the next one it shows under the same name with
    /// nothing reported in between (#2705), so once it left that dialog and
    /// no turn was reported in time, the dialog's close acknowledges it
    /// (`turnless_submit`). Text the Host counted makes the Enter a `Prompt`.
    UncountedInDialog,
    /// An admitted message queued during work. A provider report is
    /// still required, but a further queueable message can follow it.
    QueuedPrompt,
    /// The provider's own prompt, typed text, or anything admitted for a
    /// sender. Only a provider report proves the provider read it, unless
    /// the program shows it started no turn (`turnless_submit`).
    Prompt,
}

/// A key a dialog that holds the terminal's keys surely took instead of the
/// line (`key_the_dialog_takes`). It puts nothing into the line, so it is
/// never a draft of the person's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DialogKey {
    /// One character, which may answer the dialog as a bare Enter does:
    /// Claude Code's permission dialog takes `1` as its first option.
    MayAnswer,
    /// A key the Host cannot count, such as an arrow moving the selection:
    /// it chooses within the dialog and answers nothing.
    Chooses,
}

/// What proves that submitted input was taken up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum InputAcknowledgement {
    /// A provider or orchestration report applied after the submit.
    ProviderReport,
    /// The program reported itself at rest after the dialog an Enter answered.
    ProgramAtRest,
    /// The Enter closed a dialog and no report of a turn it began follows:
    /// the confirmation a provider shows after its sign-in, which reports
    /// nothing once it is closed, once its grace passed with the program not
    /// working (`SignInConfirmation::Answered`), or a dialog the program
    /// reported, once no turn was reported in time after the program left it
    /// (`turnless_submit`), for the answer and the Enters after keys the
    /// Host could not count pressed into it.
    DialogClosed,
    /// The program rested from the Enter on, or the agent rested beside its
    /// background work with no turn reported since, and is back at its empty
    /// prompt: the Enter started no turn, so no report will follow it
    /// (`turnless_submit`).
    NoTurnStarted,
}

impl SubmittedInput {
    fn acknowledged_by(self, acknowledgement: InputAcknowledgement) -> bool {
        match acknowledgement {
            InputAcknowledgement::ProviderReport | InputAcknowledgement::NoTurnStarted => true,
            // A rest ingested before keys that recalled a prompt reached the
            // provider's prompt says nothing of them.
            InputAcknowledgement::ProgramAtRest => self == Self::DialogAnswer,
            InputAcknowledgement::DialogClosed => self < Self::QueuedPrompt,
        }
    }

    /// Whether it may have submitted a prompt the provider reads: anything
    /// but an Enter that surely answered a dialog.
    pub(super) fn may_be_a_prompt(self) -> bool {
        self != Self::DialogAnswer
    }
}

impl PendingControllerInput {
    pub(super) fn is_submitted(self) -> bool {
        matches!(self, Self::Submitted(_))
    }

    /// The submit still waiting for its acknowledgement, if any.
    pub(super) fn unacknowledged_submit(self) -> Option<SubmittedInput> {
        match self {
            Self::Submitted(submit)
            | Self::Draft {
                after_unacknowledged_submit: Some(submit),
            } => Some(submit),
            Self::None
            | Self::Draft {
                after_unacknowledged_submit: None,
            } => None,
        }
    }

    /// Another Enter crossed the PTY: whatever stood at the prompt is
    /// submitted, and it waits at least as long as an earlier submit nothing
    /// has acknowledged.
    fn submitted(self, submit: SubmittedInput) -> Self {
        Self::Submitted(
            self.unacknowledged_submit()
                .map_or(submit, |earlier| earlier.max(submit)),
        )
    }

    /// Ends the wait of a submit `acknowledgement` proves was taken up. A
    /// draft typed after it stays pending on its own.
    /// Whether `acknowledgement` settles the submit still waiting.
    pub(super) fn settles_on(self, acknowledgement: InputAcknowledgement) -> bool {
        self.unacknowledged_submit()
            .is_some_and(|submit| submit.acknowledged_by(acknowledgement))
    }

    fn acknowledged(self, acknowledgement: InputAcknowledgement) -> Self {
        if !self.settles_on(acknowledgement) {
            return self;
        }
        match self {
            Self::Submitted(_) => Self::None,
            _ => Self::Draft {
                after_unacknowledged_submit: None,
            },
        }
    }
}

/// A key whose effect on a running turn depends on the program.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InterruptKey {
    Escape,
    ControlC,
}

/// One change to the provider's unsubmitted line, derived from accepted
/// controller input: the Host counts the characters it wrote and the
/// Backspaces that erase them, keeps the start of that text (`DraftText`),
/// and stops counting at the first input it cannot follow.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ControllerDraftEdit {
    /// These characters typed or pasted at the end of the line.
    Inserted(DraftText),
    /// Backspace erased up to this many characters before the cursor.
    Erased(usize),
    /// Text may have been inserted in a way the Host cannot count:
    /// completion, history recall, a yank, an unrecognized sequence, or a
    /// key a card on the screen offers as a choice (`choice_keys`).
    InsertedUncounted,
    /// The cursor moved into the line or a word was erased: an existing
    /// draft changed in a way the Host cannot count, but an empty line
    /// stays empty.
    EditedUncounted,
}

impl ControllerDraftEdit {
    /// `text` typed or pasted at the end of the line.
    #[must_use]
    pub fn inserted(text: &str) -> Self {
        Self::Inserted(DraftText::from(text))
    }

    /// Whether it may have put text on the line.
    fn may_insert(&self) -> bool {
        matches!(self, Self::Inserted(_) | Self::InsertedUncounted)
    }

    /// A key whose effect the Host cannot count, such as an arrow.
    fn is_uncounted(&self) -> bool {
        matches!(self, Self::InsertedUncounted | Self::EditedUncounted)
    }
}

/// The Host's estimate of the unsubmitted text in the provider's line
/// editor. Counting is intentionally independent of terminal output: line
/// editors may retain or erase a draft without echoing it. Only a line the
/// screen shows empty ends a draft besides its keys (`line_reading`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum ControllerDraft {
    /// Nothing typed since the last accepted submit, or every typed
    /// character was erased again.
    Empty,
    /// These characters (never none) stand at the end of the line, with the
    /// cursor after them.
    Counted(DraftText),
    /// Text whose length the Host cannot follow. A submit clears it, or the
    /// screen showing the line empty. Keys the Host cannot count, such as an
    /// arrow choosing a dialog option or recalling history, may have put it
    /// there; `with_counted_text` says characters the Host counted are in it
    /// too.
    Uncounted { with_counted_text: bool },
}

impl ControllerDraft {
    #[must_use]
    pub(super) fn is_empty(&self) -> bool {
        *self == Self::Empty
    }

    /// Whether characters the Host counted are in it.
    fn has_counted_text(&self) -> bool {
        matches!(
            self,
            Self::Counted(_)
                | Self::Uncounted {
                    with_counted_text: true
                }
        )
    }

    /// The text, while the Host counts every character of it.
    #[must_use]
    pub(super) fn counted(&self) -> Option<&DraftText> {
        match self {
            Self::Counted(text) => Some(text),
            Self::Empty | Self::Uncounted { .. } => None,
        }
    }

    /// Folds one accepted edit. An erase counts only against characters the
    /// Host counted, so the estimate never reports an empty line while text
    /// the Host did not count may remain. Inserted bytes that complete a
    /// character written earlier (no new character) only join that text.
    #[must_use]
    pub(super) fn apply(self, edit: ControllerDraftEdit) -> Self {
        match (self, edit) {
            (draft, ControllerDraftEdit::Erased(0)) => draft,
            (Self::Counted(mut text), ControllerDraftEdit::Inserted(inserted)) => {
                text.append(inserted);
                Self::Counted(text)
            }
            (draft, ControllerDraftEdit::Inserted(inserted)) if inserted.chars() == 0 => draft,
            (Self::Uncounted { .. }, ControllerDraftEdit::Inserted(_))
            | (
                Self::Counted(_),
                ControllerDraftEdit::InsertedUncounted | ControllerDraftEdit::EditedUncounted,
            ) => Self::Uncounted {
                with_counted_text: true,
            },
            (draft @ Self::Uncounted { .. }, _) => draft,
            (Self::Empty, ControllerDraftEdit::InsertedUncounted) => Self::Uncounted {
                with_counted_text: false,
            },
            (
                Self::Empty,
                ControllerDraftEdit::Erased(_) | ControllerDraftEdit::EditedUncounted,
            ) => Self::Empty,
            (Self::Empty, ControllerDraftEdit::Inserted(text)) => Self::Counted(text),
            (Self::Counted(mut text), ControllerDraftEdit::Erased(count)) => {
                text.erase(count);
                if text.chars() == 0 {
                    Self::Empty
                } else {
                    Self::Counted(text)
                }
            }
        }
    }
}

impl TerminalReplay {
    pub fn observe_agent_runtime_state(
        &mut self,
        observation: AgentRuntimeObservation,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        self.observe_agent_runtime_state_at(observation, Instant::now())
    }

    pub(super) fn observe_agent_runtime_state_at(
        &mut self,
        observation: AgentRuntimeObservation,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        validate_agent_runtime_observation(observation)?;
        // Process inspection can prove that a provider exists, but not that
        // its active turn is idle. Its running/waiting observation is only an
        // initial baseline; a typed controller or provider fact is stronger.
        if observation.source == AgentRuntimeStateSource::ProcessLifecycle
            && observation.lifecycle == AgentRuntimeLifecycle::Running
            && observation.activity == AgentRuntimeActivity::Waiting
            && (self.agent_runtime_state.is_some() || self.pending_turn_completion.is_some())
        {
            return Ok(None);
        }
        if observation.lifecycle == AgentRuntimeLifecycle::Exited {
            self.compaction = None;
        }
        let working_observation = observation.activity == AgentRuntimeActivity::Working;
        let controller_submit =
            observation.source == AgentRuntimeStateSource::ControllerInput && working_observation;
        let acknowledges_input = matches!(
            observation.source,
            AgentRuntimeStateSource::ProviderEvent | AgentRuntimeStateSource::OrchestrationEvent
        );
        // A launch may report work before process inspection names it.
        // A submit can reach us before the next tick folds that work.
        let continuing = controller_submit && self.program_work_rest(now).is_some();
        let counts_held_turn = self.exit_counts_held_turn(&observation);
        let projection = self.fold_agent_runtime_observation(
            observation,
            counts_held_turn,
            acknowledges_input,
            now,
        )?;
        if counts_held_turn {
            self.pending_turn_completion = None;
        }
        // A typed runtime observation supersedes an Escape the Host saw: the
        // provider, its process or a controller submit now says what the turn
        // did. A repeated process-inspection baseline returned above instead.
        self.interrupt_requested = false;
        self.line_view.startup.started |= acknowledges_input && working_observation;
        let released =
            acknowledges_input && self.acknowledge_provider_report(working_observation, true);
        // A repeated controller-submit remains a fresh acknowledgement even
        // when the projection is a no-op. Commit these related mutations only
        // after the fallible fold so revision exhaustion cannot erase pending
        // input after bytes already crossed the PTY boundary.
        if controller_submit {
            self.program_status.controller_submitted(continuing);
            self.rest_beside_turn = None;
            self.pending_controller_input = PendingControllerInput::None;
            // A controller-owned successor is newer than an uncommitted
            // provider completion even when `working` is a projection no-op.
            self.retire_pending_turn_completion();
        }
        let projection = if released {
            self.republish_presentation(now)?.or(projection)
        } else {
            projection
        };
        // Legacy controller estimates and semantic working observations share
        // one revision-fenced deadline. Repeated observations refresh that
        // deadline; later accepted state supersedes it. Semantic sessions do
        // not enter this path for controller submits.
        self.working_deadline = if working_observation {
            self.default_working_deadline(now)
        } else {
            None
        };
        if observation.source == AgentRuntimeStateSource::ProcessLifecycle
            && observation.lifecycle == AgentRuntimeLifecycle::Running
        {
            return Ok(self.follow_program_work(now)?.or(projection));
        }
        Ok(projection)
    }

    pub(super) fn default_working_deadline(&self, now: Instant) -> Option<WorkingDeadline> {
        let expires_at = now
            .checked_add(Duration::from_millis(DEFAULT_WORKING_TTL_MS))
            .unwrap_or(now);
        self.agent_runtime_state
            .as_ref()
            .map(|current| WorkingDeadline {
                expires_at,
                state_revision: current.revision,
            })
    }

    /// Records that a controller operation may have reached the PTY. This
    /// consumes fresh-prompt authority without inventing a pending draft for
    /// control-only traffic. Keys pressed before the provider reported
    /// anything can only answer what it shows before its prompt (Claude
    /// Code's folder-trust question, its Code Mode offer) or type into a
    /// prompt it has not reported; its first report settles which
    /// (`acknowledge_provider_report`). After a report that came before an
    /// expected first-run question was answered (#2398), such keys (an
    /// arrow, Enter, Escape) still answer that question while it may show:
    /// they take nothing from the brief. Typed text stays the person's own
    /// prompt (`apply_controller_draft_edit`).
    pub fn record_controller_write(&mut self) {
        if self.provider_start == ProviderStart::Ready {
            if !self.start_held() {
                self.spend_fresh_prompt();
            }
        } else {
            self.input_before_provider_start = true;
        }
        self.program_status.key_reached_program();
    }

    /// A fresh brief's one attempt is used up, whatever the provider has
    /// reported: by the person's typed text, or by a sender's admitted write.
    pub(super) fn spend_fresh_prompt(&mut self) {
        self.fresh_agent_prompt_consumed = true;
    }

    /// Records draft-capable user input only after the PTY accepted it, when
    /// the Host cannot count what that input put into the line. Such input
    /// never empties the line, so no held prompt is released.
    pub fn record_controller_input(&mut self) {
        self.program_status.key_reached_program();
        self.apply_controller_draft_edit(
            ControllerDraftEdit::InsertedUncounted,
            ProgramStatusRead::Unsettled,
        );
    }

    /// Records one accepted edit of the unsubmitted line. This is
    /// intentionally independent of terminal output sequencing: line editors
    /// may retain or erase a draft without echoing it, and automatic
    /// replacement must preserve that invisible state. The Host therefore
    /// counts only what it wrote. A count that returns to zero is an empty
    /// prompt again, which releases draft-guarded automation, the
    /// pending-input fact and held agent prompts alike; input the Host
    /// cannot follow holds them until the next accepted submit, or until the
    /// screen shows the line empty (`line_reading`). A key a dialog surely
    /// took is no edit of the line (`key_the_dialog_takes`). Returns the
    /// projection to publish when released prompts leave it, or when the
    /// draft that holds them changed (`held_prompts.draft`).
    pub fn record_controller_draft_edit(
        &mut self,
        edit: ControllerDraftEdit,
        read: ProgramStatusRead,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        self.program_status.key_reached_program();
        match self.key_the_dialog_takes(&edit, read) {
            Some(DialogKey::MayAnswer) => {
                self.line_view.submitted_nothing();
                return self.fold_controller_submit(SubmittedInput::DialogAnswer, None, None, read);
            }
            Some(DialogKey::Chooses) => return Ok(None),
            None => {}
        }
        self.apply_controller_draft_edit(edit, read);
        if !self.held_agent_prompts.holds_any() {
            return Ok(None);
        }
        self.republish_presentation(Instant::now())
    }

    fn apply_controller_draft_edit(&mut self, edit: ControllerDraftEdit, read: ProgramStatusRead) {
        // A key a card offers may answer the card instead of reaching the
        // line, so the Host cannot count it (`choice_keys`).
        let card = self.card_offering(&edit);
        let edit = if card.is_some() {
            ControllerDraftEdit::InsertedUncounted
        } else {
            edit
        };
        // An uncounted key while a dialog holds the keys, read settled,
        // begins no conversation, so a fresh agent's brief keeps its one
        // attempt: it chooses in that dialog (an arrow picking an option),
        // or, after an answer nothing took up yet, may recall a line that
        // only a later Enter, a prompt, could submit.
        // Before any state or dialog report, a counted line can still be
        // erased or turn out to be an option number. Settle it on Enter
        // or at the first report, while the draft protects the line.
        let startup_line = self.before_startup_answer()
            && !matches!(
                self.unsubmitted_controller_draft,
                ControllerDraft::Uncounted { .. }
            );
        // After an answer, Up at the prompt can already recall a line,
        // even if the program acknowledged Enter before the first report.
        let may_recall = self.provider_start == ProviderStart::Unreported
            && self.past_start_question
            && !self.start_held()
            && self.keys_reach_line_editor()
            && edit == ControllerDraftEdit::InsertedUncounted;
        if (may_recall || (matches!(edit, ControllerDraftEdit::Inserted(_)) && !startup_line))
            && !self.sign_in_takes_text(Instant::now())
        {
            self.spend_fresh_prompt();
        } else if !(edit.is_uncounted()
            && read == ProgramStatusRead::Settled
            && self.terminal_dialog_open())
        {
            self.record_controller_write();
        }
        let inserts = edit.may_insert();
        let after = self.unsubmitted_controller_draft.clone().apply(edit);
        self.change_controller_draft(after);
        self.key_reached_line(inserts);
        if let Some(card) = card {
            self.line_view.offered_by(card);
        }
    }

    /// Changes the draft estimate and the pending-input fact with it: input
    /// on an empty line is a pending draft, and a draft back to an empty line
    /// returns to the wait of the submit it followed, if any.
    pub(super) fn change_controller_draft(&mut self, after: ControllerDraft) {
        let before_empty = self.unsubmitted_controller_draft.is_empty();
        let after_empty = after.is_empty();
        self.replace_controller_draft(after);
        self.pending_controller_input = match (self.pending_controller_input, after_empty) {
            (PendingControllerInput::None, false) => PendingControllerInput::Draft {
                after_unacknowledged_submit: None,
            },
            (PendingControllerInput::Submitted(submit), false) => PendingControllerInput::Draft {
                after_unacknowledged_submit: Some(submit),
            },
            (
                PendingControllerInput::Draft {
                    after_unacknowledged_submit,
                },
                true,
            ) if !before_empty => after_unacknowledged_submit.map_or(
                PendingControllerInput::None,
                PendingControllerInput::Submitted,
            ),
            (pending, _) => pending,
        };
    }

    /// Replaces the draft estimate; a different draft is a new revision,
    /// so a decision made about the old one is refused
    /// (`draft_resolution_admitted`). A line that leaves an empty prompt
    /// starts where the cursor stands, before the program draws the key.
    fn replace_controller_draft(&mut self, draft: ControllerDraft) {
        if draft == self.unsubmitted_controller_draft {
            return;
        }
        if draft.is_empty() {
            self.line_view.clear();
        } else if self.unsubmitted_controller_draft.is_empty() {
            self.line_view.start(self.line_anchor_now());
        }
        self.draft_revision = super::draft_resolution::next_draft_revision();
        self.unsubmitted_controller_draft = draft;
        self.draft_unfollowed_key = false;
    }

    #[must_use]
    pub fn has_pending_controller_input(&self) -> bool {
        self.pending_controller_input != PendingControllerInput::None
    }

    /// Whether input of the person's keeps an agent prompt from going in: it
    /// is still pending, or what their last Enter opened may stand where the
    /// prompt was (`person_enter`). So does a sender's message left on the line
    /// (`left_message`).
    pub(super) fn person_input_holds_prompt(&self) -> bool {
        self.has_pending_controller_input()
            || self.person_enter_holds_keys()
            || self.message_left_on_line()
    }

    /// Whether all of the person's input that holds an agent prompt back is
    /// their last Enter, in a wait that something other than the person ends
    /// as things stand `now`: nothing they typed since stands unsent, the
    /// Enter's wait ends as the program stands (`submit_wait_end`), and the
    /// prompt shows again where the Enter may have opened something
    /// (`person_enter_sees_prompt`). A turn the Enter began, whether the
    /// program goes on from a dialog it answered or works since, leaves the
    /// agent at work, so a prompt waits for it only where its provider takes
    /// input while it works (`takes_input_while_working`).
    pub(super) fn only_their_enter_holds_prompt(
        &self,
        takes_input_while_working: bool,
        now: Instant,
    ) -> bool {
        if self.message_left_on_line() {
            return false;
        }
        let submit_ends = match self.pending_controller_input {
            PendingControllerInput::Draft { .. } => return false,
            PendingControllerInput::Submitted(_) => match self.submit_wait_end(now) {
                // Nothing the program drew since the Enter can have opened
                // anything yet.
                Some(SubmitWaitEnd::Unanswered) => return true,
                Some(SubmitWaitEnd::EmptyPrompt) => true,
                Some(SubmitWaitEnd::DialogLeft) => {
                    !self.program_worked_since_submit() || takes_input_while_working
                }
                Some(SubmitWaitEnd::TurnReport) => takes_input_while_working,
                None => false,
            },
            PendingControllerInput::None => true,
        };
        submit_ends && (!self.person_enter_holds_keys() || self.person_enter_sees_prompt())
    }

    /// Whether draft-capable input reached the PTY after its last submit
    /// without every counted character being erased again. Line editors may
    /// erase text without echoing it, so input the Host cannot count
    /// conservatively remains pending until the next accepted submit, or
    /// until the screen shows the line empty (`line_reading`).
    #[must_use]
    pub fn has_unsubmitted_controller_draft(&self) -> bool {
        !self.unsubmitted_controller_draft.is_empty()
    }

    /// Republishes the agent projection after a fact from the terminal side
    /// changed: the program's own status, the prompts the person's input
    /// holds, what became of a brief left with the Host, a person-wait the
    /// Host raises (see `person_wait`) coming due or ending, or whether a
    /// raised approval's or question's dialog takes an answer from outside
    /// the terminal (`answerable`). Only those and the ordering
    /// fields move. Nothing the provider reported about the turn has changed,
    /// so every revision-fenced decision (a settling turn completion, a
    /// working lease) moves to the new revision instead of being superseded
    /// by it. Semantic idle age stays put, unless such a person-wait was
    /// raised or ended.
    pub(super) fn republish_presentation(
        &mut self,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        self.release_unheld_prompts();
        self.follow_question_wait();
        let Some(current) = &self.agent_runtime_state else {
            return Ok(None);
        };
        let program_status = self.program_status_projection(current.lifecycle);
        let held_prompts = self.held_prompts_projection(current.lifecycle, now);
        let fresh_prompt = self.fresh_prompt_projection(current.lifecycle);
        let wait_changes = self.raised_wait_changes(now);
        if current.program_status == program_status
            && current.held_prompts == held_prompts
            && current.fresh_prompt == fresh_prompt
            && !self.agent_runtime_state().is_some_and(|published| {
                published.attention == AgentRuntimeAttention::None
                    && published.quiet_since_unix_ms != self.quiet_since(now)
            })
            && !self.compaction_changed()
            && !self.limit_menu_changed()
            && !wait_changes
            && !self.offered_dialog_changes(now)
        {
            return Ok(None);
        }
        let previous = current.revision;
        let revision = previous
            .checked_add(1)
            .ok_or(TerminalReplayError::StateRevisionExhausted)?;
        let projection = AgentRuntimeStateProjection {
            revision,
            observed_through_output_seq: self.output_seq,
            program_status,
            held_prompts,
            fresh_prompt,
            ..current.clone()
        };
        if let Some(deadline) = self
            .working_deadline
            .as_mut()
            .filter(|deadline| deadline.state_revision == previous)
        {
            deadline.state_revision = revision;
        }
        if let Some(pending) = self
            .pending_turn_completion
            .as_mut()
            .filter(|pending| pending.state_revision == Some(previous))
        {
            pending.state_revision = Some(revision);
        }
        self.agent_runtime_state = Some(projection);
        if wait_changes || self.compaction_changed() {
            self.agent_runtime_changed_at = Some(now);
        }
        Ok(self.publish_agent_runtime_state(now))
    }

    pub(super) fn compacting_since(&self) -> Option<u64> {
        self.compaction?.since_ms
    }

    pub(super) fn observe_compaction(
        &mut self,
        report: &AgentStateReportObservation,
        now: Instant,
    ) {
        use crate::local_protocol::AgentCompaction;
        match report.compaction {
            Some(AgentCompaction::Pending | AgentCompaction::Started) => {
                let active = self.compaction.get_or_insert(Compaction {
                    began: now,
                    since_ms: None,
                    line: CompactionLine::Unseen,
                    checked: None,
                    holds_submit: false,
                });
                if report.compaction == Some(AgentCompaction::Started) && active.since_ms.is_none()
                {
                    active.began = now;
                    active.since_ms = Some(super::unix_ms_now());
                    active.holds_submit = report.activity == AgentRuntimeActivity::Waiting
                        && self
                            .pending_controller_input
                            .unacknowledged_submit()
                            .is_some();
                }
            }
            Some(AgentCompaction::Ended) => self.finish_compaction(),
            // Preparation spans tool calls. A new turn, its end or a provider
            // wait supersedes it. A child tool speaks only for the child.
            None if report.reports_only_background_work() && !report.ends_foreground_turn() => {}
            None if report.reports_own_turn_work()
                && !self.begins_turn(report)
                && self.compacting_since().is_none() => {}
            None => self.finish_compaction(),
        }
    }

    pub(super) fn finish_compaction(&mut self) {
        if self
            .compaction
            .take()
            .is_some_and(|active| active.holds_submit)
        {
            self.acknowledge_provider_report(false, true);
        }
    }

    pub(super) fn advance_compaction(&mut self, now: Instant) {
        use CompactionLine::*;
        let Some(mut active) = self.compaction else {
            return;
        };
        if now.saturating_duration_since(active.began) >= Duration::from_secs(45 * 60) {
            self.finish_compaction();
            return;
        }
        if active.checked == Some(self.output_seq) && active.line != MissingOnce {
            return;
        }
        if self.synchronized_update.is_open() {
            return;
        }
        active.checked = Some(self.output_seq);
        match self.claude_compaction_line() {
            Some(true) => {
                if active.since_ms.is_none() {
                    active.began = now;
                    active.since_ms = Some(super::unix_ms_now());
                }
                active.line = Visible;
            }
            // Claude may redraw the prompt before the spinner. Require
            // two looks at a complete box after actually seeing the line.
            Some(false) if active.line == Visible => active.line = MissingOnce,
            Some(false) if matches!(active.line, MissingOnce | Escaped) => {
                return self.finish_compaction();
            }
            None if active.line == MissingOnce => active.line = Visible,
            _ => {}
        }
        self.compaction = Some(active);
    }

    /// Claude Code 2.1.358 draws a status block above its input box.
    /// Stop at the first transcript entry. An incomplete view is inconclusive.
    fn claude_compaction_line(&self) -> Option<bool> {
        let mut rows = (0..self.terminal.size().0).rev().map(|row| {
            self.terminal
                .row_cells(row)
                .ok()
                .map(|cells| super::approval_dialog::text_of(&cells))
        });
        let rule =
            |line: &str| line.starts_with("───") && line.trim_end().chars().all(|c| c == '─');
        // Skip trailing space and up to two status rows below the box.
        let mut footer = 0;
        let mut prompt_below = false;
        loop {
            let row = rows.next()??;
            if rule(&row) {
                break;
            }
            prompt_below = row.starts_with('❯');
            if !row.trim().is_empty() {
                footer += 1;
                if footer > 2 {
                    return None;
                }
            }
        }
        // A screen may end at the prompt itself, before the lower rule.
        // The prompt may also contain a hint about a queued message.
        if !prompt_below && (!rows.next()??.starts_with('❯') || !rule(&rows.next()??)) {
            return None;
        }
        for row in rows.take(20) {
            let row = row?;
            let text = row.trim_end();
            if let Some(result) = text.trim_start().strip_prefix('⎿') {
                let result = result.trim_start();
                if result == "Compaction canceled." || result.starts_with("Compacted (") {
                    return Some(false);
                }
                continue;
            }
            // Wrapped tips, notices and tasks can all intervene.
            if text.is_empty() || text.starts_with(char::is_whitespace) {
                continue;
            }
            return Some(
                // On Linux Claude draws `*` where macOS shows `✳`.
                text.strip_prefix(['·', '✢', '✳', '*', '✶', '✻', '✽'])
                    .and_then(|s| s.strip_prefix(" Compacting conversation…"))
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(" (")),
            );
        }
        None
    }

    pub(super) fn compaction_changed(&self) -> bool {
        self.compacting_since()
            != self
                .agent_runtime_state()
                .and_then(|state| state.compacting_since_unix_ms)
    }

    pub(super) fn publish_compaction(
        &mut self,
        now: Instant,
    ) -> Result<AgentStateReportFold, TerminalReplayError> {
        Ok(self
            .republish_presentation(now)?
            .map_or(AgentStateReportFold::NoOp, |state| {
                AgentStateReportFold::Applied(Box::new(state))
            }))
    }

    /// Whether the terminal's input is its person's right now: they typed
    /// text they have not submitted, the program has not taken a sender's last
    /// message (`left_message`), or the keys are theirs
    /// (`keys_held_for_person_at`). Text and Enter written now would merge into
    /// their draft or that message, answer for them or go before their brief,
    /// so draft-guarded input waits for this.
    #[must_use]
    pub fn input_reserved_for_person(&self) -> bool {
        self.input_reserved_for_person_at(Instant::now())
    }

    pub(super) fn input_reserved_for_person_at(&self, now: Instant) -> bool {
        self.has_unsubmitted_controller_draft()
            || self.sent_message_untaken(now)
            || self.editor_holds_input()
            || self.keys_held_for_person_at(now)
    }

    /// Whether a draft-guarded write within `scope` waits now: for all of the
    /// person's hold, or for all but their draft.
    #[must_use]
    pub fn input_reserved_within(&self, scope: DraftGuardScope) -> bool {
        let now = Instant::now();
        match scope {
            // --ignore-draft may join a draft only where the same write's
            // Enter submits both. Gemini and OpenClaude need the paste alone
            // for recovery. Hermes needs its paste token and Goose needs a
            // live readline prompt. Qwen accepts short messages, while a collapsed
            // paste still requires its own empty editor before the first byte.
            DraftGuardScope::OverDraft
                if matches!(
                    self.paste_editor(),
                    None | Some(PasteEditor::Qwen | PasteEditor::Startup(_))
                ) =>
            {
                self.keys_held_for_person_at(now)
            }
            DraftGuardScope::Whole | DraftGuardScope::OverDraft => {
                self.sender_editor_pending() || self.input_reserved_for_person_at(now)
            }
            // The key is for the last message itself, so it doesn't wait until
            // the program has taken that.
            DraftGuardScope::QueuedPrompt => {
                self.has_unsubmitted_controller_draft()
                    || self.editor_holds_input()
                    || self.keys_held_for_person_at(now)
                    || !self.queued_line_cleared(now)
                    || self.pending_controller_input
                        != PendingControllerInput::Submitted(SubmittedInput::QueuedPrompt)
                    || !self.working_prompt()
            }
        }
    }

    /// Whether the keys are the person's, whatever they typed: the provider
    /// reports a question or approval prompt it has not moved past and the
    /// keys still go to it (`has_open_provider_prompt`), a dialog holds them
    /// (`dialog_holds_keys`), a first-run question the provider shows
    /// before it says anything may be on screen (`start_held`),
    /// what their last Enter opened may stand where the prompt was
    /// (`person_enter_holds_keys`), or the brief they started the agent with is
    /// still on its way (`fresh_prompt_on_its_way`). A write over their draft
    /// still waits for this: an Enter would answer for them or go before their
    /// brief.
    pub(super) fn keys_held_for_person_at(&self, now: Instant) -> bool {
        self.has_open_provider_prompt()
            || self.dialog_holds_keys()
            || self.start_held()
            || self.person_enter_holds_keys()
            || self.fresh_prompt_on_its_way(now)
    }

    /// Records that a bare Escape reached the PTY. While the provider reports
    /// an unfinished turn, that keypress may interrupt it, and Claude Code
    /// runs no hook for an interrupt, so the turn's working lease would
    /// otherwise refuse every prompt until a later turn reports. (Work that
    /// went on from an answered prompt ends once the program is `idle`; see
    /// `provider_prompt`. So does any turn of a program whose adapter says
    /// that its rest ends one; see `unreported_end`.) The Host does not guess
    /// the provider's state from the key: the projection stays `working` and
    /// semantic quiescence stays blocked, but agent prompt admission treats the prompt as able to take input
    /// until the next provider report or accepted submit. An Escape that
    /// closed a menu instead therefore only widens admission; it never makes
    /// the pane look idle. An Escape may also dismiss a dialog the
    /// program reports open, which ends a raised wait for it, or close the
    /// confirmation of a sign-in (see `terminal_dialog`); returns the
    /// projection to publish then.
    pub fn record_controller_interrupt_request(
        &mut self,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        self.record_controller_interrupt_key_at(InterruptKey::Escape, Instant::now())
    }

    pub(crate) fn record_controller_interrupt_key_at(
        &mut self,
        key: InterruptKey,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let dialog = self.drawn_dialog_kind();
        if dialog.is_some() || !self.terminal_dialog_open() {
            self.program_status.drawn_interrupt(key, dialog, now);
        }
        // Ctrl+C has no effect on hook-based prompt admission or Escape
        // handling. Keep the normal non-inserting edit in every program.
        if key == InterruptKey::ControlC {
            return self.record_controller_non_inserting_key();
        }
        if !self.startup_dialog_open() {
            self.record_controller_write();
        }
        self.record_unfollowed_draft_key();
        if self.agent_runtime_state.as_ref().is_some_and(|state| {
            state.source == AgentRuntimeStateSource::ProviderEvent
                && state.lifecycle == AgentRuntimeLifecycle::Running
                && state.activity == AgentRuntimeActivity::Working
                && !state.background_work
        }) {
            self.interrupt_requested = true;
            self.queued_turn_interrupted();
            self.turn_origin.clear_current();
        }
        // Escape requests cancellation. Keep the submit and stop fence
        // until the next clear look at the box confirms the line is gone.
        if let Some(active) = self.compaction.as_mut().filter(|c| c.since_ms.is_some()) {
            active.line = CompactionLine::Escaped;
            active.checked = None;
        } else {
            self.finish_compaction();
        }
        self.count_key(|keys| keys.escapes = keys.escapes.saturating_add(1));
        self.person_answered_dialog(now);
        self.republish_presentation(now)
    }

    /// Records that key input from a controller reached the PTY: typing, a
    /// submit, Escape or any other keypress, but not focus or pointer
    /// reports. While an attention is raised, that input may have answered
    /// it, so no attention response is admitted for it any more. Nor does
    /// the Host write its own Enter for a sender once any key reached the line
    /// after theirs (`brief_submit`, `left_message`).
    pub fn record_controller_key_input(&mut self) {
        self.record_controller_key_input_at(Instant::now());
    }

    pub fn record_controller_key_input_at(&mut self, now: Instant) {
        self.note_limit_menu_person_key(now);
        self.forget_brief_submit();
        self.leave_sent_message_to_person();
        self.count_key(|keys| keys.pressed = keys.pressed.saturating_add(1));
        // That key ends a hook's wait for answers, before anything follows it.
        self.follow_question_wait();
    }

    /// Counts a key toward what it may answer: the attention raised now, and
    /// the limit the agent may still stand at behind a prompt
    /// (`dropped_prompt`).
    fn count_key(&mut self, count: impl Fn(&mut KeysSinceRaised)) {
        if self
            .agent_runtime_state()
            .is_some_and(|state| state.attention_id.is_some())
        {
            count(&mut self.keys_since_raised);
        }
        if let Some(behind) = self.limit_behind_prompt.as_mut() {
            count(&mut behind.keys);
        }
    }

    /// Whether `response` may be written now: the attention it names is still
    /// the current one, no key input reached the PTY since it was raised, the
    /// program's output is applied (a settled read, or, where the Host can not
    /// settle, a program that wrote nothing for `ANSWER_QUIET`), and its key
    /// goes to the dialog of the approval or question the person read
    /// (`takes_answer`). The caller checks under the serialized PTY writer, so
    /// nothing can interleave before the first byte. A provider's request
    /// takes its adapter's choices. The only Host-raised wait that takes a
    /// response is the resume menu, with its cursor still on the first option.
    #[must_use]
    pub fn attention_response_admitted(
        &self,
        response: &AttentionResponse,
        read: ProgramStatusRead,
        now: Instant,
    ) -> bool {
        let Some(key) = response.key.as_deref() else {
            return false;
        };
        if !self.output_applied(read, now) {
            return false;
        }
        // The Host raised this attention over the observed state. Recheck
        // the published identity and the live selection under the same lock.
        if let Some(state) = self.agent_runtime_state()
            && state.input_reason == Some(crate::local_protocol::AgentInputReason::ResumeChoice)
        {
            return matches!(key, "Enter" | "2")
                && state.attention_id.as_deref() == Some(response.expected_attention_id.as_str())
                && !self.keys_since_raised.any()
                && ((self.program_reports_blocked() && self.program_status.dialog_unanswered())
                    || self.start_obstacle_due(now) == Some(super::StartObstacle::Unnamed))
                && self.resume_choice() == Some(1);
        }
        self.attention_unanswered(&response.expected_attention_id)
            && self.takes_answer(key, response.arrived_at.min(now))
    }

    /// Whether what the program wrote by `now` counts as applied, so that a
    /// key goes to the dialog the Host sees: the read settled, or the program
    /// wrote nothing for `ANSWER_QUIET`. The one proof for an approval's
    /// answer and for the person's own keys (`read_without_settling`).
    pub(super) fn output_applied(&self, read: ProgramStatusRead, now: Instant) -> bool {
        read == ProgramStatusRead::Settled
            || self
                .last_output_at
                .is_none_or(|at| now.saturating_duration_since(at) >= ANSWER_QUIET)
    }

    /// How a Host that can not settle the program's output (Windows) read it
    /// before a write at `now`: `Settled` while the program reports a dialog
    /// open and was quiet (`output_applied`), as the Unix Host settles only
    /// while it sees a dialog. The confirmation of a sign-in proves nothing
    /// here, as no program report says it is still drawn.
    ///
    /// A key that may have closed the dialog is written before the program
    /// says so, and the program is still quiet right after it. What follows
    /// that key is then no answer of the same dialog
    /// (`dialog_awaits_its_answer`): text is the person's own, and an Enter
    /// after keys the Host can not count is a prompt (`submitted_input`).
    /// That holds until the provider acknowledges the key. From then on
    /// nothing tells the answered dialog from the prompt behind it, so being
    /// quiet proves nothing until the program reports its next dialog.
    #[must_use]
    pub fn read_without_settling(&self, now: Instant) -> ProgramStatusRead {
        let answer_acknowledged = !self.program_status.dialog_unanswered()
            && self
                .pending_controller_input
                .unacknowledged_submit()
                .is_none();
        if ((self.program_reports_blocked() && !answer_acknowledged)
            || self.startup_dialog_unanswered())
            && self.output_applied(ProgramStatusRead::Unsettled, now)
        {
            ProgramStatusRead::Settled
        } else {
            ProgramStatusRead::Unsettled
        }
    }

    /// Whether `response` waits at `now` before its key is written: the
    /// dialog it answers took an answer only a moment ago, and the program
    /// could drop the key (`APPROVAL_ANSWER_DELAY`). It is admitted again
    /// once it waited (`attention_response_admitted`).
    #[must_use]
    pub fn attention_response_waits(&self, response: &AttentionResponse, now: Instant) -> bool {
        self.attention_response_ready_at(response)
            .is_some_and(|ready_at| now < ready_at)
    }

    /// When `response` may be written, if it waits for that at all; see
    /// `attention_response_waits`.
    #[must_use]
    pub fn attention_response_ready_at(&self, response: &AttentionResponse) -> Option<Instant> {
        response.key.as_ref()?;
        self.answer_ready_at(&response.expected_attention_id)
    }

    /// Whether a bare Escape reached a provider-reported working turn that no
    /// later provider report or accepted submit has superseded.
    #[must_use]
    pub fn has_interrupt_request(&self) -> bool {
        // A screen can explain a cancelled answer, never authorize input.
        self.interrupt_requested && self.provider_reports_turns()
    }

    pub(crate) fn is_semantically_quiescent(&self) -> bool {
        !self.has_pending_controller_input()
            && !self.interrupt_requested
            && self
                .agent_runtime_state()
                .is_some_and(|state| state.is_semantically_quiescent())
    }

    /// Whether a fenced stop whose caller accepts ending scheduled work may
    /// end the provider here: its turn ended with nothing running and only
    /// prompts it scheduled pending, no input is pending at the prompt and no
    /// Escape is outstanding. The program also says when that is over: it
    /// shows a dialog, or takes up a scheduled prompt, which it reports ahead
    /// of the provider.
    pub(crate) fn is_scheduled_work_stop_boundary(&self) -> bool {
        !self.has_pending_controller_input()
            && !self.interrupt_requested
            && !self.terminal_dialog_open()
            && self.program_state() != Some(ProgramStatusState::Working)
            && self
                .agent_runtime_state()
                .is_some_and(AgentRuntimeStateProjection::is_settled_with_scheduled_work)
    }

    /// Whether a quiescence-fenced managed stop may end the provider here:
    /// it is semantically quiescent, its turn settled on a provider error,
    /// typed or not, or it is stopped at a gate such as an expired sign-in,
    /// and nobody has answered that yet. Some providers report nothing until
    /// their first turn (#1925): one whose program says that it is idle there,
    /// or shows only a resumed open review freed by `NamedTurn::Resumed` before
    /// any input (not a plain `done` from a turn whose background work is
    /// unknown), may end too, unless its brief still waits. Input pending at
    /// the prompt, an Escape that may have interrupted a turn, or key input
    /// since it was raised (a person may be answering it in the terminal)
    /// keeps the session, except an Escape that only cancelled a limit's wait.
    /// Semantic idle age on the wire stays quiescence-only.
    pub(crate) fn is_stop_boundary(&self) -> bool {
        if self.program_reports_work() {
            return false;
        }
        self.is_semantically_quiescent()
            || (!self.has_pending_controller_input()
                && !self.interrupt_requested
                && self.agent_runtime_state().is_some_and(|state| {
                    ((state.is_settled_turn_failure() || state.is_settled_startup_gate())
                        && (!self.keys_since_raised.any() || self.escape_cancelled_limit_wait()))
                        || (state.attention == AgentRuntimeAttention::None
                            && self.awaited_fresh_prompts == 0
                            && self.held_fresh_prompt.is_none()
                            && !self.may_have_left_work
                            && (self.program_state() == Some(ProgramStatusState::Idle)
                                || self.program_status.is_resumed_open_review())
                            && self.rests_before_its_first_report())
                }))
    }

    /// Whether all that was pressed at the provider's limit is one Escape,
    /// which answers nothing there: it cancels the wait for the reset that
    /// Claude Code shows, and the program rests. A second one may have opened
    /// Claude Code's rewind, a dialog its program status does not report.
    fn escape_cancelled_limit_wait(&self) -> bool {
        self.keys_since_raised.one_escape()
            && self.program_rests()
            && self
                .agent_runtime_state()
                .is_some_and(AgentRuntimeStateProjection::is_settled_at_provider_limit)
    }

    /// The provider's foreground stopped on its login: its turn settled on a
    /// usage or rate limit, or it waits at its sign-in. Background work it
    /// started on that login meets the same stop, so its reports never move
    /// the foreground on. After any other failure that work can still run,
    /// and it keeps the session busy. Reads the observed projection, as the
    /// fold it decides does: the confirmation of a sign-in may stand over the
    /// limit in the published one.
    pub(super) fn stopped_on_its_login(&self) -> bool {
        self.agent_runtime_state.as_ref().is_some_and(|state| {
            state.is_settled_at_provider_limit()
                || (state.is_settled_startup_gate()
                    && state.startup_gate == Some(AgentStartupGate::Login))
        })
    }

    /// What the running provider does at rest with nothing to attend to,
    /// when no turn's end says what is left: it waits, or the work the last
    /// turn's end left runs on beside its ready prompt. A turn the person
    /// interrupts reports no end: Claude Code runs no hook for it, and the
    /// cron jobs, wakeups and shells left before it outlive it (#1714).
    pub(super) fn at_rest(&self) -> (AgentRuntimeActivity, bool) {
        if self.turn_left_work {
            (AgentRuntimeActivity::Working, true)
        } else {
            (AgentRuntimeActivity::Waiting, false)
        }
    }

    /// Remembers what the turn `report` ends left (`work_left_by_turn`).
    pub(super) fn remember_turn_end(&mut self, report: &AgentStateReportObservation) {
        if let Some(left) = report.work_left_by_turn() {
            self.turn_left_work = left;
            self.may_have_left_work = false;
        }
    }

    /// Remembers work the turn that `report`, overtaken by a later event,
    /// ends left: it may still run. Nothing it says ends work, since a newer
    /// report may already have said what is left.
    pub(super) fn remember_overtaken_turn_end(&mut self, report: &AgentStateReportObservation) {
        self.turn_left_work |= report.work_left_by_turn() == Some(true);
    }

    /// The gate the running provider last reported it is stopped at, such
    /// as its sign-in. It lasts for the attention episode it arrived with
    /// and is never inferred from terminal output.
    #[must_use]
    pub fn agent_startup_gate(&self) -> Option<AgentStartupGate> {
        self.agent_runtime_state
            .as_ref()
            .filter(|state| state.lifecycle == AgentRuntimeLifecycle::Running)
            .and_then(|state| state.startup_gate)
    }

    /// Whether a report says the provider moved past the gate it is stopped
    /// at now. A report naming any other gate, or arriving while no gate is
    /// current, resolves nothing: an approval, a question or an error is
    /// not a gate, and outlives it.
    pub(super) fn resolves_current_startup_gate(
        &self,
        report: &AgentStateReportObservation,
    ) -> bool {
        report
            .resolved_startup_gate
            .is_some_and(|gate| self.agent_startup_gate() == Some(gate))
    }

    /// Whether a report says only that the running provider signed in,
    /// at no gate it is stopped at: a person ran its sign-in themselves
    /// (Claude Code's `/login`, to switch accounts or before any turn failed
    /// on it). That proves the provider took up the submit that opened the
    /// sign-in and that its confirmation now holds the keys. Everything else
    /// the Host observes stands: an approval, a question or an error is the
    /// provider's own and outlives it, and a report that waits says nothing
    /// of a turn or of background work it did not see.
    pub(super) fn signs_in_at_no_gate(&self, report: &AgentStateReportObservation) -> bool {
        report.resolved_startup_gate.is_some()
            && !self.resolves_current_startup_gate(report)
            && report.activity == AgentRuntimeActivity::Waiting
            && report.attention == AgentRuntimeAttention::None
            && !report.turn_completed
            && !report.background_work
            && self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|state| state.lifecycle == AgentRuntimeLifecycle::Running)
    }

    /// Whether a report says that the person signed in at the provider's
    /// onboarding, ahead of its start: Claude Code reports that sign-in seconds
    /// before its session starts, with more screens to answer in between. It
    /// shows no start.
    pub(super) fn signs_in_before_start(&self, report: &AgentStateReportObservation) -> bool {
        self.provider_start == ProviderStart::Unreported && self.signs_in_at_no_gate(report)
    }

    /// Folds a report that `signs_in_at_no_gate`: its confirmation opens,
    /// raised as a terminal dialog unless an approval or a question stands, and
    /// the submit nothing acknowledged yet was taken up.
    pub(super) fn open_sign_in_confirmation(
        &mut self,
        report: &AgentStateReportObservation,
        now: Instant,
        arrival: ReportArrival,
    ) -> Result<AgentStateReportFold, TerminalReplayError> {
        let shows_start = !self.signs_in_before_start(report);
        let previous = self.sign_in_confirmation;
        self.sign_in_confirmation = SignInConfirmation::Open;
        let projection = self
            .republish_presentation(now)
            .inspect_err(|_| self.sign_in_confirmation = previous)?;
        if arrival == ReportArrival::Delivered {
            self.remember_report_causality(report);
        }
        let released = report.expected_observation.is_none()
            && self.acknowledge_provider_report(false, shows_start);
        let projection = if released {
            self.republish_presentation(now)?.or(projection)
        } else {
            projection
        };
        Ok(projection.map_or(AgentStateReportFold::NoOp, |projection| {
            AgentStateReportFold::Applied(Box::new(projection))
        }))
    }

    /// How long the agent has been idle, while it is known to be: a turn that
    /// may have left work running starts no idle time (`unreported_end`).
    pub(crate) fn semantic_idle_ms_at(&self, now: Instant) -> Option<u64> {
        if !self.is_semantically_quiescent()
            || self.may_have_left_work
            || self.program_reports_work()
        {
            return None;
        }
        let elapsed = now.checked_duration_since(self.agent_runtime_changed_at?)?;
        u64::try_from(elapsed.as_millis()).ok()
    }

    /// The program may be waiting for its first choice without reporting
    /// either a dialog or a process state.
    fn before_startup_answer(&self) -> bool {
        !self.has_agent_runtime_state()
            && self.program_state().is_none()
            && !self.past_start_question
    }

    /// A PTY submit consumes input authority, not provider activity. Retain
    /// the legacy bounded estimate only until a semantic reporter owns state.
    pub fn record_controller_submit(
        &mut self,
        write: SubmitWrite,
        read: ProgramStatusRead,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        self.record_controller_submit_with_origin(write, read, None)
    }

    /// Like [`Self::record_controller_submit`], with an explicit authorship
    /// override (for example, `Some(true)` for a person prompt delivered over
    /// the phone Chat tab's `AgentPrompt` lane, or `Some(false)` for scripted
    /// ordinary input like `hmux send-keys`).
    pub fn record_controller_submit_with_origin(
        &mut self,
        write: SubmitWrite,
        read: ProgramStatusRead,
        person_override: Option<bool>,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        self.record_written_submit(write, read, person_override, None)
    }

    pub(crate) fn record_written_submit(
        &mut self,
        write: SubmitWrite,
        read: ProgramStatusRead,
        person_override: Option<bool>,
        text: Option<&str>,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        // What the Enter answered depends on the line it submits, so read it
        // before the submit empties it.
        let (submitted, write) = match write {
            SubmitWrite::Queueable if self.working_prompt() => {
                (SubmittedInput::QueuedPrompt, SubmitWrite::Queueable)
            }
            SubmitWrite::Queueable => (SubmittedInput::Prompt, SubmitWrite::Admitted),
            _ => (self.submitted_input(write), write),
        };
        // A sender's write through an admission check, a brief among them,
        // and text submitted with its Enter use the fresh attempt up,
        // whatever the provider reported, unless its sign-in took the text.
        match write {
            SubmitWrite::Admitted
            | SubmitWrite::AdmittedEnter
            | SubmitWrite::Queueable
            | SubmitWrite::Brief
            | SubmitWrite::Resubmit => {
                self.spend_fresh_prompt();
            }
            SubmitWrite::OrdinaryEnter | SubmitWrite::OrdinaryText => {
                let startup_text = self.input_before_provider_start
                    && self.unsubmitted_controller_draft.has_counted_text()
                    && submitted != SubmittedInput::DialogAnswer;
                if (write == SubmitWrite::OrdinaryText || startup_text)
                    && !self.sign_in_takes_text(Instant::now())
                {
                    self.spend_fresh_prompt();
                }
            }
        }
        if matches!(
            submitted,
            SubmittedInput::Prompt | SubmittedInput::QueuedPrompt
        ) && (!matches!(
            write,
            SubmitWrite::OrdinaryEnter | SubmitWrite::AdmittedEnter
        ) || self.has_unsubmitted_controller_draft())
        {
            self.note_startup_submit();
        }
        let pressed_at = self.enter_reached_line(write);
        self.record_turn_origin_submit(write, submitted, person_override);
        self.follow_sent_message(
            write,
            pressed_at.as_ref(),
            text.filter(|_| person_override != Some(true)),
        );
        if self.submits_a_persons_line(write) {
            self.person_line_past_start(Instant::now());
        }
        self.fold_controller_submit(submitted, pressed_at, Some(write), read)
    }

    /// Whether the provider reports its turns, so that a submit waits for the
    /// report of the turn it starts.
    pub(super) fn provider_reports_turns(&self) -> bool {
        self.pending_turn_completion.is_some()
            || self.agent_runtime_state.as_ref().is_some_and(|state| {
                matches!(
                    state.source,
                    AgentRuntimeStateSource::ProviderEvent
                        | AgentRuntimeStateSource::OrchestrationEvent
                )
            })
    }

    /// Folds input that answered a dialog or submitted the line, which
    /// started at `pressed_at` if the Host could tell, and the `write` that
    /// carried it, if a submit did.
    fn fold_controller_submit(
        &mut self,
        submitted: SubmittedInput,
        pressed_at: Option<LineAnchor>,
        write: Option<SubmitWrite>,
        read: ProgramStatusRead,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let now = Instant::now();
        // A message sent meanwhile waits for its own acknowledgement.
        if let Some(active) = self.compaction.as_mut() {
            active.holds_submit = false;
        }
        let answered_startup_dialog = matches!(
            submitted,
            SubmittedInput::DialogAnswer | SubmittedInput::UncountedInDialog
        ) && self.startup_dialog_open();
        self.launch_conversation_in_doubt |=
            !answered_startup_dialog && submitted != SubmittedInput::DialogAnswer;
        self.person_answered_dialog(now);
        self.program_status.forget_turn();
        let provider_reports_turns = self.provider_reports_turns();
        // Nor does an Enter or choice key that answers a dialog, where the
        // provider reports any turn it does start (see
        // `acknowledge_provider_report`), or an unreported startup dialog
        // whose answer enters the composer rather than starting a turn.
        // Elsewhere the submit becomes the runtime's working state, which no
        // fresh brief waits through.
        if !answered_startup_dialog
            && !(submitted == SubmittedInput::DialogAnswer
                && read == ProgramStatusRead::Settled
                && provider_reports_turns)
        {
            self.record_controller_write();
        }
        // The submitted input no longer holds prompts back; their senders'
        // next attempts meet the turn it starts instead. What it released is
        // published below with anything else the submit changed.
        self.held_agent_prompts.release();
        self.interrupt_requested = false;
        self.note_person_enter(pressed_at.as_ref(), write, provider_reports_turns);
        if provider_reports_turns {
            self.remember_submit_over_turn(submitted);
            if submitted.may_be_a_prompt() {
                self.note_prompt_queued();
            }
            let prompt = pressed_at.as_ref().and_then(PromptFrame::around);
            self.note_program_at_submit(submitted, prompt, write, now);
        }
        // The PTY accepted the line. Even without a runtime state yet,
        // pending input now waits as a submit the first report can acknowledge.
        if provider_reports_turns || self.has_pending_controller_input() {
            self.pending_controller_input = self.pending_controller_input.submitted(submitted);
        }
        self.change_controller_draft(ControllerDraft::Empty);
        if provider_reports_turns || answered_startup_dialog {
            // Publishes the prompts it released or the dialog wait it ended.
            return self.republish_presentation(now);
        }
        if !self.has_agent_runtime_state() {
            return Ok(None);
        }
        match self.observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ControllerInput,
        ))? {
            None => self.republish_presentation(now),
            projection => Ok(projection),
        }
    }

    /// What an Enter accepted now answers. While a dialog holds the keys
    /// (`terminal_dialog_open`), an ordinary Enter on its own answers it, as
    /// choosing an option does, when the line it submits could not start a
    /// turn had the dialog already closed:
    /// - an empty line submits nothing;
    /// - a line only uncounted keys changed (an arrow choosing an option)
    ///   may hold a recalled history entry instead, so it answers only as
    ///   the first Enter since everything earlier was acknowledged. A second
    ///   one, Up and Enter after an answer, may be that recall reaching the
    ///   provider's prompt before the program's rest is ingested, so it is
    ///   `UncountedInDialog`;
    /// - before the first state, one digit may choose an option. Any other
    ///   counted text is a prompt.
    ///
    /// Text submitted as a prompt and anything admitted for a sender
    /// keep the stricter answer, whatever the program reports.
    fn submitted_input(&self, write: SubmitWrite) -> SubmittedInput {
        if write != SubmitWrite::OrdinaryEnter {
            return SubmittedInput::Prompt;
        }
        let startup = self.before_startup_answer() && self.has_unsubmitted_controller_draft();
        // Without a report to settle the person's Enter, Gemini must
        // actually show the question. A hook can be absent altogether,
        // or the first editor can be up while we still expect the hook.
        let dialog = if self.provider_start != ProviderStart::Ready
            && self.is_gemini()
            && !self.provider_reports_turns()
        {
            !self.synchronized_update.is_open() && self.gemini_start_question()
        } else {
            self.terminal_dialog_open() || self.start_held()
        };
        if !startup && !dialog {
            return SubmittedInput::Prompt;
        }
        match &self.unsubmitted_controller_draft {
            ControllerDraft::Empty => SubmittedInput::DialogAnswer,
            ControllerDraft::Counted(text) if startup && text.chars() == 1 && text.is_digits() => {
                SubmittedInput::DialogAnswer
            }
            ControllerDraft::Uncounted {
                with_counted_text: false,
            } => match self.pending_controller_input.unacknowledged_submit() {
                None => SubmittedInput::DialogAnswer,
                Some(_) => SubmittedInput::UncountedInDialog,
            },
            ControllerDraft::Uncounted {
                with_counted_text: true,
            }
            | ControllerDraft::Counted(_) => SubmittedInput::Prompt,
        }
    }

    /// Whether `write` submits a line of text a person wrote. A single
    /// character, digits, or a line with keys the Host cannot count in it may
    /// have picked options instead.
    fn submits_a_persons_line(&self, write: SubmitWrite) -> bool {
        match write {
            SubmitWrite::OrdinaryText => true,
            SubmitWrite::OrdinaryEnter => match &self.unsubmitted_controller_draft {
                ControllerDraft::Counted(text) => text.chars() > 1 && !text.is_digits(),
                ControllerDraft::Uncounted { .. } | ControllerDraft::Empty => false,
            },
            SubmitWrite::Admitted
            | SubmitWrite::AdmittedEnter
            | SubmitWrite::Queueable
            | SubmitWrite::Brief
            | SubmitWrite::Resubmit => false,
        }
    }

    /// What a key, folded as `edit`, does to a dialog that surely took it
    /// instead of the line. That is so only when the Host read the program
    /// settled before the key, so the dialog was open as far as the program
    /// had written, and no key since it opened may have answered or
    /// dismissed it (`dialog_awaits_its_answer`). A key the dialog took
    /// leaves the line as it was, so a digit that picked an option is no
    /// unsent draft once the dialog closed. Otherwise the key is the line's,
    /// as text that may stand after a close the Host has not read yet: a
    /// key after an answer, or text of more than one character, where the
    /// first may have answered and the rest reached the prompt. Text the
    /// person typed before the dialog opened stays theirs, and keys join it
    /// as before. A question the provider asks as it starts has a rule of
    /// its own (`start_question_takes`).
    fn key_the_dialog_takes(
        &self,
        edit: &ControllerDraftEdit,
        read: ProgramStatusRead,
    ) -> Option<DialogKey> {
        if !self.unsubmitted_controller_draft.is_empty() {
            return None;
        }
        if self.start_question_takes(edit) {
            return Some(DialogKey::MayAnswer);
        }
        if read != ProgramStatusRead::Settled || !self.dialog_awaits_its_answer() {
            return None;
        }
        match edit {
            ControllerDraftEdit::Inserted(text) => {
                text.single_character().map(|_| DialogKey::MayAnswer)
            }
            ControllerDraftEdit::InsertedUncounted => Some(DialogKey::Chooses),
            ControllerDraftEdit::Erased(_) | ControllerDraftEdit::EditedUncounted => None,
        }
    }

    pub(super) fn acknowledge_controller_submit(&mut self, acknowledgement: InputAcknowledgement) {
        // A program status change or a return to the same empty prompt
        // cannot account for an unseen paste. A report settling its own
        // submit can, even after the sender hold expired.
        if acknowledgement == InputAcknowledgement::ProviderReport
            && self.pending_controller_input.unacknowledged_submit() == Some(SubmittedInput::Prompt)
        {
            self.unseen_paste.take_if(|paste| paste.submitted);
        }
        self.pending_controller_input = self.pending_controller_input.acknowledged(acknowledgement);
        self.forget_taken_message(Instant::now());
        self.turn_origin_acknowledge(acknowledgement);
    }

    /// A provider or orchestration report applied after the submit, which
    /// acknowledges it. When a dialog answer is what waits, a report of a
    /// turn (working, or a turn completed) says that Enter started one after
    /// all: the dialog had closed, so the person began a conversation, and
    /// the authority the answer left a fresh brief is consumed. A prompt's
    /// turn says its line was typed at the provider's prompt (`LineView`).
    ///
    /// The provider's first report that shows it started settles the keys
    /// the person pressed before it: a report of a turn says they began the
    /// first conversation (or answered a startup screen before a launch-carried
    /// prompt ran), so the brief's attempt is used up and no pre-prompt Enter
    /// stands over a panel; one at rest says they answered what it showed
    /// before its prompt, so none of them stands at its prompt. A report that
    /// only says it is stopped at a startup gate shows no start.
    ///
    /// Returns whether settling this report released prompts that were held
    /// behind the person's input so the caller can republish the projection.
    pub(super) fn acknowledge_provider_report(
        &mut self,
        reports_turn: bool,
        shows_start: bool,
    ) -> bool {
        let held_before = self.held_agent_prompts.holds_any();
        if shows_start && self.provider_start != ProviderStart::Ready {
            if !reports_turn && self.startup_editor_pending() {
                if self.provider_start == ProviderStart::Unreported {
                    self.provider_start = ProviderStart::AwaitingEditor(Instant::now());
                }
            } else {
                self.finish_provider_start(reports_turn);
            }
        }
        if reports_turn {
            self.past_start_question = true;
            match self.pending_controller_input.unacknowledged_submit() {
                Some(SubmittedInput::DialogAnswer) => self.record_controller_write(),
                Some(
                    SubmittedInput::UncountedInDialog
                    | SubmittedInput::QueuedPrompt
                    | SubmittedInput::Prompt,
                ) => {
                    self.line_view.turn_started();
                }
                None => {}
            }
        }
        self.acknowledge_controller_submit(InputAcknowledgement::ProviderReport);
        self.person_enter_hears_provider();
        self.release_unheld_prompts();
        held_before && !self.held_agent_prompts.holds_any()
    }

    /// A launcher starts before its child can take input. Check the editor
    /// both while waiting and immediately before writing the first byte.
    pub(super) fn shows_startup_editor(&self, agent: AgentProvider) -> bool {
        if let Some(editor) = PasteEditor::for_provider(agent).filter(|e| e.requires_editor()) {
            return matches!(editor.read(self), Some(Editor::Empty));
        }
        !self.synchronized_update.is_open()
            && self.terminal.cursor_visible()
            && match agent {
                // The same framed placeholder must prove the editor empty
                // for both a launch brief and a later collapsed paste.
                AgentProvider::QwenCode => self.at_empty_qwen_editor(),
                _ => self
                    .cursor_row()
                    .is_ok_and(|row| row.at_launch_prompt(agent)),
            }
    }

    /// The hook may run before folder trust is answered or after the editor
    /// appears. Require that editor again when the writer takes the keys.
    pub(super) fn startup_editor_pending(&self) -> bool {
        if self.is_gemini() {
            // Only follow_startup_editor may finish the settle interval.
            // Admitting a brief a tick earlier would let finish_provider_start
            // acknowledge it as startup input before its first redraw.
            return self.provider_start != ProviderStart::Ready
                || self.synchronized_update.is_open()
                || self.line_view.gemini_brief_pending;
        }
        if self.sender_editor_pending() {
            return true;
        }
        self.provider_conversation_identity
            .as_ref()
            .is_some_and(|identity| identity.provider_id == AgentProvider::QwenCode.as_str())
            && !self.shows_startup_editor(AgentProvider::QwenCode)
    }

    pub(super) fn follow_startup_editor(&mut self, now: Instant) {
        if let Some(agent) = self.starting_editor()
            && !self.synchronized_update.is_open()
        {
            self.observe_startup_frame(agent, now);
        }
        if self.is_gemini() {
            if self.synchronized_update.is_open()
                || (self.provider_start == ProviderStart::Ready && self.fresh_agent_prompt_consumed)
            {
                return;
            }
            let question = self.gemini_start_question();
            self.follow_held_brief_question(question, now);
            let empty = !question && self.at_available_gemini_editor();
            let settled = self.line_view.observe_gemini_start(empty, now);
            // Time spent answering a question cannot settle the layout
            // or prove the resumed history arrived.
            let screen = if question {
                String::new()
            } else {
                self.screen_contents()
            };
            let drawn = !empty && !screen.trim().is_empty();
            let overdue = match self.provider_start {
                ProviderStart::Unreported => {
                    self.start_held()
                        && self.line_view.gemini_drawn.seen_for(
                            drawn,
                            GEMINI_SILENT_START_GRACE,
                            now,
                        )
                }
                ProviderStart::AwaitingEditor(reported) => {
                    self.line_view
                        .gemini_drawn
                        .seen_for(drawn, GEMINI_START_GRACE, now)
                        && now.saturating_duration_since(reported) >= GEMINI_START_GRACE
                }
                ProviderStart::Ready => {
                    self.line_view
                        .gemini_drawn
                        .seen_for(drawn, GEMINI_START_GRACE, now)
                }
            };
            self.line_view.gemini_brief_pending =
                self.gemini_resume_pending(&screen, now) || (!empty && !overdue);
            if self.provider_start == ProviderStart::Ready || self.line_view.gemini_brief_pending {
                return;
            }
            if (settled || !empty) && !self.editor_holds_input() {
                self.start_hold.end();
                self.finish_provider_start(false);
            }
            return;
        }
        if matches!(self.provider_start, ProviderStart::AwaitingEditor(_))
            && !self.startup_editor_pending()
        {
            self.finish_provider_start(false);
        }
    }

    fn finish_provider_start(&mut self, reports_turn: bool) {
        self.provider_start = ProviderStart::Ready;
        if self.input_before_provider_start {
            // What a sign-in took was submitted there, so text still unsent
            // now is the person's own, typed at the prompt.
            if reports_turn || self.unsubmitted_controller_draft.has_counted_text() {
                self.spend_fresh_prompt();
            }
            if !reports_turn {
                // Navigation during startup belongs to the dialog. Text typed
                // after its answer has already spent the brief and stays put.
                if !self.fresh_agent_prompt_consumed {
                    self.change_controller_draft(ControllerDraft::Empty);
                }
                self.acknowledge_controller_submit(InputAcknowledgement::ProviderReport);
            }
            self.person_enter = None;
        }
    }
}
