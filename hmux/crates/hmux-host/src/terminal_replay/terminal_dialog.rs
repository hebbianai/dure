//! A dialog the running program reports open that nothing else reports.
//!
//! A program that speaks the Program Status Protocol reports `blocked` while
//! a dialog of its own waits on the person, including dialogs its provider
//! adapter never reports: an offer after a turn, a notice the program shows
//! behind a gateway. Once the program has said so for a short grace, and
//! while no provider report raised an attention of its own, the Host
//! publishes that wait as `input_required` with the reason
//! `terminal_dialog`, so every view reads one fact. It ends when the program
//! stops reporting `blocked`, and a provider attention always replaces it.
//!
//! The grace starts again whenever the dialog may be another one: when the
//! program reports a dialog of another kind, when the person submits or
//! presses Escape in it, and when a provider attention it stood behind
//! clears (the provider's `working` after an approval can arrive before the
//! program's own).
//!
//! A provider's own confirmation after it signed in is such a dialog too
//! (Claude Code's "Login successful. Press Enter to continue"): the provider
//! reported the sign-in and its program status shows nothing, so the Host
//! raises it at once, with no grace, and follows it as a
//! `SignInConfirmation` until the person's answer settles.
//!
//! The observed projection (`TerminalReplay::agent_runtime_state`) never
//! holds this attention, so the provider report fold keeps its own rules.
//! The published projection is the observed one with the dialog raised over
//! it; everything outside the fold reads that one.
use super::TerminalReplay;
use super::agent_runtime::InputAcknowledgement;
use crate::local_protocol::{
    AgentInputReason, AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
    AgentRuntimeStateProjection, ProgramStatusState,
};
use std::time::{Duration, Instant};

/// How long a program's `blocked` stands before the Host raises it. A
/// provider reports some of its prompts a moment after the program draws
/// them; a report within the grace raises its own attention instead, so
/// such an approval does not first read as a plain input wait. A provider
/// slower than the grace still replaces the wait once it reports.
pub(super) const TERMINAL_DIALOG_GRACE: Duration = Duration::from_secs(3);

/// The confirmation a provider shows once it signed in (Claude Code's
/// "Login successful. Press Enter to continue"), which its program status
/// does not report as a dialog. Any newer report of a sign-in opens it,
/// whether it ends the gate the provider was stopped at or a person ran the
/// sign-in themselves (Claude Code's `/login`). Like `provider_prompt_open`,
/// only its episode's idle reports keep it; any other report, a completed
/// turn included, means the provider moved past it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum SignInConfirmation {
    #[default]
    Closed,
    /// It shows and waits for the person.
    Open,
    /// The person's Enter or Escape reached it at this time. Either key
    /// closes it, but the provider may still draw it while it finishes the
    /// sign-in, and may start a turn from it: Claude Code retries a turn
    /// that failed on the sign-in. It holds the keys until its grace passes
    /// with the program not working, and then the Enter that answered it
    /// was taken up. Work the program reports first ends it, and that
    /// turn's reports settle the Enter instead.
    Answered(Instant),
}

/// Whether the Host raises, over `observed`, a dialog that is due: the
/// program's past its grace, or a provider's confirmation.
fn raised(observed: &AgentRuntimeStateProjection, due: bool) -> bool {
    observed.lifecycle == AgentRuntimeLifecycle::Running
        && observed.attention == AgentRuntimeAttention::None
        && due
}

/// Whether the dialog whose grace started at `grace_started` is due at `now`.
fn grace_over(grace_started: Option<Instant>, now: Instant) -> bool {
    grace_started.is_some_and(|since| now.saturating_duration_since(since) >= TERMINAL_DIALOG_GRACE)
}

/// `observed` as published. A raised dialog is a person-wait at the prompt,
/// so it reads as waiting, without background work or progress, and keeps
/// the attention identity it was raised with until it ends.
fn present(
    observed: &AgentRuntimeStateProjection,
    previous: Option<&AgentRuntimeStateProjection>,
    raised: bool,
) -> AgentRuntimeStateProjection {
    if !raised {
        return observed.clone();
    }
    let attention_id = previous
        .filter(|previous| previous.input_reason == Some(AgentInputReason::TerminalDialog))
        .and_then(|previous| previous.attention_id.clone())
        .unwrap_or_else(|| format!("attention-{}", observed.revision));
    AgentRuntimeStateProjection {
        progress: None,
        activity: AgentRuntimeActivity::Waiting,
        attention: AgentRuntimeAttention::InputRequired,
        attention_id: Some(attention_id),
        background_work: false,
        input_reason: Some(AgentInputReason::TerminalDialog),
        ..observed.clone()
    }
}

