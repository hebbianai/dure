//! The question or approval a provider reported, followed from the terminal.
//!
//! A provider reports a prompt when it asks, and as a rule when it moves on:
//! its next tool call, its turn's end. Claude Code's hooks report neither the
//! answer nor what follows it: no hook runs when the person approves or
//! denies, when their own hook answers for them, or when Escape interrupts
//! the approved tool, and the next event can be minutes away. Its program
//! status (OSC 7501) shows all of it: the program is `blocked` while any
//! prompt waits for the person, whatever it draws over it, and reports
//! something else as soon as none does.
//!
//! So where the provider is reported through ordered events
//! (`provider_reports_ordered_events`) and its program reports its status,
//! the prompt is what the program's dialog shows:
//! - a report that finds a dialog open raises a wait for the person, and so
//!   does a dialog that opens while a reported prompt waits for one. It
//!   carries the request only if that dialog is the request's own
//!   (`ReportedPrompt::is_shown_by`), and an answer is admitted only then and
//!   while the screen shows that dialog (`takes_answer`);
//! - a prompt whose report finds no dialog, or another one, waits for its own
//!   (`WaitingPrompt`), and so does one whose report a later event overtook.
//!   Something may have answered it already, and then none comes;
//! - requests with one name can not be told apart, so while more than one
//!   may still be asked, their dialogs show none of them. A request the Host
//!   stopped waiting for may be asked until the turn ends, and one it never
//!   heard of may have opened the dialog that stands: a request is shown only
//!   by a dialog that opened at most `REPORT_DELAY` before it was reported;
//! - the prompt stands while its dialog does, whatever the provider does
//!   beside it, such as a background agent's tool call. Only a turn that
//!   failed or finished ends it before. It ends when the dialog closes or
//!   shows something else, and the provider goes on with what it was doing
//!   when it asked, or with the background work alone once its turn ended
//!   beside the dialog, whichever order that end arrived in;
//! - work its answer let go on can still be interrupted. The program coming
//!   to `idle`, with no finished or failed turn to report, leaves a provider
//!   at rest: it waits, or runs on what an earlier turn's end left (`at_rest`).
//!
//! For any other reporter the program may show something else than what the
//! provider asked, so its dialog closing ends the prompt only after key input
//! reached the terminal since the attention was raised (the person's keys, or
//! the Host's own answer), and once the program is `idle` (#1582, #1584)
//! or Qwen reports working past its approval.
//! Until then its attention stands, and its keys no longer go to it.
//!
//! For every reporter the end of a turn ends the attention when key input may
//! have answered it, or the program shows no dialog for it any more
//! (`attention_may_be_answered`). A turn the program reports `done` or
//! `error` is the provider's to report, and no turn is counted here.
//!
//! A gate such as the sign-in is never left this way: only the provider's
//! report that it moved past it ends it.
mod question_answers;
use super::agent_runtime::ControllerDraftEdit;
use super::approval_dialog;
use super::line_reading::RowCell;
use super::reported_prompt::{PromptRequest, ReportedPrompt};
use super::{
    AgentRuntimeObservation, AgentStateReportFold, AgentStateReportObservation, TerminalReplay,
    TerminalReplayError,
};
use crate::local_protocol::{
    AgentApprovalAlways, AgentApprovalDialog, AgentApprovalDialogDrawing,
    AgentQuestionDialogDrawing, AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
    AgentRuntimeStateProjection, ProgramStatusProjection, ProgramStatusState,
};
pub(super) use question_answers::QuestionAnswering;
pub use question_answers::{QuestionAnswers, QuestionWait};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// How long a reported prompt waits for its dialog while the program shows
/// none. The program reports its dialog before the report is sent, so only a
/// Host that reads the terminal late ever needs it.
const DIALOG_READ_DELAY: Duration = Duration::from_secs(1);

/// How long after the program shows something its report may come: a request
/// after its dialog opened, a turn's failure after the program's `error`, a
/// turn the answer to a dialog began after the program left that dialog
/// (`turnless_submit`). The program shows it as it runs the reporter, which
/// gives up before this.
pub(super) const REPORT_DELAY: Duration = Duration::from_secs(3);

/// More prompts than this at once drop the oldest, which then waits as any
/// dialog no provider reported (`terminal_dialog`).
const MAX_WAITING_PROMPTS: usize = 16;

/// More names than this of requests nothing waits for are not told apart.
const MAX_FORGOTTEN_NAMES: usize = 1024;

/// How long an answer waits after the Host first saw its dialog take one, an
/// approval's or a question's. Claude Code drops a key typed into a dialog it
/// drew moments before: in 2.1.346, `1` sent within about 125 ms of the
/// drawing is lost, and from about 150 ms on it is taken.
pub const APPROVAL_ANSWER_DELAY: Duration = Duration::from_millis(500);

/// Since when the raised prompt's dialog takes an answer, and for which
/// attention.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct AnswerableSince {
    attention_id: String,
    dialog: String,
    since: Instant,
}

