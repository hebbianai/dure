//! A fresh brief's Enter the program never read.
//!
//! A fresh agent's brief is typed in one write, its text and then Enter,
//! once the provider reports itself ready. A program can report that before
//! its line editor reads keys. Claude Code keeps text typed that early and
//! shows it on its line once its prompt is up, but drops the Enter (#2360):
//! the brief then stands on the line unsubmitted, and no report follows it.
//!
//! The program's own status tells that apart (`program_status`). A program
//! that reads an Enter that starts a turn reports `working` within
//! milliseconds. When it had reported no rest by the time the brief reached
//! it, reported itself at rest only afterwards, never busy since, and still
//! rests `BRIEF_SUBMIT_SETTLE` later, it came to its prompt after the Enter
//! and never read it. The Host then writes that Enter again, once, and never
//! the text, which already stands on the line. Any key since the brief, a
//! provider report, a dialog or a raised wait leaves the brief to the person.
//!
//! A program already at rest when the brief reached it read the Enter,
//! whatever it made of it, and a program that reports no status is never
//! second-guessed: the brief waits for its provider report as before.
use std::time::{Duration, Instant};

use super::TerminalReplay;
use super::agent_runtime::{PendingControllerInput, SubmittedInput};
use crate::local_protocol::{AgentRuntimeAttention, AgentRuntimeLifecycle};

/// How long the program must have rested, from its first rest after the
/// brief, before the Host takes the brief's Enter for one it never read. A
/// program that reads an Enter reports it within milliseconds, so this is
/// time for one slow to read its input.
pub(super) const BRIEF_SUBMIT_SETTLE: Duration = Duration::from_secs(3);

/// A fresh brief's Enter the program had not reported reading when the
/// brief reached it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct BriefSubmit {
    /// How many times the program had reported itself busy by then.
    busy_reports: u64,
    /// Since when the program has rested, from its first rest after the
    /// brief.
    rested_since: Option<Instant>,
    /// The Host's own Enter for it is on its way
    /// (`claim_brief_resubmit`).
    claimed: bool,
}

impl TerminalReplay {
    /// Notes the Enter of a fresh brief that just crossed the PTY, unless
    /// the program already reported itself at rest and so was reading keys.
    pub(super) fn note_brief_submit(&mut self) {
        self.brief_submit = (!self.program_rests()).then(|| BriefSubmit {
            busy_reports: self.program_status.busy_reports(),
            rested_since: None,
            claimed: false,
        });
    }

    /// Follows the program's changed status: work it reported means it read
    /// the brief, and its first rest starts the wait.
    pub(super) fn follow_brief_submit(&mut self, now: Instant) {
        let busy_reports = self.program_status.busy_reports();
        let rests = self.program_rests();
        let Some(brief) = &mut self.brief_submit else {
            return;
        };
        if brief.busy_reports != busy_reports {
            self.brief_submit = None;
        } else if rests && brief.rested_since.is_none() {
            brief.rested_since = Some(now);
        }
    }

    /// Key input reached the PTY after the brief: the line is the person's.
    pub(super) fn forget_brief_submit(&mut self) {
        self.brief_submit = None;
    }

    /// Whether the brief's Enter is one the program never read, now that its
    /// rest has lasted `BRIEF_SUBMIT_SETTLE`; if so, the Host's own Enter for
    /// it is claimed and this answers `true` only once.
    pub fn claim_brief_resubmit(&mut self, now: Instant) -> bool {
        let due = self.brief_submit.is_some_and(|brief| {
            !brief.claimed
                && brief.rested_since.is_some_and(|since| {
                    now.checked_duration_since(since)
                        .is_some_and(|rested| rested >= BRIEF_SUBMIT_SETTLE)
                })
                && self.brief_submit_unread(brief)
        });
        if let Some(brief) = self.brief_submit.as_mut().filter(|_| due) {
            brief.claimed = true;
        }
        due
    }

    /// Whether the claimed Enter may still be written: nothing changed since
    /// the claim. The caller checks under the serialized PTY writer.
    #[must_use]
    pub fn brief_resubmit_admitted(&self) -> bool {
        self.brief_submit
            .is_some_and(|brief| brief.claimed && self.brief_submit_unread(brief))
    }

    /// The brief still waits on its Enter alone: the program rests and was
    /// never busy since the brief, nothing acknowledged the brief, and no
    /// dialog, startup gate or attention holds the keys of the running
    /// agent.
    fn brief_submit_unread(&self, brief: BriefSubmit) -> bool {
        brief.busy_reports == self.program_status.busy_reports()
            && self.program_rests()
            && self.pending_controller_input
                == PendingControllerInput::Submitted(SubmittedInput::Prompt)
            && !self.terminal_dialog_open()
            && self.agent_startup_gate().is_none()
            && self.agent_runtime_state.as_ref().is_some_and(|state| {
                state.lifecycle == AgentRuntimeLifecycle::Running
                    && state.attention == AgentRuntimeAttention::None
            })
    }
}
