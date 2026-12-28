//! Keys a card on the screen offers as its choices.
//!
//! A program may draw a card above its empty prompt whose choices answer to
//! one key each, drawn as the key, a colon and the choice: Claude Code's
//! notes (`1: Learn more   2: Knew this already   0: Dismiss`) and its
//! session survey. Typed into the empty prompt, such a key answers the card
//! and never reaches the line. With no card to take it, the same key is text
//! on the line. The key alone cannot tell the Host which happened, so it
//! does not count a key a card offers, and the Host reads the line once the
//! program drew it (`line_reading`). If the line shows the key, it is the
//! draft. An empty line ends the draft only once the card shows it took the
//! key: the program drew since the key, and the card's row no longer stands
//! as it did. A program that stalled may first draw a frame from before the
//! key, with the card unchanged above an empty line. A card that never
//! changes leaves the key to the wait for typed text (`COUNTED_TEXT_GONE`).
//!
//! A row offers choices only when it shows at least two of them, so one
//! `Step 1: build` in a program's output offers nothing. While a dialog
//! holds the keys, they are the dialog's, and a card offers none of them.
use std::time::Instant;

use super::agent_runtime::ControllerDraft;
use super::line_reading::{CursorRow, RowCell};
use super::{ControllerDraftEdit, TerminalReplay};

/// The fewest choices a row shows to offer any of them.
const FEWEST_CHOICES: usize = 2;

/// The row of a card that offered the person's last key as a choice, as it
/// stood when the key came.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct OfferingCard {
    row: u16,
    cells: Vec<RowCell>,
}

/// Whether `row` offers `key` among its choices.
fn row_offers(row: &[RowCell], key: &str) -> bool {
    let choices: Vec<&str> = choice_keys(row).collect();
    choices.len() >= FEWEST_CHOICES && choices.contains(&key)
}

/// The keys `row` shows as choices. Each is one character that starts the
/// row or follows a blank, then a colon, a blank and the choice's label.
fn choice_keys(row: &[RowCell]) -> impl Iterator<Item = &str> {
    row.windows(4).enumerate().filter_map(|(column, cells)| {
        let [
            RowCell::Text { text: key, .. },
            RowCell::Text { text: colon, .. },
            RowCell::Blank,
            RowCell::Text { .. },
        ] = cells
        else {
            return None;
        };
        let starts_word = column
            .checked_sub(1)
            .is_none_or(|before| row[before] == RowCell::Blank);
        let one_character = key.chars().nth(1).is_none();
        (starts_word && one_character && key != ":" && colon == ":").then_some(key.as_str())
    })
}

impl TerminalReplay {
    /// The card that may take `edit` instead of the line: `edit` is a single
    /// key typed at an empty line while keys reach the line editor, and a
    /// row above the cursor offers that key as a choice.
    pub(super) fn card_offering(&self, edit: &ControllerDraftEdit) -> Option<OfferingCard> {
        let ControllerDraftEdit::Inserted(text) = edit else {
            return None;
        };
        if !self.unsubmitted_controller_draft.is_empty() || !self.keys_reach_line_editor() {
            return None;
        }
        let key = text.single_character()?;
        let (cursor_row, _) = self.terminal.cursor_position();
        (0..cursor_row).find_map(|row| {
            let cells = self.terminal.row_cells(row).ok()?;
            row_offers(&cells, key).then_some(OfferingCard { row, cells })
        })
    }

    /// Whether the line that `row` shows read empty proves the last key put
    /// nothing there. Where the person typed text after such a key, the line
    /// must have read empty as long as any typed text must
    /// (`LineView::counted_text_gone`), whose wait this keeps on every look.
    /// So it must after a key a card offered, unless that card shows it took
    /// the key.
    pub(super) fn line_shows_key_put_nothing(&mut self, row: &CursorRow, now: Instant) -> bool {
        let reads_empty = self
            .line_view
            .reading()
            .is_some_and(|text| text.chars() == 0);
        let holds_typed_text = matches!(
            self.unsubmitted_controller_draft,
            ControllerDraft::Uncounted {
                with_counted_text: true
            }
        );
        let took_no_text = match self.line_view.offering_card() {
            Some(card) => {
                self.line_view.drew_since_key()
                    && self
                        .terminal
                        .row_cells(card.row)
                        .is_ok_and(|cells| cells != card.cells)
            }
            None => !holds_typed_text,
        };
        let waited = self.line_view.counted_text_gone(row, now);
        reads_empty && (took_no_text || waited)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row as drawn, where `~` makes the rest of the row faint.
    fn row(drawn: &str) -> Vec<RowCell> {
        let mut faint = false;
        drawn
            .chars()
            .filter_map(|character| match character {
                '~' => {
                    faint = true;
                    None
                }
                ' ' => Some(RowCell::Blank),
                character => Some(RowCell::Text {
                    text: character.to_string(),
                    bold: false,
                    faint,
                }),
            })
            .collect()
    }

    #[test]
    fn a_row_of_choices_offers_each_of_its_keys() {
        // Claude Code 2.1.337's note, its answered note and its survey,
        // whose fixed-width choices can stand one blank apart.
        let note = row("  1: Learn more   2: Knew this already   ~4: Disable   0: Dismiss");
        for key in ["1", "2", "4", "0"] {
            assert!(row_offers(&note, key), "{key}");
        }
        let answered = row("  Dismissed.   1: That was helpful   2: Not relevant   0: Dismiss");
        assert!(row_offers(&answered, "2"));
        let survey = row("  1: Bad     2: Fine    3: Good    4: Unsure 0: Dismiss");
        assert!(row_offers(&survey, "0"));
        assert!(row_offers(&survey, "3"));
        // Letters and punctuation answer too.
        assert!(row_offers(&row("y: yes  n: no  ?: help"), "?"));
    }

    #[test]
    fn a_key_the_row_does_not_offer_is_not_offered() {
        let note = row("  1: Learn more   2: Knew this already   0: Dismiss");
        assert!(!row_offers(&note, "3"));
        assert!(!row_offers(&note, "12"));
        assert!(!row_offers(&note, ":"));
    }

    #[test]
    fn text_that_is_not_a_row_of_choices_offers_nothing() {
        for drawn in [
            // One choice alone.
            "  Couldn't publish that page · 0: OK",
            "  Step 1: build the release",
            // A word ending before the colon, no blank after it, a key of
            // two characters, a colon with nothing after it.
            "  Note: x   Ratio 2:1   12: twelve   2:   3: ",
            "",
        ] {
            let drawn = row(drawn);
            for key in ["0", "1", "2", "3", "e"] {
                assert!(!row_offers(&drawn, key), "{drawn:?} {key}");
            }
        }
    }
}
