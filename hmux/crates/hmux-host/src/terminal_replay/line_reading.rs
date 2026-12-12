//! The person's unsent line, as the Host's own screen shows it.
//!
//! The Host counts the keys it writes (`DraftText`), but some keys put text
//! on the line it cannot count: Tab or Right accepting the suggestion a line
//! editor draws after the cursor, a completion, a recalled history entry.
//! The screen still shows that text. When the line left an empty prompt, the
//! Host keeps where it started and what surrounded it (`LineAnchor`). Once
//! the program had time to draw the last key, it reads the line back from
//! there: the text between the anchor and the cursor, on the anchor's row,
//! with the prompt marker before it and the row below it as they were, and
//! nothing of the line after the cursor. Only that reading lets a person
//! send or clear such a draft, and only what it read is sent or cleared; a
//! line it cannot read that way offers Open. A line that reads empty holds
//! nothing: the keys put no text there.
//!
//! That start is lost when the screen is laid out anew, as by a resize, or
//! when the line was begun in a picker drawn over the prompt. The Host then
//! finds the line by the prompt itself (`PromptFrame`): the marker before it
//! and the rule drawn below it, as they stood around a line that became a
//! turn.
//!
//! Text the Host counted can leave the line without a key it can count:
//! Ctrl+C or a second Escape clears it, or a card took the key and it was
//! never there. It is gone once the program drew since the last key and the
//! line then reads empty for `COUNTED_TEXT_GONE`.
//!
//! After an Enter the Host looks for the program's prompt again, empty: the
//! known prompt, or else the one that Enter was pressed at. A picker or a
//! panel the Enter opened stands where that prompt was until it closes.
//! The prompt showing empty for `TURNLESS_SUBMIT_SETTLE` is part of what
//! says the Enter started no turn (`turnless_submit`).
//!
//! Suggestions and placeholders are drawn faint after the cursor. They are
//! not the person's text until a key accepts them, so a line that shows only
//! faint text reads as empty, and faint text never counts as text after the
//! cursor.
use std::time::{Duration, Instant};

use super::DraftText;
use super::choice_keys::OfferingCard;

/// How long after the last key the Host waits before it reads the line: a
/// frame the program drew before the key can still arrive after it, and the
/// program draws the key itself within a few frames.
pub(super) const LINE_SETTLE: Duration = Duration::from_secs(1);

/// How long the line must have read empty before text the Host counted there
/// is gone. The Host wrote that text itself, so an empty line is first taken
/// for a program slow to draw it: releasing text a person still sees would
/// send it with the next message. Every look in between must read empty, and
/// the wait starts only once the program drew since the last key.
pub(super) const COUNTED_TEXT_GONE: Duration = Duration::from_secs(5);

/// How long the program's empty prompt must have shown after an Enter, with
/// the program resting throughout, before that Enter counts as one that
/// started no turn (`turnless_submit`). A program that takes up a prompt
/// reports it within milliseconds, so this is time for a program slow to
/// read its input; the Enter may have drawn nothing at all.
pub(super) const TURNLESS_SUBMIT_SETTLE: Duration = Duration::from_secs(3);

/// One cell of a screen row, as the person sees it.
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

/// The cursor, the cells of its row one per column, and the cells of the
/// row below it, if there is one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct CursorRow {
    pub row: u16,
    pub column: u16,
    pub cells: Vec<RowCell>,
    pub below: Option<Vec<RowCell>>,
}

/// Where the person's line starts on the screen: the cursor while the Host
/// knew the line was empty, with what stood left of it (the prompt marker)
/// and the row below. A later screen shows the same line on that row only
/// while both are unchanged. A second line pushed into the row, as an input
/// box pinned to the bottom of the screen does, starts with other cells, and
/// a line that grew downward changed the row below.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct LineAnchor {
    row: u16,
    column: u16,
    prefix: Vec<RowCell>,
    below: Option<Vec<RowCell>>,
}

impl LineAnchor {
    /// The line that starts at the cursor of `screen`, when something is
    /// drawn left of the cursor to tell its first row from any other.
    #[must_use]
    pub(super) fn at(screen: &CursorRow) -> Option<Self> {
        let prefix = screen.cells.get(..usize::from(screen.column))?.to_vec();
        prefix.iter().any(|cell| !cell.is_blank()).then(|| Self {
            row: screen.row,
            column: screen.column,
            prefix,
            below: screen.below.clone(),
        })
    }
}

