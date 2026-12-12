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
//! - a report that finds a dialog open raises a wait for the person. It
//!   carries the request only if that dialog is the request's own
//!   (`ReportedPrompt::is_shown_by`), and an answer is admitted only then
//!   (`shows_its_request`);
//! - a prompt whose report finds no dialog, or another one, waits for its own
//!   (`WaitingPrompt`), and so does one whose report a later event overtook.
//!   Something may have answered it already, and then none comes;
//! - the prompt stands while its dialog does, whatever else the provider
//!   reports, such as a background agent's tool call. It ends when the
//!   dialog closes or shows something else, and the provider goes on with
//!   what it was doing when it asked;
//! - work its answer let go on can still be interrupted. The program coming
//!   to `idle`, with no finished or failed turn to report, leaves a provider
//!   that waits.
//!
//! For any other reporter the program may show something else than what the
//! provider asked, so its dialog closing ends the prompt only after key input
//! reached the terminal since the attention was raised (the person's keys, or
//! the Host's own answer), and once the program is `idle` (#1582, #1584).
//! Until then its attention stands, and its keys no longer go to it.
//!
//! For every reporter the end of a turn ends the attention when key input may
//! have answered it, or the program shows no dialog for it any more
//! (`attention_may_be_answered`). A turn the program reports `done` or
//! `error` is the provider's to report, and no turn is counted here.
//!
//! A gate such as the sign-in is never left this way: only the provider's
//! report that it moved past it ends it.
use super::reported_prompt::{ReportedPrompt, attention_of};
use super::{
    AgentRuntimeObservation, AgentStateReportFold, AgentStateReportObservation, TerminalReplay,
    TerminalReplayError,
};
use crate::local_protocol::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
    AgentRuntimeStateProjection, ProgramStatusProjection, ProgramStatusState,
};
use std::time::{Duration, Instant};

/// How long a reported prompt waits for its dialog while the program shows
/// none. The program reports its dialog before the report is sent, so only a
/// Host that reads the terminal late ever needs it.
const DIALOG_READ_DELAY: Duration = Duration::from_secs(1);

/// More prompts than this at once drop the oldest, which then waits as any
/// dialog no provider reported (`terminal_dialog`).
const MAX_WAITING_PROMPTS: usize = 16;

