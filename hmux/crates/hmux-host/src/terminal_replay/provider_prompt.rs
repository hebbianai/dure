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
//!   means those keys answered or dismissed the prompt: it is left, and the
//!   keys no longer go to it;
//! - key input that interrupted the program's work leaves the prompt too,
//!   even when it came before the attention was raised: the program was past
//!   its dialog, which may be gone before the provider's report of it
//!   arrives. A prompt whose report arrives just after the interrupt never
//!   opens (`without_interrupted_prompt`);
//! - a left prompt ends its episode once the program is `idle`, with no turn
//!   counted. A turn the program reports `done` or `error` is the provider's
//!   to report;
//! - the report of a turn's end ends the episode when key input may have
//!   answered the prompt, or the program shows no dialog for it any more
//!   (`attention_may_be_answered`).
//!
//! A gate such as the sign-in is never left this way: only the provider's
//! report that it moved past it ends it.
use super::{
    AgentRuntimeObservation, AgentStateReportObservation, TerminalReplay, TerminalReplayError,
};
use crate::local_protocol::{
    AgentRuntimeAttention, AgentRuntimeLifecycle, AgentRuntimeStateProjection, ProgramStatusState,
};
use std::time::{Duration, Instant};

/// How long after key input interrupted the program's work a prompt that
/// work asked may still be reported: the time Claude Code gives Dure's hook.
const LATE_PROMPT_REPORT: Duration = Duration::from_secs(3);

/// The question or approval the provider last reported, as the terminal
/// shows it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum ProviderPrompt {
    /// None: the provider never asked, or moved past what it asked.
    #[default]
    Closed,
    /// It waits for the person: text and Enter written now would answer it.
    Open,
    /// Key input reached it and the program then closed its dialog, or
    /// interrupted the work the program went on to, so it no longer waits.
    /// The provider has reported nothing since; its attention stands until it
    /// does or the program is `idle`.
    Left,
}

/// Whether the attention is a question or an approval.
fn asks(attention: AgentRuntimeAttention) -> bool {
    matches!(
        attention,
        AgentRuntimeAttention::InputRequired | AgentRuntimeAttention::ApprovalRequired
    )
}

impl ProviderPrompt {
    /// The prompt after a provider report: a question or approval opens one,
    /// an idle report of the same episode (`keeps_attention_episode`) keeps
    /// what there is, and any other report means the provider moved past it.
    pub(super) fn after_report(
        self,
        attention: AgentRuntimeAttention,
        keeps_attention_episode: bool,
    ) -> Self {
        if asks(attention) {
            Self::Open
        } else if keeps_attention_episode {
            self
        } else {
            Self::Closed
        }
    }
}

impl TerminalReplay {
    /// Whether the running provider reports a question or approval prompt it
    /// has not moved past, and the keys still go to it. Text and Enter
    /// written now would answer that prompt for the person, however the
    /// provider draws it.
    #[must_use]
    pub fn has_open_provider_prompt(&self) -> bool {
        self.provider_prompt == ProviderPrompt::Open && self.reported_prompt().is_some()
    }

    /// The running provider's question or approval attention, if one stands.
    fn reported_prompt(&self) -> Option<&AgentRuntimeStateProjection> {
        self.agent_runtime_state.as_ref().filter(|state| {
            state.lifecycle == AgentRuntimeLifecycle::Running && asks(state.attention)
        })
    }

    /// Whether key input interrupted the program's work so recently that a
    /// prompt reported now is one that work asked.
    fn work_just_interrupted(&self, now: Instant) -> bool {
        self.program_status
            .interrupted_since()
            .is_some_and(|at| now.saturating_duration_since(at) < LATE_PROMPT_REPORT)
    }

    /// The report as it still holds: a question or approval of work that was
    /// just interrupted is over, which leaves a provider that waits.
    pub(super) fn without_interrupted_prompt(
        &self,
        report: AgentStateReportObservation,
        now: Instant,
    ) -> AgentStateReportObservation {
        if !asks(report.attention)
            || report.startup_gate.is_some()
            || !self.work_just_interrupted(now)
        {
            return report;
        }
        AgentStateReportObservation {
            attention: AgentRuntimeAttention::None,
            approval_request: None,
            ..report
        }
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

    /// Follows the prompt after the program's status changed, when
    /// `dialog_closed` says a dialog it reported open closed in that read.
    /// Returns the projection to publish when the prompt's episode ended.
    pub(super) fn follow_provider_prompt(
        &mut self,
        dialog_closed: bool,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let keys_ended_it =
            (dialog_closed && self.attention_input_since_raised) || self.work_just_interrupted(now);
        if keys_ended_it && self.has_open_provider_prompt() && self.agent_startup_gate().is_none() {
            self.provider_prompt = ProviderPrompt::Left;
        }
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
            ProviderPrompt::Open,
            ProviderPrompt::Left,
        ] {
            for asks in [Attention::InputRequired, Attention::ApprovalRequired] {
                assert_eq!(before.after_report(asks, false), ProviderPrompt::Open);
            }
            assert_eq!(
                before.after_report(Attention::None, true),
                before,
                "an idle report of the episode"
            );
            for moves_on in [Attention::None, Attention::Error] {
                assert_eq!(before.after_report(moves_on, false), ProviderPrompt::Closed);
            }
        }
    }
}