/// How a program draws the prompt its lines are typed at, on whichever row:
/// the marker left of the line, and below it a rule, one character drawn
/// across the whole row. A line's second row would stand where the rule
/// does, so a row between the two is the whole line.
#[derive(Clone, Debug, Eq, PartialEq)]
struct PromptFrame {
    marker: Vec<RowCell>,
    rule: RowCell,
}

impl PromptFrame {
    /// The frame around a line that started at `anchor`, if a rule closed it.
    fn around(anchor: &LineAnchor) -> Option<Self> {
        let rule = drawn_rule(anchor.below.as_deref()?)?.clone();
        Some(Self {
            marker: anchor.prefix.clone(),
            rule,
        })
    }

    /// Where the line starts on the cursor's row of `screen`, if this frame
    /// stands around that row. `CursorRow::line_from` checks the marker.
    fn anchor_on(&self, screen: &CursorRow) -> Option<LineAnchor> {
        let below = screen.below.as_ref()?;
        (drawn_rule(below)? == &self.rule).then(|| LineAnchor {
            row: screen.row,
            column: u16::try_from(self.marker.len()).unwrap_or(u16::MAX),
            prefix: self.marker.clone(),
            below: Some(below.clone()),
        })
    }
}

/// The character drawn in every column of `row`, if one is.
fn drawn_rule(row: &[RowCell]) -> Option<&RowCell> {
    let first = row.first().filter(|cell| !cell.is_blank())?;
    row.iter().all(|cell| cell == first).then_some(first)
}

impl CursorRow {
    /// The cells from the cursor to the end of the row.
    fn after_cursor(&self) -> &[RowCell] {
        self.cells
            .get(usize::from(self.column)..)
            .unwrap_or_default()
    }

    /// Whether the line editor draws faint text after the cursor, as it
    /// draws a suggestion or a placeholder: nothing else but blanks after the
    /// cursor's own cell, where a program may draw its cursor over the first
    /// character in a style of its own. Right may accept a suggestion.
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

    /// The person's line, read from `anchor` to the cursor, when this
    /// screen shows all of it: the cursor stands on the anchor's row, at or
    /// after it and short of its last column; the prompt marker before the
    /// anchor and the row below are as they were when the line started;
    /// nothing faint stands before the cursor; and after the cursor there
    /// are only blanks or faint text. `None` when the screen cannot show
    /// that, such as a line of more than one row or a cursor moved back
    /// into the text.
    #[must_use]
    pub(super) fn line_from(&self, anchor: &LineAnchor) -> Option<DraftText> {
        // A cursor in the last column may stand after a character that
        // filled the row, which the row cannot say.
        if self.row != anchor.row
            || usize::from(self.column) + 1 >= self.cells.len()
            || self.cells.get(..usize::from(anchor.column)) != Some(anchor.prefix.as_slice())
            || self.below != anchor.below
        {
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

/// What the Host sees of the person's unsent line: where it starts, when
/// the last key reached it, and the text read there once the program had
/// `LINE_SETTLE` to draw that key. The prompt the lines are typed at outlives
/// each of them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct LineView {
    prompt: KnownPrompt,
    anchor: Option<LineAnchor>,
    last_key: Option<Instant>,
    reading: Option<DraftText>,
    /// The last key or Enter, until the program draws something after it.
    undrawn: Option<UndrawnInput>,
    /// Since when every look at the line read it empty, from the first one
    /// after the screen showed the last key or Enter.
    empty_since: Option<Instant>,
    /// The card that offered the last key as a choice, which it may have
    /// answered instead of reaching the line (`choice_keys`).
    offering_card: Option<OfferingCard>,
}

/// Input the program has drawn nothing since: the screen may still be the one
/// from before it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UndrawnInput {
    /// It may have put text on the line.
    Key,
    Enter,
}

/// The prompt of the running program, learned from a submitted line that
/// became a turn: only then was the line typed at the prompt, and not in a
/// picker or a menu that takes Enter too.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct KnownPrompt {
    frame: Option<PromptFrame>,
    /// Where the last submitted line started, until a turn follows it: the
    /// prompt that Enter was pressed at, if a rule closes it there.
    submitted: Option<LineAnchor>,
}

