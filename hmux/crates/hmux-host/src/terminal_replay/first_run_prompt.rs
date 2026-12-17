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
//! Only the program's own status at work or at rest ends it, for good:
//! Claude Code reports its status only once its prompt is up, past the
//! question. A provider report does not (#2398): a start report can come
//! before the question is drawn, as Claude Code's own session start could if
//! it ran early, and the question would still take the keys. A dialog the
//! program reports open (`blocked`) only sets it aside, since it may be
//! another first-run question shown before this one: Claude Code 2.1.347
//! reports its folder-trust question `blocked`, clears its status once it is
//! answered, and then shows the Code Mode question without a word. The
//! person's keys end nothing by themselves, as they may answer that other
//! question. The agent's exit ends it too.
//!
//! The question takes the terminal's keys from the moment it is drawn, well
//! before its grace is up, so from the runtime's read until the program
//! reports its status a sender's guarded write waits for it
//! (`input_reserved_for_person`), and a fresh brief waits as for a dialog
//! (`agent_prompt_admission`): an Enter would answer the question for the
//! person, and the Code Mode question asks for their consent. An Enter the
//! person presses there answers it, as for a dialog, and the program's rest
//! settles it. There is no time bound: a program that never reports its
//! status keeps guarded writes out until it exits, and the draft guard's
//! refusal guidance names the question. A terminal that may drop the
//! program's status (a Windows ConPTY) ends the hold on the provider's first
//! report too (`FirstRunPromptEnd`), so there an early report still ends it
//! early.
use super::TerminalReplay;
use crate::local_protocol::{AgentRuntimeLifecycle, AgentRuntimeStateSource, ProgramStatusState};
use std::time::{Duration, Instant};

/// How long a started provider may stay silent before the Host raises the
/// question it expects. Claude Code 2.1.346 reports its session start and
/// program status about 0.2 s after it starts when nothing holds it, and
/// draws the question just as fast; the margin covers a slow start under load.
pub(super) const FIRST_RUN_PROMPT_GRACE: Duration = Duration::from_secs(8);

/// What tells the Host that the program is past an expected first-run
/// question, by what its terminal relays.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FirstRunPromptEnd {
    /// The program's own status at rest or at work, which a Unix PTY relays.
    #[default]
    ProgramStatus,
    /// That, or the provider's first report. A Windows ConPTY may drop the
    /// program's status (OSC 7501), and the hold would then last until the
    /// agent exits; a report that comes while the question still shows ends
    /// it early there (#2398).
    ProgramStatusOrReport,
}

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
    /// unanswered, and what `ends` it in this terminal. A program already
    /// past it, by that rule, shows none.
    pub fn expect_first_run_prompt(&mut self, now: Instant, ends: FirstRunPromptEnd) {
        if self.first_run_prompt != FirstRunPrompt::Unexpected {
            return;
        }
        self.first_run_prompt_end = ends;
        if self.past_first_run_prompt() {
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

    /// The program is past the question.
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
            && !self.past_first_run_prompt()
            && !self.program_reports_blocked()
    }

    /// Whether the expected question may be on screen: the runtime read it
    /// unanswered, the program has reported no status past it since, and the
    /// agent has not exited. Its grace does not matter here; see the module.
    pub(super) fn first_run_prompt_may_show(&self) -> bool {
        self.first_run_prompt != FirstRunPrompt::Unexpected
            && !self.past_first_run_prompt()
            && !self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|state| state.lifecycle == AgentRuntimeLifecycle::Exited)
    }

    /// Whether the program reported a status past its first-run questions,
    /// at work or at rest, or, where a report ends the question
    /// (`FirstRunPromptEnd::ProgramStatusOrReport`), the provider reported.
    fn past_first_run_prompt(&self) -> bool {
        self.program_state()
            .is_some_and(|state| state != ProgramStatusState::Blocked)
            || (self.first_run_prompt_end == FirstRunPromptEnd::ProgramStatusOrReport
                && self
                    .agent_runtime_state
                    .as_ref()
                    .is_some_and(|state| state.source == AgentRuntimeStateSource::ProviderEvent))
    }

    /// The provider reported: where that ends the question, it is behind.
    pub(super) fn provider_reported_past_first_run_prompt(&mut self) {
        if self.first_run_prompt_end == FirstRunPromptEnd::ProgramStatusOrReport {
            self.end_first_run_prompt();
        }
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
