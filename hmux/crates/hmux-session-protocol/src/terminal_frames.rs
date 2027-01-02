use super::{ReconnectCursor, SessionFence, VersionRange};
use crate::discovery::SessionRetirementPolicy;
use serde::{Deserialize, Serialize};
use std::fmt;

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenSnapshotEncoding {
    AnsiRedrawV1,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkingDirectorySource {
    LaunchFallback,
    /// Decode-only compatibility for projections published by older Hosts.
    /// Current Hosts never derive runtime state from terminal presentation.
    Osc7,
    ProcessInspection,
}

/// The agent CLI the process sampler recognised. Its one definition is shared
/// with the sampler, and it serializes as the app's provider id.
pub use hebbian_agent_provider::AgentProvider;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentIdentitySource {
    ProcessInspection,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRuntimeLifecycle {
    Starting,
    Running,
    Exited,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRuntimeActivity {
    Working,
    Waiting,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRuntimeAttention {
    None,
    InputRequired,
    ApprovalRequired,
    Error,
}

/// A prompt the provider is stopped at that only a person can answer, and
/// until then it runs no turn: at its start, before any conversation, or
/// when its sign-in expires in the middle of one. The provider adapter reads
/// it from the provider's own state, or the Host raises it over a silent start
/// whose account was never signed in; it is never inferred from terminal
/// output.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStartupGate {
    /// The provider found no usable sign-in for its account, missing or
    /// expired, and asks the person to sign in.
    Login,
}

impl AgentStartupGate {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
        }
    }
}

/// Why the Host itself reports `input_required` when no provider report
/// asked for input. Every subscriber decodes it without negotiation, so a
/// reason a newer Host adds reads as `Unknown`, a plain input wait, instead
/// of failing the whole frame.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentInputReason {
    /// A dialog holds the running program's terminal and its provider
    /// reported nothing for it: one the program reports open (OSC 7501
    /// `blocked`), until it stops reporting `blocked`, or the confirmation a
    /// provider shows once it signed in (Claude Code's "Login successful.
    /// Press Enter to continue"), whose program status reads idle under it,
    /// until the person's Enter or Escape closing it settles. Or what the
    /// person's Enter opened there, such as a `/status` panel, has held agent
    /// prompts back (`held_prompts.opened_by_enter`) as long, or as many of
    /// them, as makes `HeldPrompts` of unsent text. The person answers or
    /// closes it in the terminal.
    TerminalDialog,
    /// The terminal asks whether to resume a long conversation from a
    /// summary or in full. The selected option can move while it waits.
    ResumeChoice,
    /// The person's unsent text at the prompt has held agent prompts back
    /// (`held_prompts`) long enough, or held enough of them, that the
    /// agent's messages wait on the person, while the agent itself waits at
    /// its prompt. Only they can send or clear that text in the terminal;
    /// the wait ends when they do.
    HeldPrompts,
    /// The provider is held by a first-run question its launch asked for,
    /// such as Claude Code's one-time question whether to turn on Code Mode,
    /// which it shows before it reports anything. The Host raises it when the
    /// provider's own state, read where it runs, says the question is still
    /// unanswered, and the provider stays silent through a grace after it
    /// starts. Its program's status at rest or at work ends it (on Windows,
    /// also its first report). The person answers it in the terminal.
    FirstRunPrompt,
    /// The provider reports its own start, started, and has said nothing
    /// since: something in its terminal stands in the way that neither it nor
    /// the Host can name. Its first report or its program's status at rest or
    /// at work ends it. The person looks in the terminal. A start that waits
    /// for a sign-in says so with `startup_gate` instead.
    StartHeld,
    /// A reason this build does not know yet: read it as a plain input wait.
    #[serde(other)]
    Unknown,
}

impl AgentInputReason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TerminalDialog => "terminal_dialog",
            Self::ResumeChoice => "resume_choice",
            Self::HeldPrompts => "held_prompts",
            Self::FirstRunPrompt => "first_run_prompt",
            Self::StartHeld => "start_held",
            Self::Unknown => "unknown",
        }
    }
}

/// What became of the brief a fresh agent's sender left with the Host
/// (`hold_until_admitted`). Every subscriber decodes it without negotiation,
/// so a state or reason a newer Host adds reads as `Unknown`, "not known",
/// instead of failing the whole frame.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FreshPromptProjection {
    pub state: FreshPromptState,
    /// Why the brief was let go. Only beside `let_go`; read it through
    /// `let_go_reason`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<FreshPromptLetGoReason>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FreshPromptState {
    /// The Host still holds the brief for the agent's start.
    Held,
    /// The brief reached the agent's terminal, whole or in part, so it is
    /// never sent again. A write that broke off after its first byte reads
    /// so too: a second one would repeat what the program already took.
    Written,
    /// The Host let the brief go, and nothing of it reached the terminal.
    LetGo,
    /// A state this build does not know yet.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FreshPromptLetGoReason {
    /// A prompt of someone else's went first: something was typed in the
    /// terminal before the brief could be.
    PersonPrompt,
    /// The agent, or its Host, ended before it could take the brief.
    AgentExited,
    /// The terminal took nothing of the brief, twice.
    WriteFailed,
    /// A reason this build does not know yet.
    #[serde(other)]
    Unknown,
}

impl FreshPromptProjection {
    pub const HELD: Self = Self {
        state: FreshPromptState::Held,
        reason: None,
    };
    pub const WRITTEN: Self = Self {
        state: FreshPromptState::Written,
        reason: None,
    };

    #[must_use]
    pub const fn let_go(reason: FreshPromptLetGoReason) -> Self {
        Self {
            state: FreshPromptState::LetGo,
            reason: Some(reason),
        }
    }

    /// Why the brief was let go, when the Host says so in words this build
    /// knows. `None` is "not known", never a reason to say it was not given.
    #[must_use]
    pub fn let_go_reason(&self) -> Option<FreshPromptLetGoReason> {
        self.reason.filter(|reason| {
            self.state == FreshPromptState::LetGo && *reason != FreshPromptLetGoReason::Unknown
        })
    }
}

impl FreshPromptState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Held => "held",
            Self::Written => "written",
            Self::LetGo => "let_go",
            Self::Unknown => "unknown",
        }
    }
}

impl FreshPromptLetGoReason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PersonPrompt => "person_prompt",
            Self::AgentExited => "agent_exited",
            Self::WriteFailed => "write_failed",
            Self::Unknown => "unknown",
        }
    }
}

/// Why a provider turn ended on an API error, as its adapter read it from the
/// provider's own failure event; it is never inferred from terminal output.
/// The vocabulary is provider-neutral and matches the structured drivers'
/// turn failures.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentTurnFailure {
    /// The account's usage allowance or billing limit is exhausted.
    UsageLimit,
    /// The provider refused the request as rate limited.
    RateLimit,
    /// Any other provider or API failure.
    ProviderError,
}

impl AgentTurnFailure {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UsageLimit => "usage_limit",
            Self::RateLimit => "rate_limit",
            Self::ProviderError => "provider_error",
        }
    }

    /// The provider stopped at the account's usage or rate limit: another
    /// turn started before the limit resets stops the same way.
    #[must_use]
    pub const fn is_provider_limit(self) -> bool {
        matches!(self, Self::UsageLimit | Self::RateLimit)
    }
}

/// Longest provider tool name an approval request carries.
pub const AGENT_APPROVAL_REQUEST_MAX_TOOL_NAME_BYTES: usize = 128;
/// Longest tool input summary an approval request carries. The provider
/// adapter shortens longer input on a character boundary before reporting.
pub const AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES: usize = 2048;
/// Longest dialog name an approval request carries: the longest one a program
/// can report (`PROGRAM_STATUS_MESSAGE_MAX_BYTES`).
pub const AGENT_APPROVAL_REQUEST_MAX_DIALOG_NAME_BYTES: usize =
    super::PROGRAM_STATUS_MESSAGE_MAX_BYTES;