/// How long the rule an option saves must stand unchanged on its dialog
/// before "Always allow" is offered with it and its key is taken. Claude Code
/// 2.1.346 may first draw the request's own command there, and a wider rule
/// in its place once it has worked one out. An answer names only its
/// attention, so this is longer than any answer waits (twice
/// `APPROVAL_ANSWER_DELAY`, hmux-runtime's budget): a rule that takes the
/// place of the one a surface showed never settles before that answer is
/// written or refused.
pub const ALWAYS_RULE_SETTLE: Duration = Duration::from_millis(1500);
const _: () = assert!(ALWAYS_RULE_SETTLE.as_millis() > 2 * APPROVAL_ANSWER_DELAY.as_millis());

/// The rule the raised approval's dialog shows for "Always allow", since when
/// it stands unchanged, and for which attention (`follow_always_rule`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct AlwaysRule {
    attention_id: String,
    rule: String,
    since: Instant,
}

/// The raised prompt's dialog while it takes an answer from outside the
/// terminal (`answerable`), and what its adapter says of how it is drawn.
pub(super) enum Answerable<'a> {
    Approval {
        dialog: &'a AgentApprovalDialog,
        drawing: &'a AgentApprovalDialogDrawing,
        /// What the screen shows of it.
        shown: approval_dialog::ShownDialog,
    },
    Question {
        dialog: &'a AgentApprovalDialog,
        drawing: &'a AgentQuestionDialogDrawing,
    },
}

impl<'a> Answerable<'a> {
    pub(super) fn dialog(&self) -> &'a AgentApprovalDialog {
        match self {
            Self::Approval { dialog, .. } | Self::Question { dialog, .. } => dialog,
        }
    }
}

/// What a fold knows of the request a prompt asks.
#[derive(Clone, Debug)]
pub(super) enum AskedRequest {
    /// Nothing new, such as the provider's own notice of the prompt it already
    /// described: a question or approval that goes on keeps its request.
    Continued,
    /// This prompt's: the request, or none to show.
    Is(Option<PromptRequest>),
}

/// What the provider last reported that it asks, as the terminal shows it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct ProviderPrompt {
    episode: PromptEpisode,
    /// Reported prompts the program does not show, oldest first.
    waiting: Vec<WaitingPrompt>,
    forgotten: ForgottenRequests,
    /// The event that described the prompt that opened with no program status
    /// to show it.
    unshown_sequence: Option<u64>,
}

/// Requests of this turn that the Host no longer waits for, though the
/// program may still ask them: it opens a background agent's dialog only once
/// the person's own hooks have run, however long they take.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct ForgottenRequests {
    /// The names of their dialogs.
    names: HashSet<String>,
    /// How many there are, with or without a dialog or a name of their own.
    count: usize,
    /// There were more than the Host keeps, so any dialog may be one's.
    uncounted: bool,
}

impl ForgottenRequests {
    fn add(&mut self, request: &ReportedPrompt) {
        self.count = self.count.saturating_add(1);
        let Some(dialog) = request.dialog() else {
            return;
        };
        if self.names.len() == MAX_FORGOTTEN_NAMES {
            self.uncounted = true;
        } else {
            self.names.insert(dialog.name.clone());
        }
    }

    fn may_share_its_name_with(&self, request: &ReportedPrompt) -> bool {
        request
            .dialog()
            .is_some_and(|dialog| self.uncounted || self.names.contains(&dialog.name))
    }
}

/// The prompt that is raised, or was last.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
enum PromptEpisode {
    /// None: the provider never asked, or moved past what it asked.
    #[default]
    Closed,
    /// It waits for the person: text and Enter written now would answer it.
    Open {
        /// The prompt, if the program's dialog is its own.
        prompt: Option<ReportedPrompt>,
        /// The provider's turn had ended and only background work ran.
        over_background_work: bool,
    },
    /// The program shows no dialog for it, so the keys do not go to it: it
    /// closed that dialog, or shows none since the report. The provider has
    /// reported nothing since.
    Left,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct WaitingPrompt {
    prompt: ReportedPrompt,
    reported_at: Instant,
    /// None while the program shows another prompt, which this one may
    /// follow however long that takes.
    until: Option<Instant>,
}

/// Whether the attention is a question or an approval.
fn asks(attention: AgentRuntimeAttention) -> bool {
    matches!(
        attention,
        AgentRuntimeAttention::InputRequired | AgentRuntimeAttention::ApprovalRequired
    )
}

impl ProviderPrompt {
    /// Follows a provider report the program's status says nothing about: a
    /// question or approval opens an episode, an idle report of the same one
    /// (`keeps_attention_episode`) keeps it, and any other report means the
    /// provider moved past it. What waits for its dialog still does. The
    /// dialog of the prompt that stood may still be open, and the reported
    /// one's still to come.
    pub(super) fn follow_report(
        &mut self,
        report: &AgentStateReportObservation,
        keeps_attention_episode: bool,
    ) {
        let ends = asks(report.attention) || !keeps_attention_episode;
        if let PromptEpisode::Open {
            prompt: Some(raised),
            ..
        } = &self.episode
        {
            if ends {
                self.forgotten.add(raised);
            }
        }
        if asks(report.attention) {
            let asked = ReportedPrompt::of(report);
            self.forgotten.add(&asked);
            // A report without content is the provider's own notice of the
            // prompt it already described (`AskedRequest::Continued`).
            if asked.request.is_some() {
                self.unshown_sequence = asked.source_sequence;
            }
            self.episode = PromptEpisode::Open {
                prompt: None,
                over_background_work: false,
            };
        } else if !keeps_attention_episode {
            self.episode = PromptEpisode::Closed;
        }
    }

