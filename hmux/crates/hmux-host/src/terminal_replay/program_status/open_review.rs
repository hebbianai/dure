//! A review the program left open at its own prompt.
//!
//! A program may report `blocked` for one although its prompt is up and
//! takes a message: a turn that wrote something for the person to look at
//! can end that way. Its adapter knows that report (`OpenReviewCheck`). The
//! program may say the same of a plan that waits for the person's approval,
//! which text and Enter would give, so its word alone frees nothing: the
//! review holds the keys as any dialog does, until the provider reports that
//! the turn ended and asks for nothing. Then the review is that turn's end,
//! and the program's record says `done`, for every reader of it.
//!
//! That report has to name the turn (`turn_completion_id`). The adapter of a
//! program with open reviews names only a turn it knows to ask for nothing:
//! one that could not tell a plan from a note, or of a version that never
//! looked, reports a plain end, which frees nothing. Where no named end comes, as
//! from an agent whose hooks are not Dure's, the review holds the keys until
//! the program reports something else.
use super::report::RecordId;
use super::{ProgramStatus, follow_blocked};
use crate::local_protocol::{
    AgentRuntimeAttention, AgentRuntimeStateProjection, ProgramStatusProjection, ProgramStatusState,
};
use crate::terminal_replay::{AgentStateReportObservation, TerminalReplay, TerminalReplayError};
use std::time::Instant;

/// Whether a program's status only says that it left a review open, from an
/// adapter that knows the program.
pub type OpenReviewCheck = fn(&ProgramStatusProjection) -> bool;

pub(super) struct OpenReviews {
    is_one: OpenReviewCheck,
    /// Since the program last said it works, the provider's latest report
    /// names a turn that ended and asks for nothing.
    turn_asks_nothing: bool,
}

impl Default for OpenReviews {
    fn default() -> Self {
        Self {
            is_one: |_| false,
            turn_asks_nothing: false,
        }
    }
}

impl OpenReviews {
    /// What the program's own `status` comes to as it is reported.
    pub(super) fn reported(&mut self, status: ProgramStatusProjection) -> ProgramStatusProjection {
        if status.state == ProgramStatusState::Working {
            self.forget_turn();
        }
        self.read(status)
    }

    /// The program works, or another one runs: no report so far speaks of
    /// the turn it is in.
    pub(super) fn forget_turn(&mut self) {
        self.turn_asks_nothing = false;
    }

    /// What `status` comes to, as far as the provider has said.
    fn read(&self, status: ProgramStatusProjection) -> ProgramStatusProjection {
        if !(self.turn_asks_nothing && (self.is_one)(&status)) {
            return status;
        }
        ProgramStatusProjection {
            state: ProgramStatusState::Done,
            blocked_kind: None,
            ..status
        }
    }
}

impl ProgramStatus {
    /// Takes the provider's word on the turn. Returns whether that made a
    /// review the program had reported the turn's end.
    fn provider_reported(&mut self, turn_asks_nothing: bool, now: Instant) -> bool {
        self.open_reviews.turn_asks_nothing = turn_asks_nothing;
        let Some(root) = self.records.root() else {
            return false;
        };
        let read = self.open_reviews.read(root.clone());
        if read == root {
            return false;
        }
        let changed = self.records.report(RecordId::root(), read);
        follow_blocked(&self.records, &mut self.open_dialog, now);
        changed
    }
}

impl TerminalReplay {
    /// Has the Host know the reviews a program of this terminal leaves open
    /// at its prompt, as `is_one` tells them, from now on.
    pub fn recognize_open_reviews(&mut self, is_one: OpenReviewCheck) {
        self.program_status.open_reviews.is_one = is_one;
    }

    /// Follows what the provider's `report` says of a review left open.
    /// Returns the projection to publish when that review is now the end of
    /// its turn.
    pub(in crate::terminal_replay) fn follow_open_review(
        &mut self,
        report: &AgentStateReportObservation,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let turn_asks_nothing =
            report.turn_completion_id.is_some() && report.attention == AgentRuntimeAttention::None;
        if !self
            .program_status
            .provider_reported(turn_asks_nothing, now)
        {
            return Ok(None);
        }
        self.program_status_changed(true, now)
    }
}