/// One answer a provider offers for an approval, in provider-neutral terms.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentApprovalChoice {
    /// Allow this one request.
    Approve,
    /// Allow it and stop asking for requests like it.
    ApproveAlways,
    /// Refuse it.
    Deny,
}

impl AgentApprovalChoice {
    /// The wire name, as surfaces that carry a choice as text spell it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::ApproveAlways => "approve_always",
            Self::Deny => "deny",
        }
    }

    /// The choice a wire name spells, or none for any other text.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        [Self::Approve, Self::ApproveAlways, Self::Deny]
            .into_iter()
            .find(|choice| choice.as_str() == value)
    }
}

/// What a provider asks the person to approve, as its adapter read it from
/// the provider's own permission event; it is never inferred from terminal
/// output. The Host keeps it with the approval it arrived with and interprets
/// only its `dialog`.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentApprovalRequest {
    /// The provider's name for the tool, such as `Bash`.
    pub tool_name: String,
    /// A bounded summary of the tool's input: a command, a path, a URL.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    /// The answers the provider offers, in its order.
    pub choices: Vec<AgentApprovalChoice>,
    /// The tool name and the summary say all a person allows by this request,
    /// as the provider gave it: the adapter altered nothing, cut nothing, and
    /// left out at most what allows nothing more, such as a command's
    /// description. An adapter or a Host that predates this never says it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
    /// The dialog that asks this in the provider's terminal, from a reporter
    /// whose adapter knows it. The Host keeps it and never projects it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog: Option<AgentApprovalDialog>,
    /// On a projection, the name of that dialog, only while the program
    /// reports it open and it takes an answer. A surface offers the choices
    /// only then: without it the request is answered in the terminal. Hosts
    /// that predate the field never send it, and a reporter's is ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog_name: Option<String>,
    /// On a projection, what `ApproveAlways` saves, as the dialog's own
    /// option shows it, only beside `dialog_name`. A surface offers that
    /// choice only beside this and shows the rule with it; `choices` never
    /// has it, so surfaces that predate the field do not offer it. Hosts that
    /// predate it never send it, and a reporter's is ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub always: Option<AgentApprovalAlways>,
    /// On a projection, why the program asks, as its dialog says under the
    /// request, such as a safety check's finding, only beside `dialog_name`:
    /// a surface shows it with the request. The program says it nowhere
    /// else. Hosts that predate the field never send it, and a reporter's is
    /// ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// What allowing a request always saves, so that its provider stops asking
/// for requests like it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentApprovalAlways {
    /// The rule, as the provider writes it in its settings, such as
    /// `Bash(npm run *)`. The program chooses it, and it can allow more than
    /// the request.
    pub rule: String,
}

/// The dialog a provider's terminal UI asks an approval with, as its adapter
/// knows it. An answer is a key typed into it, so the Host writes one only
/// while the program reports this dialog open and the live screen shows it
/// whole, untouched and taking the keys.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentApprovalDialog {
    /// The name its program's status gives it (OSC 7501 `msg`).
    pub name: String,
    /// How the program draws it, when that shows the request as it is. Without
    /// it the dialog takes no answer but the person's own in the terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing: Option<Box<AgentApprovalDialogDrawing>>,
    /// The approval is asked in this dialog alone, with options of its own,
    /// such as Claude Code's plan review: it has nothing a surface could show
    /// or answer. The Host follows the dialog, so the request is not taken for
    /// the provider's notice of another, and projects the approval without
    /// the request. Never with a drawing, and a question's says nothing.
    /// Capability-gated: older Hosts receive the approval without its
    /// request.
    #[serde(default, skip_serializing_if = "is_false")]
    pub terminal_only: bool,
}

/// What a dialog shows: a title under a full-width rule, the request between
/// two dashed rules, a question with its numbered options, and the key hints
/// at the bottom of the screen. Every text is one line; where the program
/// wraps it, the Host joins the rows.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentApprovalDialogDrawing {
    /// Its title, any one of these. The count of the dialogs that wait may
    /// stand at the end of its row.
    pub titles: Vec<String>,
    /// What stands under the title, any one of these; empty when that is no
    /// part of the request.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subjects: Vec<String>,
    /// The lines between the dashed rules, from the first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<String>,
    /// More may follow `lines` there, such as the change to a file.
    #[serde(default, skip_serializing_if = "is_false")]
    pub more_lines: bool,
    /// The question, any one of these.
    pub questions: Vec<String>,
    /// The first option, which an untouched dialog has its pointer on.
    pub first_option: String,
    /// One of the key hints.
    pub hint: String,
    /// The keys that answer it (W3C `KeyboardEvent` `key`), each alone.
    pub keys: Vec<String>,
    /// Its option that allows the request and saves a rule for requests like
    /// it, when it has one. The program chooses the rule, so the Host reads
    /// it from the option's row. Hosts that predate this never take its key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub always: Option<AgentApprovalDialogAlways>,
}

/// An option that saves a rule, drawn on one row as `<key>. <before><rule>`,
/// such as `2. Yes, and don’t ask again for: npm run *`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentApprovalDialogAlways {
    /// The key that picks it (W3C `KeyboardEvent` `key`): its number.
    pub key: String,
    /// What the option says before the rule.
    pub before: String,
    /// What the provider writes before the rule the option shows, and after
    /// it, when it saves it: `Bash(` and `)`.
    pub saved_before: String,
    pub saved_after: String,
}

impl AgentApprovalDialogAlways {
    /// The rule it saves when its row shows `shown`.
    #[must_use]
    pub fn saved(&self, shown: &str) -> String {
        format!("{}{shown}{}", self.saved_before, self.saved_after)
    }
}

impl fmt::Debug for AgentApprovalDialog {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Both repeat the request's input; see `AgentApprovalRequest`.
        formatter
            .debug_struct("AgentApprovalDialog")
            .field("name_len", &self.name.len())
            .field("drawing", &self.drawing)
            .field("terminal_only", &self.terminal_only)
            .finish()
    }
}

impl fmt::Debug for AgentApprovalDialogDrawing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentApprovalDialogDrawing")
            .field("titles", &self.titles)
            .field("keys", &self.keys)
            .finish_non_exhaustive()
    }
}

impl AgentApprovalDialog {
    /// Bounded texts of one line each, and no drawing of a dialog that is the
    /// whole request.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        is_dialog_name(&self.name)
            && self
                .drawing
                .as_ref()
                .is_none_or(|drawing| !self.terminal_only && drawing.is_valid())
    }
}

impl AgentApprovalDialogDrawing {
    const MAX_WAYS: usize = 8;
    const MAX_LINES: usize = 256;

    /// Bounded texts of one line each, which say what it asks.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let ways = |texts: &[String]| {
            texts.len() <= Self::MAX_WAYS && texts.iter().all(|text| is_dialog_text(text))
        };
        [&self.first_option, &self.hint]
            .into_iter()
            .all(|text| is_dialog_text(text))
            && [&self.titles, &self.questions, &self.keys]
                .into_iter()
                .all(|texts| !texts.is_empty() && ways(texts))
            && ways(&self.subjects)
            && self.lines.len() <= Self::MAX_LINES
            && self.lines.iter().all(|line| is_dialog_line(line))
            && self.lines.iter().map(String::len).sum::<usize>() <= DIALOG_TEXT_MAX_BYTES
            && !(self.subjects.is_empty() && self.lines.is_empty())
            && self
                .always
                .as_ref()
                .is_none_or(|always| always.is_valid() && !self.keys.contains(&always.key))
    }
}

impl AgentApprovalDialogAlways {
    /// A number key other than the first option's, and texts of one line.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        matches!(self.key.as_bytes(), [b'2'..=b'9'])
            && is_dialog_text(&self.before)
            && [&self.saved_before, &self.saved_after]
                .into_iter()
                .all(|text| is_dialog_line(text))
    }
}