    fn is_open(&self) -> bool {
        matches!(self.episode, PromptEpisode::Open { .. })
    }

    /// What the raised prompt's answer lets go on: the background work the
    /// turn it was asked in left as it ended, or that turn, which works on.
    fn lets_go_on(&mut self, background_work: bool) {
        if let PromptEpisode::Open {
            over_background_work,
            ..
        } = &mut self.episode
        {
            *over_background_work = background_work;
        }
    }

    /// The raised prompt, if it is the one `dialog` shows.
    fn shown_by(&self, dialog: &ProgramStatusProjection) -> Option<&ReportedPrompt> {
        match &self.episode {
            PromptEpisode::Open { prompt, .. } => {
                prompt.as_ref().filter(|prompt| prompt.is_shown_by(dialog))
            }
            PromptEpisode::Closed | PromptEpisode::Left => None,
        }
    }

    /// How many requests the Host knows may wait for a dialog now: the
    /// raised one, those reported and not shown yet, and those it no longer
    /// waits for, which the program may still ask. Any number once it lost
    /// count of those.
    fn known_waiting(&self) -> Option<usize> {
        (!self.forgotten.uncounted).then(|| 1 + self.waiting.len() + self.forgotten.count)
    }

    /// Whether the person is needed for a dialog that is no reported prompt's.
    fn is_open_for_another_dialog(&self) -> bool {
        matches!(self.episode, PromptEpisode::Open { prompt: None, .. })
    }

    /// `asked`, reported at `now`, waits for its dialog. So does a raised
    /// prompt that this leaves unsure: the dialog on the terminal may be
    /// either's. An approval that says nothing of itself, beside a raised one,
    /// is the provider's own notice of that. One that names only its dialog,
    /// such as Claude Code's plan review, is its own.
    fn wait(&mut self, asked: ReportedPrompt, until: Option<Instant>, now: Instant) {
        if let PromptEpisode::Open {
            prompt: Some(raised),
            ..
        } = &self.episode
        {
            if raised.attention == AgentRuntimeAttention::ApprovalRequired
                && asked.attention == raised.attention
                && asked.request.is_none()
            {
                return;
            }
        }
        let waits = |prompt| WaitingPrompt {
            prompt,
            reported_at: now,
            until,
        };
        self.waiting.push(waits(asked));
        self.drop_the_oldest();
        if let PromptEpisode::Open { prompt, .. } = &mut self.episode {
            let (waiting, forgotten) = (&self.waiting, &self.forgotten);
            let unsure = prompt.take_if(|raised| {
                forgotten.may_share_its_name_with(raised)
                    || waiting
                        .iter()
                        .any(|waiting| waiting.prompt.shares_its_name_with(raised))
            });
            self.waiting.extend(unsure.map(waits));
            self.drop_the_oldest();
        }
    }

    fn drop_the_oldest(&mut self) {
        if self.waiting.len() > MAX_WAITING_PROMPTS {
            self.waiting.remove(0);
            self.forgotten.uncounted = true;
        }
    }

    /// The program shows a dialog, which the waiting prompts may follow, or
    /// none, which leaves them `DIALOG_READ_DELAY`.
    fn follow_dialog(&mut self, open: bool, now: Instant) {
        let forgotten = &mut self.forgotten;
        self.waiting.retain(|waiting| {
            let waits = waiting.until.is_none_or(|until| now <= until);
            if !waits {
                forgotten.add(&waiting.prompt);
            }
            waits
        });
        for waiting in &mut self.waiting {
            waiting.until = if open {
                None
            } else {
                waiting.until.or(Some(now + DIALOG_READ_DELAY))
            };
        }
    }

    /// Takes the waiting prompt shown by `dialog`, open under its name since
    /// `named_since`, unless that may be another's.
    fn take_shown_by(
        &mut self,
        dialog: &ProgramStatusProjection,
        named_since: Option<Instant>,
    ) -> Option<ReportedPrompt> {
        let shown = self.waiting.iter().position(|waiting| {
            waiting.prompt.is_shown_by(dialog)
                && (waiting.prompt.dialog().is_none()
                    || named_since.is_some_and(|since| waiting.reported_at <= since + REPORT_DELAY))
        })?;
        let prompt = &self.waiting[shown].prompt;
        let sharing = self
            .waiting
            .iter()
            .filter(|waiting| waiting.prompt.shares_its_name_with(prompt));
        if self.forgotten.may_share_its_name_with(prompt) || sharing.count() > 1 {
            return None;
        }
        Some(self.waiting.remove(shown).prompt)
    }

