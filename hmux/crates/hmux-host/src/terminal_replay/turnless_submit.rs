//! An Enter that started no turn.
//!
//! The Host waits for a provider report after an Enter that may have
//! submitted a prompt (`SubmittedInput::Prompt`) and refuses agent prompts
//! meanwhile, so that a message cannot overtake the person's. A sender that
//! says how long it may wait keeps its prompt waiting instead, while that
//! wait ends without the person (`submit_wait_end`, #2705). Some Enters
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
//! (`shows_empty_prompt_at_submit`). A picker or a panel the Enter opened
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
//!
//! An answer to a dialog the program reports open (`SubmittedInput::
//! DialogAnswer`) waits too: the dialog may have closed just before the
//! program read the key, and the key then began a turn. The program at rest
//! afterwards ends that wait (`program_status_changed`), and so does a
//! provider report. A program that goes on working once the dialog closed
//! gives no such sign, and where the answer let a background agent go on
//! after the provider's own turn had ended, no report comes until that work
//! ends, often minutes later (#2705). Where the provider reports ordered
//! events (`provider_reports_ordered_events`), a turn the key began is
//! reported within `REPORT_DELAY` of the program reporting it left the
//! dialog, as it reads the key then, so an answer that none followed by then
//! began none. So did an arrow and Enter after it that the program read in a
//! dialog it still reported open (`SubmittedInput::UncountedInDialog`): had
//! the dialog closed already, the arrow may have recalled a prompt, but they
//! answered the next dialog a program shows under the same name, with
//! nothing reported in between (#2705). Text the Host counted waits for its
//! own report. An Enter at the program's prompt once it left the dialog
//! answers none either: it starts its own look at that prompt, as below.
//!
//! Once the provider's turn ended beside background work it left, the
//! program says it works, for that work, until it ends: no busy report tells
//! a turn an Enter began, and an Enter on the empty prompt or a local command
//! waited until that work ended (#2705). Where the provider reports ordered
//! events, it reports a turn the Enter began within `REPORT_DELAY` of it,
//! which the look at the empty prompt outlasts: an Enter there started none
//! when its prompt is back as above and no report since said the provider's
//! own turn works, whether in order or overtaken by a background agent's.
//!
//! Where the provider reports turns, the same note of how the program stood
//! at the Enter tells a fresh brief's Enter that reached the program before
//! it could read keys, and keeps a sender behind a fresh brief's Enter until
//! the program takes it up (`brief_submit`).
use std::time::Instant;

use super::TerminalReplay;
use super::agent_runtime::{InputAcknowledgement, SubmitWrite, SubmittedInput};
use super::brief_submit::UnreadBrief;
use super::line_reading::{CursorRow, LineAnchor, PromptFrame, TURNLESS_SUBMIT_SETTLE};
use super::provider_prompt::REPORT_DELAY;
use crate::local_protocol::{AgentRuntimeAttention, AgentRuntimeLifecycle, ProgramStatusState};

/// How the program stood when the earliest Enter nothing acknowledged yet
/// arrived: what tells whether that Enter started a turn.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SubmitNote {
    /// How many times the program had reported itself busy by then.
    pub(super) busy_reports: u64,
    /// When it arrived: a turn it began is reported within `REPORT_DELAY`.
    pub(super) at: Instant,
    pub(super) standing: Standing,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Standing {
    /// It rested at its prompt. The prompt it was pressed at, if a rule
    /// closes it there, or else the first such prompt of the Enters that
    /// share its wait: one pressed in a picker has none. When the Enter was
    /// a fresh brief's, when it arrived: until the program shows it took the
    /// brief up, a sender's write waits behind it (`brief_submit`).
    Rested {
        pressed_at: Option<PromptFrame>,
        brief_at: Option<Instant>,
    },
    /// It had reported no rest yet, and the Enter was a fresh brief's, or a
    /// sender's while the program still started, which it may never have read
    /// (`brief_submit`).
    BeforeItsPrompt(UnreadBrief),
    /// It reported a dialog open, which the Enter answered, and since when
    /// it reports it left that dialog, if it does.
    InDialog { left_at: Option<Instant> },
    /// It worked for the background work the provider's turn left, beside
    /// the prompt (`rests_beside_its_work`). The prompt it was pressed at as
    /// in `Rested`, and the sequence of the provider's last report then: one
    /// after it that says the provider's own turn works may be the Enter's.
    BesideWork {
        pressed_at: Option<PromptFrame>,
        last_report: u64,
    },
}