impl AgentApprovalAlways {
    /// A rule of one bounded, printable line.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        is_dialog_text(&self.rule) && self.rule.len() <= AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES
    }
}

const DIALOG_TEXT_MAX_BYTES: usize = 4096;

fn is_dialog_line(text: &str) -> bool {
    text.len() <= DIALOG_TEXT_MAX_BYTES && !text.chars().any(char::is_control)
}

/// A name a program can give its dialog: one bounded line with something to
/// read.
pub(crate) fn is_dialog_name(name: &str) -> bool {
    is_dialog_text(name) && name.len() <= AGENT_APPROVAL_REQUEST_MAX_DIALOG_NAME_BYTES
}

fn is_dialog_text(text: &str) -> bool {
    is_dialog_line(text) && !text.trim().is_empty()
}

impl AgentApprovalRequest {
    /// Whether `reason` can say why a program asks (`reason`): one line with
    /// something to read, no longer than a summary.
    #[must_use]
    pub fn is_reason(reason: &str) -> bool {
        is_dialog_text(reason) && reason.len() <= AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES
    }

    /// The answers a surface may offer now: the provider's, while the
    /// request's dialog is on the terminal (`dialog_name`), and else none.
    #[must_use]
    pub fn offered_choices(&self) -> &[AgentApprovalChoice] {
        if self.dialog_name.is_some() {
            &self.choices
        } else {
            &[]
        }
    }

    /// Whether a surface may give `choice` now: one of `offered_choices`, or
    /// `ApproveAlways` beside the rule it saves (`always`).
    #[must_use]
    pub fn offers(&self, choice: AgentApprovalChoice) -> bool {
        self.offered_choices().contains(&choice)
            || (choice == AgentApprovalChoice::ApproveAlways
                && self.dialog_name.is_some()
                && self.always.is_some())
    }

    /// Bounded, printable, with distinct choices that always include a way
    /// to approve and a way to refuse.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let printable = |text: &str| {
            !text
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
        };
        let distinct = self
            .choices
            .iter()
            .enumerate()
            .all(|(index, choice)| !self.choices[..index].contains(choice));
        !self.tool_name.is_empty()
            && self.tool_name.len() <= AGENT_APPROVAL_REQUEST_MAX_TOOL_NAME_BYTES
            && !self.tool_name.chars().any(char::is_control)
            && self.summary.len() <= AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES
            && printable(&self.summary)
            && self
                .dialog
                .as_ref()
                .is_none_or(AgentApprovalDialog::is_valid)
            && self.dialog_name.as_deref().is_none_or(|name| {
                !name.is_empty()
                    && name.len() <= AGENT_APPROVAL_REQUEST_MAX_DIALOG_NAME_BYTES
                    && !name.chars().any(char::is_control)
            })
            && self
                .always
                .as_ref()
                .is_none_or(AgentApprovalAlways::is_valid)
            && self.reason.as_deref().is_none_or(Self::is_reason)
            && self.choices.len() <= 3
            && distinct
            && self.choices.contains(&AgentApprovalChoice::Approve)
            && self.choices.contains(&AgentApprovalChoice::Deny)
    }
}

impl fmt::Debug for AgentApprovalRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A command line can carry secrets; diagnostics name only its size.
        formatter
            .debug_struct("AgentApprovalRequest")
            .field("tool_name", &self.tool_name)
            .field("summary_len", &self.summary.len())
            .field("choices", &self.choices)
            .field("whole", &self.whole)
            .field("dialog", &self.dialog)
            .field(
                "dialog_name_len",
                &self.dialog_name.as_ref().map(String::len),
            )
            .field(
                "always_rule_len",
                &self.always.as_ref().map(|always| always.rule.len()),
            )
            .field("reason_len", &self.reason.as_ref().map(String::len))
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRuntimeStateSource {
    ProviderEvent,
    OrchestrationEvent,
    ControllerInput,
    /// Rolling decode compatibility for projections emitted by old Hosts.
    /// Current Hosts never derive agent semantics from terminal output.
    TerminalInference,
    ProcessLifecycle,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderConversationIdentitySource {
    LaunchRequest,
    ProviderEvent,
}

/// Exact Host-owned projection of an opaque provider conversation identifier.
/// The complete session fence prevents a delayed predecessor event from being
/// applied to a successor Host, while `revision` orders semantic changes inside
/// one terminal epoch.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProviderConversationIdentityProjection {
    pub fence: SessionFence,
    #[serde(with = "super::json_u64")]
    pub revision: u64,
    #[serde(with = "super::json_u64")]
    pub observed_through_output_seq: u64,
    pub provider_id: String,
    pub conversation_id: String,
    pub source: ProviderConversationIdentitySource,
}

