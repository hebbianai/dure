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
//! it (`Standing::BeforeItsPrompt`, noted with the brief's Enter in
//! `turnless_submit`), reported itself at rest only afterwards, was never busy
//! since and has rested `BRIEF_SUBMIT_SETTLE` without a break, it came to its
//! prompt after the Enter and never read it. The Host then writes that Enter
//! again, once, and never the text, which already stands on the line. A key
//! since the brief, a provider report, a dialog or a raised wait leaves the
//! brief to the person.
//!
//! A program already at rest when the brief reached it read the Enter,
//! whatever it made of it, and a program that reports no status is never
//! second-guessed: the brief waits for its provider report as before.
//!
//! A brief that reached the program in the moment after its line editor
//! took keys but before it reported its rest, and that opened a picker of
//! the program's own (a local command), would get that Enter in the picker:
//! programs report no status for one. A brief is a task, not such a command.
use std::time::{Duration, Instant};

use super::TerminalReplay;
use super::agent_runtime::{PendingControllerInput, SubmittedInput};
use super::turnless_submit::{Standing, SubmitNote};
use crate::local_protocol::{AgentRuntimeAttention, AgentRuntimeLifecycle};

/// How long the program must have rested without a break, from its first
/// rest after the brief, before the Host takes the brief's Enter for one it
/// never read. A program that reads an Enter reports it within milliseconds,
/// so this is time for one slow to read its input.
pub(super) const BRIEF_SUBMIT_SETTLE: Duration = Duration::from_secs(3);

/// What the Host follows of a fresh brief's Enter that reached the program
/// before it reported itself at rest.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct UnreadBrief {
    /// Since when the program has rested after the brief, without a break.
    rested_since: Option<Instant>,
    /// The Host's own Enter for it is on its way (`claim_brief_resubmit`).
    claimed: bool,
}

impl TerminalReplay {
    /// Follows the program's changed status: work it reported means it read
    /// the brief, and its rest after the brief starts the wait, which a
    /// status other than rest ends.
    pub(super) fn follow_brief_submit(&mut self, now: Instant) {
        let busy_reports = self.program_status.busy_reports();
        let rests = self.program_rests();
        let Some(SubmitNote {
            busy_reports: noted,
            standing: Standing::BeforeItsPrompt(brief),
        }) = &mut self.submit_note
        else {
            return;
        };
        if *noted != busy_reports {
            self.submit_note = None;
        } else if !rests {
            brief.rested_since = None;
        } else if brief.rested_since.is_none() {
            brief.rested_since = Some(now);
        }
    }

    /// Key input reached the PTY after a brief's Enter the program had not
    /// read: what stands on the line is the person's, or a sender's, from
    /// then on.
    pub(super) fn forget_brief_submit(&mut self) {
        if matches!(
            self.submit_note,
            Some(SubmitNote {
                standing: Standing::BeforeItsPrompt(_),
                ..
            })
        ) {
            self.submit_note = None;
        }
    }

    /// Whether the brief's Enter is one the program never read, now that its
    /// rest has lasted `BRIEF_SUBMIT_SETTLE`; if so, the Host's own Enter for
    /// it is claimed and this answers `true` only once.
    pub fn claim_brief_resubmit(&mut self, now: Instant) -> bool {
        let due = self.unread_brief().is_some_and(|brief| {
            !brief.claimed
                && brief.rested_since.is_some_and(|since| {
                    now.checked_duration_since(since)
                        .is_some_and(|rested| rested >= BRIEF_SUBMIT_SETTLE)
                })
        });
        if let Some(SubmitNote {
            standing: Standing::BeforeItsPrompt(brief),
            ..
        }) = self.submit_note.as_mut().filter(|_| due)
        {
            brief.claimed = true;
        }
        due
    }

    /// Whether the claimed Enter may still be written: nothing changed since
    /// the claim. The caller checks under the serialized PTY writer.
    #[must_use]
    pub fn brief_resubmit_admitted(&self) -> bool {
        self.unread_brief().is_some_and(|brief| brief.claimed)
    }

    /// The brief whose Enter still waits on that Enter alone: the program
    /// rests and was never busy since the brief, nothing acknowledged the
    /// brief, and its keys reach the line editor of the running agent, with
    /// no startup gate or attention standing.
    fn unread_brief(&self) -> Option<UnreadBrief> {
        let Some(SubmitNote {
            busy_reports,
            standing: Standing::BeforeItsPrompt(brief),
        }) = &self.submit_note
        else {
            return None;
        };
        (*busy_reports == self.program_status.busy_reports()
            && self.program_rests()
            && self.pending_controller_input
                == PendingControllerInput::Submitted(SubmittedInput::Prompt)
            && self.keys_reach_line_editor()
            && self.agent_startup_gate().is_none()
            && self.agent_runtime_state.as_ref().is_some_and(|state| {
                state.lifecycle == AgentRuntimeLifecycle::Running
                    && state.attention == AgentRuntimeAttention::None
            }))
        .then_some(*brief)
    }
}
