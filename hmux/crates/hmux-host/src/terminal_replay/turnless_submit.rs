//! An Enter that started no turn.
//!
//! The Host waits for a provider report after an Enter that may have
//! submitted a prompt (`SubmittedInput::Prompt`) and refuses agent prompts
//! meanwhile, so that a message cannot overtake the person's. A sender that
//! says how long it may wait keeps its prompt waiting instead, while that
//! wait ends by itself (`submit_wait_ends_by_itself`, #2705). Some Enters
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
//! began none. So did an Enter after it that the program read in a dialog it
//! still reported open, whatever the Host took that Enter for: after an
//! answer, an arrow may have recalled a prompt had the dialog closed already,
//! so the Host takes arrow and Enter for a prompt, though they answered the
//! next dialog a program shows under the same name, with nothing reported in
//! between (#2705). A prompt typed at the program's prompt since waits for
//! its own report.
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
use super::line_reading::{PromptFrame, TURNLESS_SUBMIT_SETTLE};
use super::provider_prompt::REPORT_DELAY;
use crate::local_protocol::{AgentRuntimeAttention, AgentRuntimeLifecycle, ProgramStatusState};

/// How the program stood when the earliest Enter nothing acknowledged yet
/// arrived: what tells whether that Enter started a turn.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SubmitNote {
    /// How many times the program had reported itself busy by then.
    pub(super) busy_reports: u64,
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
    /// It had reported no rest yet, and the Enter was a fresh brief's, which
    /// it may never have read (`brief_submit`).
    BeforeItsPrompt(UnreadBrief),
    /// It reported a dialog open, which the Enter answered, and since when
    /// it reports it left the dialog of the last Enter pressed into one, if
    /// it does. Whether an Enter since arrived with no dialog reported open:
    /// a prompt at the program's prompt.
    InDialog {
        left_at: Option<Instant>,
        prompt_since: bool,
    },
    /// It worked for the background work the provider's turn left, beside
    /// the prompt (`rests_beside_its_work`). The prompt it was pressed at as
    /// in `Rested`, and the sequence of the provider's last report then: one
    /// after it that says the provider's own turn works may be the Enter's.
    BesideWork {
        pressed_at: Option<PromptFrame>,
        last_report: u64,
    },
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
    /// program at rest, as the Host writes it only then.
    pub(super) fn note_program_at_submit(
        &mut self,
        submitted: SubmittedInput,
        pressed_at: Option<PromptFrame>,
        write: Option<SubmitWrite>,
        now: Instant,
    ) {
        let in_dialog = self.program_reports_blocked();
        let answers_dialog = submitted == SubmittedInput::DialogAnswer
            && in_dialog
            && self.provider_reports_ordered_events();
        if self
            .pending_controller_input
            .unacknowledged_submit()
            .is_some()
        {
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
                    standing:
                        Standing::InDialog {
                            left_at,
                            prompt_since,
                        },
                    ..
                }) => {
                    if in_dialog {
                        *left_at = None;
                    } else {
                        *prompt_since = true;
                    }
                }
                None if write == Some(SubmitWrite::BriefResubmit) => {
                    self.submit_note = Some(SubmitNote {
                        busy_reports: self.program_status.busy_reports(),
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
        let brief = write == Some(SubmitWrite::Brief);
        let standing = if self.program_rests() {
            Some(Standing::Rested {
                pressed_at,
                brief_at: brief.then_some(now),
            })
        } else if answers_dialog {
            Some(Standing::InDialog {
                left_at: None,
                prompt_since: false,
            })
        } else if brief {
            Some(Standing::BeforeItsPrompt(UnreadBrief::noted(now)))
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
        self.submit_note = standing.map(|standing| SubmitNote {
            busy_reports: self.program_status.busy_reports(),
            standing,
        });
    }

    /// The program reports it left the dialog it showed, at `now`: an
    /// answer pressed into it waits `REPORT_DELAY` from then for a turn it
    /// began.
    pub(super) fn answered_dialog_left(&mut self, now: Instant) {
        if let Some(SubmitNote {
            standing:
                Standing::InDialog {
                    left_at: left @ None,
                    ..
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
        if let Some(SubmitNote {
            standing:
                Standing::InDialog {
                    left_at: Some(left_at),
                    prompt_since,
                },
            ..
        }) = &self.submit_note
        {
            let (left_at, prompt_since) = (*left_at, *prompt_since);
            self.settle_dialog_answer(left_at, prompt_since, now);
        } else {
            self.settle_submit_at_prompt(now);
        }
    }

    /// Ends the wait of an answer whose dialog the program left at `left_at`
    /// once no turn was reported for `REPORT_DELAY`, whatever was typed
    /// since: text typed after it keeps its own hold. Every Enter pressed
    /// into the dialog began no turn then; a prompt submitted at the
    /// program's prompt since waits for its own report.
    fn settle_dialog_answer(&mut self, left_at: Instant, prompt_since: bool, now: Instant) {
        if now.saturating_duration_since(left_at) >= REPORT_DELAY {
            self.acknowledge_controller_submit(if prompt_since {
                InputAcknowledgement::DialogClosed
            } else {
                InputAcknowledgement::NoTurnStarted
            });
        }
    }

    /// Ends the wait of an Enter at the program's prompt once it is back
    /// there empty, so a frame the program is still drawing is not taken
    /// for its prompt. Only while the submit itself waits, with nothing
    /// typed since (typed text has its own look, `counted_text_gone`), and
    /// while the program has reported itself busy no more and still rests,
    /// or the agent still rests beside its background work and no report
    /// since said the provider's own turn works.
    fn settle_submit_at_prompt(&mut self, now: Instant) {
        let Some(SubmitNote {
            busy_reports,
            standing,
        }) = &self.submit_note
        else {
            return;
        };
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
            Standing::BeforeItsPrompt(_) | Standing::InDialog { .. } => return,
        };
        if !(self.pending_controller_input.is_submitted()
            && *busy_reports == self.program_status.busy_reports()
            && rests)
        {
            return;
        }
        let back_at_empty_prompt = match self.cursor_row() {
            Ok(row) => self
                .line_view
                .back_at_empty_prompt(&row, pressed_at.as_ref(), now),
            Err(_) => false,
        };
        if back_at_empty_prompt {
            self.acknowledge_controller_submit(InputAcknowledgement::NoTurnStarted);
        }
    }

    /// Whether the wait of the Enter nothing acknowledged yet ends by itself:
    /// the Host settles it as one that began no turn (`settle_turnless_submit`),
    /// or the provider reports the turn it began. Once the program worked
    /// since the Enter, that wait ends at an agent still at work, so only
    /// where the provider takes input while it works
    /// (`takes_input_while_working`) does a sender wait for it. A fresh
    /// brief's Enter and an Enter into a dialog the program still reports
    /// open wait on what only the program or the person ends.
    pub(super) fn submit_wait_ends_by_itself(&self, takes_input_while_working: bool) -> bool {
        let Some(SubmitNote {
            busy_reports,
            standing,
        }) = &self.submit_note
        else {
            return false;
        };
        let ends = match standing {
            Standing::Rested { brief_at: None, .. }
            | Standing::BesideWork { .. }
            | Standing::InDialog {
                left_at: Some(_), ..
            } => true,
            Standing::Rested {
                brief_at: Some(_), ..
            }
            | Standing::BeforeItsPrompt(_)
            | Standing::InDialog { left_at: None, .. } => false,
        };
        let worked_since = *busy_reports != self.program_status.busy_reports();
        ends && (!worked_since || takes_input_while_working)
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
