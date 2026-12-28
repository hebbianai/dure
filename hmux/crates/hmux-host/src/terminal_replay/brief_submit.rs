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
//! A program already at rest when the brief reached it had its prompt up, so
//! only the screen can tell that it dropped the Enter (`left_message`), which
//! is also all there is to go by for a program its terminal silences
//! (`ProgramStatusAdapter::silenced`). Any other program that reports no
//! status is never second-guessed: the brief waits for its provider report as
//! before.
//!
//! Until the program shows it took the brief's Enter up, a sender's guarded
//! write waits behind it (`brief_enter_untaken`, #2361). Before the prompt
//! takes keys, text written then would join the brief on the line and lose
//! its Enter too, and its keys would leave the brief to the person, so
//! neither would be sent. At rest, Claude Code 2.1.347 read the Enter but
//! added text that followed within a moment to the brief's line, and sent
//! both as one prompt, just after its first-run question. Work the program
//! reports, a provider report, or an Enter that settles as one that started
//! no turn (`turnless_submit`) ends that wait. The Host's own Enter is the
//! brief's Enter reaching the program at rest, and the wait goes on behind
//! it as behind any such Enter. `BRIEF_ENTER_HOLD` bounds the wait: counted
//! from the brief's Enter at rest, or, for one before the prompt, from the
//! program's last change of status while it has not rested and from its
//! rest after. So a program that reports no status keeps a sender behind
//! its brief until its provider reports the turn, 10 s at most, as the Host
//! cannot tell whether it took keys. A program slower than that to come to
//! its prompt lets the sender's write go as before.
//!
//! A sender's own message meets the same start when its agent was started
//! for it, such as one that rested in its conversation (#3928): the provider
//! reports itself ready, the message is typed, and the program drops its
//! Enter. An Enter admitted for a sender while the program still starts
//! (`program_still_starts`) is followed as a brief's. Other senders wait
//! behind it only where no prompt was on the screen yet.
//!
//! A brief that reached the program in the moment after its line editor
//! took keys but before it reported its rest, and that opened a picker of
//! the program's own (a local command), would get that Enter in the picker:
//! programs report no status for one. A brief is a task, not such a command.
use std::time::{Duration, Instant};

use super::TerminalReplay;
use super::agent_runtime::PendingControllerInput;
use super::left_message::PasteEditor;
use super::turnless_submit::{Standing, SubmitNote};
use crate::local_protocol::{AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle};

/// How long the program must have rested without a break, from its first
/// rest after the brief, before the Host takes the brief's Enter for one it
/// never read. A program that reads an Enter reports it within milliseconds,
/// so this is time for one slow to read its input.
pub(super) const BRIEF_SUBMIT_SETTLE: Duration = Duration::from_secs(3);

/// How long a sender's guarded write waits behind a brief's Enter the
/// program has not shown it took up (`brief_enter_untaken`): from the Enter
/// at rest, the brief's or the Host's own, for the program to report work,
/// or from the program's last change of status, for one not at rest to come
/// to its prompt, and from its rest, for the Host's own Enter after
/// `BRIEF_SUBMIT_SETTLE`. A program that never comes to rest or reports
/// work keeps a sender out no longer.
pub(super) const BRIEF_ENTER_HOLD: Duration = Duration::from_secs(10);

/// What the Host follows of a fresh brief's Enter that reached the program
/// before it reported itself at rest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct UnreadBrief {
    /// When the brief's Enter reached the program, or the program last
    /// changed its status since.
    moved_at: Instant,
    /// Since when the program has rested after the brief, without a break.
    rested_since: Option<Instant>,
    /// The Host's own Enter for it is on its way (`claim_resubmit`).
    claimed: bool,
    /// Whether other senders wait behind it (`brief_enter_untaken`).
    holds_senders: bool,
}

impl UnreadBrief {
    /// A brief's Enter that reached the program `now`.
    pub(super) fn noted(now: Instant, holds_senders: bool) -> Self {
        Self {
            moved_at: now,
            rested_since: None,
            claimed: false,
            holds_senders,
        }
    }
}

impl TerminalReplay {
    /// Whether the program may not read keys yet: it has reported no status
    /// of its own, and its provider neither a turn that ended nor one at work.
    pub(super) fn program_still_starts(&self) -> bool {
        self.program_state().is_none()
            && self.program_status.busy_reports() == 0
            && self.agent_runtime_state.as_ref().is_some_and(|state| {
                state.turn_completed_count == 0 && state.activity != AgentRuntimeActivity::Working
            })
    }