/// The Enters one wait is for, as the screen showed them: the prompt the
/// earliest was pressed at, if a rule closes it there, and whether every one
/// submitted an empty line, which leaves the screen as it was.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SubmittedLines {
    pressed_at: Option<PromptFrame>,
    all_empty: bool,
}

impl SubmittedLines {
    /// A later Enter joins the same wait. Its prompt stands in only when
    /// the earlier ones were pressed where nothing marked one, as an Enter
    /// in a picker is.
    pub(super) fn add(&mut self, later: Self) {
        self.pressed_at = self.pressed_at.take().or(later.pressed_at);
        self.all_empty &= later.all_empty;
    }
}

impl LineView {
    /// The line left an empty prompt at `anchor`, or where the Host cannot
    /// tell (a dialog takes the keys, or nothing marks the line's start).
    pub(super) fn start(&mut self, anchor: Option<LineAnchor>) {
        self.clear();
        self.anchor = anchor;
    }

    /// The line is empty again. Whether the program drew since the last key
    /// stays: the screen showing the line empty is no key.
    pub(super) fn clear(&mut self) {
        *self = Self {
            prompt: std::mem::take(&mut self.prompt),
            undrawn: self.undrawn,
            ..Self::default()
        };
    }

    /// An Enter submitted the line, which started at `anchor` if it left an
    /// empty prompt with that Enter. The Enter is a key the program may not
    /// have drawn yet, so the look for its prompt starts over.
    pub(super) fn submitted(&mut self, anchor: Option<LineAnchor>) {
        self.prompt.submitted = anchor.or_else(|| self.anchor.take());
        self.undrawn = Some(UndrawnInput::Enter);
        self.empty_since = None;
    }

    /// The provider reports a turn the last submitted line started.
    pub(super) fn turn_started(&mut self) {
        if let Some(frame) = self
            .prompt
            .submitted
            .take()
            .as_ref()
            .and_then(PromptFrame::around)
        {
            self.prompt.frame = Some(frame);
        }
    }

    /// A key reached the line at `now`. The screen may not show it yet, so
    /// what was read before no longer stands. Returns whether there was a
    /// reading.
    pub(super) fn key_reached_line(&mut self, now: Instant) -> bool {
        self.last_key = Some(now);
        self.undrawn = Some(UndrawnInput::Key);
        self.empty_since = None;
        self.offering_card = None;
        self.forget_reading()
    }

    /// The last key was one `card` offered as a choice.
    pub(super) fn offered_by(&mut self, card: OfferingCard) {
        self.offering_card = Some(card);
    }

    /// The card that offered the last key as a choice, if one did.
    #[must_use]
    pub(super) fn offering_card(&self) -> Option<&OfferingCard> {
        self.offering_card.as_ref()
    }

    /// The program changed its screen.
    pub(super) fn program_drew(&mut self) {
        self.undrawn = None;
    }

    /// Whether the program changed its screen since the last key or Enter.
    #[must_use]
    pub(super) fn drew_since_key(&self) -> bool {
        self.undrawn.is_none()
    }

    /// Whether the last key may have put text on the line that the program
    /// has not drawn, so a line that reads empty does not show it.
    #[must_use]
    pub(super) fn key_undrawn(&self) -> bool {
        self.undrawn == Some(UndrawnInput::Key)
    }

    /// Forgets what was read. Returns whether there was a reading.
    pub(super) fn forget_reading(&mut self) -> bool {
        self.reading.take().is_some()
    }

    #[cfg(test)]
    pub(super) fn anchor(&self) -> Option<&LineAnchor> {
        self.anchor.as_ref()
    }

    /// Whether the line may be read at `now`: the Host can tell where it
    /// starts and the program had `LINE_SETTLE` to draw the last key.
    #[must_use]
    pub(super) fn settled(&self, now: Instant) -> bool {
        (self.anchor.is_some() || self.prompt.frame.is_some())
            && self
                .last_key
                .is_some_and(|key| now.saturating_duration_since(key) >= LINE_SETTLE)
    }

    /// The line `screen` shows: from where it started, or else at the known
    /// prompt, wherever that stands now.
    fn line_on(&self, screen: &CursorRow) -> Option<DraftText> {
        let from_start = self
            .anchor
            .as_ref()
            .and_then(|anchor| screen.line_from(anchor));
        from_start.or_else(|| {
            let anchor = self.prompt.frame.as_ref()?.anchor_on(screen)?;
            screen.line_from(&anchor)
        })
    }

