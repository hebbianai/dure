//! A first-run question the launch asked for, which the provider shows before
//! it reports anything, such as Claude Code's one-time question whether to
//! turn on Code Mode (2.1.346 runs no hook and reports no program status
//! until the person answers).
//!
//! The runtime reads the provider's own answer where the provider runs and,
//! when the question is still unanswered, expects it here. Once the agent has
//! started and stayed silent through a grace, the Host raises
//! `input_required` with the reason `first_run_prompt` (see `person_wait`),
//! so every view shows the person's wait instead of a merely waiting agent.
//!
//! The provider's first report ends it for good, and so does a program
//! status that says the provider is at work or at rest: Claude Code reports
//! its status only once its prompt is up. A dialog the program reports open
//! (`blocked`) only sets it aside, since it may be another first-run question
//! shown before this one: Claude Code 2.1.347 reports its folder-trust
//! question `blocked`, clears its status once it is answered, and then shows
//! the Code Mode question without a word. The person's keys end nothing by
//! themselves, as they may answer that other question; the provider's own
//! report after an answer to this one does.
//!
//! The question takes the terminal's keys from the moment it is drawn, well
//! before its grace is up, so from the runtime's read until the provider
//! speaks a sender's guarded write waits for it (`input_reserved_for_person`):
//! its Enter would answer the question for the person.
use super::TerminalReplay;
use crate::local_protocol::{AgentRuntimeLifecycle, AgentRuntimeStateSource, ProgramStatusState};
use std::time::{Duration, Instant};

/// How long a started provider may stay silent before the Host raises the
/// question it expects. Claude Code 2.1.346 reports its session start and
/// program status about 0.2 s after it starts when nothing holds it, and
/// draws the question just as fast; the margin covers a slow start under load.
pub(super) const FIRST_RUN_PROMPT_GRACE: Duration = Duration::from_secs(8);

/// Where an expected first-run question stands.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum FirstRunPrompt {
    /// None is expected, or the one expected ended.
    #[default]
    Unexpected,
    /// Expected, and the agent has not started yet.
    Expected,
    /// Expected, and the agent started at this time.
    Started(Instant),
}

impl FirstRunPrompt {
    fn due(self, now: Instant) -> bool {
        matches!(self, Self::Started(at) if now.saturating_duration_since(at) >= FIRST_RUN_PROMPT_GRACE)
    }
}

impl TerminalReplay {
    /// The runtime read that the provider's first-run question is still
    /// unanswered. A provider that has already said something is past it.
    pub fn expect_first_run_prompt(&mut self, now: Instant) {
        if self.first_run_prompt != FirstRunPrompt::Unexpected || self.provider_has_spoken() {
            return;
        }
        let started = self
            .agent_runtime_state
            .as_ref()
            .is_some_and(|state| state.lifecycle == AgentRuntimeLifecycle::Running);
        self.first_run_prompt = if started {
            FirstRunPrompt::Started(now)
        } else {
            FirstRunPrompt::Expected
        };
    }

    /// The agent started: the grace runs from now.
    pub(super) fn first_run_prompt_agent_started(&mut self, now: Instant) {
        if self.first_run_prompt == FirstRunPrompt::Expected {
            self.first_run_prompt = FirstRunPrompt::Started(now);
        }
    }

    /// The provider spoke: the question is behind it.
    pub(super) fn end_first_run_prompt(&mut self) {
        self.first_run_prompt = FirstRunPrompt::Unexpected;
    }

    /// The program reported its status: one at work or at rest says it is
    /// past every first-run question; a dialog it reports open leaves the
    /// expectation for after that dialog.
    pub(super) fn program_reported_past_first_run_prompt(&mut self) {
        if self
            .program_state()
            .is_some_and(|state| state != ProgramStatusState::Blocked)
        {
            self.end_first_run_prompt();
        }
    }

    /// Whether the expected question is due to be raised at `now`. While the
    /// program reports a dialog of its own, that dialog is the wait.
    pub(super) fn first_run_prompt_due(&self, now: Instant) -> bool {
        self.first_run_prompt.due(now)
            && !self.provider_has_spoken()
            && !self.program_reports_blocked()
    }

    /// Whether the expected question may be on screen: the runtime read it
    /// unanswered, the provider has not spoken since, and the agent has not
    /// exited. Its grace does not matter here; see the module.
    pub(super) fn first_run_prompt_may_show(&self) -> bool {
        self.first_run_prompt != FirstRunPrompt::Unexpected
            && !self.provider_has_spoken()
            && !self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|state| state.lifecycle == AgentRuntimeLifecycle::Exited)
    }

    /// Whether the provider said anything of its own in this terminal: a
    /// report the Host folded, or a program status past its first-run
    /// questions.
    fn provider_has_spoken(&self) -> bool {
        self.program_state()
            .is_some_and(|state| state != ProgramStatusState::Blocked)
            || self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|state| state.source == AgentRuntimeStateSource::ProviderEvent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expected_question_is_due_only_after_the_agents_grace() {
        let started = Instant::now();
        assert!(!FirstRunPrompt::Unexpected.due(started + FIRST_RUN_PROMPT_GRACE));
        assert!(!FirstRunPrompt::Expected.due(started + FIRST_RUN_PROMPT_GRACE));
        let wait = FirstRunPrompt::Started(started);
        assert!(!wait.due(started + FIRST_RUN_PROMPT_GRACE - Duration::from_millis(1)));
        assert!(wait.due(started + FIRST_RUN_PROMPT_GRACE));
    }
}
