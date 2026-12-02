//! The person's unsent line, as the Host's own screen shows it.
//!
//! The Host counts the keys it writes (`DraftText`), but some keys put text
//! on the line it cannot count: Tab or Right accepting the suggestion a line
//! editor draws after the cursor, a completion, a recalled history entry.
//! The screen still shows that text. When the line left an empty prompt, the
//! Host keeps where it started (`LineAnchor`, the cursor at that moment), and
//! reads the line back from there: the text between the anchor and the
//! cursor, on the cursor's row, with nothing of the line after the cursor.
//! Only that reading lets a person send or clear such a draft, and only what
//! it read is sent or cleared; a line it cannot read that way offers Open.
//!
//! A suggestion is drawn faint after the cursor. It is not the person's text
//! until a key accepts it, so a line that shows only a suggestion reads as
//! empty, and the faint text never counts as text after the cursor.

use super::DraftText;

/// Where the person's line starts on the screen: the cursor while the Host
/// knew the line was empty.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct LineAnchor {
    pub row: u16,
    pub column: u16,
}

/// One cell of the row the cursor stands on, as the person sees it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum RowCell {
    /// Nothing drawn, or a space.
    Blank,
    /// A character with any combining marks, and whether it is drawn faint.
    Text { text: String, faint: bool },
    /// The second column of the wide character before it.
    WideTail,
}

impl RowCell {
    fn is_blank(&self) -> bool {
        matches!(self, Self::Blank | Self::WideTail)
    }

    fn is_faint_text(&self) -> bool {
        matches!(self, Self::Text { faint: true, .. })
    }
}

/// The cursor and the cells of the row it stands on, one per column.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct CursorRow {
    pub row: u16,
    pub column: u16,
    pub cells: Vec<RowCell>,
}

impl CursorRow {
    /// The cells from the cursor to the end of the row.
    fn after_cursor(&self) -> &[RowCell] {
        self.cells
            .get(usize::from(self.column)..)
            .unwrap_or_default()
    }

    /// Whether the line editor draws a suggestion after the cursor: faint
    /// text, and nothing else but blanks after the cursor's own cell, where
    /// a program may draw its cursor over the suggestion's first character
    /// in a style of its own. Right or End accepts it.
    #[must_use]
    pub(super) fn suggestion_follows_cursor(&self) -> bool {
        let after = self.after_cursor();
        let Some((_, rest)) = after.split_first() else {
            return false;
        };
        after.iter().any(RowCell::is_faint_text)
            && rest
                .iter()
                .all(|cell| cell.is_blank() || cell.is_faint_text())
    }

    /// The person's line, read from `anchor` to the cursor, when this row
    /// shows all of it: the cursor stands on the anchor's row at or after
    /// it and short of its last column, nothing faint stands before the
    /// cursor, and after the cursor there are only blanks or a suggestion.
    /// `None` when the row cannot show that, such as a line wrapped onto
    /// another row or a cursor moved back into the text.
    #[must_use]
    pub(super) fn line_from(&self, anchor: LineAnchor) -> Option<DraftText> {
        // A cursor in the last column may stand after a character that
        // filled the row, which the row cannot say.
        if self.row != anchor.row || usize::from(self.column) + 1 >= self.cells.len() {
            return None;
        }
        let before = self
            .cells
            .get(usize::from(anchor.column)..usize::from(self.column))?;
        let after = self.after_cursor();
        if !(after.iter().all(RowCell::is_blank) || self.suggestion_follows_cursor()) {
            return None;
        }
        if before.first() == Some(&RowCell::WideTail) {
            return None;
        }
        let mut text = String::new();
        for cell in before {
            match cell {
                RowCell::Blank => text.push(' '),
                RowCell::Text {
                    text: character,
                    faint: false,
                } => text.push_str(character),
                RowCell::Text { faint: true, .. } => return None,
                RowCell::WideTail => {}
            }
        }
        Some(DraftText::from(text.as_str()))
    }
}

/// What the Host sees of the person's unsent line: where it starts, and the
/// text read there since the last key reached it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct LineView {
    anchor: Option<LineAnchor>,
    reading: Option<DraftText>,
}

impl LineView {
    /// The line left an empty prompt with the cursor at `anchor`, or where
    /// the Host cannot tell (a dialog takes the keys).
    pub(super) fn start(&mut self, anchor: Option<LineAnchor>) {
        *self = Self {
            anchor,
            reading: None,
        };
    }

    /// The line is empty again.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Forgets what was read, as when a key reached the line that the
    /// screen may not show yet. Returns whether there was a reading.
    pub(super) fn forget_reading(&mut self) -> bool {
        self.reading.take().is_some()
    }

    #[must_use]
    pub(super) fn anchor(&self) -> Option<LineAnchor> {
        self.anchor
    }