    /// The turn ended and nothing of it runs on: nothing it asked still waits.
    pub(super) fn turn_ended(&mut self) {
        self.waiting.clear();
        self.forgotten = ForgottenRequests::default();
    }
}

impl TerminalReplay {
    /// Whether the running provider reports a question or approval prompt it
    /// has not moved past, and the keys still go to it. Text and Enter
    /// written now would answer that prompt for the person, however the
    /// provider draws it.
    #[must_use]
    pub fn has_open_provider_prompt(&self) -> bool {
        self.provider_prompt.is_open() && self.reported_prompt().is_some()
    }

    /// Whether a question the provider asks as it starts takes the key folded
    /// as `edit`: Codex's about hooks nobody approved, which takes an
    /// option's number. The program reports no status the Host reads there,
    /// so only the provider's report tells of the question. It takes the
    /// digit as long as no key before that may have answered it
    /// (`past_start_question`): after one, Codex may show its line already.
    /// Codex 0.179 also shows a line while it starts, so a single digit typed
    /// there between the report and the question counts as its answer too.
    /// Any other key stays the line's: a letter is no option, and what reads
    /// as an arrow may be an Enter the terminal encoded. A question of a
    /// later turn can take text or stand beside another line, as Codex's
    /// `/side` chat does, and a sign-in can stand beside the provider's own
    /// prompt.
    pub(super) fn start_question_takes(&self, edit: &ControllerDraftEdit) -> bool {
        let ControllerDraftEdit::Inserted(text) = edit else {
            return false;
        };
        text.single_character()
            .is_some_and(|key| key.starts_with(|key: char| key.is_ascii_digit()))
            && !self.past_start_question
            && self.has_open_provider_prompt()
            && self.agent_startup_gate().is_none()
            && self.program_state().is_none()
    }

    /// Whether `key` typed now answers the raised prompt: its dialog takes
    /// an answer (`answerable`), the key is one of its answers, and the
    /// screen is not in the middle of an update.
    /// An approval's option that saves a rule takes its key only while it
    /// shows the rule that had settled there by `settled_by`
    /// (`answerable_always`).
    pub(super) fn takes_answer(&self, key: &str, settled_by: Instant) -> bool {
        if self.synchronized_update.is_open() {
            return false;
        }
        match self.answerable() {
            Some(Answerable::Approval { drawing, .. }) => {
                drawing.keys.iter().any(|answer| answer == key)
                    || drawing.always.as_ref().is_some_and(|always| {
                        always.key == key && self.answerable_always(settled_by).is_some()
                    })
            }
            Some(Answerable::Question { drawing, .. }) => {
                drawing.keys.iter().any(|answer| answer == key)
            }
            None => false,
        }
    }

    /// What allowing the raised approval always saves, as the provider
    /// writes it: the rule its dialog's option shows now while the dialog
    /// takes an answer, if it had stood unchanged there for
    /// `ALWAYS_RULE_SETTLE` by `settled_by` (`AlwaysRule`). Its time starts
    /// again whenever the dialog shows another rule.
    pub(super) fn answerable_always(&self, settled_by: Instant) -> Option<AgentApprovalAlways> {
        self.always_of(&self.answerable()?, settled_by)
    }

    /// What "Always allow" saves beside `answerable` by `settled_by`, as
    /// `answerable_always` says.
    pub(super) fn always_of(
        &self,
        answerable: &Answerable<'_>,
        settled_by: Instant,
    ) -> Option<AgentApprovalAlways> {
        let Answerable::Approval { drawing, shown, .. } = answerable else {
            return None;
        };
        let attention_id = self.raised_attention_id()?;
        let shown = shown.always.as_ref()?;
        let followed = self
            .always_rule
            .as_ref()
            .filter(|followed| followed.attention_id == attention_id && &followed.rule == shown)?;
        let always = AgentApprovalAlways {
            rule: drawing.always.as_ref()?.saved(shown),
        };
        (settled_by.saturating_duration_since(followed.since) >= ALWAYS_RULE_SETTLE
            && always.is_valid())
        .then_some(always)
    }

    /// Follows, at `now`, the rule the raised approval's dialog shows for
    /// "Always allow" and since when (`AlwaysRule`), while it takes an
    /// answer. Any other rule, or none, starts it again.
    fn follow_always_rule(&mut self, now: Instant) {
        let Some(attention_id) = self.raised_attention_id() else {
            return;
        };
        let Some(Answerable::Approval { shown, .. }) = self.answerable() else {
            return;
        };
        let followed = shown.always.map(|rule| {
            let since = self
                .always_rule
                .as_ref()
                .filter(|followed| followed.attention_id == attention_id && followed.rule == rule)
                .map_or(now, |followed| followed.since);
            AlwaysRule {
                attention_id: attention_id.to_owned(),
                rule,
                since,
            }
        });
        self.always_rule = followed;
    }

