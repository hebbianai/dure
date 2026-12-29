//! A person's Enter that has started nothing the Host knows of.
//!
//! Some Enters start no turn: a local command such as `/model` opens a picker
//! or a panel where the prompt was. No program reports that one is open, and
//! the prompt takes no keys until the person closes it. A message, whether a
//! draft-guarded write or an agent prompt, therefore waits behind a person's
//! Enter until the Host knows that the prompt takes them again:
//! - the agent rested and began work since: the Enter opened nothing. The
//!   program says so, or the provider reports a turn. Work that went on at the
//!   Enter goes on behind a panel, so nothing said of it counts, its end
//!   included; what begins after that end does;
//! - the prompt is back: every look for `TURNLESS_SUBMIT_SETTLE` saw it, empty
//!   or with what the person typed there since, which is a draft and holds a
//!   message on its own.
//!
//! The prompt is the one the last typed turn showed (`KnownPrompt`), or else
//! the one this Enter was pressed at, known by what stood around the line as
//! it began. When neither matches — for example after an Enter inside a panel
//! before any typed turn, on a ruleless shaded Codex prompt, or when the
//! prompt marker/frame changed — a visible empty Codex prompt with its faint
//! placeholder still ends the wait once the agent rests and no submit waits on
//! a turn report. Where the Host could tell nothing, only a report can end the
//! wait, so any report does that ends the wait of an agent prompt behind a
//! submit (`InputAcknowledgement::ProviderReport`).
//!
//! That wait keeps the order of turns and so may last longer than this one:
//! no report follows a shell command, nor a prompt put into a running turn.
//!
//! Only an agent whose turns the Host can see holds a message this way: its
//! provider reports them, or its program reports when it works. An Enter
//! admitted for a sender holds back no other sender, and one that answers a
//! dialog needs no wait of its own: the dialog holds the keys until it closes
//! (`terminal_dialog_open`, `has_open_provider_prompt`). An agent that exits takes its panels along, and
//! what one showed before its prompt is over with its provider's first report
//! showing it started (`acknowledge_provider_report`).
use std::time::Instant;

