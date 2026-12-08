//! An Enter that started no turn.
//!
//! The Host waits for a provider report after an Enter that may have
//! submitted a prompt (`SubmittedInput::Prompt`) and refuses agent prompts
//! meanwhile, so that a message cannot overtake the person's. Some Enters
//! start no turn, and no report follows them: Enter on an empty prompt, or a
//! local command such as `/model` or `/status` that opens a picker or a
//! panel and is closed again. Only the next turn would end that wait, and
//! nothing starts one while every agent prompt is refused (#1386).
//!
//! The program's own status tells such an Enter apart (`program_status`). A
//! program that reports it says `working` as it takes up a prompt, ahead of
//! the provider's report: Claude Code does within milliseconds of reading
//! the Enter, while its hooks may take seconds. It does the same for a shell
//! command or a compaction, so their Enters wait as a prompt's do. An Enter
//! that arrived while the program rested started no turn when the program
//! has reported itself neither working nor blocked since, still rests, and
//! has shown its prompt empty at every look for `TURNLESS_SUBMIT_SETTLE`
//! (`LineView::back_at_empty_prompt`). A picker or a panel the Enter opened
//! stands where that prompt was, so the Enter waits until it closes.
//!
//! A program slow to read its input still shows the screen from before the
//! Enter. That screen is what an Enter on an empty line leaves, but where
//! the Enter carried text, or text typed just before it was never drawn,
//! the empty prompt may only be a frame from before the text: for such an
//! Enter the look counts only from a draw after it. An Enter after another
//! that nothing acknowledged yet shares that one's wait: the program's state
//! at the earlier one decides, and any of them with text needs that draw.
//!
//! Without the program's status, or with no prompt known on the screen, the
//! Enter waits for a report as before.
use std::time::Instant;

use super::TerminalReplay;
use super::agent_runtime::InputAcknowledgement;

/// How the program stood when the earliest Enter nothing acknowledged yet
/// arrived, if it rested then.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct RestingSubmit {
    /// How many times the program had reported itself busy by then.
    busy_reports: u64,
    /// Every Enter since submitted an empty line, so the screen from before
    /// them already shows what they leave.
    empty_lines: bool,
}

impl TerminalReplay {
    /// Notes how the program stood as an Enter arrived, and whether that
    /// Enter submitted an empty line. An Enter after another that nothing
    /// acknowledged yet adds to that one's note: they share one wait.
    pub(super) fn note_program_at_submit(&mut self, empty_line: bool) {
        if self
            .pending_controller_input
            .unacknowledged_submit()
            .is_some()
        {
            if let Some(submit) = &mut self.resting_submit {
                submit.empty_lines &= empty_line;
            }
            return;
        }
        self.resting_submit = self.program_rests().then(|| RestingSubmit {
            busy_reports: self.program_status.busy_reports(),
            empty_lines: empty_line,
        });
    }

    /// Ends the wait of an Enter that started no turn, looking once per
    /// periodic tick, so a frame the program is still drawing is not taken
    /// for its prompt. Only while the submit itself waits, with nothing
    /// typed since: typed text has its own look (`counted_text_gone`).
    pub(super) fn settle_turnless_submit(&mut self, now: Instant) {
        let Some(submit) = self.resting_submit else {
            return;
        };
        if !(self.pending_controller_input.is_submitted()
            && submit.busy_reports == self.program_status.busy_reports()
            && self.program_rests())
        {
            return;
        }
        if self.cursor_row().is_ok_and(|row| {
            self.line_view
                .back_at_empty_prompt(&row, submit.empty_lines, now)
        }) {
            self.acknowledge_controller_submit(InputAcknowledgement::NoTurnStarted);
        }
    }
}