impl fmt::Debug for ProviderConversationIdentityProjection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderConversationIdentityProjection")
            .field("fence", &self.fence)
            .field("revision", &self.revision)
            .field(
                "observed_through_output_seq",
                &self.observed_through_output_seq,
            )
            .field("provider_id", &self.provider_id)
            .field("conversation_id_len", &self.conversation_id.len())
            .field("source", &self.source)
            .finish()
    }
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentRuntimeStateProjection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<super::AgentProgressProjection>,
    pub terminal_epoch: String,
    #[serde(with = "super::json_u64")]
    pub revision: u64,
    #[serde(with = "super::json_u64")]
    pub observed_through_output_seq: u64,
    pub lifecycle: AgentRuntimeLifecycle,
    pub activity: AgentRuntimeActivity,
    pub attention: AgentRuntimeAttention,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention_id: Option<String>,
    /// When the attention `attention_id` names began, on the Host's clock in
    /// Unix milliseconds. Only beside an attention, and kept for exactly that
    /// one. Additive, so older decoders ignore it and older Hosts never send
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention_since_unix_ms: Option<u64>,
    /// Start on the clock of the computer running the agent, even between turns.
    /// The Host omits it after 45 minutes even if compaction continues. Readers
    /// clamp elapsed time at zero and never use this timestamp for ordering.
    /// Older Hosts omit it and older readers ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacting_since_unix_ms: Option<u64>,
    /// Start of prolonged foreground silence with little process activity,
    /// on the Host clock. Presentation only. Older Hosts omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet_since_unix_ms: Option<u64>,
    pub source: AgentRuntimeStateSource,
    // Additive turn-completion counter. Completed turns are counted rather
    // than modeled as an activity value so a completion that leaves the
    // (lifecycle, activity, attention) triple unchanged still produces an
    // observable projection change. Zero is omitted on the wire and absent
    // frames deserialize to zero, so older peers stay compatible.
    #[serde(default, with = "super::json_u64", skip_serializing_if = "u64_is_zero")]
    pub turn_completed_count: u64,
    /// Whether the most recently completed turn (`turn_completed_count`) was
    /// started and fed only by prompts the person submitted at an interactive
    /// terminal, and not by an automated write, a launch prompt, or a
    /// provider-internal wakeup. Omitted when false (including when
    /// `turn_completed_count == 0`) and by older Hosts, so older decoders
    /// ignore it and newer readers fail closed on older Hosts.
    #[serde(default, skip_serializing_if = "is_false")]
    pub last_turn_by_person: bool,
    /// What the running program reported about itself through OSC 7501,
    /// present only while the agent is running. Boxed so snapshot frames
    /// carrying this projection stay compact. It reaches the semantic fields
    /// above only through the attention: a dialog it reports open that
    /// nothing else reports is raised as `input_required` (see
    /// `input_reason`), and it shows whether a question or approval still
    /// waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_status: Option<Box<super::ProgramStatusProjection>>,
    /// The provider's turn ended and its prompt accepts input, but background
    /// work it started (child agents, shells, scheduled wakeups) is in flight.
    /// Only set beside `working`, so decoders that predate it keep treating
    /// the session as busy; agent prompt admission treats it as ready.
    #[serde(default, skip_serializing_if = "is_false")]
    pub background_work: bool,
    /// Beside `background_work`: nothing runs, and only prompts the provider
    /// scheduled to run later are pending, as it reported when its turn
    /// ended. Omitted while false, and by older Hosts.
    #[serde(default, skip_serializing_if = "is_false")]
    pub scheduled_only: bool,
    /// What the pending approval asks, when its provider adapter reported
    /// it. Only beside `approval_required`, and kept for exactly that
    /// approval: a new request is a new `attention_id`. Additive and
    /// presentation-only, so older decoders ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_request: Option<Box<AgentApprovalRequest>>,
    /// What the pending question asks, when its provider adapter reported
    /// it, while the program shows its dialog. Only beside a running
    /// `input_required` without a startup gate, and kept for exactly that
    /// question: a new question is a new `attention_id`. Additive and
    /// presentation-only, so older decoders ignore it and older Hosts never
    /// send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_request: Option<Box<super::AgentQuestionRequest>>,
    /// Agent prompts the person's input holds back: prompts to the running
    /// conversation, such as inbox messages, that the Host refused because
    /// unsent text, or what their Enter opened, stands at the prompt. Present
    /// only while it stands and beside a running agent. Additive and presentation-only, so
    /// older decoders ignore it and older Hosts never send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_prompts: Option<HeldAgentPromptsProjection>,
    /// Why the provider's turn ended on an API error, when its adapter
    /// reported it. Only beside `waiting` with `error`, and kept for exactly
    /// that error episode: a new failure is a new `attention_id`. Additive,
    /// so older decoders ignore it and older Hosts never send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_failure: Option<AgentTurnFailure>,
    /// The prompt the provider is stopped at, such as its sign-in, when its
    /// adapter reported it. Only beside a running `input_required`, and kept
    /// for exactly that attention episode. Additive, so older decoders ignore
    /// it; Hosts advertise it with `agent_runtime_sign_in_gate_v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_gate: Option<AgentStartupGate>,
    /// Why the Host reports `input_required` itself, when no provider report
    /// raised it. Only beside a running `input_required`, and kept for exactly
    /// that attention. Additive, so older decoders read a plain input wait
    /// and older Hosts never send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_reason: Option<AgentInputReason>,
    /// What became of the brief the sender left with the Host for this
    /// terminal epoch's agent, once the Host was asked to hold one. It stays
    /// after the provider exited, for as long as the Host answers, and says
    /// nothing about another epoch's agent. Additive, so older decoders
    /// ignore it; without it the Host is older, or was never asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_prompt: Option<FreshPromptProjection>,
    /// When the running provider's usage-limit menu was first observed open
    /// below its prompt (such as agy's "Quota limit reached" menu beside its
    /// keyboard hint row), on the Host's clock in Unix milliseconds. Present
    /// only while that menu stands beside a running agent; omitted otherwise
    /// and by older Hosts, and ignored by older decoders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_menu_since_unix_ms: Option<u64>,
}

/// How many messages the person's input holds back, from whom, and since when.
/// The Host counts each prompt once however often its sender retries it,
/// and an inbox wake's sender counts the distinct messages behind it: a
/// repeat or replacement of a held message counts once.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HeldAgentPromptsProjection {
    #[serde(with = "super::json_u64")]
    pub count: u64,
    /// When the first of them was refused, in Unix milliseconds.
    #[serde(with = "super::json_u64")]
    pub since_unix_ms: u64,
    /// Whether what the person's Enter opened in the terminal, such as a
    /// `/status` panel, holds them, rather than unsent text: the person
    /// closes it there. Additive, so older decoders ignore it and older Hosts
    /// never send it: they count only what unsent text holds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opened_by_enter: bool,
    /// The unsent text that holds them, for the person to send or clear:
    /// present only while the Host counts every character of it and could
    /// resolve it (`DraftResolutionInputIntent`), absent otherwise, when the
    /// person sends or clears it in the terminal. Additive, so older decoders
    /// ignore it and older Hosts never send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<HeldDraftProjection>,
    /// Who sent the held messages, most first, when an inbox wake's sender
    /// counted them: at most [`MAX_HELD_MESSAGE_SENDERS`]. The rest of
    /// `count` came from other senders, or from prompts the Host counted by
    /// their text. Additive, so older decoders ignore it and older Hosts
    /// never send it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub senders: Vec<HeldMessageSender>,
}

/// The most senders of held messages the Host names; the rest are summed
/// into the count. The same bound as the agent prompt's `HeldMessages`.
pub const MAX_HELD_MESSAGE_SENDERS: usize = 5;

/// The longest sender Agent id or label the Host names: the Backend's own
/// bound for both.
pub const MAX_HELD_MESSAGE_SENDER_BYTES: usize = 256;

/// The distinct messages waiting behind an agent prompt, as an inbox wake's
/// sender counted them: at most [`MAX_HELD_MESSAGE_SENDERS`] senders, most
/// first, and the rest of `count` from others. A repeat or replacement of a
/// waiting message counts once.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HeldMessages {
    pub count: u64,
    pub senders: Vec<HeldMessageSender>,
}

/// Who sent some held messages, as the sender's Backend recorded it: the
/// Agent whose Session sent them, else the label the sender chose, or
/// answers to the agent's own questions, which name neither; none of these
/// is a message from an unknown sender. Never read from the messages' text.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HeldMessageSender {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub decision_answer: bool,
    #[serde(with = "super::json_u64")]
    pub messages: u64,
}

impl HeldMessageSender {
    /// At least one message, and at most one of a bounded plain-text
    /// identity or the answers mark.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let identity_valid = |identity: &String| {
            !identity.is_empty()
                && identity.len() <= MAX_HELD_MESSAGE_SENDER_BYTES
                && !identity.chars().any(char::is_control)
        };
        let kinds = usize::from(self.agent_id.is_some())
            + usize::from(self.label.is_some())
            + usize::from(self.decision_answer);
        self.messages != 0
            && kinds <= 1
            && self.agent_id.as_ref().is_none_or(identity_valid)
            && self.label.as_ref().is_none_or(identity_valid)
    }
}

impl HeldAgentPromptsProjection {
    /// A count of at least one, a valid draft if any and only where unsent
    /// text holds them, and at most [`MAX_HELD_MESSAGE_SENDERS`] valid senders
    /// within the count.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.count != 0
            && !(self.opened_by_enter && self.draft.is_some())
            && self
                .draft
                .as_ref()
                .is_none_or(HeldDraftProjection::is_valid)
            && self.senders.len() <= MAX_HELD_MESSAGE_SENDERS
            && self.senders.iter().all(HeldMessageSender::is_valid)
            && self
                .senders
                .iter()
                .try_fold(0_u64, |sum, sender| sum.checked_add(sender.messages))
                .is_some_and(|named| named <= self.count)
    }
}

/// The most characters of the person's unsent text the Host shows: enough to
/// recognize the draft left at the prompt. A longer draft's preview ends in
/// an ellipsis after them.
pub const MAX_HELD_DRAFT_PREVIEW_CHARS: usize = 200;

/// The person's unsent text that holds agent prompts back, as the Host
/// counted it. A decision about it, sending or clearing it, names `revision`
/// (`DraftResolutionInputIntent`), which changes with every change to the
/// draft. `preview` is the person's own text: `Debug` never prints it, and
/// it must stay out of logs and diagnostics.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct HeldDraftProjection {
    #[serde(with = "super::json_u64")]
    pub revision: u64,
    /// The start of the text, at most `MAX_HELD_DRAFT_PREVIEW_CHARS`
    /// characters and then an ellipsis when it is longer, with no control
    /// characters but newline and tab.
    pub preview: String,
}

