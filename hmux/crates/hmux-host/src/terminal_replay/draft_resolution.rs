//! The person's decision about the unsent text that holds their agent's
//! prompts: send it with one Enter, or clear it with one Backspace per
//! character of it.
//!
//! Both are person input. The Host shows the draft beside the held prompts
//! (`held_prompts.draft`): the text it counted, or, where keys it cannot
//! count put text on the line, the text its own screen shows there once the
//! program drew the last key (`line_reading`). It writes a decision only while that
//! exact draft stands and no dialog, question or approval holds the keys,
//! so a decision made on a stale view can neither submit nor erase other
//! text. The written keys then fold like a person's own: an Enter submits
//! the line and a Backspace erases one counted character, so the prompts
//! the draft held are released by the same rules as when a person sends or
//! erases the text in the terminal.
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use super::agent_runtime::{ControllerDraft, ControllerDraftEdit, ProgramStatusRead, SubmitWrite};
use super::line_reading::{CursorRow, LineAnchor};
use super::{DraftText, TerminalReplay, TerminalReplayError};
use crate::local_protocol::{
    AgentRuntimeLifecycle, AgentRuntimeStateProjection, HeldDraftProjection,
};

/// The longest draft a decision may resolve. Clear writes one Backspace per
/// character; past this the person's paste is better erased by them in the
/// terminal than by a Host-generated write that size, so Dure offers Open.
pub const MAX_RESOLVABLE_DRAFT_CHARS: usize = 4096;

static NEXT_DRAFT_REVISION: AtomicU64 = AtomicU64::new(1);

/// A draft revision no other draft in this Host process has had, so a
/// decision made about one terminal's draft can never match another's, nor
/// a later replay's of the same terminal. Other Host processes have another
/// terminal epoch, which every structured input record names and the Host
/// checks before admission.
pub(super) fn next_draft_revision() -> u64 {
    NEXT_DRAFT_REVISION.fetch_add(1, Ordering::Relaxed)
}

impl TerminalReplay {
    /// The draft a person may decide about, if any. Its text is what the
    /// Host counted, while no key it does not follow reached the line since
    /// its last counted edit; or, when keys it cannot count put text there,
    /// what its screen shows of the line once the program drew the last
    /// key. It shows
    /// something to recognize, Send would submit it (it does not end in a
    /// backslash, which some line editors take as a newline), and Clear
    /// stays a bounded write. What their Enter may have opened would take
    /// those keys itself. Otherwise Dure offers only Open: the person
    /// sends or clears it in the terminal.
    fn resolvable_draft(&self) -> Option<&DraftText> {
        if self.person_enter_holds_keys() {
            return None;
        }
        let text = match &self.unsubmitted_controller_draft {
            ControllerDraft::Counted(text) if !self.draft_unfollowed_key => text,
            ControllerDraft::Uncounted { .. } => self.line_view.reading()?,
            ControllerDraft::Empty | ControllerDraft::Counted(_) => return None,
        };
        Some(text).filter(|text| {
            text.has_visible_text()
                && !text.may_end_in_backslash()
                && text.chars() <= MAX_RESOLVABLE_DRAFT_CHARS
        })
    }

    /// The draft that holds prompts, for a person to decide about: present
    /// only while it is resolvable, and never a projection that would not
    /// validate on the wire.
    pub(super) fn held_draft(&self) -> Option<HeldDraftProjection> {
        self.resolvable_draft()
            .map(|text| HeldDraftProjection {
                revision: self.draft_revision,
                preview: text.preview(),
            })
            .filter(HeldDraftProjection::is_valid)
    }

    /// Records a key the Host does not follow reaching the line: Escape,
    /// Ctrl+C or another key that inserts nothing. A counted draft stops
    /// being resolvable until the person edits it again, and its revision
    /// moves so a decision made before the key is refused.
    pub(super) fn record_unfollowed_draft_key(&mut self) {
        if !self.draft_unfollowed_key && self.unsubmitted_controller_draft.counted().is_some() {
            self.draft_revision = next_draft_revision();
        }
        self.draft_unfollowed_key = true;
        self.key_reached_line(false);
    }

    /// A key reached the person's line: what the screen showed of it before
    /// may not include the key yet, so it no longer stands for the draft
    /// until the line is read again (`read_person_line`).
    pub(super) fn key_reached_line(&mut self, inserts: bool) {
        if self.line_view.key_reached_line(Instant::now(), inserts) {
            self.draft_revision = next_draft_revision();
        }
    }

