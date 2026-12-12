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
//! keys. An Enter on an empty line, Escape or Backspace there leave that
//! screen as it is, but after text was typed or submitted its empty prompt may
//! only be a frame from before the text: the look then counts only from the
//! next draw. An Enter after another that nothing acknowledged yet shares that
//! one's wait: the program's state at the earlier one decides, as does the
//! prompt it was pressed at.
//!
//! Without the program's status, or with no prompt known on the screen, the
//! Enter waits for a report as before.
use std::time::Instant;

use super::TerminalReplay;
use super::agent_runtime::InputAcknowledgement;
use super::line_reading::PromptFrame;

/// How the program stood when the earliest Enter nothing acknowledged yet
/// arrived, if it rested then.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct RestingSubmit {
    /// How many times the program had reported itself busy by then.
    busy_reports: u64,
    /// The prompt it was pressed at, if a rule closes it there, or else the
    /// first such prompt of the Enters that share its wait: one pressed in a
    /// picker has none.
    pressed_at: Option<PromptFrame>,
}

impl TerminalReplay {
    /// Notes how the program stood as an Enter arrived, and the prompt it was
    /// pressed at. An Enter after another that nothing acknowledged yet shares
    /// that one's note, as it shares its wait.
    pub(super) fn note_program_at_submit(&mut self) {
        let pressed_at = self.line_view.submitted_at();
        if self
            .pending_controller_input
            .unacknowledged_submit()
            .is_some()
        {
            if let Some(submit) = &mut self.resting_submit {
                submit.pressed_at = submit.pressed_at.take().or(pressed_at);
            }
            return;
        }
        self.resting_submit = self.program_rests().then(|| RestingSubmit {
            busy_reports: self.program_status.busy_reports(),
            pressed_at,
        });
    }

    /// Ends the wait of an Enter that started no turn, looking once per
    /// periodic tick, so a frame the program is still drawing is not taken
    /// for its prompt. Only while the submit itself waits, with nothing
    /// typed since: typed text has its own look (`counted_text_gone`).
    pub(super) fn settle_turnless_submit(&mut self, now: Instant) {
        let Some(submit) = &self.resting_submit else {
            return;
        };
        if !(self.pending_controller_input.is_submitted()
            && submit.busy_reports == self.program_status.busy_reports()
            && self.program_rests())
        {
            return;
        }
        let back_at_empty_prompt = match self.cursor_row() {
            Ok(row) => self
                .line_view
                .back_at_empty_prompt(&row, submit.pressed_at.as_ref(), now),
            Err(_) => false,
        };
        if back_at_empty_prompt {
            self.acknowledge_controller_submit(InputAcknowledgement::NoTurnStarted);
        }
    }
}