impl HeldDraftProjection {
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.revision != 0
            && !self.preview.is_empty()
            && self.preview.chars().count() <= MAX_HELD_DRAFT_PREVIEW_CHARS + 1
            && self
                .preview
                .chars()
                .all(|character| matches!(character, '\n' | '\t') || !character.is_control())
    }
}

impl fmt::Debug for HeldDraftProjection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HeldDraftProjection")
            .field("revision", &self.revision)
            .field("preview_chars", &self.preview.chars().count())
            .finish()
    }
}

fn u64_is_zero(value: &u64) -> bool {
    *value == 0
}

impl AgentRuntimeStateProjection {
    /// Semantic quiescence is shared by observation and Host stop admission.
    #[must_use]
    pub fn is_semantically_quiescent(&self) -> bool {
        self.lifecycle == AgentRuntimeLifecycle::Running
            && self.activity == AgentRuntimeActivity::Waiting
            && self.compacting_since_unix_ms.is_none()
            && self.attention == AgentRuntimeAttention::None
            && self.attention_id.is_none()
            && !self.background_work
            && matches!(
                self.source,
                AgentRuntimeStateSource::ProviderEvent
                    | AgentRuntimeStateSource::OrchestrationEvent
            )
    }

    /// The provider's turn ended, and only prompts it scheduled to run later
    /// keep the session busy: nothing runs and no attention is open. Never
    /// idle; it admits only a fenced stop whose caller accepts ending the
    /// provider that holds them.
    #[must_use]
    pub fn is_settled_with_scheduled_work(&self) -> bool {
        self.lifecycle == AgentRuntimeLifecycle::Running
            && self.background_work
            && self.scheduled_only
            && self.attention == AgentRuntimeAttention::None
            && self.attention_id.is_none()
            && matches!(
                self.source,
                AgentRuntimeStateSource::ProviderEvent
                    | AgentRuntimeStateSource::OrchestrationEvent
            )
    }

    /// The provider's turn ended on an error its adapter reported, with or
    /// without a typed reason: nothing runs and nothing more is coming until
    /// someone sends input. Unlike semantic quiescence this leaves an open
    /// error episode, so it never counts as idle; it only admits a fenced
    /// managed stop.
    #[must_use]
    pub fn is_settled_turn_failure(&self) -> bool {
        self.lifecycle == AgentRuntimeLifecycle::Running
            && self.activity == AgentRuntimeActivity::Waiting
            && self.attention == AgentRuntimeAttention::Error
            && !self.background_work
            && self.source == AgentRuntimeStateSource::ProviderEvent
    }

    /// The provider's last turn stopped at its usage or rate limit and
    /// nothing has run since. Agent messages wait then, since one typed now
    /// starts a turn that stops the same way; a person's own input still
    /// continues the conversation.
    #[must_use]
    pub fn is_settled_at_provider_limit(&self) -> bool {
        self.is_settled_turn_failure()
            && self
                .turn_failure
                .is_some_and(AgentTurnFailure::is_provider_limit)
    }

    /// The provider is stopped at a gate, such as an expired sign-in its
    /// adapter reported, or a missing one the Host raised over a start that
    /// said nothing: nothing runs until a person answers it, and agent
    /// prompts stay refused. Like a settled failure it is never idle; it only
    /// admits a fenced managed stop, which ends nothing that was running.
    #[must_use]
    pub fn is_settled_startup_gate(&self) -> bool {
        self.lifecycle == AgentRuntimeLifecycle::Running
            && self.activity == AgentRuntimeActivity::Waiting
            && self.attention == AgentRuntimeAttention::InputRequired
            && self.startup_gate.is_some()
            && !self.background_work
            && matches!(
                self.source,
                AgentRuntimeStateSource::ProviderEvent | AgentRuntimeStateSource::ProcessLifecycle
            )
    }
}

impl fmt::Debug for AgentRuntimeStateProjection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentRuntimeStateProjection")
            .field("terminal_epoch", &self.terminal_epoch)
            .field("revision", &self.revision)
            .field(
                "observed_through_output_seq",
                &self.observed_through_output_seq,
            )
            .field("lifecycle", &self.lifecycle)
            .field("activity", &self.activity)
            .field("attention", &self.attention)
            .field("has_attention_id", &self.attention_id.is_some())
            .field("attention_since_unix_ms", &self.attention_since_unix_ms)
            .field("compacting_since_unix_ms", &self.compacting_since_unix_ms)
            .field("quiet_since_unix_ms", &self.quiet_since_unix_ms)
            .field("source", &self.source)
            .field("turn_completed_count", &self.turn_completed_count)
            .field("last_turn_by_person", &self.last_turn_by_person)
            .field("program_status", &self.program_status)
            .field("background_work", &self.background_work)
            .field("approval_request", &self.approval_request)
            .field("question_request", &self.question_request)
            .field("held_prompts", &self.held_prompts)
            .field("turn_failure", &self.turn_failure)
            .field("startup_gate", &self.startup_gate)
            .field("input_reason", &self.input_reason)
            .field("fresh_prompt", &self.fresh_prompt)
            .field("limit_menu_since_unix_ms", &self.limit_menu_since_unix_ms)
            .finish()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentIdentityProjection {
    pub terminal_epoch: String,
    #[serde(with = "super::json_u64")]
    pub observed_through_output_seq: u64,
    pub agent: Option<AgentProvider>,
    pub source: AgentIdentitySource,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct WorkingDirectoryProjection {
    pub terminal_epoch: String,
    #[serde(with = "super::json_u64")]
    pub observed_through_output_seq: u64,
    pub path: String,
    pub source: WorkingDirectorySource,
}

impl fmt::Debug for WorkingDirectoryProjection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Paths can disclose repository names and user home layouts. Protocol
        // diagnostics retain ordering and provenance without logging the path.
        formatter
            .debug_struct("WorkingDirectoryProjection")
            .field("terminal_epoch", &self.terminal_epoch)
            .field(
                "observed_through_output_seq",
                &self.observed_through_output_seq,
            )
            .field("path_len", &self.path.len())
            .field("source", &self.source)
            .finish()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExecutionLocation {
    Local,
    Ssh { target: String },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionLocationSource {
    ProcessInspection,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct ExecutionLocationProjection {
    pub terminal_epoch: String,
    #[serde(with = "super::json_u64")]
    pub observed_through_output_seq: u64,
    pub location: ExecutionLocation,
    pub source: ExecutionLocationSource,
}

impl fmt::Debug for ExecutionLocationProjection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, target_len) = match &self.location {
            ExecutionLocation::Local => ("local", None),
            ExecutionLocation::Ssh { target } => ("ssh", Some(target.len())),
        };
        formatter
            .debug_struct("ExecutionLocationProjection")
            .field("terminal_epoch", &self.terminal_epoch)
            .field(
                "observed_through_output_seq",
                &self.observed_through_output_seq,
            )
            .field("kind", &kind)
            .field("target_len", &target_len)
            .field("source", &self.source)
            .finish()
    }
}

/// CPU use and size of the provider's process tree, as the Host measured
/// them over its last sampling window. Snapshot-only: the Host includes it
/// while the measurement is current, and absence means unknown, never idle.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProcessLoadProjection {
    /// Percent of one logical CPU the tree used over the window, so a tree
    /// keeping two cores busy reads 200.
    pub cpu_percent: u32,
    /// Live processes in the tree, the provider included.
    pub process_count: u32,
    /// How long the measured window was.
    pub window_ms: u32,
}

/// How much retained history a canonical snapshot reconstructs. `ViewportOnly`
/// paints just the visible grid so a cold attach can present immediately; the
/// client follows up with a `Full` one-shot request when it wants scrollback.
/// Only honored on connections that selected `screen_snapshot_profile_v1`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenSnapshotProfile {
    Full,
    ViewportOnly,
}