impl TerminalReplay {
    /// Whether a dialog holds the terminal's keys: one the program reports
    /// open (OSC 7501 `blocked`), or the confirmation a provider shows after
    /// its sign-in until the person's answer settles. Text and Enter written
    /// now would answer it, so writes the Host admits for a sender do not go
    /// out: a prompt to a running conversation refuses, and a fresh agent's
    /// brief and a draft-guarded write wait. Ordinary input still reaches
    /// it, and a bare Enter answers it (`submitted_input`).
    #[must_use]
    pub fn terminal_dialog_open(&self) -> bool {
        self.program_reports_blocked() || self.sign_in_confirmation_holds_keys()
    }

    /// Whether the confirmation of a sign-in holds the keys of the running
    /// agent. An agent that exited took it along.
    fn sign_in_confirmation_holds_keys(&self) -> bool {
        self.sign_in_confirmation != SignInConfirmation::Closed
            && self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|state| state.lifecycle == AgentRuntimeLifecycle::Running)
    }

    /// Whether a dialog is due to be raised at `now`.
    fn terminal_dialog_due(&self, now: Instant) -> bool {
        self.sign_in_confirmation_holds_keys() || grace_over(self.dialog_grace_started(), now)
    }

    /// The program reports itself working. A confirmation the person
    /// answered is closed: their key started a turn, as Claude Code's retry
    /// of a turn that failed on its sign-in, and that turn's reports and
    /// rest settle the Enter.
    pub(super) fn program_works_past_sign_in_confirmation(&mut self) {
        if matches!(self.sign_in_confirmation, SignInConfirmation::Answered(_)) {
            self.sign_in_confirmation = SignInConfirmation::Closed;
        }
    }

    /// An answered confirmation whose grace passed with the program not
    /// working is closed, and the Enter that answered it was taken up. One
    /// the program still reports itself working past stays until it rests,
    /// or until the turn's reports close it. One the program still reports
    /// its own dialog over waits for that rest.
    pub(super) fn settle_sign_in_confirmation(&mut self, now: Instant) {
        let SignInConfirmation::Answered(answered_at) = self.sign_in_confirmation else {
            return;
        };
        if !grace_over(Some(answered_at), now)
            || self.program_state() == Some(ProgramStatusState::Working)
        {
            return;
        }
        self.sign_in_confirmation = SignInConfirmation::Closed;
        if !self.program_reports_blocked() {
            self.acknowledge_controller_submit(InputAcknowledgement::DialogClosed);
        }
    }

    /// When the open dialog's grace started: when the program reported it,
    /// or when a provider attention cleared after that.
    fn dialog_grace_started(&self) -> Option<Instant> {
        let reported = self.program_status.blocked_since()?;
        Some(
            self.provider_attention_cleared_at
                .map_or(reported, |cleared| reported.max(cleared)),
        )
    }

    /// The person's submit or bare Escape reached the program while it
    /// reported a dialog open: it may have answered or dismissed it, and the
    /// program may already show the next one under the same report. The
    /// dialog still reported waits its grace again from `now`, so a raised
    /// wait ends with the next publish. Keys that only choose in the dialog,
    /// such as an arrow moving its selection, change nothing: the person is
    /// still answering the same dialog, and ending its wait would raise it
    /// again as a new episode once they pause. Either key answers the
    /// confirmation of a sign-in too, which stays raised until that settles
    /// (`SignInConfirmation::Answered`).
    pub(super) fn person_answered_dialog(&mut self, now: Instant) {
        self.program_status.restart_dialog(now);
        if self.sign_in_confirmation != SignInConfirmation::Closed {
            self.sign_in_confirmation = SignInConfirmation::Answered(now);
        }
    }

    /// Notes, before the fold publishes `next`, when a provider attention
    /// cleared.
    pub(super) fn follow_provider_attention(
        &mut self,
        next: &AgentRuntimeStateProjection,
        now: Instant,
    ) {
        let cleared = next.attention == AgentRuntimeAttention::None
            && self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|current| current.attention != AgentRuntimeAttention::None);
        if cleared {
            self.provider_attention_cleared_at = Some(now);
        }
    }

    /// Publishes the observed projection, with the dialog raised over it
    /// when it is due, and returns what was published. Every change to the
    /// observed projection goes through here, so the published one never
    /// lags it. A new attention identity means nobody has typed since it was
    /// raised.
    pub(super) fn publish_agent_runtime_state(
        &mut self,
        now: Instant,
    ) -> Option<AgentRuntimeStateProjection> {
        let observed = self.agent_runtime_state.as_ref()?;
        let previous = self.published_agent_runtime_state.as_ref();
        let published = present(
            observed,
            previous,
            raised(observed, self.terminal_dialog_due(now)),
        );
        if previous.and_then(|previous| previous.attention_id.as_ref())
            != published.attention_id.as_ref()
        {
            self.attention_input_since_raised = false;
        }
        self.published_agent_runtime_state = Some(published.clone());
        Some(published)
    }

    /// Whether publishing at `now` would raise the dialog or end it.
    pub(super) fn terminal_dialog_changes(&self, now: Instant) -> bool {
        let Some(observed) = self.agent_runtime_state.as_ref() else {
            return false;
        };
        raised(observed, self.terminal_dialog_due(now))
            != self
                .published_agent_runtime_state
                .as_ref()
                .is_some_and(|published| {
                    published.input_reason == Some(AgentInputReason::TerminalDialog)
                })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_protocol::AgentRuntimeStateSource;

    fn observed(
        activity: AgentRuntimeActivity,
        attention: AgentRuntimeAttention,
    ) -> AgentRuntimeStateProjection {
        AgentRuntimeStateProjection {
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: 7,
            observed_through_output_seq: 3,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity,
            attention,
            attention_id: (attention != AgentRuntimeAttention::None).then(|| "attention-5".into()),
            source: AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: 1,
            program_status: None,
            background_work: false,
            approval_request: None,
            held_prompts: None,
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
        }
    }

    #[test]
    fn a_dialog_is_raised_only_after_its_grace_and_only_over_no_attention() {
        let opened = Instant::now();
        let due = opened + TERMINAL_DIALOG_GRACE;
        assert!(!grace_over(None, due));
        assert!(!grace_over(Some(opened), due - Duration::from_millis(1)));
        assert!(grace_over(Some(opened), due));
        let idle = observed(AgentRuntimeActivity::Waiting, AgentRuntimeAttention::None);
        assert!(!raised(&idle, false));
        assert!(raised(&idle, true));
        assert!(
            raised(
                &observed(AgentRuntimeActivity::Working, AgentRuntimeAttention::None),
                true
            ),
            "a dialog during a turn waits on the person too"
        );
        for attention in [
            AgentRuntimeAttention::InputRequired,
            AgentRuntimeAttention::ApprovalRequired,
            AgentRuntimeAttention::Error,
        ] {
            assert!(
                !raised(&observed(AgentRuntimeActivity::Waiting, attention), true),
                "{attention:?} is the provider's own"
            );
        }
        let exited = AgentRuntimeStateProjection {
            lifecycle: AgentRuntimeLifecycle::Exited,
            ..idle
        };
        assert!(!raised(&exited, true));
    }

    #[test]
    fn a_raised_dialog_is_a_person_wait_that_keeps_its_identity() {
        let working = AgentRuntimeStateProjection {
            background_work: true,
            ..observed(AgentRuntimeActivity::Working, AgentRuntimeAttention::None)
        };
        assert_eq!(present(&working, None, false), working);

        let dialog = present(&working, None, true);
        assert_eq!(
            (
                dialog.activity,
                dialog.attention,
                dialog.attention_id.as_deref(),
                dialog.background_work,
                dialog.input_reason,
            ),
            (
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::InputRequired,
                Some("attention-7"),
                false,
                Some(AgentInputReason::TerminalDialog),
            )
        );
        assert_eq!(
            (dialog.revision, dialog.turn_completed_count, dialog.source),
            (
                working.revision,
                working.turn_completed_count,
                working.source
            )
        );

        let later = AgentRuntimeStateProjection {
            revision: 9,
            ..working.clone()
        };
        assert_eq!(
            present(&later, Some(&dialog), true).attention_id.as_deref(),
            Some("attention-7"),
            "the same dialog keeps its attention"
        );
        let approval = AgentRuntimeStateProjection {
            revision: 9,
            ..observed(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::ApprovalRequired,
            )
        };
        let after_approval = AgentRuntimeStateProjection {
            revision: 10,
            ..working
        };
        assert_eq!(
            present(&after_approval, Some(&approval), true)
                .attention_id
                .as_deref(),
            Some("attention-10"),
            "a dialog raised after another attention is a new one"
        );
    }
}