    /// Reads the line from `row`. Returns whether the reading changed.
    pub(super) fn read(&mut self, row: &CursorRow) -> bool {
        let reading = self.line_on(row);
        if reading == self.reading {
            return false;
        }
        self.reading = reading;
        true
    }

    /// The line the last Enter submitted, as a wait for Enters counts it
    /// (`SubmittedLines`): `empty` when it submitted nothing.
    pub(super) fn last_submitted(&self, empty: bool) -> SubmittedLines {
        SubmittedLines {
            pressed_at: self.prompt.submitted.as_ref().and_then(PromptFrame::around),
            all_empty: empty,
        }
    }

    /// The line at the known prompt, or else at the one `pressed_at` names,
    /// wherever that stands on `screen` now.
    fn prompt_line_on(
        &self,
        screen: &CursorRow,
        pressed_at: Option<&PromptFrame>,
    ) -> Option<DraftText> {
        let frame = self.prompt.frame.as_ref().or(pressed_at)?;
        screen.line_from(&frame.anchor_on(screen)?)
    }

    /// Counts one look at `line`, read at `now`. Returns whether every look
    /// for `settle` read it empty. Only looks taken once the screen shows
    /// what the last key did (`shown`) count: a program that stalled may
    /// draw a frame from before the key first, and needs the whole wait
    /// from there to draw the rest.
    fn reads_empty_for(
        &mut self,
        line: Option<DraftText>,
        shown: bool,
        settle: Duration,
        now: Instant,
    ) -> bool {
        let reads_empty = line.is_some_and(|text| text.chars() == 0);
        if !(shown && reads_empty) {
            self.empty_since = None;
            return false;
        }
        let since = *self.empty_since.get_or_insert(now);
        now.saturating_duration_since(since) >= settle
    }

    /// Looks at the line at `now` for text the Host counted there, or a key
    /// a card offered that may be on its way there. Returns whether it is
    /// gone: each look for `COUNTED_TEXT_GONE` read the line empty, counting
    /// from the first after the program drew since the last key.
    pub(super) fn counted_text_gone(&mut self, row: &CursorRow, now: Instant) -> bool {
        let line = self.line_on(row);
        self.reads_empty_for(line, self.drew_since_key(), COUNTED_TEXT_GONE, now)
    }

    /// Looks at `row` at `now` for the program's prompt after the Enters
    /// `lines` counts. Returns whether each look for
    /// `TURNLESS_SUBMIT_SETTLE` found it with nothing typed there
    /// (`prompt_line_on`), counting from the first after the program drew
    /// since the last key or Enter. A frame from before counts too when it
    /// already shows what the Enters left: an Enter on an empty line changes
    /// nothing on the screen.
    pub(super) fn back_at_empty_prompt(
        &mut self,
        row: &CursorRow,
        lines: &SubmittedLines,
        now: Instant,
    ) -> bool {
        let line = self.prompt_line_on(row, lines.pressed_at.as_ref());
        let shown = lines.all_empty || self.drew_since_key();
        self.reads_empty_for(line, shown, TURNLESS_SUBMIT_SETTLE, now)
    }