    /// The raised prompt's dialog while it would take an answer from outside
    /// the terminal: the program reports it open, no key may have answered it
    /// or reached the terminal since the prompt was raised, and the live
    /// screen shows it whole (`approval_dialog`). The answer itself is checked
    /// again when it comes (`attention_response_admitted`).
    pub(super) fn answerable(&self) -> Option<Answerable<'_>> {
        let state = self.reported_prompt()?;
        if self.raised_attention_answered() || !self.program_status.dialog_unanswered() {
            return None;
        }
        let status = self
            .program_status
            .root()
            .filter(|status| status.state == ProgramStatusState::Blocked)?;
        let prompt = self.provider_prompt.shown_by(&status)?;
        let dialog = prompt.dialog()?;
        match prompt.request.as_ref()? {
            PromptRequest::Approval(_) if state.approval_request.is_some() => {
                let drawing = dialog.drawing.as_deref()?;
                let shown = approval_dialog::shown(
                    drawing,
                    &self.screen_rows()?,
                    self.terminal.cursor_position(),
                    self.provider_prompt.known_waiting(),
                )?;
                Some(Answerable::Approval {
                    dialog,
                    drawing,
                    shown,
                })
            }
            PromptRequest::Question(request) if state.question_request.is_some() => {
                let drawing = request.drawing.as_deref()?;
                // A drawing describes the dialog of one question (`is_valid`).
                let question = request.questions.first()?;
                approval_dialog::question::shown(
                    question,
                    drawing,
                    &self.screen_rows()?,
                    self.terminal.cursor_position(),
                )
                .then_some(Answerable::Question { dialog, drawing })
            }
            PromptRequest::Approval(_) | PromptRequest::Question(_) => None,
        }
    }

    /// The identity of the attention that is raised.
    fn raised_attention_id(&self) -> Option<&str> {
        self.agent_runtime_state.as_ref()?.attention_id.as_deref()
    }

    /// The attention and the dialog that would take an answer now.
    fn answerable_attention(&self) -> Option<(&str, &str)> {
        let answerable = self.answerable()?;
        Some((self.raised_attention_id()?, &answerable.dialog().name))
    }

    /// Follows, at `now`, since when the raised prompt's dialog takes an
    /// answer. Output only starts that, as a frame drawn in several reads may
    /// show the dialog in part for a moment; a projection the program, the
    /// provider or the poll leads to (`may_end`) also ends it. Nothing is
    /// read in the middle of an update.
    pub(super) fn follow_answerable_dialog(&mut self, now: Instant, may_end: bool) {
        if self.synchronized_update.is_open() {
            return;
        }
        self.follow_always_rule(now);
        let followed = match (self.answerable_attention(), &self.answerable_since) {
            (Some((attention_id, dialog)), Some(since))
                if since.attention_id == attention_id && since.dialog == dialog =>
            {
                return;
            }
            (Some((attention_id, dialog)), _) => Some(AnswerableSince {
                attention_id: attention_id.into(),
                dialog: dialog.into(),
                since: now,
            }),
            (None, _) if may_end => None,
            (None, _) => return,
        };
        self.answerable_since = followed;
    }

    /// When an answer to `attention_id` may be written: `APPROVAL_ANSWER_DELAY`
    /// after its dialog first took one, as the program might drop a key
    /// before. None where it is not that attention's dialog that takes one,
    /// or the Host did not follow since when: nothing waits then.
    pub(super) fn answer_ready_at(&self, attention_id: &str) -> Option<Instant> {
        let (current, dialog) = self.answerable_attention()?;
        let since = self.answerable_since.as_ref()?;
        (current == attention_id && since.attention_id == current && since.dialog == dialog)
            .then(|| since.since + APPROVAL_ANSWER_DELAY)
    }

    /// The live screen, row by row.
    fn screen_rows(&self) -> Option<Vec<Vec<RowCell>>> {
        let (rows, _) = self.terminal.size();
        (0..rows)
            .map(|row| self.terminal.row_cells(row))
            .collect::<Result<Vec<_>, _>>()
            .ok()
    }

    /// The running provider's question or approval attention, if one stands.
    fn reported_prompt(&self) -> Option<&AgentRuntimeStateProjection> {
        self.agent_runtime_state.as_ref().filter(|state| {
            state.lifecycle == AgentRuntimeLifecycle::Running && asks(state.attention)
        })
    }

