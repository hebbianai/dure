//! The question or approval a provider reported, followed from the terminal.
//!
//! A provider reports a prompt when it asks, and as a rule when it moves on:
//! its next tool call, its turn's end. A person can also dismiss the prompt,
//! or stop the work their answer started, and a provider may report neither.
//! Claude Code runs no hook when Escape denies its permission prompt (#1582)
//! or interrupts the tool it approved (#1584), and it reports a request that
//! the person's own hook then approves, with no key and no word of the
//! answer (#1595). Its program status (OSC 7501) shows what happened: the
//! dialog that drew the prompt closes, and the program comes back to `idle`,
//! with no finished or failed turn to report.
//!
//! So the Host follows the prompt (`ProviderPrompt`) beside the attention
//! episode it belongs to:
//! - a reported question or approval opens it, the episode's idle reports
//!   keep it, and any other report or a completed turn closes it;
//! - once key input reached the terminal since the attention was raised (the
//!   person's keys, or the Host's own answer), the program closing its dialog
//!   means those keys answered or dismissed the prompt, and the program
//!   stopping its work for `idle` means they interrupted what it went on to
//!   do: it is left, and the keys no longer go to it. A dialog may be gone
//!   before the provider's report of it arrives, so the stopped work counts
//!   whether or not the Host saw one;
//! - an Escape that reached the provider's turn just before that report
//!   counts as such input too (`interrupted`), and the program may be `idle`
//!   already when the report arrives;
//! - a left prompt ends its episode once the program is `idle`, with no turn
//!   counted. A turn the program reports `done` or `error` is the provider's
//!   to report;
//! - the report of that turn's end also ends the episode when key input may
//!   have answered it, or the program shows no dialog for it any more
//!   (`attention_may_be_answered`).
//!
//! A gate such as the sign-in is never left this way: only the provider's
//! report that it moved past it ends it.
use super::program_status::ProgramStatusIngest;
use super::{AgentRuntimeObservation, TerminalReplay, TerminalReplayError};
use crate::local_protocol::{
    AgentRuntimeAttention, AgentRuntimeLifecycle, AgentRuntimeStateProjection, ProgramStatusState,
};
use std::time::Instant;

/// The question or approval the provider last reported, as the terminal
/// shows it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum ProviderPrompt {
    /// None: the provider never asked, or moved past what it asked.
    #[default]
    Closed,
    /// It waits for the person: text and Enter written now would answer it.
    /// `interrupted` when it was reported after an Escape that may have
    /// interrupted the turn that asked (`interrupt_requested`).
    Open { interrupted: bool },
    /// Key input reached it and the program then closed its dialog or
    /// stopped its work, so the keys answered, dismissed or interrupted it.
    /// The provider has reported nothing since; its attention stands until
    /// it does or the program is `idle`.
    Left,
}

impl ProviderPrompt {
    /// The prompt after a provider report: a question or approval opens one
    /// (`interrupted` as in `Open`), an idle report of the same episode
    /// (`keeps_attention_episode`) keeps what there is, and any other report
    /// means the provider moved past it.
    fn after_report(
        self,
        attention: AgentRuntimeAttention,
        keeps_attention_episode: bool,
        interrupted: bool,
    ) -> Self {
        match attention {
            AgentRuntimeAttention::InputRequired | AgentRuntimeAttention::ApprovalRequired => {
                Self::Open { interrupted }
            }
            _ if keeps_attention_episode => self,
            _ => Self::Closed,
        }
    }

    fn opened_interrupted(self) -> bool {
        self == Self::Open { interrupted: true }
    }
}

impl TerminalReplay {
    /// Whether the running provider reports a question or approval prompt it
    /// has not moved past, and the keys still go to it. Text and Enter
    /// written now would answer that prompt for the person, however the
    /// provider draws it.
    #[must_use]
    pub fn has_open_provider_prompt(&self) -> bool {
        matches!(self.provider_prompt, ProviderPrompt::Open { .. })
            && self.reported_prompt().is_some()
    }

    /// The running provider's question or approval attention, if one stands.
    fn reported_prompt(&self) -> Option<&AgentRuntimeStateProjection> {
        self.agent_runtime_state.as_ref().filter(|state| {
            state.lifecycle == AgentRuntimeLifecycle::Running
                && matches!(
                    state.attention,
                    AgentRuntimeAttention::InputRequired | AgentRuntimeAttention::ApprovalRequired
                )
        })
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

    /// Follows the prompt after a provider report of `attention`. A prompt
    /// the program already stopped for is over as it opens. Returns the
    /// projection to publish when its episode ended.
    pub(super) fn provider_prompt_reported(
        &mut self,
        attention: AgentRuntimeAttention,
        keeps_attention_episode: bool,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        self.provider_prompt = self.provider_prompt.after_report(
            attention,
            keeps_attention_episode,
            self.interrupt_requested,
        );
        if self.provider_prompt.opened_interrupted()
            && self.program_state() == Some(ProgramStatusState::Idle)
        {
            self.leave_provider_prompt();
        }
        self.end_left_provider_prompt(now)
    }

    /// Follows the prompt after the program's status changed as `status`
    /// says. Returns the projection to publish when its episode ended.
    pub(super) fn follow_provider_prompt(
        &mut self,
        status: &ProgramStatusIngest,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let keys_reached_it =
            self.attention_input_since_raised || self.provider_prompt.opened_interrupted();
        if keys_reached_it && (status.dialog_closed || status.work_stopped) {
            self.leave_provider_prompt();
        }
        self.end_left_provider_prompt(now)
    }

    /// The keys that reached the prompt ended it. They sign nobody in, so a
    /// gate stays.
    fn leave_provider_prompt(&mut self) {
        if self.has_open_provider_prompt() && self.agent_startup_gate().is_none() {
            self.provider_prompt = ProviderPrompt::Left;
        }
    }

    /// Ends the episode of a left prompt once the program is `idle`.
    fn end_left_provider_prompt(
        &mut self,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        if self.provider_prompt != ProviderPrompt::Left
            || self.program_state() != Some(ProgramStatusState::Idle)
        {
            return Ok(None);
        }
        let Some(current) = self.reported_prompt() else {
            return Ok(None);
        };
        let ended = AgentRuntimeObservation {
            attention: AgentRuntimeAttention::None,
            ..AgentRuntimeObservation::of(current)
        };
        let projection = self.fold_agent_runtime_observation(ended, false, false, now)?;
        self.provider_prompt = ProviderPrompt::Closed;
        Ok(projection)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_opens_keeps_or_closes_the_prompt() {
        use AgentRuntimeAttention as Attention;
        for before in [
            ProviderPrompt::Closed,
            ProviderPrompt::Open { interrupted: false },
            ProviderPrompt::Open { interrupted: true },
            ProviderPrompt::Left,
        ] {
            for asks in [Attention::InputRequired, Attention::ApprovalRequired] {
                for interrupted in [false, true] {
                    assert_eq!(
                        before.after_report(asks, false, interrupted),
                        ProviderPrompt::Open { interrupted }
                    );
                }
            }
            assert_eq!(
                before.after_report(Attention::None, true, false),
                before,
                "an idle report of the episode"
            );
            for moves_on in [Attention::None, Attention::Error] {
                assert_eq!(
                    before.after_report(moves_on, false, false),
                    ProviderPrompt::Closed
                );
            }
        }
    }
}
