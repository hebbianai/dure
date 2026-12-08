//! Keys a card on the screen offers as its choices.
//!
//! A program may draw a card above its empty prompt whose choices answer to
//! one key each, drawn as the key, a colon and the choice: Claude Code's
//! notes (`1: Learn more   2: Knew this already   0: Dismiss`) and its
//! session survey. Typed into the empty prompt, such a key answers the card
//! and never reaches the line. With no card to take it, the same key is text
//! on the line. The key alone cannot tell the Host which happened, so it
//! does not count a key a card offers. Once the program has drawn the key,
//! the Host reads the line (`line_reading`). If the line reads empty, the
//! key put nothing there and nothing is held. If the line shows the key, it
//! is the draft.
//!
//! A row offers choices only when it shows at least two of them, so one
//! `Step 1: build` in a program's output offers nothing.
use super::line_reading::RowCell;
use super::{ControllerDraftEdit, TerminalReplay};

/// The fewest choices a row shows to offer any of them.
const FEWEST_CHOICES: usize = 2;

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
    /// `edit` as the Host can count it. A single key typed at an empty line
    /// that a card above the cursor offers as a choice may answer the card
    /// instead of reaching the line, so it is a key the Host cannot count:
    /// the line read once the program drew it says what it did.
    pub(super) fn countable_edit(&self, edit: ControllerDraftEdit) -> ControllerDraftEdit {
        match &edit {
            ControllerDraftEdit::Inserted(text)
                if self.unsubmitted_controller_draft.is_empty()
                    && text
                        .single_character()
                        .is_some_and(|key| self.card_offers(key)) =>
            {
                ControllerDraftEdit::InsertedUncounted
            }
            _ => edit,
        }
    }

    /// Whether a row above the cursor offers `key` as a choice.
    fn card_offers(&self, key: &str) -> bool {
        let (cursor_row, _) = self.terminal.cursor_position();
        (0..cursor_row).any(|row| {
            self.terminal
                .row_cells(row)
                .is_ok_and(|cells| row_offers(&cells, key))
        })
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