/// Durable presentation inherited from one exact predecessor fence. These
/// bytes seed the successor's terminal parser before output sequence 1; they
/// are never represented as successor output deltas.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RecoveredPresentation {
    pub source_fence: SessionFence,
    #[serde(with = "super::json_u64")]
    pub sequence_through: u64,
    #[serde(with = "super::json_u64")]
    pub captured_unix_ms: u64,
    pub truncated: bool,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct ScreenSnapshot {
    pub fence: SessionFence,
    #[serde(with = "super::json_u64")]
    pub sequence_through: u64,
    pub rows: u16,
    pub columns: u16,
    pub encoding: ScreenSnapshotEncoding,
    #[serde(with = "super::json_bytes")]
    pub repaint_bytes: Vec<u8>,
    pub alternate_screen: bool,
    pub cursor_visible: bool,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<WorkingDirectoryProjection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_location: Option<ExecutionLocationProjection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_identity: Option<AgentIdentityProjection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_runtime_state: Option<AgentRuntimeStateProjection>,
    /// Host input protection at this snapshot, not a promise of future stop
    /// admission. Older Hosts omit the fact; absence must remain unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller_input_pending: Option<bool>,
    /// Host-monotonic age of the current semantic idle revision at this exact
    /// snapshot. Missing is unknown, never zero or predecessor activity.
    #[serde(
        default,
        with = "super::json_u64::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub semantic_idle_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_conversation_identity: Option<Box<ProviderConversationIdentityProjection>>,
    /// Load of the provider's process tree. Older Hosts omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_load: Option<ProcessLoadProjection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovered_presentation: Option<Box<RecoveredPresentation>>,
    /// `Some(ViewportOnly)` means retained scrollback was intentionally
    /// omitted by the requested profile — the client may pull a `Full`
    /// snapshot to hydrate it. Absent when nothing was omitted (or the host
    /// predates profiles), so a same-sequence `Full` reply is distinguishable
    /// from a metadata-only repeat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_profile: Option<ScreenSnapshotProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to_request_id: Option<String>,
}

impl fmt::Debug for ScreenSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Why: repaint bytes can contain terminal secrets. Transport diagnostics
        // need ordering and shape facts, never the user's terminal contents.
        formatter
            .debug_struct("ScreenSnapshot")
            .field("fence", &self.fence)
            .field("sequence_through", &self.sequence_through)
            .field("rows", &self.rows)
            .field("columns", &self.columns)
            .field("encoding", &self.encoding)
            .field("repaint_bytes_len", &self.repaint_bytes.len())
            .field("alternate_screen", &self.alternate_screen)
            .field("cursor_visible", &self.cursor_visible)
            .field("truncated", &self.truncated)
            .field("working_directory", &self.working_directory)
            .field("execution_location", &self.execution_location)
            .field("agent_identity", &self.agent_identity)
            .field("agent_runtime_state", &self.agent_runtime_state)
            .field("controller_input_pending", &self.controller_input_pending)
            .field("semantic_idle_ms", &self.semantic_idle_ms)
            .field(
                "provider_conversation_identity",
                &self.provider_conversation_identity,
            )
            .field("process_load", &self.process_load)
            .field("recovered_presentation", &self.recovered_presentation)
            .field("actual_profile", &self.actual_profile)
            .field("in_reply_to_request_id", &self.in_reply_to_request_id)
            .finish()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ScreenSnapshotRequest {
    pub request_id: String,
    pub expected_fence: SessionFence,
    /// Requested capture profile; `None` means `Full` (legacy behavior).
    /// Ignored unless the connection selected `screen_snapshot_profile_v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<ScreenSnapshotProfile>,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct OutputDelta {
    pub terminal_epoch: String,
    #[serde(with = "super::json_u64")]
    pub output_seq: u64,
    #[serde(with = "super::json_bytes")]
    pub bytes: Vec<u8>,
    /// Canonical Host grid adopted before these bytes are parsed. Present only
    /// on the first output delta after a real geometry change; older clients
    /// safely ignore the additive fields and attach snapshots remain the
    /// authority for a fresh presentation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<WorkingDirectoryProjection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_location: Option<ExecutionLocationProjection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_identity: Option<AgentIdentityProjection>,
}

