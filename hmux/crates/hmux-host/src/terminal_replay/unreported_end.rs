//! A turn whose end the provider never reports (#2393).
//!
//! agy runs no hook for a turn the person cancels, so its last report says
//! `working`, and the agent would work until something else starts a turn. A
//! hook that outlasts the turn says it again: a background command's end
//! reports a step after the cancelled turn is over.
//!
//! The program's status tells (`program_status`): one whose adapter says so
//! (`ProgramStatusAdapter::ends_turn`) shows itself at rest only once its turn
//! is over, and `working` for as long as that goes on, however quiet. So the
//! turn is over once the program has rested for as long as a report takes
//! (`REPORT_DELAY`), and the agent waits. It counts as no completed turn: the
//! provider reported none. The time a turn may work for is not shortened.
//!
//! The end of a turn does not say that nothing runs: agy says `idle` after a
//! cancel though a command an earlier turn left still does. Only `done` says
//! that all of it finished. So a cancelled turn's rest is no idle time
//! (`semantic_idle_ms_at`) until the provider reports a completed turn, and
//! idle hibernation, which nobody asked for, leaves the agent alone. Every
//! other stop goes ahead, a restart someone asked for or chose to have after
//! each update among them, as it does after a turn of Claude Code the person
//! interrupted (#1714).
//!
//! What was submitted into such a turn stays unacknowledged: agy puts a message
//! it had queued back on its line, where another one would join it.
use std::time::Instant;

use super::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeStateProjection,
    AgentRuntimeStateSource, ProgramStatusState, TerminalReplay, TerminalReplayError,
};

impl TerminalReplay {
    /// Ends the running turn (or clears background work once the program says
    /// `done`) once the program has shown it over for as long as the
    /// provider's report of it may take. Looks once per periodic tick.
    pub(super) fn settle_unreported_end(
        &mut self,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let done = self.program_state() == Some(ProgramStatusState::Done);
        let works = self.running_agent().is_some_and(|state| {
            state.source == AgentRuntimeStateSource::ProviderEvent
                && state.activity == AgentRuntimeActivity::Working
                && state.attention == AgentRuntimeAttention::None
                && (!state.background_work || done)
        });
        if !works || !self.program_status.ends_turn() {
            self.rest_beside_turn = None;
            return Ok(None);
        }
        let rest = self.program_status.shown_since(self.rest_beside_turn, now);
        self.rest_beside_turn = Some(rest);
        if !rest.outlasts_a_report(now) {
            return Ok(None);
        }
        if done {
            self.turn_left_work = false;
        }
        let (activity, background_work) = self.at_rest();
        let published = self.fold_asking_nothing(activity, background_work, now)?;
        self.rest_beside_turn = None;
        // The Escape that may have cancelled the turn has done so.
        self.interrupt_requested = false;
        self.may_have_left_work = !done;
        Ok(published)
    }
}