use super::agent_runtime::SubmitWrite;
use super::line_reading::{LineAnchor, SteadyLooks, TURNLESS_SUBMIT_SETTLE};
use super::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle, AgentRuntimeObservation,
    AgentRuntimeStateSource, TerminalReplay,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct PersonEnter {
    /// Where the line it submitted began, if the Host could tell. An Enter
    /// pressed while an earlier one still holds keeps that one's: it may have
    /// been pressed in what the earlier one opened.
    pressed_at: Option<EnterSite>,
    /// How many times the program had reported itself busy when the agent
    /// rested, at the Enter or first since. Without it, the work that went on
    /// at the Enter still does.
    rested_after: Option<u64>,
    /// The looks that found the prompt on the screen again.
    prompt_back: SteadyLooks,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum EnterSite {
    Line(LineAnchor),
    /// A panel left the cursor at the end of its instructions (#3757).
    HiddenCursor,
}

/// Whether an agent rests that its provider tells of so. Work a turn left in
/// the background goes on beside its prompt.
fn rests(activity: AgentRuntimeActivity, background_work: bool) -> bool {
    activity == AgentRuntimeActivity::Waiting || background_work
}

/// Whether a provider says in this that a turn of its own runs.
fn runs_a_turn(
    source: AgentRuntimeStateSource,
    activity: AgentRuntimeActivity,
    background_work: bool,
) -> bool {
    matches!(
        source,
        AgentRuntimeStateSource::ProviderEvent | AgentRuntimeStateSource::OrchestrationEvent
    ) && !rests(activity, background_work)
}

impl TerminalReplay {
    /// Notes an Enter that arrived in `write`, the line it submitted having
    /// started at `pressed_at`. `provider_reports_turns` is whether the
    /// provider has reported any.
    pub(super) fn note_person_enter(
        &mut self,
        pressed_at: Option<&LineAnchor>,
        write: Option<SubmitWrite>,
        provider_reports_turns: bool,
    ) {
        let of_a_person = matches!(
            write,
            Some(SubmitWrite::OrdinaryEnter | SubmitWrite::OrdinaryText)
        );
        let in_an_agent = self
            .agent_runtime_state
            .as_ref()
            .is_some_and(|state| state.lifecycle == AgentRuntimeLifecycle::Running);
        let sees_turns = provider_reports_turns || self.program_state().is_some();
        let answers_dialog =
            self.terminal_dialog_open() || self.has_open_provider_prompt() || self.start_held();
        if !(of_a_person && in_an_agent && sees_turns) || answers_dialog {
            return;
        }
        let earlier = self
            .person_enter
            .take()
            .filter(|enter| !self.program_worked_since(enter));
        self.person_enter = Some(PersonEnter {
            pressed_at: earlier
                .and_then(|enter| enter.pressed_at)
                .or_else(|| pressed_at.map(|anchor| self.enter_site(anchor, write))),
            rested_after: self
                .agent_rests()
                .then(|| self.program_status.busy_reports()),
            prompt_back: SteadyLooks::default(),
        });
    }

    /// A bare Enter with the cursor hidden at the right margin cannot
    /// identify a line: even an unchanged row fails `CursorRow::line_from`.
    /// Keep the start of a typed line and any previously learned prompt.
    fn enter_site(&self, anchor: &LineAnchor, write: Option<SubmitWrite>) -> EnterSite {
        if write == Some(SubmitWrite::OrdinaryEnter)
            && self
                .pending_controller_input
                .unacknowledged_submit()
                .is_none()
            && !self.line_view.knows_prompt()
            && !self.terminal.cursor_visible()
            && self.terminal.cursor_position().1 + 1 == self.terminal.size().1
        {
            EnterSite::HiddenCursor
        } else {
            EnterSite::Line(anchor.clone())
        }
    }

    /// Whether the agent does nothing now. Its program knows first; where that
    /// says nothing of itself, the provider's last report does, unless the end
    /// of a turn still settles.
    fn agent_rests(&self) -> bool {
        if self.program_state().is_some() {
            return self.program_rests();
        }
        self.pending_turn_completion.is_none()
            && self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|state| rests(state.activity, state.background_work))
    }

    /// Whether a person's Enter still holds the keys; see the module.
    pub(super) fn person_enter_holds_keys(&self) -> bool {
        self.person_enter
            .as_ref()
            .is_some_and(|enter| !self.program_worked_since(enter))
    }

    fn program_worked_since(&self, enter: &PersonEnter) -> bool {
        enter
            .rested_after
            .is_some_and(|busy| busy != self.program_status.busy_reports())
    }

    /// Ends the hold with the agent, or with a turn that began since the agent
    /// rested: `observation` says that one runs, and may say so of the Enter
    /// (`acknowledges_input`, which work in the background may not), or, where
    /// the program says nothing of its work, that one ended
    /// (`turn_completed`). Where the program says nothing, the observation also
    /// tells that the agent rests now. Called before it replaces the runtime's
    /// state.
    pub(super) fn person_enter_follows(
        &mut self,
        observation: &AgentRuntimeObservation,
        turn_completed: bool,
        acknowledges_input: bool,
    ) {
        if observation.lifecycle == AgentRuntimeLifecycle::Exited {
            self.person_enter = None;
        }
        let program_tells = self.program_state().is_some();
        let busy_reports = self.program_status.busy_reports();
        let Some(enter) = &mut self.person_enter else {
            return;
        };
        let ran = self
            .agent_runtime_state
            .as_ref()
            .is_some_and(|state| runs_a_turn(state.source, state.activity, state.background_work));
        let runs = runs_a_turn(
            observation.source,
            observation.activity,
            observation.background_work,
        );
        let began = (runs && acknowledges_input) || (turn_completed && !program_tells);
        let asks_the_person = matches!(
            observation.attention,
            AgentRuntimeAttention::ApprovalRequired | AgentRuntimeAttention::InputRequired
        );
        if enter.rested_after.is_some() {
            if began && !ran {
                self.person_enter = None;
            }
        } else if !program_tells
            && rests(observation.activity, observation.background_work)
            && !asks_the_person
        {
            enter.rested_after = Some(busy_reports);
        }
    }

    /// The provider reported something after the Enter: all that can end its
    /// hold where the Host can tell no prompt.
    pub(super) fn person_enter_hears_provider(&mut self) {
        if self
            .person_enter
            .as_ref()
            .is_some_and(|enter| enter.pressed_at.is_none())
            && !self.line_view.knows_prompt()
        {
            self.person_enter = None;
        }
    }

    /// Whether the prompt shows again after the person's Enter that holds
    /// the keys, empty or with what they typed there since: once every look
    /// for `TURNLESS_SUBMIT_SETTLE` saw it, the hold ends
    /// (`settle_person_enter`).
    pub(super) fn person_enter_sees_prompt(&self) -> bool {
        self.person_enter_line_start().is_some()
    }

    /// Where the line starts at the prompt that shows again after the
    /// person's Enter, empty or with what they typed there since.
    fn person_enter_line_start(&self) -> Option<LineAnchor> {
        let enter = self.person_enter.as_ref()?;
        let typed_since = self.has_unsubmitted_controller_draft();
        let row = self.cursor_row().ok()?;
        if !matches!(enter.pressed_at, Some(EnterSite::HiddenCursor)) {
            let start = match &enter.pressed_at {
                Some(EnterSite::Line(anchor)) => Some(anchor),
                Some(EnterSite::HiddenCursor) | None => None,
            };
            if let Some(matched) =
                self.line_view
                    .line_start_after_enter(&row, start)
                    .filter(|start| {
                        row.line_from(start)
                            .is_some_and(|line| typed_since || line.chars() == 0)
                    })
            {
                return Some(matched);
            }
        }
        // An arrow in the panel can look like history recall. Let
        // settle_person_enter read it at the returned line, just as at a
        // known prompt. A submit waiting on a turn report, or counted text,
        // still waits.
        let submit_waits_for_report = self
            .pending_controller_input
            .unacknowledged_submit()
            .is_some()
            && !self.submit_may_settle_at_empty_prompt();
        if submit_waits_for_report || self.unsent_text_holds_prompts() || !self.agent_rests() {
            return None;
        }
        self.visible_empty_prompt_with_placeholder(&row)
    }

    /// Looks for the prompt after a person's Enter, once per periodic tick,
    /// and ends the hold once it is back. What the keys since have typed is
    /// read there from then on (`read_person_line`,
    /// `end_counted_draft_gone_from_line`): one that chose something in a
    /// panel left nothing. Also notes that the program rests now.
    pub(super) fn settle_person_enter(&mut self, now: Instant) {
        if self.person_enter.is_none() {
            return;
        }
        let rests = self
            .program_rests()
            .then(|| self.program_status.busy_reports());
        let typed_since = self.has_unsubmitted_controller_draft();
        let line_start = self.person_enter_line_start();
        let Some(enter) = &mut self.person_enter else {
            return;
        };
        enter.rested_after = enter.rested_after.or(rests);
        if enter
            .prompt_back
            .seen_for(line_start.is_some(), TURNLESS_SUBMIT_SETTLE, now)
        {
            self.person_enter = None;
            if let Some(start) = line_start.filter(|_| typed_since) {
                self.line_view.line_starts_at(start);
            }
        }
    }
}