    /// An Enter reached the line, before the submit empties the draft. Returns
    /// where that line started, if the Host knows.
    ///
    /// A line that left an empty prompt with its Enter, whether that write
    /// carried its text or there was none, starts where the cursor stands. The
    /// Host's own Enter submits the line an earlier one did.
    pub(super) fn enter_reached_line(&mut self, write: SubmitWrite) -> Option<LineAnchor> {
        if write == SubmitWrite::Resubmit {
            return self.line_view.submitted_again();
        }
        let left_empty_prompt = self.unsubmitted_controller_draft.is_empty();
        let start = left_empty_prompt.then(|| self.line_anchor_now()).flatten();
        let ordinary = write == SubmitWrite::OrdinaryEnter;
        if left_empty_prompt && ordinary {
            self.line_view.submitted_nothing();
            return start;
        }
        let cleared = ordinary
            && self
                .cursor_row()
                .is_ok_and(|row| self.line_view.shows_empty(&row));
        self.line_view.submitted(start, cleared)
    }

    /// Whether keys written now reach the line editor: no dialog, question
    /// or approval takes them instead.
    pub(super) fn keys_reach_line_editor(&self) -> bool {
        !self.terminal_dialog_open() && !self.has_open_provider_prompt()
    }

    /// The cursor, its row and the row below it, as the screen shows them.
    pub(super) fn cursor_row(&self) -> Result<CursorRow, TerminalReplayError> {
        let (row, column) = self.terminal.cursor_position();
        let (rows, _) = self.terminal.size();
        let cells_of = |row: Option<u16>| row.map(|row| self.terminal.row_cells(row)).transpose();
        Ok(CursorRow {
            row,
            column,
            above: cells_of(row.checked_sub(1))?,
            cells: self.terminal.row_cells(row)?,
            below: cells_of(row.checked_add(1).filter(|below| *below < rows))?,
        })
    }

    /// Where the line starts if the person's next key leaves an empty
    /// prompt: the cursor, while keys reach the line editor and the screen
    /// marks the start. After a message left there (`left_message`) it does
    /// not. Until the program draws what the last Enter did, the cursor may
    /// stand after the text that one submitted, and the next line starts where
    /// that one did.
    pub(super) fn line_anchor_now(&self) -> Option<LineAnchor> {
        if !self.keys_reach_line_editor() || self.message_left_on_line() {
            return None;
        }
        if self.line_view.submitted_text_undrawn() {
            return self.line_view.submitted_start();
        }
        LineAnchor::at(&self.cursor_row().ok()?)
    }

    /// Reads the person's line from the screen at `now`, while keys the Host
    /// cannot count stand there and the program had `LINE_SETTLE` to draw
    /// the last of them. A line that reads empty holds nothing: the keys put
    /// no text there, such as Right over a placeholder, so the draft ends
    /// and the prompts it held are released. After a key a card offered,
    /// the card must show it took the key (`choice_keys`). Returns whether
    /// the draft a person may decide about, or whether there is one,
    /// changed.
    pub(super) fn read_person_line(&mut self, now: Instant) -> bool {
        if !matches!(
            self.unsubmitted_controller_draft,
            ControllerDraft::Uncounted { .. }
        ) || !self.line_view.settled(now)
        {
            return false;
        }
        // A row the core cannot project reads as no line at all.
        let row = self.cursor_row();
        let changed = match &row {
            Ok(row) => self.line_view.read(row),
            Err(_) => self.line_view.forget_reading(),
        };
        if row.is_ok_and(|row| self.line_shows_key_put_nothing(&row, now)) {
            self.end_draft_the_screen_shows_gone();
            return true;
        }
        if changed {
            self.draft_revision = next_draft_revision();
        }
        changed
    }