/// What the provider last reported that it asks, as the terminal shows it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct ProviderPrompt {
    episode: PromptEpisode,
    /// Reported prompts the program does not show, oldest first.
    waiting: Vec<WaitingPrompt>,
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
    /// provider moved past it. What waits for its dialog still does.
    pub(super) fn follow_report(
        &mut self,
        report: &AgentStateReportObservation,
        keeps_attention_episode: bool,
    ) {
        if asks(report.attention) {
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

    /// Whether the raised prompt is the one `dialog` shows.
    fn is_shown_by(&self, dialog: &ProgramStatusProjection) -> bool {
        matches!(
            &self.episode,
            PromptEpisode::Open { prompt: Some(prompt), .. } if prompt.is_shown_by(dialog)
        )
    }

    /// Whether the person is needed for a dialog that is no reported prompt's.
    fn is_open_for_another_dialog(&self) -> bool {
        matches!(self.episode, PromptEpisode::Open { prompt: None, .. })
    }

    fn wait(&mut self, prompt: ReportedPrompt, until: Option<Instant>) {
        if self.waiting.len() == MAX_WAITING_PROMPTS {
            self.waiting.remove(0);
        }
        self.waiting.push(WaitingPrompt { prompt, until });
    }

    /// The program shows a dialog, which the waiting prompts may follow, or
    /// none, which leaves them `DIALOG_READ_DELAY`.
    fn follow_dialog(&mut self, open: bool, now: Instant) {
        self.waiting
            .retain(|waiting| waiting.until.is_none_or(|until| now <= until));
        for waiting in &mut self.waiting {
            waiting.until = if open {
                None
            } else {
                waiting.until.or(Some(now + DIALOG_READ_DELAY))
            };
        }
    }

    /// Takes the waiting prompt `dialog` shows.
    fn take_shown_by(&mut self, dialog: &ProgramStatusProjection) -> Option<ReportedPrompt> {
        let shown = self
            .waiting
            .iter()
            .position(|waiting| waiting.prompt.is_shown_by(dialog))?;
        Some(self.waiting.remove(shown).prompt)
    }
}

fn prompt_of(report: &AgentStateReportObservation) -> ReportedPrompt {
    ReportedPrompt {
        attention: report.attention,
        approval_request: report.approval_request.clone(),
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

    /// Whether the program's dialog, as the terminal shows it now, is the one
    /// the raised approval's request names. Keys that answer that approval
    /// are written only then.
    pub(super) fn shows_its_request(&self) -> bool {
        self.program_status.root().is_some_and(|status| {
            status.state == ProgramStatusState::Blocked && self.provider_prompt.is_shown_by(&status)
        }) && self
            .reported_prompt()
            .is_some_and(|state| state.approval_request.is_some())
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
                    let mut alone = report.clone();
                    if let Some(request) = &mut alone.approval_request {
                        request.dialog_name = None;
                    }
                    (alone, None)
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
            && !report.turn_completed;
        if !stands {
            return None;
        }
        let mut prompt = self.provider_prompt.clone();
        if let PromptEpisode::Open {
            over_background_work,
            ..
        } = &mut prompt.episode
        {
            *over_background_work = match report.activity {
                // A background agent's tool call never grants the prompt that
                // the end of the turn does.
                AgentRuntimeActivity::Working => *over_background_work && report.background_work,
                _ => *over_background_work || report.background_work,
            };
        }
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
        let asked = prompt_of(report);
        let over_background_work = self.asked_over_background_work();
        let without_prompt = |activity, background_work| AgentStateReportObservation {
            activity,
            attention: AgentRuntimeAttention::None,
            approval_request: None,
            background_work,
            ..report.clone()
        };
        let mut prompt = self.provider_prompt.clone();
        match status.state {
            // Back at its own prompt, the program waits for nothing it asked.
            ProgramStatusState::Idle => (
                without_prompt(AgentRuntimeActivity::Waiting, false),
                ProviderPrompt::default(),
            ),
            ProgramStatusState::Blocked => {
                // Another prompt already stands for this dialog.
                if self.has_open_provider_prompt() && prompt.is_shown_by(status) {
                    // Without a request it may be the provider's own notice
                    // of the prompt that stands.
                    if asked.approval_request.is_some() {
                        prompt.wait(asked, None);
                    }
                    return (without_prompt(AgentRuntimeActivity::Waiting, false), prompt);
                }
                let mut seen = report.clone();
                let shown = if asked.is_shown_by(status) {
                    Some(asked)
                } else {
                    // The person is needed, but this is not its dialog.
                    seen.attention = attention_of(status, asked.attention);
                    seen.approval_request = None;
                    prompt.wait(asked, None);
                    None
                };
                prompt.episode = PromptEpisode::Open {
                    prompt: shown,
                    over_background_work,
                };
                (seen, prompt)
            }
            _ => {
                prompt.episode = PromptEpisode::Left;
                prompt.wait(asked, Some(now + DIALOG_READ_DELAY));
                (
                    without_prompt(AgentRuntimeActivity::Working, over_background_work),
                    prompt,
                )
            }
        }
    }

    /// Folds a report that a later event overtook (`causal_report_matches`).
    /// It says nothing of the provider any more, except that a prompt it
    /// asked may still wait: hooks that overlap can arrive in either
    /// order. Such a prompt waits for its dialog.
    pub(super) fn fold_overtaken_report(
        &mut self,
        report: AgentStateReportObservation,
        now: Instant,
    ) -> Result<AgentStateReportFold, TerminalReplayError> {
        let overtaken = report
            .causality
            .as_ref()
            .zip(self.report_causality.as_ref())
            .is_some_and(|(incoming, current)| incoming.sequence < current.sequence);
        if !overtaken
            || !asks(report.attention)
            || report.approval_request.is_none()
            || self.program_state().is_none()
        {
            return Ok(AgentStateReportFold::NoOp);
        }
        self.provider_prompt.wait(prompt_of(&report), None);
        let raised = self.follow_provider_prompt(false, now)?;
        Ok(raised.map_or(AgentStateReportFold::NoOp, |projection| {
            AgentStateReportFold::Applied(Box::new(projection))
        }))
    }

    /// Whether the current attention may be answered already, so the end of
    /// its turn ends it. Key input since it was raised may have answered it.
    /// So may something else, such as the person's own hook, when it is the
    /// provider's prompt and the program reports its state but no dialog. A
    /// completion alone shows neither: its reporter may leave out that the
    /// prompt still stands.
    pub(super) fn attention_may_be_answered(&self) -> bool {
        self.attention_input_since_raised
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
        } else if dialog_closed
            && self.attention_input_since_raised
            && self.has_open_provider_prompt()
            && self.agent_startup_gate().is_none()
        {
            self.provider_prompt.episode = PromptEpisode::Left;
        }
        // What a prompt let go on was interrupted, and the keys that did it
        // have done so.
        if self.provider_prompt.episode == PromptEpisode::Left
            && status.state == ProgramStatusState::Idle
        {
            published = self
                .fold_past_prompt(AgentRuntimeActivity::Waiting, false, now)?
                .or(published);
            self.provider_prompt = ProviderPrompt::default();
            self.interrupt_requested = false;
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
        if same_dialog && self.provider_prompt.is_shown_by(status) {
            return Ok(None);
        }
        let shown = blocked
            .then(|| self.provider_prompt.take_shown_by(status))
            .flatten();
        let stands =
            same_dialog && shown.is_none() && self.provider_prompt.is_open_for_another_dialog();
        let mut published = None;
        if !stands && self.has_open_provider_prompt() && self.agent_startup_gate().is_none() {
            self.provider_prompt.episode = PromptEpisode::Left;
            published =
                self.fold_past_prompt(AgentRuntimeActivity::Working, over_background_work, now)?;
        }
        let Some(prompt) = shown else {
            return Ok(published);
        };
        let raised = self.fold_prompt(&prompt, now)?;
        self.provider_prompt.episode = PromptEpisode::Open {
            prompt: Some(prompt),
            over_background_work,
        };
        Ok(raised.or(published))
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
            ..AgentRuntimeObservation::of(current)
        };
        self.fold_agent_runtime_observation_with_request(
            waits,
            prompt.approval_request.as_ref(),
            false,
            false,
            now,
        )
    }

    /// Folds the running provider past its prompt, into `activity`.
    fn fold_past_prompt(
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
            ..AgentRuntimeObservation::of(current)
        };
        self.fold_agent_runtime_observation(past, false, false, now)
    }

    fn running_agent(&self) -> Option<&AgentRuntimeStateProjection> {
        self.agent_runtime_state
            .as_ref()
            .filter(|state| state.lifecycle == AgentRuntimeLifecycle::Running)
    }
}