    /// Whether the provider's turn had ended, with only background work
    /// running, when it asked the prompt that stands or asks one now.
    fn asked_over_background_work(&self) -> bool {
        match self.provider_prompt.episode {
            PromptEpisode::Open {
                over_background_work,
                ..
            } => over_background_work,
            PromptEpisode::Closed | PromptEpisode::Left => self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|current| current.background_work),
        }
    }

    /// What `report` says beside what the program shows, and the prompt that
    /// leaves, or None where the report alone decides.
    pub(super) fn read_beside_the_program(
        &self,
        report: &AgentStateReportObservation,
        now: Instant,
    ) -> (AgentStateReportObservation, Option<ProviderPrompt>) {
        self.read_where_the_program_decides(report, now)
            .map_or_else(
                || {
                    // Nothing says the request's dialog is on the terminal.
                    let request = report.request().and_then(PromptRequest::unshown);
                    (report.clone().asking(request), None)
                },
                |(seen, prompt)| (seen, Some(prompt)),
            )
    }

    /// `read_beside_the_program` where the program decides: not for a
    /// reporter without source order, a program that reports no status, or a
    /// report that is neither a prompt nor made while one is shown.
    fn read_where_the_program_decides(
        &self,
        report: &AgentStateReportObservation,
        now: Instant,
    ) -> Option<(AgentStateReportObservation, ProviderPrompt)> {
        let status = self
            .program_status
            .root()
            .filter(|_| self.provider_reports_ordered_events())?;
        if report.startup_gate.is_some() || self.agent_startup_gate().is_some() {
            return None;
        }
        if asks(report.attention) {
            return Some(self.read_asked_prompt(report, &status, now));
        }
        // The prompt stands while the program shows it. The report still
        // says what the provider does beside it.
        let stands = status.state == ProgramStatusState::Blocked
            && self.has_open_provider_prompt()
            && report.attention == AgentRuntimeAttention::None
            && !self.ends_turn(report);
        if !stands {
            return None;
        }
        let mut prompt = self.provider_prompt.clone();
        let over_background_work = self.asked_over_background_work();
        prompt.lets_go_on(match report.activity {
            // A background agent's tool call never grants the prompt that
            // the end of the turn does.
            AgentRuntimeActivity::Working => over_background_work && report.background_work,
            _ => over_background_work || report.background_work,
        });
        let seen = AgentStateReportObservation {
            activity: AgentRuntimeActivity::Waiting,
            background_work: false,
            ..report.clone()
        };
        Some((seen, prompt))
    }

    fn read_asked_prompt(
        &self,
        report: &AgentStateReportObservation,
        status: &ProgramStatusProjection,
        now: Instant,
    ) -> (AgentStateReportObservation, ProviderPrompt) {
        let asked = ReportedPrompt::of(report);
        let over_background_work = self.asked_over_background_work();
        let without_prompt = |activity, background_work| {
            AgentStateReportObservation {
                activity,
                attention: AgentRuntimeAttention::None,
                background_work,
                ..report.clone()
            }
            .asking(None)
        };
        let mut prompt = self.provider_prompt.clone();
        match status.state {
            // Back at its own prompt, the program waits for nothing it asked.
            ProgramStatusState::Idle => (
                without_prompt(AgentRuntimeActivity::Waiting, false),
                ProviderPrompt::default(),
            ),
            ProgramStatusState::Blocked => {
                let attention = asked.attention;
                let stood = self.has_open_provider_prompt() && prompt.shown_by(status).is_some();
                prompt.wait(asked, None, now);
                if stood && prompt.shown_by(status).is_some() {
                    // Another prompt stands for this dialog, or this is the
                    // provider's own notice of it.
                    return (without_prompt(AgentRuntimeActivity::Waiting, false), prompt);
                }
                // The person is needed, also when this is not its dialog.
                let named_since = self.program_status.dialog_named_since();
                let shown = prompt.take_shown_by(status, named_since);
                let raised = shown
                    .clone()
                    .unwrap_or_else(|| ReportedPrompt::of_another(status, attention));
                let seen = AgentStateReportObservation {
                    attention: raised.attention,
                    ..report.clone()
                }
                .asking(raised.shown_request());
                prompt.episode = PromptEpisode::Open {
                    prompt: shown,
                    over_background_work,
                };
                (seen, prompt)
            }
            _ => {
                prompt.episode = PromptEpisode::Left;
                prompt.wait(asked, Some(now + DIALOG_READ_DELAY), now);
                (
                    without_prompt(AgentRuntimeActivity::Working, over_background_work),
                    prompt,
                )
            }
        }
    }

    /// Folds a report that a later event overtook (`causal_report_matches`).
    /// It says nothing of the provider any more, except that a prompt it
    /// asked may still wait, and what its own turn did after the events
    /// before it: hooks that overlap can arrive in either order. The turn
    /// may have ended beside the work it left, which may still run, or
    /// worked on (`follow_overtaken_turn`). Such a prompt waits for its
    /// dialog, and nothing it says ends that work (`at_rest`).
    pub(super) fn fold_overtaken_report(
        &mut self,
        report: AgentStateReportObservation,
        now: Instant,
    ) -> Result<AgentStateReportFold, TerminalReplayError> {
        // An ordered SessionStart can be too weak to settle an open turn
        // even when newer than it. It still ends the live summary.
        if self.compaction.is_some()
            && report.activity == AgentRuntimeActivity::Waiting
            && !report.background_work
            && report
                .causality
                .as_ref()
                .zip(self.report_causality.as_ref())
                .is_some_and(|(incoming, current)| incoming.sequence > current.sequence)
        {
            self.finish_compaction();
            return self.publish_compaction(now);
        }
        let overtaken = report
            .causality
            .as_ref()
            .zip(self.report_causality.as_ref())
            .is_some_and(|(incoming, current)| incoming.sequence < current.sequence);
        let mut published = None;
        if overtaken {
            self.remember_own_turn_report(&report);
            self.remember_overtaken_turn_end(&report);
            published = self.follow_overtaken_turn(&report, now)?;
            // Its turn ended all the same, and took the prompts queued into
            // it along (`queued_turn`).
            self.take_queued_prompts(&report);
        }
        if overtaken && asks(report.attention) {
            if self.program_state().is_none() {
                self.provider_prompt
                    .forgotten
                    .add(&ReportedPrompt::of(&report));
            } else {
                self.provider_prompt
                    .wait(ReportedPrompt::of(&report), None, now);
                published = self.follow_provider_prompt(false, now)?.or(published);
            }
        }
        Ok(published.map_or(AgentStateReportFold::NoOp, |projection| {
            AgentStateReportFold::Applied(Box::new(projection))
        }))
    }

    /// What `report` says of the provider's own turn though a later event
    /// overtook it, unless a report since said otherwise
    /// (`own_turn_reported_since`): the turn ended beside the work it left,
    /// as when a background agent's tool call overtakes the turn's Stop, or
    /// it works on, as one its Stop hook kept going does behind such a call.
    /// The agent then reads as it would had the report arrived in order:
    /// what a standing prompt's answer lets go on is that work or that turn
    /// (`read_where_the_program_decides`), and with no prompt standing the
    /// provider rests beside that work, its prompt ready, or works on its
    /// turn, unless a later end still settles.
    fn follow_overtaken_turn(
        &mut self,
        report: &AgentStateReportObservation,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let beside_work = if report.work_left_by_turn() == Some(true) {
            true
        } else if report.reports_own_turn_work() {
            false
        } else {
            return Ok(None);
        };
        let still_says = report
            .causality
            .as_ref()
            .is_some_and(|incoming| !self.own_turn_reported_since(incoming.sequence));
        if !still_says {
            return Ok(None);
        }
        if self.provider_prompt.is_open() {
            self.provider_prompt.lets_go_on(beside_work);
            return Ok(None);
        }
        // A later end that still settles says what is left once it does.
        if self.pending_turn_completion.is_some() {
            return Ok(None);
        }
        let reads_otherwise = self.running_agent().is_some_and(|state| {
            state.activity == AgentRuntimeActivity::Working
                && state.background_work != beside_work
                && state.attention == AgentRuntimeAttention::None
        });
        if !reads_otherwise {
            return Ok(None);
        }
        self.fold_asking_nothing(AgentRuntimeActivity::Working, beside_work, now)
    }

    /// Whether the current attention may be answered already, so the end of
    /// its turn ends it. Key input since it was raised may have answered it.
    /// So may something else, such as the person's own hook, when it is the
    /// provider's prompt and the program reports its state but no dialog. A
    /// completion alone shows neither: its reporter may leave out that the
    /// prompt still stands.
    pub(super) fn attention_may_be_answered(&self) -> bool {
        self.raised_attention_answered()
            || (self.reported_prompt().is_some()
                && self.agent_startup_gate().is_none()
                && self
                    .program_state()
                    .is_some_and(|state| state != ProgramStatusState::Blocked))
    }

    /// Follows the prompt after the program's status changed, when
    /// `dialog_closed` says a dialog it reported open closed in that read.
    /// Returns the projection to publish when that raised a prompt, or ended
    /// one or the work that went on from it.
    pub(super) fn follow_provider_prompt(
        &mut self,
        dialog_closed: bool,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let Some(status) = self.program_status.root() else {
            return Ok(None);
        };
        let mut published = None;
        if self.provider_reports_ordered_events() {
            published = self.follow_shown_prompt(&status, dialog_closed, now)?;
            // A question or approval a completed turn kept, as nothing said it
            // was answered (`attention_may_be_answered`), ends once the
            // program leaves its dialog. The turn's end let go of the prompt,
            // so nothing else follows that dialog. While that end still
            // settles, it ends the prompt itself, and counts.
            if status.state != ProgramStatusState::Blocked
                && self.pending_turn_completion.is_none()
                && !self.provider_prompt.is_open()
                && self.reported_prompt().is_some()
                && self.agent_startup_gate().is_none()
            {
                let (activity, background_work) = self.at_rest();
                published = self
                    .fold_asking_nothing(activity, background_work, now)?
                    .or(published);
            }
        } else if dialog_closed
            && self.raised_attention_answered()
            && self.has_open_provider_prompt()
            && self.agent_startup_gate().is_none()
        {
            self.provider_prompt.episode = PromptEpisode::Left;
            // Qwen 0.33 runs PreToolUse before asking. Its own OSC 7501
            // status reports execution after approval, while the next hook
            // can be minutes away, when the tool finishes.
            let qwen = super::AgentProvider::QwenCode.as_str();
            if status.state == ProgramStatusState::Working
                && status.app.as_deref() == Some(qwen)
                && self
                    .provider_conversation_identity()
                    .is_some_and(|id| id.provider_id == qwen)
                && self
                    .reported_prompt()
                    .is_some_and(|state| state.attention == AgentRuntimeAttention::ApprovalRequired)
            {
                published = self.fold_asking_nothing(AgentRuntimeActivity::Working, false, now)?;
            }
        }
        // What a prompt let go on was interrupted, and the keys that did it
        // have done so.
        if self.provider_prompt.episode == PromptEpisode::Left
            && status.state == ProgramStatusState::Idle
        {
            self.remember_own_turn_rest();
            let (activity, background_work) = self.at_rest();
            published = self
                .fold_asking_nothing(activity, background_work, now)?
                .or(published);
            self.provider_prompt = ProviderPrompt::default();
            self.interrupt_requested = false;
        } else if status.state == ProgramStatusState::Idle && !self.provider_prompt.is_open() {
            // An interrupted turn has no other end.
            self.provider_prompt.turn_ended();
        }
        Ok(published)
    }

    /// Follows the prompt the program's dialog shows: the raised one ends
    /// when that dialog closed or is another, and a waiting one is raised when
    /// the dialog is its own.
    fn follow_shown_prompt(
        &mut self,
        status: &ProgramStatusProjection,
        dialog_closed: bool,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let blocked = status.state == ProgramStatusState::Blocked;
        let over_background_work = self.asked_over_background_work();
        let same_dialog = blocked && !dialog_closed;
        self.provider_prompt.follow_dialog(blocked, now);
        if self.agent_startup_gate().is_some()
            || (same_dialog && self.provider_prompt.shown_by(status).is_some())
        {
            return Ok(None);
        }
        let waiting = self
            .provider_prompt
            .waiting
            .last()
            .map(|waiting| waiting.prompt.attention);
        let named_since = self.program_status.dialog_named_since();
        let shown = blocked
            .then(|| self.provider_prompt.take_shown_by(status, named_since))
            .flatten();
        let stands =
            same_dialog && shown.is_none() && self.provider_prompt.is_open_for_another_dialog();
        let mut published = None;
        if !stands && self.has_open_provider_prompt() {
            self.provider_prompt.episode = PromptEpisode::Left;
            // The question about to be raised is not over in between.
            let hook = shown
                .as_ref()
                .and_then(|prompt| self.question_answering.set_aside(prompt));
            let past =
                self.fold_asking_nothing(AgentRuntimeActivity::Working, over_background_work, now);
            self.question_answering.take_back(hook);
            published = past?;
        }
        // A dialog no waiting prompt is shown by needs the person as well.
        let Some(raised) = shown.clone().or_else(|| {
            waiting
                .filter(|_| blocked)
                .map(|asked| ReportedPrompt::of_another(status, asked))
        }) else {
            return Ok(published);
        };
        self.provider_prompt.episode = PromptEpisode::Open {
            prompt: shown,
            over_background_work,
        };
        Ok(self.fold_prompt(&raised, now)?.or(published))
    }

    /// Folds the running provider into a wait for `prompt`.
    fn fold_prompt(
        &mut self,
        prompt: &ReportedPrompt,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let Some(current) = self.running_agent() else {
            return Ok(None);
        };
        let waits = AgentRuntimeObservation {
            activity: AgentRuntimeActivity::Waiting,
            attention: prompt.attention,
            background_work: false,
            scheduled_only: false,
            ..AgentRuntimeObservation::of(current)
        };
        self.fold_agent_runtime_observation_with_request(
            waits,
            AskedRequest::Is(prompt.shown_request()),
            false,
            false,
            None,
            now,
        )
    }

    /// Folds the running provider, past its prompt or at none, into
    /// `activity` with nothing asked.
    pub(super) fn fold_asking_nothing(
        &mut self,
        activity: AgentRuntimeActivity,
        background_work: bool,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let Some(current) = self.running_agent() else {
            return Ok(None);
        };
        let past = AgentRuntimeObservation {
            activity,
            attention: AgentRuntimeAttention::None,
            background_work,
            // Nothing proves that only scheduled prompts are left: what the
            // answer let go on runs, a turn cut short may have started work
            // that no report named (`at_rest`), and a turn's end that a
            // later event overtook says less than that event may have.
            scheduled_only: false,
            ..AgentRuntimeObservation::of(current)
        };
        self.fold_agent_runtime_observation(past, false, false, now)
    }

    pub(super) fn running_agent(&self) -> Option<&AgentRuntimeStateProjection> {
        self.agent_runtime_state
            .as_ref()
            .filter(|state| state.lifecycle == AgentRuntimeLifecycle::Running)
    }
}