/// What may end the wait of an Enter nothing acknowledged yet without the
/// person (`TerminalReplay::submit_wait_end`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SubmitWaitEnd {
    /// The program stands as it did at the Enter and shows its prompt empty
    /// again: once it has for `TURNLESS_SUBMIT_SETTLE`, the Enter began no
    /// turn (`settle_submit_at_prompt`).
    EmptyPrompt,
    /// The program left the dialog the Enter answered: `REPORT_DELAY` later,
    /// a turn the answer began has been reported or none began
    /// (`settle_dialog_answer`), whatever the program does since. Not for
    /// text the Host counted, sent since, which waits for its own report.
    DialogLeft,
    /// The program, still at rest, has drawn nothing since the Enter, which
    /// submitted text: it shows its prompt again or works, within
    /// `REPORT_DELAY` of the Enter.
    Unanswered,
    /// The program works since the Enter, which may have begun a turn: that
    /// turn's report is due within `REPORT_DELAY` of the Enter.
    TurnReport,
}

// The look at the empty prompt starts over at each Enter
// (`LineView::submitted`), so it lets an Enter beside background work go no
// sooner than the provider reports a turn the Enter began.
const _: () = assert!(TURNLESS_SUBMIT_SETTLE.as_millis() >= REPORT_DELAY.as_millis());

impl TerminalReplay {
    /// Notes how the program stood as an Enter that `submitted` arrived
    /// `now` in `write`, and the prompt it was `pressed_at`. An Enter after
    /// another that nothing acknowledged yet shares that one's note, as it
    /// shares its wait, and an answer among them waits on the dialog it went
    /// into. The Host's own Enter for a brief the program never read shares
    /// the brief's wait, but the brief's note ended as its key crossed
    /// (`forget_brief_submit`): it notes the brief's Enter anew, reaching the
    /// program at rest, as the Host writes it only then. One for a message left
    /// on the line during a turn (`left_message`) needs no note.
    pub(super) fn note_program_at_submit(
        &mut self,
        submitted: SubmittedInput,
        pressed_at: Option<PromptFrame>,
        write: Option<SubmitWrite>,
        now: Instant,
    ) {
        let answers_dialog = submitted < SubmittedInput::QueuedPrompt
            && self.program_reports_blocked()
            && self.provider_reports_ordered_events();
        if self
            .pending_controller_input
            .unacknowledged_submit()
            .is_some()
        {
            // An Enter at the prompt once the program left the dialog an
            // answer went into is noted as its own: a turn the answer began
            // is reported before the look at the empty prompt from this Enter
            // can end (`REPORT_DELAY`), and its report acknowledges both.
            let left_the_dialog = matches!(
                self.submit_note,
                Some(SubmitNote {
                    standing: Standing::InDialog { left_at: Some(_) },
                    ..
                })
            ) && !self.program_reports_blocked();
            if left_the_dialog {
                self.submit_note = self.submit_note_from_here(pressed_at, write, now);
                return;
            }
            let program_rests = self.program_rests();
            match &mut self.submit_note {
                Some(SubmitNote {
                    standing:
                        Standing::Rested {
                            pressed_at: shared, ..
                        }
                        | Standing::BesideWork {
                            pressed_at: shared, ..
                        },
                    ..
                }) => *shared = shared.take().or(pressed_at),
                Some(SubmitNote {
                    standing: Standing::InDialog { left_at },
                    ..
                }) if answers_dialog => *left_at = None,
                None if write == Some(SubmitWrite::Resubmit) && program_rests => {
                    self.submit_note = Some(SubmitNote {
                        busy_reports: self.program_status.busy_reports(),
                        at: now,
                        standing: Standing::Rested {
                            pressed_at,
                            brief_at: Some(now),
                        },
                    });
                }
                _ => {}
            }
            return;
        }
        self.submit_note = if answers_dialog && !self.program_rests() {
            Some(SubmitNote {
                busy_reports: self.program_status.busy_reports(),
                at: now,
                standing: Standing::InDialog { left_at: None },
            })
        } else {
            self.submit_note_from_here(pressed_at, write, now)
        };
    }