    /// Ends a draft the Host counted once the screen shows its text gone
    /// (`LineView::counted_text_gone`), looking once per periodic tick, so a
    /// frame the program is still drawing is not taken for its line. Only
    /// beside a running agent, whose prompt shows what is typed there: a
    /// password prompt reads empty with the text on it.
    pub(super) fn end_counted_draft_gone_from_line(&mut self, now: Instant) {
        if self.unsubmitted_controller_draft.counted().is_none()
            || !self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|state| state.lifecycle == AgentRuntimeLifecycle::Running)
        {
            return;
        }
        if self
            .cursor_row()
            .is_ok_and(|row| self.line_view.counted_text_gone(&row, now))
        {
            self.end_draft_the_screen_shows_gone();
        }
    }

    /// The line is empty, so the draft ends. The next publication releases the
    /// prompts it held (`release_unheld_prompts`).
    fn end_draft_the_screen_shows_gone(&mut self) {
        self.change_controller_draft(ControllerDraft::Empty);
    }

    /// Right reached the line. Where the line editor draws faint text after
    /// the cursor, the key may accept it as a suggestion: text the Host
    /// cannot count until the line is read (`read_person_line`), which also
    /// finds a placeholder the key left alone. Elsewhere it inserts nothing
    /// (`record_controller_non_inserting_key`).
    pub fn record_controller_suggestion_key(
        &mut self,
        read: ProgramStatusRead,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let may_accept = self.keys_reach_line_editor()
            && self
                .cursor_row()
                .is_ok_and(|row| row.suggestion_follows_cursor());
        if may_accept {
            return self.record_controller_draft_edit(ControllerDraftEdit::InsertedUncounted, read);
        }
        self.record_controller_non_inserting_key()
    }

    /// A controller key that cannot insert text reached the PTY, such as
    /// Ctrl+C, Delete or a function key. Returns the projection to publish
    /// when that took a held draft's preview away.
    pub fn record_controller_non_inserting_key(
        &mut self,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        if !self.startup_dialog_open() {
            self.record_controller_write();
        }
        self.record_unfollowed_draft_key();
        // Ctrl+C or the Host's own answer may have closed a dialog.
        let now = Instant::now();
        self.program_status.dialog_may_be_answered();
        self.past_start_question = true;
        self.republish_presentation(now)
    }

    /// Whether a decision about the draft `expected_revision` names may be
    /// written now: it is still that exact, resolvable draft, and no dialog,
    /// question, approval or menu would take its keys instead of the line
    /// editor.
    /// The caller checks under the serialized PTY writer, so nothing can
    /// interleave before the first byte.
    #[must_use]
    pub(super) fn draft_resolution_admitted(&self, expected_revision: u64) -> bool {
        self.resolvable_draft().is_some()
            && self.draft_revision == expected_revision
            && self.keys_reach_line_editor()
            && !self.menu_open()
    }

    /// Admits a decision as `draft_resolution_admitted` does. Its keys then
    /// act on the text the person saw, so a draft read from the screen is
    /// counted as that text from here: Clear's Backspaces erase it to an
    /// empty line, which releases what it held, as for a counted draft.
    pub fn admit_draft_resolution(&mut self, expected_revision: u64) -> bool {
        if !self.draft_resolution_admitted(expected_revision) {
            return false;
        }
        if let (ControllerDraft::Uncounted { .. }, Some(text)) =
            (&self.unsubmitted_controller_draft, self.line_view.reading())
        {
            // The same text under the same revision: only who counts it
            // changes, and the reading came after any key it did not follow.
            self.unsubmitted_controller_draft = ControllerDraft::Counted(text.clone());
            self.draft_unfollowed_key = false;
        }
        true
    }

    /// The keys a decision writes, each encoded from the terminal's current
    /// keyboard mode as a person's key would be: one Enter, or one Backspace
    /// per counted character. Nothing while the draft is not resolvable;
    /// admission then refuses before a byte is written.
    pub(super) fn encode_draft_resolution(
        &mut self,
        intent: &terminal_state_protocol::DraftResolutionInputIntent,
    ) -> Result<Vec<u8>, TerminalReplayError> {
        use terminal_state_protocol::DraftResolution;

        let resolution = DraftResolution::try_from(intent.resolution)
            .map_err(|_| TerminalReplayError::InvalidStructuredInput)?;
        let Some(counted) = self.resolvable_draft().map(DraftText::chars) else {
            return Ok(Vec::new());
        };
        let (key, times) = match resolution {
            DraftResolution::Submit => ("Enter", 1),
            DraftResolution::Clear => ("Backspace", counted),
            DraftResolution::Unspecified => {
                return Err(TerminalReplayError::InvalidStructuredInput);
            }
        };
        let encoded = self
            .terminal
            .encode_input(&terminal_state_protocol::InputIntent {
                intent: Some(terminal_state_protocol::input_intent::Intent::Key(
                    terminal_state_protocol::KeyInputIntent {
                        key: key.to_string(),
                        code: key.to_string(),
                        modifiers: 0,
                        repeat: false,
                    },
                )),
            })?;
        Ok(encoded.repeat(times))
    }
}
