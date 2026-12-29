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
//! Without hooks a matching program can report a turn, even on launch or
//! when it takes a queued message. Each settled `done` after `working` counts once,
//! except for an empty launch turn. Commands can outlive that answer, so it cannot
//! attest to a safe stop or change the source.
//! Its error may still be a retry, so allow a fresh retry interval even
//! after a long command. Neither failure nor cancellation counts as done.
//!
//! For hook turns, agy says `idle` after a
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
use std::time::{Duration, Instant};

use super::provider_prompt::REPORT_DELAY;
use super::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeObservation,
    AgentRuntimeStateProjection, AgentRuntimeStateSource, ProgramStatusState, TerminalReplay,
    TerminalReplayError,
};

impl TerminalReplay {
    /// Follow only the launched program's own editor, on complete paints.
    /// Only a dialog blocks a turn. An unreadable editor or a missing
    /// status row falls back to the estimate after one repaint.
    pub(super) fn follow_drawn_work(
        &mut self,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let Some((provider, editor)) = self.drawn_editor() else {
            self.program_status.forget_drawn_work();
            return Ok(None);
        };
        let state = if self.synchronized_update.is_open() || self.drawn_dialog_repainting() {
            None
        } else if self.terminal_dialog_open() {
            Some(ProgramStatusState::Blocked)
        } else {
            editor.turn(self, provider)
        };
        let previous = self.program_status.turn_state();
        let Some(state) = state else {
            self.drawn_work_unreadable(now);
            return Ok(None);
        };
        self.program_status.drawn(provider, state, now);
        self.program_work_changed(previous, now)
    }

    pub(super) fn drawn_work_unreadable(&mut self, now: Instant) {
        if self.program_status.drawn_work() {
            self.rest_beside_turn = None;
            self.program_status.drawn_unreadable(now);
        }
    }

    /// Ink may not repaint after a height change. Read the resized cells
    /// once. Only an already visible finish can survive reflow, and it
    /// must rest again. Reflow cannot report new work or a new finish.
    pub(super) fn recheck_drawn_rest_after_resize(&mut self, now: Instant) {
        if self.program_status.drawn_work()
            && self.program_status.ends_turn(true)
            && !self.synchronized_update.is_open()
            && let Some((provider, editor)) = self.drawn_editor()
            && editor.turn(self, provider) == self.program_status.turn_state()
        {
            self.rest_beside_turn = None;
        } else {
            self.drawn_work_unreadable(now);
        }
    }

    /// Work reported by the running program itself, never a substitute
    /// for a provider or orchestration event. The matching root record
    /// carries the work through a dialog, a retry or a whole turn read at once.
    pub(super) fn program_work_rest(&self, now: Instant) -> Option<Duration> {
        if !matches!(
            self.running_agent()?.source,
            AgentRuntimeStateSource::ControllerInput | AgentRuntimeStateSource::ProcessLifecycle
        ) || self.pending_turn_completion.is_some()
        {
            return None;
        }
        self.program_status
            .controller_rest(self.current_agent_provider()?, now)
    }

    /// Work can begin without a fresh submit, including on launch or retry.
    pub(super) fn follow_program_work(
        &mut self,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let Some(state) = self.running_agent() else {
            return Ok(None);
        };
        if state.activity != AgentRuntimeActivity::Waiting
            || (state.attention != AgentRuntimeAttention::None
                && !(state.attention == AgentRuntimeAttention::Error
                    && self.program_status.turn_state() != Some(ProgramStatusState::Error)))
            || self.program_work_rest(now).is_none()
        {
            return Ok(None);
        }
        let work = AgentRuntimeObservation::working(state.source);
        let published = self.fold_agent_runtime_observation(work, false, false, now)?;
        self.working_deadline = self.default_working_deadline(now);
        self.rest_beside_turn = None;
        self.may_have_left_work |= !self.empty_launch_turn();
        Ok(published)
    }

    /// Clear, reset, a different app or a day without a fresh working report
    /// leaves only the original deadline. Exit supersedes it immediately.
    pub(super) fn controller_rest(&self, now: Instant) -> Option<Duration> {
        let state = self.running_agent()?;
        if state.activity != AgentRuntimeActivity::Working
            || self.working_deadline?.state_revision != state.revision
        {
            return None;
        }
        self.program_work_rest(now)
    }

    /// Wake the Host at a short rest's deadline between periodic ticks.
    pub(crate) fn program_rest_deadline(&self, now: Instant) -> Option<Instant> {
        self.rest_beside_turn?
            .deadline(self.controller_rest(now)?)
            .filter(|due| *due > now)
    }

    /// Ends the running turn (or clears background work once the program says
    /// `done`) once the program has shown it over for as long as the
    /// provider's report of it may take. Looks once per periodic tick.
    pub(super) fn settle_unreported_end(
        &mut self,
        now: Instant,
        controller_rest: Option<Duration>,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let state = self.program_status.turn_state();
        let done = state == Some(ProgramStatusState::Done);
        let provider_works = self.running_agent().is_some_and(|state| {
            state.source == AgentRuntimeStateSource::ProviderEvent
                && state.activity == AgentRuntimeActivity::Working
                && state.attention == AgentRuntimeAttention::None
                && (!state.background_work || done)
        });
        let failed = controller_rest.is_some() && state == Some(ProgramStatusState::Error);
        if (!provider_works && controller_rest.is_none())
            || (!failed && !self.program_status.ends_turn(controller_rest.is_some()))
        {
            self.rest_beside_turn = None;
            return Ok(None);
        }
        let rest = self.program_status.shown_since(self.rest_beside_turn, now);
        self.rest_beside_turn = Some(rest);
        if rest
            .deadline(controller_rest.unwrap_or(REPORT_DELAY))
            .is_none_or(|due| now < due)
        {
            return Ok(None);
        }
        let published = if controller_rest.is_some() {
            let source = self
                .running_agent()
                .expect("a confirmed turn is running")
                .source;
            let mut end = AgentRuntimeObservation::waiting(source);
            if failed {
                end.attention = AgentRuntimeAttention::Error;
            }
            let cancelled = self.program_status.drawn_interrupted();
            let completed = done && !cancelled && !self.empty_launch_turn();
            let published = self.fold_agent_runtime_observation(end, completed, false, now)?;
            if !done || cancelled {
                self.turn_origin.clear_current();
            }
            self.working_deadline = None;
            self.program_status.settle_controller_turn();
            published
        } else {
            if done {
                self.turn_left_work = false;
            }
            let (activity, background_work) = self.at_rest();
            self.fold_asking_nothing(activity, background_work, now)?
        };
        self.rest_beside_turn = None;
        // The Escape that may have cancelled the turn has done so.
        self.interrupt_requested = false;
        if controller_rest.is_none() {
            self.may_have_left_work = !done;
        }
        Ok(published)
    }
}