    /// The note of an Enter that answers no dialog, from where the program
    /// stands at `now`, if anything but a provider report may end its wait.
    fn submit_note_from_here(
        &self,
        pressed_at: Option<PromptFrame>,
        write: Option<SubmitWrite>,
        now: Instant,
    ) -> Option<SubmitNote> {
        let brief = write == Some(SubmitWrite::Brief);
        let senders = matches!(
            write,
            Some(SubmitWrite::Admitted | SubmitWrite::AdmittedEnter)
        );
        let unread = brief || (senders && self.program_still_starts());
        let standing = if self.program_rests() {
            Some(Standing::Rested {
                pressed_at,
                brief_at: brief.then_some(now),
            })
        } else if unread {
            let holds_senders = brief || pressed_at.is_none();
            Some(Standing::BeforeItsPrompt(UnreadBrief::noted(
                now,
                holds_senders,
            )))
        } else if self.rests_beside_its_work() {
            self.report_causality
                .as_ref()
                .map(|last| Standing::BesideWork {
                    pressed_at,
                    last_report: last.sequence,
                })
        } else {
            None
        };
        standing.map(|standing| SubmitNote {
            busy_reports: self.program_status.busy_reports(),
            at: now,
            standing,
        })
    }

    /// The program reports it left the dialog it showed, at `now`: an
    /// answer pressed into it waits `REPORT_DELAY` from then for a turn it
    /// began.
    pub(super) fn answered_dialog_left(&mut self, now: Instant) {
        if let Some(SubmitNote {
            standing: Standing::InDialog {
                left_at: left @ None,
            },
            ..
        }) = &mut self.submit_note
        {
            *left = Some(now);
        }
    }

    /// Ends the wait of an Enter that started no turn, looking once per
    /// periodic tick: one at the program's prompt once it is back there
    /// empty, or one that answered a dialog once a turn it began had to be
    /// reported.
    pub(super) fn settle_turnless_submit(&mut self, now: Instant) {
        if self.compacting_since().is_some() {
            return;
        }
        if let Some(SubmitNote {
            standing: Standing::InDialog {
                left_at: Some(left_at),
            },
            ..
        }) = &self.submit_note
        {
            let left_at = *left_at;
            self.settle_dialog_answer(left_at, now);
        } else {
            self.settle_submit_at_prompt(now);
        }
    }

    /// Ends the wait of an answer whose dialog the program left at `left_at`
    /// once no turn was reported for `REPORT_DELAY`, whatever was typed
    /// since: text typed after it keeps its own hold, and a prompt
    /// submitted since waits for its own report.
    fn settle_dialog_answer(&mut self, left_at: Instant, now: Instant) {
        if now.saturating_duration_since(left_at) >= REPORT_DELAY {
            self.acknowledge_controller_submit(InputAcknowledgement::DialogClosed);
        }
    }

    /// Ends the wait of an Enter at the program's prompt once it is back
    /// there empty, so a frame the program is still drawing is not taken
    /// for its prompt (`look_for_empty_prompt`).
    fn settle_submit_at_prompt(&mut self, now: Instant) {
        let Some(pressed_at) = self.look_for_empty_prompt().map(|frame| frame.cloned()) else {
            return;
        };
        let empty = self
            .cursor_row()
            .is_ok_and(|row| self.shows_empty_prompt_at_submit(&row, pressed_at.as_ref()));
        if self.line_view.note_empty_prompt_look(empty, now) {
            self.acknowledge_controller_submit(InputAcknowledgement::NoTurnStarted);
        }
    }

    /// The prompt the earliest unacknowledged Enter was pressed at, if any,
    /// while the program's standing still allows an empty prompt to end its
    /// wait: it rested or stood beside background work at the Enter, has
    /// reported itself busy no more since, and still rests the same way.
    fn empty_prompt_submit_standing(&self) -> Option<Option<&PromptFrame>> {
        let SubmitNote {
            busy_reports,
            standing,
            ..
        } = self.submit_note.as_ref()?;
        // Whether it still rests as it did. Beside background work the
        // program says it works throughout, so only the provider tells a
        // turn the Enter began.
        let (pressed_at, rests) = match standing {
            Standing::Rested { pressed_at, .. } => (pressed_at, self.program_rests()),
            Standing::BesideWork {
                pressed_at,
                last_report,
            } => (
                pressed_at,
                self.rests_beside_its_work() && !self.turn_work_reported_since(*last_report),
            ),
            Standing::BeforeItsPrompt(_) | Standing::InDialog { .. } => return None,
        };
        (*busy_reports == self.program_status.busy_reports() && rests)
            .then_some(pressed_at.as_ref())
    }

