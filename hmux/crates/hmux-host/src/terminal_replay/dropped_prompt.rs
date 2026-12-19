//! A prompt the provider drops while its login is at a limit (#2463).
//!
//! Claude Code stopped at a usage limit waits for the reset, and its cron jobs
//! go on firing. It takes each such prompt up, runs UserPromptSubmit for it,
//! and then sends no request: no Stop or StopFailure follows. The report reads
//! as a turn that begins, so the session would work until something else
//! starts a turn, and nothing that needs an idle session, such as a switch to
//! an account with usage left, could go ahead.
//!
//! The program's status tells (`program_status`): it goes `working` as the
//! program takes the prompt up, and back to the `error` it stopped on as it
//! drops it. A turn that does reach the limit shows the same, and its provider
//! reports that failure right after. So the Host keeps the stop that a prompt
//! began at (`LimitBehindPrompt`), and brings it back once the program has
//! shown its error for as long as a report takes (`REPORT_DELAY`), with the
//! prompt's begin still the last the provider reported of it.
//!
//! It is the same stop, which the provider never left: it keeps its attention
//! identity, so nobody is told of the limit again, and the keys pressed since
//! it was raised, also while the prompt read as a turn.
use std::time::Instant;

use super::agent_runtime::KeysSinceRaised;
use super::provider_prompt::REPORT_DELAY;
use super::{
    AgentRuntimeActivity, AgentRuntimeLifecycle, AgentRuntimeStateProjection,
    AgentStateReportObservation, ProgramStatusState, TerminalReplay, TerminalReplayError,
};

/// The stop at a provider limit that the running turn began at, while nothing
/// but its begin says that the provider runs it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct LimitBehindPrompt {
    /// The agent as it stood at the limit.
    stop: AgentRuntimeStateProjection,
    /// The keys pressed since the limit was raised.
    pub(super) keys: KeysSinceRaised,
    /// Since when the program shows its error, if it does, and how many times
    /// it had been busy by then.
    error_shown: Option<(u64, Instant)>,
}

impl TerminalReplay {
    /// The limit still behind the running turn once `report` is folded: a
    /// prompt that begins at a limit leaves it behind, as does the next one
    /// after a dropped one. Background work says nothing of the foreground,
    /// and any other report shows that the turn ran, or how it ended.
    pub(super) fn limit_behind(
        &self,
        report: &AgentStateReportObservation,
    ) -> Option<LimitBehindPrompt> {
        if self.begins_turn(report) {
            self.limit_behind_prompt.clone().or_else(|| {
                let stop = self.agent_runtime_state.as_ref()?;
                stop.is_settled_at_provider_limit()
                    .then(|| LimitBehindPrompt {
                        stop: stop.clone(),
                        keys: self.keys_since_raised,
                        error_shown: None,
                    })
            })
        } else if report.reports_only_background_work() && !report.ends_foreground_turn() {
            self.limit_behind_prompt.clone()
        } else {
            None
        }
    }

    /// Brings the agent back to the limit its running turn began at, once the
    /// provider has dropped the prompt. Looks once per periodic tick. A prompt
    /// submitted since has yet to be taken up, so its turn is waited for.
    pub(super) fn settle_dropped_prompt(
        &mut self,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let Some(mut behind) = self.limit_behind_prompt.take() else {
            return Ok(None);
        };
        let Some(current) = self.agent_runtime_state.as_ref().filter(|current| {
            current.lifecycle == AgentRuntimeLifecycle::Running
                && current.activity == AgentRuntimeActivity::Working
        }) else {
            return Ok(None);
        };
        let shows_error = self.program_state() == Some(ProgramStatusState::Error)
            && self
                .pending_controller_input
                .unacknowledged_submit()
                .is_none();
        let busy_reports = self.program_status.busy_reports();
        behind.error_shown = shows_error.then(|| {
            behind
                .error_shown
                .filter(|(busy_then, _)| *busy_then == busy_reports)
                .unwrap_or((busy_reports, now))
        });
        if behind
            .error_shown
            .is_none_or(|(_, since)| now.saturating_duration_since(since) < REPORT_DELAY)
        {
            self.limit_behind_prompt = Some(behind);
            return Ok(None);
        }
        let LimitBehindPrompt { stop, keys, .. } = behind;
        self.agent_runtime_state = Some(AgentRuntimeStateProjection {
            revision: current
                .revision
                .checked_add(1)
                .ok_or(TerminalReplayError::StateRevisionExhausted)?,
            observed_through_output_seq: self.output_seq,
            turn_completed_count: current.turn_completed_count,
            program_status: self.program_status_projection(stop.lifecycle),
            held_prompts: self.held_prompts_projection(stop.lifecycle, now),
            ..stop
        });
        self.agent_runtime_changed_at = Some(now);
        self.working_deadline = None;
        // No turn ran for an Escape to interrupt.
        self.interrupt_requested = false;
        let published = self.publish_agent_runtime_state(now);
        self.keys_since_raised = keys;
        Ok(published)
    }
}