    /// Follows the program's changed status: work it reported means it read
    /// the brief, and its rest after the brief starts the wait, which a
    /// status other than rest ends. Any other change moves its start.
    pub(super) fn follow_brief_submit(&mut self, now: Instant) {
        let busy_reports = self.program_status.busy_reports();
        let rests = self.program_rests();
        let Some(SubmitNote {
            busy_reports: noted,
            standing: Standing::BeforeItsPrompt(brief),
            ..
        }) = &mut self.submit_note
        else {
            return;
        };
        if *noted != busy_reports {
            self.submit_note = None;
            return;
        }
        brief.moved_at = now;
        if !rests {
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

    /// Whether the Host's own Enter is due: for a brief whose Enter the
    /// program never read, or a message its Enter left on the line
    /// (`left_message`). It is claimed for each, and one Enter serves both.
    pub fn claim_resubmit(&mut self, now: Instant) -> bool {
        let brief = self.claim_unread_brief(now);
        let message = self.claim_left_message(now);
        brief || message
    }

    /// Whether the brief's Enter is one the program never read, now that its
    /// rest has lasted `BRIEF_SUBMIT_SETTLE`; if so, the Host's own Enter for
    /// it is claimed and this answers `true` only once.
    fn claim_unread_brief(&mut self, now: Instant) -> bool {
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
    pub fn resubmit_admitted(&self) -> bool {
        self.unread_brief().is_some_and(|brief| brief.claimed) || self.left_message_admitted()
    }

    /// Whether a sender's guarded write waits behind a brief's Enter the
    /// program has not shown it took up: one it may not have read
    /// (`noted_brief`), until it comes to rest and while the Host's own Enter
    /// is still to come, or one that reached it at rest, the Host's own among
    /// them, until it reports work. Each wait lasts `BRIEF_ENTER_HOLD` at
    /// most: from the start's last move, from that rest, or from the Enter at
    /// rest.
    pub(super) fn brief_enter_untaken(&self, now: Instant) -> bool {
        // These editors have no status-based startup evidence. Only a
        // recognised empty editor may reserve a sender's line.
        if matches!(
            self.paste_editor(),
            Some(
                PasteEditor::OpenClaude
                    | PasteEditor::Qwen
                    | PasteEditor::Hermes
                    | PasteEditor::Goose
            )
        ) {
            return false;
        }
        let since = match self.unacknowledged_standing() {
            Some(Standing::Rested {
                brief_at: Some(brief_at),
                ..
            }) => *brief_at,
            Some(Standing::BeforeItsPrompt(brief)) if !brief.holds_senders => return false,
            Some(Standing::BeforeItsPrompt(brief)) => match brief.rested_since {
                None => brief.moved_at,
                Some(rested_since) if self.unread_brief().is_some() => rested_since,
                Some(_) => return false,
            },
            Some(
                Standing::Rested { brief_at: None, .. }
                | Standing::InDialog { .. }
                | Standing::BesideWork { .. },
            )
            | None => {
                return false;
            }
        };
        now.saturating_duration_since(since) < BRIEF_ENTER_HOLD
    }

    /// The brief whose Enter still waits on that Enter alone: one the program
    /// may not have read (`noted_brief`), now that it rests, and whose keys
    /// reach the line editor of the running agent, with no startup gate or
    /// attention standing.
    fn unread_brief(&self) -> Option<UnreadBrief> {
        // For an exact editor the only evidence for another Enter is the exact message
        // still in its editor, even for a fresh brief (#5026).
        self.noted_brief().filter(|_| {
            self.paste_editor().is_none()
                && self.program_rests()
                && self.enter_reaches_agents_line(None)
        })
    }

    /// Whether an Enter of the Host's own written now reaches the line editor
    /// of the running agent. Only a deferred submit may finish over
    /// the same provider error that admitted its text.
    pub(super) fn enter_reaches_agents_line(&self, admitted_error: Option<u64>) -> bool {
        self.keys_reach_line_editor()
            && !self.menu_open()
            && self.agent_startup_gate().is_none()
            && self.agent_runtime_state.as_ref().is_some_and(|state| {
                state.lifecycle == AgentRuntimeLifecycle::Running
                    && (state.attention == AgentRuntimeAttention::None
                        || (state.attention == AgentRuntimeAttention::Error
                            && admitted_error == Some(state.revision)))
            })
    }

    /// The brief whose Enter reached the program before it reported its
    /// rest, while the program was never busy since and nothing acknowledged
    /// the brief: an Enter it may not have read.
    fn noted_brief(&self) -> Option<UnreadBrief> {
        match self.unacknowledged_standing() {
            Some(Standing::BeforeItsPrompt(brief)) => Some(*brief),
            _ => None,
        }
    }

    /// How the program stood at the Enter of a submitted prompt that nothing
    /// acknowledged, while the program was never busy since.
    fn unacknowledged_standing(&self) -> Option<&Standing> {
        let note = self.submit_note.as_ref()?;
        (note.busy_reports == self.program_status.busy_reports()
            && matches!(
                self.pending_controller_input,
                PendingControllerInput::Submitted(submit) if submit.may_be_a_prompt()
            ))
        .then_some(&note.standing)
    }
}