    /// Whether an unacknowledged submit can still settle at the empty prompt
    /// (including once an uncounted key pressed in a panel reads empty there).
    pub(super) fn submit_may_settle_at_empty_prompt(&self) -> bool {
        self.pending_controller_input
            .unacknowledged_submit()
            .is_some()
            && self.empty_prompt_submit_standing().is_some()
    }

    /// The prompt the Enter nothing acknowledged yet was pressed at, if any,
    /// while a look at the empty prompt may still end its wait: the submit
    /// itself waits, with nothing typed since (typed text has its own look,
    /// `counted_text_gone`), and the program's standing still allows it.
    fn look_for_empty_prompt(&self) -> Option<Option<&PromptFrame>> {
        self.pending_controller_input
            .is_submitted()
            .then(|| self.empty_prompt_submit_standing())
            .flatten()
    }

    /// An empty Codex prompt with its faint placeholder when keys reach the
    /// line editor, the cursor is visible, and no menu or synchronized redraw
    /// is open.
    pub(super) fn visible_empty_prompt_with_placeholder(
        &self,
        row: &CursorRow,
    ) -> Option<LineAnchor> {
        if !self.keys_reach_line_editor()
            || self.menu_open()
            || !self.terminal.cursor_visible()
            || self.synchronized_update.is_open()
        {
            return None;
        }
        self.line_view.empty_prompt_with_placeholder(row)
    }

    /// Whether `row` shows the empty prompt for a turnless submit: the known
    /// or Enter-site `PromptFrame`, or else a visible empty Codex prompt with
    /// its faint placeholder (covering shaded ruleless prompts, marker changes,
    /// and Enters pressed inside panels).
    fn shows_empty_prompt_at_submit(
        &self,
        row: &CursorRow,
        pressed_at: Option<&PromptFrame>,
    ) -> bool {
        self.line_view.shows_empty_prompt(row, pressed_at)
            || self.visible_empty_prompt_with_placeholder(row).is_some()
    }

    /// What may still end the wait of the Enter nothing acknowledged yet
    /// without the person, as the program stands `now`; `None` where only
    /// the person or a report that may never come would. A fresh brief's
    /// Enter waits for the program to show it took the brief up, which a
    /// program still starting may never do (`brief_submit`).
    pub(super) fn submit_wait_end(&self, now: Instant) -> Option<SubmitWaitEnd> {
        let note = self.submit_note.as_ref()?;
        match note.standing {
            Standing::InDialog { left_at: Some(_) } => self
                .pending_controller_input
                .settles_on(InputAcknowledgement::DialogClosed)
                .then_some(SubmitWaitEnd::DialogLeft),
            Standing::InDialog { left_at: None }
            | Standing::BeforeItsPrompt(_)
            | Standing::Rested {
                brief_at: Some(_), ..
            } => None,
            Standing::Rested { brief_at: None, .. } | Standing::BesideWork { .. } => {
                let report_due = now < note.at + REPORT_DELAY;
                if let Some(pressed_at) = self.look_for_empty_prompt() {
                    let shown = self
                        .cursor_row()
                        .is_ok_and(|row| self.shows_empty_prompt_at_submit(&row, pressed_at));
                    if shown {
                        return Some(SubmitWaitEnd::EmptyPrompt);
                    }
                    return (self.line_view.submitted_text_undrawn() && report_due)
                        .then_some(SubmitWaitEnd::Unanswered);
                }
                (self.program_worked_since_submit()
                    && self.program_state() == Some(ProgramStatusState::Working)
                    && report_due)
                    .then_some(SubmitWaitEnd::TurnReport)
            }
        }
    }

    /// Whether the program has reported itself busy since the Enter nothing
    /// acknowledged yet.
    pub(super) fn program_worked_since_submit(&self) -> bool {
        self.submit_note
            .as_ref()
            .is_some_and(|note| note.busy_reports != self.program_status.busy_reports())
    }

    /// Whether the agent rests beside the background work its provider's
    /// turn left: the provider, which orders its reports, last said that
    /// turn ended with that work running and asks nothing, and the program
    /// says it works, for that work.
    fn rests_beside_its_work(&self) -> bool {
        self.provider_reports_ordered_events()
            && self.program_state() == Some(ProgramStatusState::Working)
            && !self.has_open_provider_prompt()
            && self.agent_runtime_state.as_ref().is_some_and(|state| {
                state.lifecycle == AgentRuntimeLifecycle::Running
                    && state.background_work
                    && state.attention == AgentRuntimeAttention::None
            })
    }
}
