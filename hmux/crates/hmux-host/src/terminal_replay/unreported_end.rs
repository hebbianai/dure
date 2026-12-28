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
//! when it takes a queued message. Its answer can finish while commands
//! still run, so it cannot attest to a safe stop or change the source.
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

    /// The program took a message without another Host submit. Fold only
    /// activity, leaving the origin and any pending input alone.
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
                    && self.program_state() != Some(ProgramStatusState::Error)))
            || self.program_work_rest(now).is_none()
        {
            return Ok(None);
        }
        let work = AgentRuntimeObservation::working(state.source);
        let published = self.fold_agent_runtime_observation(work, false, false, now)?;
        self.working_deadline = self.default_working_deadline(now);
        self.rest_beside_turn = None;
        self.may_have_left_work = true;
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
        let done = self.program_state() == Some(ProgramStatusState::Done);
        let provider_works = self.running_agent().is_some_and(|state| {
            state.source == AgentRuntimeStateSource::ProviderEvent
                && state.activity == AgentRuntimeActivity::Working
                && state.attention == AgentRuntimeAttention::None
                && (!state.background_work || done)
        });
        let failed =
            controller_rest.is_some() && self.program_state() == Some(ProgramStatusState::Error);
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
            let published = self.fold_agent_runtime_observation(end, done, false, now)?;
            // Controller input is not a foreground hook observation. On
            // cancellation no completion took the origin of that input.
            if !done {
                self.turn_origin.clear_current();
            }
            self.working_deadline = None;
            // A retry can go straight from error to done. Any other
            // settled outcome consumes this work exactly once.
            if !failed {
                self.program_status.forget_root_work();
            }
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
        self.may_have_left_work = controller_rest.is_some() || !done;
        Ok(published)
    }
}
