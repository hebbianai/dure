//! A review the program left open at its own prompt.
//!
//! A program may report `blocked` for one although its prompt is up and
//! takes a message: a turn that wrote something for the person to look at
//! can end that way. Its adapter knows that report (`ProgramStatusAdapter`). The
//! program may say the same of a plan that waits for the person's approval,
//! which text and Enter would give, so its word alone frees nothing: the
//! review holds the keys as any dialog does, until the provider reports that
//! the turn ended and asks for nothing. Then the review is that turn's end,
//! and the program's record says `done`, for every reader of it.
//!
//! That report has to name the turn (`turn_completion_id`). The adapter of a
//! program with open reviews names only a turn it knows to ask for nothing:
//! one that could not tell a plan from a note, or of a version that never
//! looked, reports a plain end, which frees nothing. Where no named end comes,
//! as from an agent whose hooks are not Dure's, the review holds the keys
//! until the program reports something else.
//!
//! A plan is open until the person's next message after its turn ended: that
//! is the program's own rule, and the turn the message starts has a name of
//! its own.
//!
//! The name is of no use once the program works again, the agent exits, or the
//! person presses Enter, which may open another conversation.
//!
//! A program that resumes a conversation reports its review again while no
//! hook runs. The launch then names the turn the conversation had ended with,
//! without a completed turn, since none ran here. That frees only what the
//! resume itself shows: once, before any input and before the provider's own
//! first report. The launch may speak before the Host has seen the program it
//! starts. It says nothing of the agent otherwise, and no reader of the Host's
//! state hears of it.
use super::report::RecordId;
use super::{ProgramStatus, ProgramStatusCheck, follow_blocked};
use crate::local_protocol::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
    AgentRuntimeStateProjection, ProgramStatusProjection, ProgramStatusState,
};
use crate::terminal_replay::{
    AgentStateReportFold, AgentStateReportObservation, TerminalReplay, TerminalReplayError,
};
use std::time::Instant;

/// A turn the provider named: it ended, and asks the person for nothing.
#[derive(Clone, Copy, Eq, PartialEq)]
enum NamedTurn {
    /// The latest one here. Every review until the next turn is its own.
    Ended,
    /// The one a resumed conversation had ended with. Only the review the
    /// resume shows is its own.
    Resumed,
}

pub(super) struct OpenReviews {
    pub(super) is_one: ProgramStatusCheck,
    /// The turn that left the review the program shows, as far as the
    /// provider has named it.
    named: Option<NamedTurn>,
    /// What the program shows from now on is not the resume's: the review of
    /// the resume was freed, or a key reached the program.
    resume_over: bool,
    /// Whether the current root `done` status is the review that a resumed
    /// conversation had left open and `NamedTurn::Resumed` freed, with no
    /// input or later program status since.
    resumed_review_freed: bool,
}

impl Default for OpenReviews {
    fn default() -> Self {
        Self {
            is_one: |_| false,
            named: None,
            resume_over: false,
            resumed_review_freed: false,
        }
    }
}

impl OpenReviews {
    /// What the program's own `status` comes to as it is reported.
    pub(super) fn reported(&mut self, status: ProgramStatusProjection) -> ProgramStatusProjection {
        self.resumed_review_freed = false;
        if status.state == ProgramStatusState::Working {
            self.forget_turn();
        }
        self.read(status)
    }

    /// No report so far speaks of what the program shows from now on.
    pub(super) fn forget_turn(&mut self) {
        self.named = None;
        self.resumed_review_freed = false;
    }

    /// Clears the resumed-review flag when the root status is removed or
    /// superseded.
    pub(super) fn clear_resumed_review(&mut self) {
        self.resumed_review_freed = false;
    }

    /// The turn before a resume has had its say.
    fn end_resume(&mut self) {
        self.named = self.named.filter(|turn| *turn != NamedTurn::Resumed);
        self.resume_over = true;
    }

    /// What `status` comes to, as far as the provider has said.
    fn read(&mut self, status: ProgramStatusProjection) -> ProgramStatusProjection {
        let Some(turn) = self.named.filter(|_| (self.is_one)(&status)) else {
            return status;
        };
        if turn == NamedTurn::Resumed {
            self.end_resume();
            self.resumed_review_freed = true;
        }
        ProgramStatusProjection {
            state: ProgramStatusState::Done,
            blocked_kind: None,
            ..status
        }
    }
}

impl ProgramStatus {
    /// Whatever the provider said of a turn is past.
    pub(in crate::terminal_replay) fn forget_turn(&mut self) {
        self.open_reviews.forget_turn();
    }

    /// A key reached the program, so what it shows may be that key's doing.
    pub(in crate::terminal_replay) fn key_reached_program(&mut self) {
        self.open_reviews.end_resume();
        self.open_reviews.clear_resumed_review();
    }

    /// Whether the current root status is a resumed conversation's open review
    /// freed by `NamedTurn::Resumed` before any input or later status.
    pub(in crate::terminal_replay) fn is_resumed_open_review(&self) -> bool {
        self.open_reviews.resumed_review_freed && self.state() == Some(ProgramStatusState::Done)
    }

    /// Takes the turn the provider's report names, if any. Returns whether
    /// that made a review the program had reported the turn's end.
    fn hear_of_turn(&mut self, named: Option<NamedTurn>, now: Instant) -> bool {
        self.open_reviews.named = named;
        self.open_reviews.clear_resumed_review();
        let Some(root) = self.records.root() else {
            return false;
        };
        let read = self.open_reviews.read(root.clone());
        if read == root {
            return false;
        }
        let changed = self.records.report(RecordId::root(), read, now);
        follow_blocked(&self.records, &mut self.open_dialog, now);
        changed
    }
}

impl TerminalReplay {
    /// Follows what the provider's `report` says of a review left open.
    /// Returns the projection to publish when that review is now the end of
    /// its turn.
    pub(in crate::terminal_replay) fn follow_open_review(
        &mut self,
        report: &AgentStateReportObservation,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let named =
            report.turn_completion_id.is_some() && report.attention == AgentRuntimeAttention::None;
        self.hear_of_turn(named.then_some(NamedTurn::Ended), now)
    }

    fn hear_of_turn(
        &mut self,
        named: Option<NamedTurn>,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        if !self.program_status.hear_of_turn(named, now) {
            return Ok(None);
        }
        self.program_status_changed(true, now)
    }

    /// Takes a report that names the turn a resumed conversation had ended
    /// with (`AgentStateReportObservation::names_resumed_turn`).
    pub(in crate::terminal_replay) fn follow_resumed_turn(
        &mut self,
        report: &AgentStateReportObservation,
        now: Instant,
    ) -> Result<AgentStateReportFold, TerminalReplayError> {
        if report.activity != AgentRuntimeActivity::Waiting
            || report.attention != AgentRuntimeAttention::None
            || report.background_work
            || report.causality.is_some()
        {
            return Err(TerminalReplayError::InvalidAgentRuntimeState);
        }
        if self
            .agent_runtime_state
            .as_ref()
            .is_some_and(|current| current.lifecycle == AgentRuntimeLifecycle::Exited)
        {
            return Ok(AgentStateReportFold::DroppedExited);
        }
        if self.provider_start != crate::terminal_replay::ProviderStart::Unreported
            || self.program_status.open_reviews.resume_over
        {
            return Ok(AgentStateReportFold::NoOp);
        }
        Ok(match self.hear_of_turn(Some(NamedTurn::Resumed), now)? {
            Some(projection) => AgentStateReportFold::Applied(Box::new(projection)),
            None => AgentStateReportFold::NoOp,
        })
    }
}