    /// Reads the line from `row`, output that arrived after the last key.
    /// Returns whether the reading changed.
    pub(super) fn read(&mut self, row: &CursorRow) -> bool {
        let reading = self.anchor.and_then(|anchor| row.line_from(anchor));
        if reading == self.reading {
            return false;
        }
        self.reading = reading;
        true
    }

    /// The text the line showed after the last key reached it, if the Host
    /// could read it.
    #[must_use]
    pub(super) fn reading(&self) -> Option<&DraftText> {
        self.reading.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row of `width` columns from `drawn`, where `~` marks faint text and
    /// `|` the cursor: `"> |~run tests"` is a prompt, the cursor, and a
    /// faint suggestion after it.
    fn row(drawn: &str, width: usize) -> CursorRow {
        let mut cells = Vec::new();
        let mut cursor = None;
        let mut faint = false;
        for character in drawn.chars() {
            match character {
                '|' => cursor = Some(cells.len()),
                '~' => faint = true,
                ' ' => cells.push(RowCell::Blank),
                '你' => {
                    cells.push(RowCell::Text {
                        text: character.to_string(),
                        faint,
                    });
                    cells.push(RowCell::WideTail);
                }
                character => cells.push(RowCell::Text {
                    text: character.to_string(),
                    faint,
                }),
            }
        }
        cells.resize(width, RowCell::Blank);
        CursorRow {
            row: 4,
            column: u16::try_from(cursor.expect("a cursor")).unwrap(),
            cells,
        }
    }

    const ANCHOR: LineAnchor = LineAnchor { row: 4, column: 2 };

    fn read(drawn: &str) -> Option<String> {
        row(drawn, 40).line_from(ANCHOR).map(|text| text.preview())
    }

    #[test]
    fn a_suggestion_alone_reads_as_an_empty_line() {
        let shown = row("> |~run the release checks", 40);
        assert!(shown.suggestion_follows_cursor());
        assert_eq!(read("> |~run the release checks"), Some(String::new()));
        // A program may draw its own cursor over the suggestion's first
        // character, not faint.
        let mut drawn = shown.clone();
        drawn.cells[2] = RowCell::Text {
            text: "r".into(),
            faint: false,
        };
        assert!(drawn.suggestion_follows_cursor());
        assert_eq!(drawn.line_from(ANCHOR).map(|text| text.chars()), Some(0));
    }

    #[test]
    fn accepted_or_typed_text_before_the_cursor_is_the_line() {
        assert_eq!(
            read("> run the release checks|"),
            Some("run the release checks".into())
        );
        assert_eq!(read("> ship |"), Some("ship ".into()));
        assert_eq!(read("> 你好|"), Some("你好".into()));
        assert!(!row("> ship|", 40).suggestion_follows_cursor());
        // Typed text with a suggestion still after it.
        assert_eq!(read("> git|~ status"), Some("git".into()));
    }

    #[test]
    fn a_line_the_row_cannot_show_whole_is_not_read() {
        // The cursor moved back into the text.
        assert_eq!(read("> shi|p"), None);
        assert_eq!(read("> sh|ip"), None);
        // Faint text before the cursor, or real text after a suggestion.
        assert_eq!(read("> ~run| tests"), None);
        let mut mixed = row("> |~run tests", 40);
        mixed.cells[12] = RowCell::Text {
            text: "x".into(),
            faint: false,
        };
        assert_eq!(mixed.line_from(ANCHOR), None);
        // Another row, or a cursor before the anchor.
        let mut wrapped = row("> run|", 40);
        wrapped.row = 5;
        assert_eq!(wrapped.line_from(ANCHOR), None);
        assert_eq!(read(">| run"), None);
        // A cursor in the last column, after a full row or on its last
        // character.
        let full = row(&format!("> {}|", "x".repeat(38)), 40);
        assert_eq!(full.column, 40);
        assert_eq!(full.line_from(ANCHOR), None);
        let last = row(&format!("> {}|", "x".repeat(37)), 40);
        assert_eq!(last.column, 39);
        assert_eq!(last.line_from(ANCHOR), None);
        // An anchor inside a wide character.
        let wide = row("你|", 40);
        assert_eq!(wide.line_from(LineAnchor { row: 4, column: 1 }), None);
    }

    #[test]
    fn the_view_keeps_only_a_reading_taken_after_the_last_key() {
        let mut view = LineView::default();
        view.start(Some(ANCHOR));
        assert_eq!(view.anchor(), Some(ANCHOR));
        assert!(view.read(&row("> run the release checks|", 40)));
        assert_eq!(
            view.reading().map(DraftText::preview).as_deref(),
            Some("run the release checks")
        );
        assert!(!view.read(&row("> run the release checks|", 40)));
        assert!(view.forget_reading());
        assert_eq!(view.reading(), None);
        assert!(!view.forget_reading());

        // A line started where the Host could not tell is never read.
        view.start(None);
        assert!(!view.read(&row("> run|", 40)));
        assert_eq!(view.reading(), None);
        view.clear();
        assert_eq!(view, LineView::default());
    }
}