    /// The text the line showed once the program had drawn the last key, if
    /// the Host could read it.
    #[must_use]
    pub(super) fn reading(&self) -> Option<&DraftText> {
        self.reading.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row of `width` columns from `drawn`, where `~` marks faint text
    /// and `|` the cursor: `"> |~run tests"` is a prompt, the cursor, and a
    /// faint suggestion after it.
    fn cells(drawn: &str, width: usize) -> (Vec<RowCell>, Option<usize>) {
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
        (cells, cursor)
    }

    /// The cursor's row `drawn` on row 4, above a blank row.
    fn row(drawn: &str, width: usize) -> CursorRow {
        let (cells, cursor) = cells(drawn, width);
        CursorRow {
            row: 4,
            column: u16::try_from(cursor.expect("a cursor")).unwrap(),
            cells,
            below: Some(vec![RowCell::Blank; width]),
        }
    }

    /// The line that started after `> ` on an empty row 4.
    fn anchor() -> LineAnchor {
        LineAnchor::at(&row("> |", 40)).expect("a prompt marks the start")
    }

    fn read(drawn: &str) -> Option<String> {
        row(drawn, 40)
            .line_from(&anchor())
            .map(|text| text.preview())
    }

    #[test]
    fn faint_text_alone_reads_as_an_empty_line() {
        let shown = row("> |~run the release checks", 40);
        assert!(shown.suggestion_follows_cursor());
        assert_eq!(read("> |~run the release checks"), Some(String::new()));
        assert_eq!(read("> |~Try \"fix the flaky test\""), Some(String::new()));
        // A program may draw its own cursor over the first faint character,
        // not faint.
        let mut drawn = shown.clone();
        drawn.cells[2] = RowCell::Text {
            text: "r".into(),
            faint: false,
        };
        assert!(drawn.suggestion_follows_cursor());
        assert_eq!(drawn.line_from(&anchor()).map(|text| text.chars()), Some(0));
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
        // Faint text before the cursor, or real text after faint text.
        assert_eq!(read("> ~run| tests"), None);
        let mut mixed = row("> |~run tests", 40);
        mixed.cells[12] = RowCell::Text {
            text: "x".into(),
            faint: false,
        };
        assert_eq!(mixed.line_from(&anchor()), None);
        // Another row, or a cursor before the anchor.
        let mut moved = row("> run|", 40);
        moved.row = 5;
        assert_eq!(moved.line_from(&anchor()), None);
        assert_eq!(read(">| run"), None);
        // A cursor in the last column, after a full row or on its last
        // character.
        let full = row(&format!("> {}|", "x".repeat(38)), 40);
        assert_eq!(full.column, 40);
        assert_eq!(full.line_from(&anchor()), None);
        let last = row(&format!("> {}|", "x".repeat(37)), 40);
        assert_eq!(last.column, 39);
        assert_eq!(last.line_from(&anchor()), None);
    }

    #[test]
    fn a_line_of_more_than_one_row_is_not_read() {
        // An input box pinned to the bottom grows upward: the second line
        // takes the first line's row, behind an indent instead of the
        // prompt marker.
        assert_eq!(read("  then tag v1|"), None);
        // A line that grows downward changes the row below its start.
        let mut first_of_two = row("> run the release checks|", 40);
        first_of_two.below = Some(cells("  then tag v1", 40).0);
        assert_eq!(first_of_two.line_from(&anchor()), None);
    }

    #[test]
    fn a_start_nothing_marks_is_never_anchored() {
        assert_eq!(LineAnchor::at(&row("|", 40)), None);
        assert_eq!(LineAnchor::at(&row("   |", 40)), None);
        // Nor one inside a wide character.
        let wide = LineAnchor::at(&row("你|", 40)).unwrap();
        let mut inside = row("你|", 40);
        inside.column = 1;
        let inside = LineAnchor::at(&inside).unwrap();
        assert_eq!(row("你x|", 40).line_from(&inside), None);
        assert_eq!(
            row("你x|", 40).line_from(&wide).map(|text| text.preview()),
            Some("x".into())
        );
    }

    #[test]
    fn the_view_reads_only_once_the_last_key_settled() {
        let start = Instant::now();
        let mut view = LineView::default();
        view.start(Some(anchor()));
        assert!(!view.settled(start), "no key yet");
        assert!(!view.key_reached_line(start));
        assert!(!view.settled(start + LINE_SETTLE / 2));
        assert!(view.settled(start + LINE_SETTLE));
        assert!(view.read(&row("> run the release checks|", 40)));
        assert_eq!(
            view.reading().map(DraftText::preview).as_deref(),
            Some("run the release checks")
        );
        assert!(!view.read(&row("> run the release checks|", 40)));
        assert!(view.key_reached_line(start + LINE_SETTLE));
        assert_eq!(view.reading(), None);
        assert!(!view.settled(start + LINE_SETTLE));

        // A line started where the Host could not tell is never read.
        view.start(None);
        view.key_reached_line(start);
        assert!(!view.settled(start + LINE_SETTLE));
        assert!(!view.read(&row("> run|", 40)));
        // Clearing it forgets the line, but not that its last key is undrawn.
        view.clear();
        assert!(view.key_undrawn());
        view.program_drew();
        assert_eq!(view, LineView::default());
    }
}