impl fmt::Debug for OutputDelta {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Why: provider output is user evidence and can carry credentials. Keep
        // only the terminal fence, sequence, and byte count in diagnostics.
        formatter
            .debug_struct("OutputDelta")
            .field("terminal_epoch", &self.terminal_epoch)
            .field("output_seq", &self.output_seq)
            .field("bytes_len", &self.bytes.len())
            .field("rows", &self.rows)
            .field("columns", &self.columns)
            .field("working_directory", &self.working_directory)
            .field("execution_location", &self.execution_location)
            .field("agent_identity", &self.agent_identity)
            .finish()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ReplayGap {
    pub cursor: ReconnectCursor,
    #[serde(with = "super::json_u64")]
    pub earliest_retained_output_seq: u64,
    #[serde(with = "super::json_u64")]
    pub current_output_seq: u64,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct Input {
    pub request_id: String,
    #[serde(with = "super::json_u64")]
    pub controller_generation: u64,
    #[serde(with = "super::json_bytes")]
    pub bytes: Vec<u8>,
}

impl fmt::Debug for Input {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Why: input may be sensitive stdin or a credential pasted into the
        // terminal. Request correlation is useful, but raw bytes must not log.
        formatter
            .debug_struct("Input")
            .field("request_id", &self.request_id)
            .field("controller_generation", &self.controller_generation)
            .field("bytes_len", &self.bytes.len())
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InputReceiptState {
    Accepted,
    WrittenToPty,
    Refused,
    Revoked,
    Failed,
    Released,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationReceiptReason {
    ControllerConflict,
    StaleControllerGeneration,
    AuthorizationDenied,
    InputTooLarge,
    ResourceLimit,
    PtyWriteFailed,
    HostExiting,
    InvalidTerminalDimensions,
    PlatformResizeFailed,
    AgentRuntimeChanged,
    /// A draft-guarded write found unsubmitted controller input; nothing was
    /// written. Classic JSON input never produces this reason.
    UnsubmittedDraft,
    /// An attention response named an attention that is no longer current or
    /// was already answered; nothing was written. Classic JSON input never
    /// produces this reason.
    AttentionChanged,
    /// An agent message found the provider's last turn stopped at its usage
    /// or rate limit; nothing was written. Classic JSON input never produces
    /// this reason.
    ProviderLimit,
    /// A draft resolution named a draft that is no longer the current one,
    /// no longer counted in full, or behind a dialog, question or approval;
    /// nothing was written. Classic JSON input never produces this reason.
    DraftChanged,
    /// A fresh agent prompt that asked to be held was still waiting for its
    /// start when its wait ended: nothing is written yet, and the Host writes
    /// it once the start converges. Classic JSON input never produces this
    /// reason.
    FreshPromptHeld,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InputReceipt {
    pub request_id: String,
    #[serde(with = "super::json_u64")]
    pub controller_generation: u64,
    pub state: InputReceiptState,
    pub reason: Option<OperationReceiptReason>,
    // Why: `reason` is a bounded enum, so an underlying PTY-write failure that
    // is really a write timeout, an unobservable prompt commit, or a channel
    // loss all collapse to PtyWriteFailed and the real cause is discarded,
    // leaving managed send_instruction failures undiagnosable (WorkNode
    // hmux-managed-input-pty-write-reason-and-wake). This optional detail
    // carries the bounded underlying failure-class token (snake_case only,
    // never prose) so the exact reason survives to the client and the daemon.
    // Additive and backward-compatible: absent frames deserialize to None and
    // the field is omitted when empty, so older peers are unaffected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Resize {
    pub request_id: String,
    #[serde(with = "super::json_u64")]
    pub controller_generation: u64,
    pub rows: u16,
    pub columns: u16,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResizeReceiptState {
    Accepted,
    AppliedToTerminal,
    Refused,
    Revoked,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ResizeReceipt {
    pub request_id: String,
    #[serde(with = "super::json_u64")]
    pub controller_generation: u64,
    pub rows: Option<u16>,
    pub columns: Option<u16>,
    pub state: ResizeReceiptState,
    pub reason: Option<OperationReceiptReason>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct StandaloneTerminate {
    pub request_id: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StandaloneTerminateReceiptState {
    Accepted,
    Refused,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct StandaloneTerminateReceipt {
    pub request_id: String,
    pub state: StandaloneTerminateReceiptState,
    pub reason: Option<OperationReceiptReason>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ManagedProviderStopQuiescenceFence {
    pub terminal_epoch: String,
    #[serde(with = "super::json_u64")]
    pub runtime_revision: u64,
    #[serde(with = "super::json_u64")]
    pub observed_through_output_seq: u64,
    /// The caller observed a turn that ended with only scheduled prompts
    /// pending and accepts ending the provider that holds them
    /// (`managed_provider_scheduled_work_stop_v1`). Older Hosts ignore it and
    /// refuse such a stop, as without it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ends_scheduled_work: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ManagedProviderStopConversationFence {
    pub provider_id: String,
    pub conversation_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ManagedProviderStop {
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_quiescence: Option<ManagedProviderStopQuiescenceFence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_conversation: Option<ManagedProviderStopConversationFence>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagedProviderStopReceiptState {
    Accepted,
    Refused,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ManagedProviderStopReceipt {
    pub request_id: String,
    pub state: ManagedProviderStopReceiptState,
    pub reason: Option<OperationReceiptReason>,
}

/// Asks a managed Host to write a single bare Escape to close a running
/// provider's usage-limit menu once the caller's own reading says the limit
/// has reset. The Host writes nothing unless the limit menu is still open on
/// its settled screen, no other dialog holds the keys, no paste is open, and
/// nobody typed into that menu within the quiet window.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DismissLimitMenu {
    pub request_id: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DismissLimitMenuState {
    Written,
    Refused,
    Failed,
}

/// Why a managed Host did not write the bare Escape to close a usage-limit
/// menu. Forward-compatible: unknown future reasons decode as `Unknown`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DismissLimitMenuRefusal {
    /// No usage-limit menu is open below the running agent's prompt, or the
    /// screen is mid-update or behind another dialog.
    NotOpen,
    /// A person typed into the limit menu within the quiet window, so the
    /// Host leaves the menu to them.
    PersonActive,
    /// A dismiss Escape was written moments ago and the Host waits for the
    /// program to close the menu before sending another.
    Cooldown,
    /// A bracketed paste is open on the PTY writer, so Escape would be pasted
    /// text.
    PasteOpen,
    /// The Host is exiting or the provider is no longer running.
    HostExiting,
    /// The connection is not authorized to dismiss the limit menu.
    AuthorizationDenied,
    /// The Escape byte could not be written to the PTY.
    PtyWriteFailed,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DismissLimitMenuReceipt {
    pub request_id: String,
    pub state: DismissLimitMenuState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<DismissLimitMenuRefusal>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ManagedAuthorizationGrantRequest {
    pub request_id: String,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct ManagedAuthorizationGrantReceipt {
    pub request_id: String,
    pub authorization_proof_reference: String,
}

impl fmt::Debug for ManagedAuthorizationGrantReceipt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ManagedAuthorizationGrantReceipt")
            .field("request_id", &self.request_id)
            .field("authorization_proof_reference", &"<redacted>")
            .finish()
    }
}

/// Validation bound for the Host-owned working deadline requested by a typed
/// provider report. Deadline expiry is independent of PTY output and cannot
/// establish task completion on semantic-quiescent-stop Hosts.
pub const AGENT_STATE_REPORT_MAX_WORKING_TTL_MS: u64 = 86_400_000;

/// A provider's signal about one compaction, independent of turn completion.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentCompaction {
    /// Claude alone may prepare a summary while working. The Host shows
    /// nothing until Claude's terminal status confirms compaction.
    Pending,
    Started,
    Ended,
}

// A newer signal must not cost an older reader the rest of the report.
fn read_compaction<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<AgentCompaction>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(input)?).ok())
}

/// One externally observed, provider-neutral agent state report. The reporter
/// never names a provider or client surface: activity, attention, and the
/// completion fact are the entire semantic vocabulary. Lifecycle is
/// deliberately absent — reports can corroborate a running provider but never
/// resurrect or exit one.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentStateReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<super::AgentProgressReport>,
    pub request_id: String,
    /// Report only `conversation_identity` and preserve the Host-owned agent
    /// runtime projection. Capability-gated so older Hosts never receive this
    /// additive field.
    #[serde(default, skip_serializing_if = "is_false")]
    pub identity_only: bool,
    pub activity: AgentRuntimeActivity,
    pub attention: AgentRuntimeAttention,
    pub turn_completed: bool,
    /// Stable source-issued identity for this completed turn, scoped by the
    /// connection's exact terminal epoch. It makes delivery retry/reload
    /// idempotent. The Host never reads anything from its text, but that a
    /// turn is named frees a review its program left open
    /// (`hmux_host::terminal_replay`, `open_review`), so a reporter of such a
    /// program names only a turn it knows to ask for nothing.
    ///
    /// Without `turn_completed` it names the turn that a resumed conversation
    /// had ended with before this session: only on a waiting report with no
    /// attention that says nothing else (`names_resumed_turn`). The Host
    /// counts no turn for it and never passes it on. Hosts up to 0.2.149
    /// refuse such a report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_completion_id: Option<String>,
    /// Source-captured order and work identity, scoped to this terminal epoch.
    /// The Host rejects obsolete reports before folding identity or activity.
    /// Only for a reporter that sends its provider's events one by one, has
    /// none for the answer to a prompt or an interrupt, and reports the
    /// conversation its program shows: where the program reports its status,
    /// the Host then reads from it whether a question or approval still
    /// waits. A reporter that reports those itself, or follows a
    /// conversation that may be off screen, leaves this out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub causality: Option<AgentStateReportCausality>,
    /// Lease hint for a `working` observation (default 30 seconds). Legacy
    /// Hosts publish `waiting` at expiry; Hosts advertising semantic quiescent
    /// stop retain confirmed work until a typed update or process exit.
    #[serde(
        default,
        with = "super::json_u64::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub working_ttl_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_identity: Option<ProviderConversationIdentityReport>,
    /// Exact Host-atomic snapshot boundary inspected by the reporter. The
    /// Host drops the report as a `no_op` if output or runtime state advanced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_observation: Option<AgentStateReportObservationFence>,
    /// Background work the provider started is in flight. With `waiting`, the
    /// provider's turn ended and its prompt accepts input; with `working`, the
    /// work observed is background work and does not start a foreground turn.
    /// Capability-gated: older Hosts receive the plain `working` report.
    #[serde(default, skip_serializing_if = "is_false")]
    pub background_work: bool,
    /// Beside `waiting` background work: the provider itself says that
    /// nothing runs and only prompts it scheduled to run later are pending.
    /// Hosts that predate it ignore it and keep plain background work.
    #[serde(default, skip_serializing_if = "is_false")]
    pub scheduled_only: bool,
    /// The provider is stopped at this prompt, at its start or when its
    /// sign-in expired mid-conversation, as its adapter read from provider
    /// state. Only beside `waiting` with `input_required`. Capability-gated:
    /// older Hosts receive the report without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_gate: Option<AgentStartupGate>,
    /// What the provider asks the person to approve. Only beside `waiting`
    /// with `approval_required`. Capability-gated: older Hosts receive the
    /// report without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_request: Option<AgentApprovalRequest>,
    /// What the provider asks the person with a question of its own. Only
    /// beside `waiting` with `input_required` and no startup gate.
    /// Capability-gated: older Hosts receive the report without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_request: Option<super::AgentQuestionRequest>,
    /// Why the provider's turn ended on an API error. Only beside `waiting`
    /// with `error`. Capability-gated: older Hosts receive the report
    /// without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_failure: Option<AgentTurnFailure>,
    /// The startup gate the provider moved past without starting a turn,
    /// such as a sign-in that succeeded. It ends that gate's attention
    /// episode, which a waiting report without attention otherwise keeps;
    /// the Host applies it only while that gate is current, so it cannot end
    /// an approval, a question or an error. The provider may still show its
    /// confirmation of the sign-in (Claude Code's "Press Enter to
    /// continue"), so the Host then holds the terminal for the person, as a
    /// terminal dialog, until their next submit. Only beside `waiting` with
    /// no attention. Capability-gated: older Hosts receive the plain waiting
    /// report, which changes nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_startup_gate: Option<AgentStartupGate>,
    /// An optional compaction signal, independent of turn completion.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_compaction"
    )]
    pub compaction: Option<AgentCompaction>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentStateReportCausality {
    #[serde(with = "super::json_u64")]
    pub sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentStateReportObservationFence {
    pub terminal_epoch: String,
    #[serde(with = "super::json_u64")]
    pub runtime_revision: u64,
    #[serde(with = "super::json_u64")]
    pub output_sequence: u64,
}

/// Provider-neutral report payload. Both values are bounded opaque
/// identifiers; the Host supplies the authoritative session fence, revision,
/// output sequence, and source.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProviderConversationIdentityReport {
    pub provider_id: String,
    pub conversation_id: String,
    /// Exact predecessor verified by the provider adapter; never an arbitrary replacement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_fence: Option<SessionFence>,
}

impl fmt::Debug for ProviderConversationIdentityReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderConversationIdentityReport")
            .field("provider_id", &self.provider_id)
            .field("conversation_id_len", &self.conversation_id.len())
            .field("expected_fence", &self.expected_fence)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStateReportOutcome {
    Applied,
    DroppedExited,
    NoOp,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentStateReportReceipt {
    pub request_id: String,
    pub outcome: AgentStateReportOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_conversation_identity: Option<Box<ProviderConversationIdentityProjection>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ControlRequest {
    pub request_id: String,
    #[serde(with = "super::json_u64")]
    pub expected_controller_generation: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ControlRelease {
    pub request_id: String,
    #[serde(with = "super::json_u64")]
    pub controller_generation: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlReceiptState {
    Granted,
    Released,
    Refused,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ControlReceipt {
    pub request_id: String,
    #[serde(with = "super::json_u64")]
    pub previous_controller_generation: u64,
    #[serde(with = "super::json_u64")]
    pub controller_generation: u64,
    pub state: ControlReceiptState,
    pub reason: Option<OperationReceiptReason>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Detach {
    pub reason: Option<String>,
}

/// A capability-gated, fully fenced request to change or exercise one
/// standalone session's Host-owned retirement contract.
///
/// This is deliberately not an extension of [`Detach`]. EOF, socket loss,
/// process teardown, and every legacy Detach reason remain preserve-only.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SessionRetirementRequest {
    pub request_id: String,
    pub expected_fence: SessionFence,
    pub action: SessionRetirementAction,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionRetirementAction {
    GracefulClientDeparture,
    /// Compensates a create that became externally discoverable but never
    /// reached a presentation. Authorization is carried only by the redacted
    /// Hello proof; the Host additionally requires an unchanged zero attach
    /// generation before it may retire anything.
    AbandonUnpresentedCreationV1,
    Configure {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        policy: Option<SessionRetirementPolicy>,
    },
    Sweep {
        apply: bool,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionRetirementReceiptState {
    PolicyUpdated,
    RetirementArmed,
    Eligible,
    SessionPreserved,
    Refused,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionRetirementReceiptReason {
    PolicyNotConfigured,
    OtherClientsAttached,
    ProviderBusy,
    ProviderIdentityChanged,
    ProcessObservationUnavailable,
    PersistenceUnavailable,
    SessionExited,
    GenerationChanged,
    HostExiting,
    ManagedSession,
    UnsupportedAction,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SessionRetirementReceipt {
    pub request_id: String,
    pub state: SessionRetirementReceiptState,
    pub reason: Option<SessionRetirementReceiptReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<SessionRetirementPolicy>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Exit {
    #[serde(with = "super::json_u64")]
    pub final_output_seq: u64,
    pub exit_code: Option<i32>,
    pub platform_status: Option<String>,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    IdentityMismatch,
    UnsupportedProtocolVersion,
    UnsupportedCapability,
    AuthorizationDenied,
    DegradedAuthorizationUnavailable,
    ControllerConflict,
    StaleControllerGeneration,
    ReplayGap,
    SessionExited,
    PtyLost,
    StaleDiscovery,
    ResourceLimit,
    InvalidTerminalDimensions,
    PlatformResizeFailed,
    TransportClosed,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryPosture {
    Never,
    Reconnect,
    RetryAfterResync,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ErrorFrame {
    pub code: ErrorCode,
    /// Original client-boundary failure when a relay has no Host refusal to forward.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_code: Option<String>,
    pub message: String,
    pub retry: RetryPosture,
    pub required_capability: Option<String>,
    pub supported_versions: Option<VersionRange>,
    pub in_reply_to_request_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::AgentProvider;

    #[test]
    fn agent_provider_ids_parse_at_the_process_boundary() {
        assert_eq!(AgentProvider::from_id("codex"), Some(AgentProvider::Codex));
        assert_eq!(
            AgentProvider::from_id("qwen-code"),
            Some(AgentProvider::QwenCode)
        );
        assert_eq!(AgentProvider::from_id("CoDeX"), None);
        assert_eq!(AgentProvider::from_id("unknown"), None);
    }
}

#[cfg(test)]
#[test]
fn compaction_is_optional_in_both_directions() {
    #[derive(Deserialize)]
    struct Old {
        activity: AgentRuntimeActivity,
    }
    let old = serde_json::json!({"activity":"working","attention":"none","request_id":"one","turn_completed":false});
    let mut report: AgentStateReport = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(&report).unwrap(), old);
    for phase in ["pending", "started", "ended", "future"] {
        let mut wire = old.clone();
        wire["compaction"] = serde_json::json!(phase);
        let report: AgentStateReport = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(report).unwrap(),
            if phase == "future" { old.clone() } else { wire }
        );
    }
    report.compaction = Some(AgentCompaction::Started);
    let old_reader: Old = serde_json::from_value(serde_json::to_value(report).unwrap()).unwrap();
    assert_eq!(old_reader.activity, AgentRuntimeActivity::Working);
    let mut pending = old.clone();
    pending["activity"] = serde_json::json!("waiting");
    pending["compaction"] = serde_json::json!("pending");
    let current: AgentStateReport = serde_json::from_value(pending.clone()).unwrap();
    assert_eq!(serde_json::to_value(&current).unwrap(), pending);
    assert_eq!(
        serde_json::from_value::<Old>(pending).unwrap().activity,
        AgentRuntimeActivity::Waiting
    );
    let old = serde_json::json!({"activity":"working","attention":"none","terminal_epoch":"terminal",
        "revision":"1","observed_through_output_seq":"1","source":"provider_event","lifecycle":"running"});
    let mut state: AgentRuntimeStateProjection = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(&state).unwrap(), old);
    state.compacting_since_unix_ms = Some(42);
    let old_reader: Old = serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
    assert_eq!(old_reader.activity, AgentRuntimeActivity::Working);
}
