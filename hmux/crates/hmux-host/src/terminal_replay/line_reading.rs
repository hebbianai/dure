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
use super::left_message::{ExpectedPaste, PasteEditor};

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
/// the program resting throughout or the agent beside its background work,
/// before that Enter counts as one that started no turn (`turnless_submit`).
/// A program that takes up a prompt reports it within milliseconds, so this
/// is time for a program slow to read its input; the Enter may have drawn
/// nothing at all. Beside background work it is also the time the provider
/// has to report a turn the Enter began (`REPORT_DELAY`).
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
/// rows above and below it, if there are any.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct CursorRow {
    pub row: u16,
    pub column: u16,
    pub above: Option<Vec<RowCell>>,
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
    /// The rule right above a line that has no marker, as Pi draws its
    /// prompt: only between that and the rule below can such a line be told.
    rule_above: Option<RowCell>,
    /// A full-width rule directly above a marked line, if one stood there
    /// when the line began (as Codex draws its prompt above a blank row).
    /// Used by `PromptFrame` when no rule closes the row below.
    above_rule: Option<RowCell>,
    below: Option<Vec<RowCell>>,
}

impl LineAnchor {
    /// The line that starts at the cursor of `screen`, when something tells
    /// its first row from any other: a marker left of the cursor, or else a
    /// rule right above and one below.
    #[must_use]
    pub(super) fn at(screen: &CursorRow) -> Option<Self> {
        let prefix = screen.cells.get(..usize::from(screen.column))?.to_vec();
        let rule_above = if prefix.iter().all(RowCell::is_blank) {
            Some(screen.rule_above_line()?.clone())
        } else {
            None
        };
        let above_rule = if rule_above.is_none() {
            screen.above.as_deref().and_then(drawn_rule).cloned()
        } else {
            None
        };
        Some(Self {
            row: screen.row,
            column: screen.column,
            prefix,
            rule_above,
            above_rule,
            below: screen.below.clone(),
        })
    }

    /// The same start on the cursor's row of `screen`, for a line whose
    /// prompt may stand on another row now. `CursorRow::line_from` checks
    /// what surrounds it.
    fn on_row_of(&self, screen: &CursorRow) -> Self {
        Self {
            row: screen.row,
            ..self.clone()
        }
    }
}

/// What bounds a prompt across rows so a single-line prompt can be told from
/// a multi-line draft or a picker on another row.
#[derive(Clone, Debug, Eq, PartialEq)]
enum FrameBoundary {
    /// A full-width rule directly below the prompt (Claude Code, Antigravity, Pi).
    RuleBelow(RowCell),
    /// A full-width rule directly above a marked prompt, with nothing drawn on
    /// the row below it (Codex).
    RuleAboveEmptyBelow(RowCell),
}

/// How a program draws the prompt its lines are typed at, on whichever row:
/// the marker left of the line, or a rule above it where there is none, and
/// either a rule drawn across the row below it or (for a marked prompt) a
/// full-width rule above it and nothing drawn below it. A line's second row
/// would stand where the rule or blank row does, so a matching row is the
/// whole line.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct PromptFrame {
    marker: Vec<RowCell>,
    rule_above: Option<RowCell>,
    boundary: FrameBoundary,
}

impl PromptFrame {
    /// The frame around a line that started at `anchor`, if a rule bounds it.
    pub(super) fn around(anchor: &LineAnchor) -> Option<Self> {
        if let Some(rule) = anchor.below.as_deref().and_then(drawn_rule) {
            return Some(Self {
                marker: anchor.prefix.clone(),
                rule_above: anchor.rule_above.clone(),
                boundary: FrameBoundary::RuleBelow(rule.clone()),
            });
        }
        if !anchor.prefix.iter().all(RowCell::is_blank) && drawn(anchor.below.as_ref()).is_empty() {
            let rule_above = anchor.above_rule.as_ref()?.clone();
            return Some(Self {
                marker: anchor.prefix.clone(),
                rule_above: None,
                boundary: FrameBoundary::RuleAboveEmptyBelow(rule_above),
            });
        }
        None
    }

    /// Where the line starts on the cursor's row of `screen`, if this frame
    /// stands around that row. `CursorRow::line_from` checks the marker.
    fn anchor_on(&self, screen: &CursorRow) -> Option<LineAnchor> {
        match &self.boundary {
            FrameBoundary::RuleBelow(rule) => {
                let below = screen.below.as_ref()?;
                (drawn_rule(below)? == rule).then(|| LineAnchor {
                    row: screen.row,
                    column: u16::try_from(self.marker.len()).unwrap_or(u16::MAX),
                    prefix: self.marker.clone(),
                    rule_above: self.rule_above.clone(),
                    above_rule: None,
                    below: Some(below.clone()),
                })
            }
            FrameBoundary::RuleAboveEmptyBelow(rule_above) => {
                let above = screen.above.as_deref()?;
                (drawn_rule(above)? == rule_above && drawn(screen.below.as_ref()).is_empty()).then(
                    || LineAnchor {
                        row: screen.row,
                        column: u16::try_from(self.marker.len()).unwrap_or(u16::MAX),
                        prefix: self.marker.clone(),
                        rule_above: None,
                        above_rule: Some(rule_above.clone()),
                        below: screen.below.clone(),
                    },
                )
            }
        }
    }

    /// Whether this prompt is one `message_line` can read.
    fn shows_messages(&self) -> bool {
        matches!(self.boundary, FrameBoundary::RuleBelow(_))
            && !self.marker.iter().all(RowCell::is_blank)
    }

    /// What `screen` shows of a message at this prompt, whose text may take
    /// several rows: the marker stands before the first, blanks as wide before
    /// each other one, and the rule runs below the last, where the cursor
    /// stands after the text. Only a marked prompt between two rules is told
    /// from other text this way.
    fn message_line(
        &self,
        screen: &CursorRow,
        row_at: impl Fn(u16) -> Option<Vec<RowCell>>,
    ) -> Option<MessageLine> {
        let FrameBoundary::RuleBelow(rule) = &self.boundary else {
            return None;
        };
        if !self.shows_messages() || drawn_rule(screen.below.as_deref()?) != Some(rule) {
            return None;
        }
        // Text after the cursor that is not faint: a hint only where the
        // cursor stands at the start of the line.
        let hint = !(screen.after_cursor().iter().all(RowCell::is_blank)
            || screen.suggestion_follows_cursor());
        if hint && screen.cells.get(..usize::from(screen.column))? != self.marker {
            return None;
        }
        let mut row = screen.row;
        let mut cells = screen.cells.get(..usize::from(screen.column))?.to_vec();
        let mut shows_text = false;
        loop {
            let (lead, text) = cells.split_at_checked(self.marker.len())?;
            if text.iter().any(RowCell::is_faint_text) {
                return None;
            }
            shows_text |= !text.iter().all(RowCell::is_blank);
            row = row.checked_sub(1)?;
            let above = row_at(row)?;
            if lead == self.marker {
                // The rule above may carry a title, but begins as a rule.
                if above.first() != Some(rule) {
                    return None;
                }
                return Some(if shows_text {
                    let first = text.iter().find(|cell| !cell.is_blank());
                    MessageLine::Text {
                        command: matches!(first, Some(RowCell::Text { text, .. }) if text == "/"),
                    }
                } else if hint {
                    MessageLine::Hint
                } else {
                    MessageLine::Empty
                });
            }
            if !lead.iter().all(RowCell::is_blank) {
                return None;
            }
            cells = above;
        }
    }
}

/// What the program's prompt shows after a message was submitted there.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum MessageLine {
    /// Occupied, but the screen does not prove this is the submitted text.
    Different,
    Empty,
    /// The cursor at the start of the line, and text after it in a colour of
    /// its own. Claude Code draws "Press up to edit queued messages" there once
    /// it has queued a message. Text whose cursor a person moved back looks the
    /// same.
    Hint,
    /// Text that is not faint, on one row or more, with the cursor after it,
    /// and whether it begins with `/`, as a provider's command does.
    Text {
        command: bool,
    },
}

/// Whether `row`, below the prompt, says that Claude Code still reads what a
/// message pasted. It draws this for as long as that takes, with its prompt
/// empty (2.1.358).
pub(super) fn says_pasting(row: &[RowCell]) -> bool {
    let mut cells = row.iter().skip_while(|cell| cell.is_blank());
    "Pasting…"
        .chars()
        .all(|shown| matches!(cells.next(), Some(RowCell::Text { text, .. }) if text.chars().eq([shown])))
}

/// The character drawn in every column of `row`, if one is.
fn drawn_rule(row: &[RowCell]) -> Option<&RowCell> {
    let first = row.first().filter(|cell| !cell.is_blank())?;
    row.iter().all(|cell| cell == first).then_some(first)
}

/// What is drawn in `row`, up to the last of it: nothing where the screen has
/// no such row.
fn drawn(row: Option<&Vec<RowCell>>) -> &[RowCell] {
    let cells = row.map_or(&[][..], Vec::as_slice);
    let end = cells.iter().rposition(|cell| !cell.is_blank());
    &cells[..end.map_or(0, |last| last + 1)]
}

impl CursorRow {
    /// The rule right above the cursor's row, if another stands right below.
    fn rule_above_line(&self) -> Option<&RowCell> {
        drawn_rule(self.below.as_deref()?)?;
        drawn_rule(self.above.as_deref()?)
    }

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

    /// The first empty prompt after a startup panel, as Codex draws it.
    /// Without a known frame, require its marker and a space, the cursor
    /// immediately after them, a faint hint and blank rows or rules on
    /// both sides. A search field in another panel can have a hint too.
    pub(super) fn empty_prompt_with_placeholder(&self) -> Option<LineAnchor> {
        let separated =
            |row: &[RowCell]| row.iter().all(RowCell::is_blank) || drawn_rule(row).is_some();
        let [RowCell::Text { text, faint: false }, RowCell::Blank] =
            self.cells.get(..usize::from(self.column))?
        else {
            return None;
        };
        if text != "›"
            || !self.after_cursor().first()?.is_faint_text()
            || !self.suggestion_follows_cursor()
            || !separated(self.above.as_ref()?)
            || !separated(self.below.as_ref()?)
        {
            return None;
        }
        LineAnchor::at(self)
    }

    /// The person's line, read from `anchor` to the cursor, when this
    /// screen shows all of it: the cursor stands on the anchor's row, at or
    /// after it and short of its last column; the prompt marker before the
    /// anchor, or the rule above where there is none, and the row below are as
    /// they were when the line started;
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
            || (anchor.rule_above.is_some() && self.rule_above_line() != anchor.rule_above.as_ref())
            || drawn(self.below.as_ref()) != drawn(anchor.below.as_ref())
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

/// Looks at the screen, one per periodic tick, that all saw the same thing.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct SteadyLooks {
    since: Option<Instant>,
}

impl SteadyLooks {
    /// Counts one look at `now`, which saw it or not. Returns whether every
    /// look for `settle` did.
    pub(super) fn seen_for(&mut self, saw: bool, settle: Duration, now: Instant) -> bool {
        if !saw {
            self.since = None;
            return false;
        }
        let since = *self.since.get_or_insert(now);
        now.saturating_duration_since(since) >= settle
    }
}

/// What the Host sees of the person's unsent line: where it starts, when
/// the last key reached it, and the text read there once the program had
/// `LINE_SETTLE` to draw that key. The prompt the lines are typed at outlives
/// each of them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct LineView {
    /// SessionStart and a complete empty editor can precede folder trust
    /// by about 100 ms. Require a settled editor for the first brief
    /// while waiting for the launch layout to become clear.
    gemini_start: SteadyLooks,
    /// Neither startup grace counts time on a blank screen.
    pub(super) gemini_drawn: SteadyLooks,
    prompt: KnownPrompt,
    anchor: Option<LineAnchor>,
    last_key: Option<Instant>,
    reading: Option<DraftText>,
    /// The program drew something after the last key.
    drew_since_key: bool,
    /// The program drew something after the last Enter.
    drew_since_submit: bool,
    /// Text was typed or submitted since the program last drew, so a line
    /// that reads empty may be from before it. Other keys, and an Enter on
    /// an empty line, may draw nothing at all.
    text_undrawn: bool,
    /// The looks that read the line empty, from the first one after the
    /// screen showed what was typed.
    empty_looks: SteadyLooks,
    /// The card that offered the last key as a choice, which it may have
    /// answered instead of reaching the line (`choice_keys`).
    offering_card: Option<OfferingCard>,
}

/// The prompt of the running program, learned from a submitted line that
/// became a turn: only then was the line typed at the prompt, and not in a
/// picker or a menu that takes Enter too.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct KnownPrompt {
    frame: Option<PromptFrame>,
    /// Where the last submitted line started, until a turn follows it.
    submitted: Option<LineAnchor>,
}

impl LineView {
    pub(super) fn observe_gemini_start(&mut self, empty: bool, now: Instant) -> bool {
        self.gemini_start.seen_for(empty, LINE_SETTLE, now)
    }

    pub(super) fn gemini_editor_settled(&self, now: Instant) -> bool {
        self.gemini_start
            .since
            .is_some_and(|since| now.saturating_duration_since(since) >= LINE_SETTLE)
    }

    /// The line left an empty prompt at `anchor`, or where the Host cannot
    /// tell (a dialog takes the keys, or nothing marks the line's start).
    pub(super) fn start(&mut self, anchor: Option<LineAnchor>) {
        self.clear();
        self.anchor = anchor;
    }

    /// The line is empty again. Text the program has not drawn stays so: only
    /// its next draw shows what became of it.
    pub(super) fn clear(&mut self) {
        *self = Self {
            prompt: std::mem::take(&mut self.prompt),
            text_undrawn: self.text_undrawn,
            drew_since_submit: self.drew_since_submit,
            ..Self::default()
        };
    }

    /// An Enter submitted the line, which started at `start` if it left an
    /// empty prompt with that Enter. Its text is on the screen until the
    /// program draws again, unless the screen showed the line `cleared`
    /// (`shows_empty`). Returns where the line started, if the Host knows.
    pub(super) fn submitted(
        &mut self,
        start: Option<LineAnchor>,
        cleared: bool,
    ) -> Option<LineAnchor> {
        self.prompt.submitted = start.or_else(|| self.anchor.take());
        self.text_undrawn |= !cleared;
        self.drew_since_submit = false;
        self.empty_looks = SteadyLooks::default();
        self.prompt.submitted.clone()
    }

    /// The Host's own Enter submits the line an earlier Enter left there.
    /// Returns where that line started, if the Host knows.
    pub(super) fn submitted_again(&mut self) -> Option<LineAnchor> {
        self.text_undrawn = true;
        self.drew_since_submit = false;
        self.empty_looks = SteadyLooks::default();
        self.prompt.submitted.clone()
    }

    /// An Enter, or a key a dialog took as its answer, submitted no text the
    /// Host knows of. A turn that follows proves no prompt: text the Host
    /// stopped following may stand before the cursor.
    pub(super) fn submitted_nothing(&mut self) {
        self.prompt.submitted = None;
        self.drew_since_submit = false;
        self.empty_looks = SteadyLooks::default();
    }

    /// The agent exited, and what runs next in its terminal has a prompt of
    /// its own.
    pub(super) fn agent_exited(&mut self) {
        self.prompt = KnownPrompt::default();
    }

    /// Whether a turn showed the Host the program's prompt.
    #[must_use]
    pub(super) fn knows_prompt(&self) -> bool {
        self.prompt.frame.is_some()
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

    /// A key reached the line at `now`, which may have put text there
    /// (`inserts`). The screen may not show it yet, so what was read before no
    /// longer stands. Returns whether there was a reading.
    pub(super) fn key_reached_line(&mut self, now: Instant, inserts: bool) -> bool {
        self.last_key = Some(now);
        self.drew_since_key = false;
        self.text_undrawn |= inserts;
        self.empty_looks = SteadyLooks::default();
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
        self.drew_since_key = true;
        self.drew_since_submit = true;
        self.text_undrawn = false;
    }

    /// Whether the program changed its screen since the last key.
    #[must_use]
    pub(super) fn drew_since_key(&self) -> bool {
        self.drew_since_key
    }

    /// Whether the last Enter submitted text the program has drawn nothing
    /// since: the screen shows nothing yet that the Enter opened.
    #[must_use]
    pub(super) fn submitted_text_undrawn(&self) -> bool {
        self.text_undrawn && !self.drew_since_submit
    }

    /// Where the last submitted line started, if the Host knows.
    pub(super) fn submitted_start(&self) -> Option<LineAnchor> {
        self.prompt.submitted.clone()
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

    /// Whether `row` shows the line empty once all text typed so far was
    /// drawn: the text the Host still counts was cleared.
    #[must_use]
    pub(super) fn shows_empty(&self, row: &CursorRow) -> bool {
        !self.text_undrawn && self.line_on(row).is_some_and(|text| text.chars() == 0)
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

    /// Where a line starts at the program's prompt on `screen` after an Enter
    /// whose own line started at `pressed_at`: at the prompt a rule closes, or
    /// else wherever what surrounded that start stands now, which
    /// `CursorRow::line_from` checks. `None` too until the screen shows all
    /// the text typed or submitted so far, as it may still be from before it.
    #[must_use]
    pub(super) fn line_start_after_enter(
        &self,
        screen: &CursorRow,
        pressed_at: Option<&LineAnchor>,
    ) -> Option<LineAnchor> {
        if self.text_undrawn {
            return None;
        }
        let closed = pressed_at.and_then(PromptFrame::around);
        match self.prompt.frame.as_ref().or(closed.as_ref()) {
            Some(frame) => frame.anchor_on(screen),
            None => Some(pressed_at?.on_row_of(screen)),
        }
    }

    /// The person's line stands at `start`: the keys since it was last empty
    /// began in what their Enter had opened, where no line starts.
    pub(super) fn line_starts_at(&mut self, start: LineAnchor) {
        self.anchor = Some(start);
    }

    /// Looks at the line at `now` for text the Host counted there, or a key
    /// a card offered that may be on its way there. Returns whether it is
    /// gone: each look for `COUNTED_TEXT_GONE` read the line empty, counting
    /// from the first after the program drew since the last key. A program
    /// that stalled may draw a frame from before the key first, and needs the
    /// whole wait from there to draw the rest.
    pub(super) fn counted_text_gone(&mut self, row: &CursorRow, now: Instant) -> bool {
        let empty = self.drew_since_key && self.line_on(row).is_some_and(|text| text.chars() == 0);
        self.empty_looks.seen_for(empty, COUNTED_TEXT_GONE, now)
    }

    /// Looks at `row` at `now` for the program's prompt after an Enter: the
    /// known one, or else the one that Enter was `pressed_at`. Returns
    /// whether each look for `TURNLESS_SUBMIT_SETTLE` found it with nothing
    /// typed there, counting only looks at a screen that shows all the text
    /// typed or submitted so far.
    pub(super) fn back_at_empty_prompt(
        &mut self,
        row: &CursorRow,
        pressed_at: Option<&PromptFrame>,
        now: Instant,
    ) -> bool {
        let empty = self.shows_empty_prompt(row, pressed_at);
        self.empty_looks
            .seen_for(empty, TURNLESS_SUBMIT_SETTLE, now)
    }

    /// Whether `row` shows the program's prompt after an Enter with nothing
    /// typed there: the known one, or else the one that Enter was
    /// `pressed_at`, on a screen that shows all the text typed or submitted
    /// so far.
    #[must_use]
    pub(super) fn shows_empty_prompt(
        &self,
        row: &CursorRow,
        pressed_at: Option<&PromptFrame>,
    ) -> bool {
        !self.text_undrawn
            && self
                .prompt_line_on(row, pressed_at)
                .is_some_and(|text| text.chars() == 0)
    }

    /// What `screen` shows at the known prompt, or else at the one a message
    /// was `typed_at`, once it shows all the text submitted so far. `row_at`
    /// gives the cells of the rows above the cursor's.
    #[must_use]
    pub(super) fn message_line(
        &self,
        screen: &CursorRow,
        typed_at: Option<&PromptFrame>,
        row_at: impl Fn(u16) -> Option<Vec<RowCell>>,
    ) -> Option<MessageLine> {
        if self.text_undrawn {
            return None;
        }
        self.message_prompt(typed_at)?.message_line(screen, row_at)
    }

    /// Whether a message sent at the known prompt, or else at the one it was
    /// `typed_at`, can be told from other text there.
    #[must_use]
    pub(super) fn shows_messages(&self, typed_at: Option<&PromptFrame>) -> bool {
        self.message_prompt(typed_at)
            .is_some_and(PromptFrame::shows_messages)
    }

    fn message_prompt<'a>(&'a self, typed_at: Option<&'a PromptFrame>) -> Option<&'a PromptFrame> {
        self.prompt.frame.as_ref().or(typed_at)
    }

    /// The text the line showed once the program had drawn the last key, if
    /// the Host could read it.
    #[must_use]
    pub(super) fn reading(&self) -> Option<&DraftText> {
        self.reading.as_ref()
    }
}

pub(super) enum Editor {
    Empty,
    Draft {
        width: usize,
        lines: Vec<Vec<RowCell>>,
        paste_hint: bool,
    },
}

impl Editor {
    pub(super) fn line(&self, expected: Option<&ExpectedPaste>) -> MessageLine {
        let Self::Draft {
            width,
            lines,
            paste_hint,
        } = self
        else {
            return MessageLine::Empty;
        };
        let matches = match expected {
            Some(ExpectedPaste::Hermes { text, label }) => {
                // A token that lost its payload during session startup still
                // looks like a label. Only a live token has the Ctrl+P row.
                let expected = if *paste_hint { label } else { text };
                editor_rows_match(expected, *width, lines, true)
            }
            Some(ExpectedPaste::Exact(text)) => editor_rows_match(text, *width, lines, false),
            Some(ExpectedPaste::OpenClaudeLabel { breaks }) if lines.len() == 1 => {
                let row = super::approval_dialog::text_of(&lines[0]);
                let suffix = if *breaks == 0 {
                    "]".to_owned()
                } else {
                    format!(" +{breaks} lines]")
                };
                row.strip_prefix("[Pasted text #")
                    .and_then(|tail| tail.strip_suffix(&suffix))
                    .is_some_and(|id| {
                        !id.is_empty()
                            && !id.starts_with('0')
                            && id.bytes().all(|b| b.is_ascii_digit())
                    })
            }
            _ => false,
        };
        if matches {
            MessageLine::Text { command: false }
        } else {
            MessageLine::Different
        }
    }

    /// Bind the session-assigned number on the first matching frame.
    /// Later redraws and the writer's recheck require the same literal label.
    pub(super) fn matched_label(&self) -> Option<Box<str>> {
        let Self::Draft { lines, .. } = self else {
            return None;
        };
        Some(super::approval_dialog::text_of(lines.first()?).into_boxed_str())
    }
}

impl PasteEditor {
    pub(super) fn read(self, replay: &super::TerminalReplay) -> Option<Editor> {
        if replay.synchronized_update.is_open() {
            return None;
        }
        match self {
            Self::Gemini => replay.gemini_editor(),
            Self::OpenClaude => replay.openclaude_editor(),
            Self::Qwen => replay.qwen_editor(),
            Self::Hermes => replay.hermes_editor(),
            Self::Goose => replay.goose_editor(),
        }
    }
}

impl super::TerminalReplay {
    fn editor_row(&self, row: u16) -> Option<String> {
        Some(super::approval_dialog::text_of(
            &self.terminal.row_cells(row).ok()?,
        ))
    }

    // Goose 1.64.0 returns the terminal to canonical mode between
    // readline calls. Its idle report can precede the next raw prompt.
    // Never infer readiness from an echoed "> " or a transcript row.
    fn goose_editor(&self) -> Option<Editor> {
        let (row, column) = self.terminal.cursor_position();
        if !self.terminal.bracketed_paste() || !self.terminal.cursor_visible() || column != 2 {
            return None;
        }
        let cells = self.terminal.row_cells(row).ok()?;
        // Readline prints the suggestion in SGR 2. Identical text typed
        // into the line and followed by Home is a draft.
        if !cells
            .get(2..)?
            .iter()
            .all(|cell| cell.is_blank() || cell.is_faint_text())
        {
            return None;
        }
        let line = super::approval_dialog::text_of(&cells);
        let key = line
            .trim_end()
            .strip_prefix("> Enter to send · Ctrl+")?
            .strip_suffix(" newline")?;
        if !matches!(key.as_bytes(), [b'A'..=b'Z']) {
            return None;
        }
        let usage = self.editor_row(row.checked_sub(1)?)?;
        let bar = usage.strip_prefix("  ")?.split_whitespace().next()?;
        (bar.chars().count() == 20 && bar.chars().all(|c| matches!(c, '╌' | '━')))
            .then_some(Editor::Empty)
    }

    // Hermes v1.1.2 anchors the composer to the bottom of the viewport.
    // A hidden cursor at column zero belongs to its idle/busy suggestion.
    // With a draft, the hardware cursor follows the last character and
    // only the live paste's expansion hint may follow the cursor row.
    fn hermes_editor(&self) -> Option<Editor> {
        use RowCell::{Blank, Text};
        if !self.terminal.bracketed_paste() {
            return None;
        }
        let (rows, cols) = self.terminal.size();
        let (cursor, column) = self.terminal.cursor_position();
        let width = usize::from(cols).checked_sub(6)?;
        let bottom = rows.checked_sub(1)?;
        let paste_hint = cursor != bottom;
        if paste_hint
            && (cursor.checked_add(1)? != bottom
                || self.editor_row(bottom)?.trim_end() != "   Ctrl+P expand paste to read / edit")
        {
            return None;
        }
        let mut row = cursor;
        let mut lines = Vec::new();
        loop {
            let mut cells = self.terminal.row_cells(row).ok()?;
            let first =
                matches!(cells.get(..3)?, [Blank, Text{text, faint:false}, Blank] if text=="❯");
            if !first && cells[..3] != [Blank, Blank, Blank] {
                return None;
            }
            let mut body = cells.split_off(3);
            if row == cursor && self.terminal.cursor_visible() {
                let end = usize::from(column).checked_sub(3)?;
                if body.get(end..)?.iter().any(|cell| *cell != Blank) {
                    return None;
                }
                body.truncate(end);
            } else {
                while body.last() == Some(&Blank) {
                    body.pop();
                }
            }
            lines.push(body);
            row = row.checked_sub(1)?;
            if first {
                break;
            }
        }
        let status = self.editor_row(row)?;
        let ready = status.starts_with(" ─ ready │ ");
        let working = status
            .strip_prefix(" ─ ")
            .and_then(|s| s.split_once(" │ "))
            .and_then(|(activity, _)| activity.rsplit_once(" · "))
            .is_some_and(|(verb, elapsed)| {
                verb.trim_end().ends_with('…') && elapsed.starts_with(|c: char| c.is_ascii_digit())
            });
        if !ready && !working {
            return None;
        }
        if !self.terminal.cursor_visible() {
            if column != 0 || lines.len() != 1 || paste_hint {
                return None;
            }
            let hint = super::approval_dialog::text_of(&lines[0]);
            // The English launch hint is selected once, at random.
            let suggestion = matches!(
                hint.as_str(),
                "Ask me anything…"
                    | "Try \"explain this codebase\""
                    | "Try \"write a test for…\""
                    | "Try \"refactor the auth module\""
                    | "Try \"/help\" for commands"
                    | "Try \"fix the lint errors\""
                    | "Try \"how does the config loader work?\""
            );
            // In 40 columns the single-row hint drops the last word.
            let clipped = hint == "Try \"how does the config loader"
                && (hint.len().."Try \"how does the config loader work?\"".len()).contains(&width);
            return ((ready && (hint.is_empty() || suggestion || clipped))
                || (working && hint == "Ctrl+C to interrupt…"))
                .then_some(Editor::Empty);
        }
        if lines.len() == 1 && lines[0].is_empty() {
            return (ready && !paste_hint).then_some(Editor::Empty);
        }
        Some(Editor::Draft {
            width,
            lines,
            paste_hint,
        })
    }

    // OpenClaude draws a nonbreaking space after the marker, a two-cell
    // hanging indent and two unused columns on the right. Focus-out parks
    // the cursor below the shortcuts footer until the next paste.
    fn openclaude_editor(&self) -> Option<Editor> {
        use RowCell::{Blank, Text};
        if self.terminal.cursor_visible() {
            return None;
        }
        let (cursor, column) = self.terminal.cursor_position();
        let last = if column == 0 {
            let footer = self.editor_row(cursor.checked_sub(1)?)?;
            if !matches!(footer.trim(), "? for shortcuts" | "esc to interrupt") {
                return None;
            }
            cursor.checked_sub(4)?
        } else {
            cursor
        };
        let rule =
            |cells: &[RowCell]| matches!(drawn_rule(cells), Some(Text {text,..}) if text == "─");
        if !rule(&self.terminal.row_cells(last + 1).ok()?) {
            return None;
        }
        let mut lines = Vec::new();
        let mut row = last;
        let width = usize::from(self.terminal.size().1).checked_sub(4)?;
        loop {
            let mut cells = self.terminal.row_cells(row).ok()?;
            let first = matches!(cells.get(..2)?,[Text{text, faint:false}, Text{text:space,..}] if text=="❯" && space=="\u{a0}");
            if !first && cells[..2] != [Blank, Blank] {
                return None;
            }
            let mut body = cells.split_off(2);
            if body.iter().any(RowCell::is_faint_text) {
                return None;
            }
            if row == last && column != 0 {
                let end = usize::from(column).checked_sub(2)?;
                if body.get(end..)?.iter().any(|cell| *cell != Blank) {
                    return None;
                }
                body.truncate(end);
            } else {
                while body.last() == Some(&Blank) {
                    body.pop();
                }
            }
            if body.len() > width {
                return None;
            }
            lines.push(body);
            row = row.checked_sub(1)?;
            if first {
                break;
            }
        }
        if !rule(&self.terminal.row_cells(row).ok()?) {
            return None;
        }
        if lines.len() == 1 && lines[0].is_empty() {
            Some(Editor::Empty)
        } else if column == 0 {
            None
        } else {
            Some(Editor::Draft {
                width,
                lines,
                paste_hint: false,
            })
        }
    }

    pub(crate) fn at_empty_qwen_editor(&self) -> bool {
        matches!(PasteEditor::Qwen.read(self), Some(Editor::Empty))
    }

    /// The same empty editor admits the first brief and a deferred paste.
    pub(crate) fn at_empty_paste_editor(&self) -> bool {
        matches!(
            self.paste_editor().and_then(|editor| editor.read(self)),
            Some(Editor::Empty)
        )
    }

    /// Waiting for an editor is a sender restriction, never evidence of
    /// a person's unsent text or a reason to display a held prompt.
    pub(super) fn sender_editor_pending(&self) -> bool {
        if !self.needs_sender_editor() {
            return false;
        }
        // Check the same gate as the eventual Enter. A provider error
        // can only stay open across this paste at its original revision.
        let open = match self.agent_runtime_state() {
            Some(state) => self.enter_reaches_agents_line(Some(state.revision)),
            None => {
                self.launch_editor.is_some() && self.keys_reach_line_editor() && !self.start_held()
            }
        };
        !open || !self.at_empty_paste_editor()
    }

    pub(crate) fn needs_sender_editor(&self) -> bool {
        matches!(
            self.paste_editor(),
            Some(PasteEditor::Goose | PasteEditor::Hermes)
        )
    }

    // 0.24 frames the entire width. 0.33 can inset both rules two cells.
    // Either rule may contain text (conversation title or localised mode).
    fn qwen_editor(&self) -> Option<Editor> {
        use RowCell::{Blank, Text};
        const VIEWPORT_ROWS: u16 = 10;
        let marker = |row: &[RowCell]| {
            let indent = row.iter().take_while(|cell| **cell == Blank).count();
            (matches!(indent, 0 | 2)
                && matches!(row.get(indent..), Some([Text {text, faint: false}, Blank, ..])
                    if matches!(text.as_str(), ">" | "*")))
            .then_some(indent)
        };
        let (cursor, column) = self.terminal.cursor_position();
        // On focus-out Ink parks the cursor in the footer. Only consider
        // the box immediately above it, including a wrapped placeholder.
        let footer = if self.terminal.cursor_visible() {
            None
        } else {
            // The default status preset wraps at narrow widths. With
            // ui.statusLine disabled the mode or shortcuts row remains.
            Some(
                (cursor.saturating_sub(3)..=cursor)
                    .find(|&row| self.editor_row(row).as_deref().is_some_and(qwen_footer))?,
            )
        };
        let last = match footer {
            None => cursor,
            Some(row) => row.checked_sub(2)?,
        };
        let mut first = last;
        let mut rows = Vec::new();
        let indent = loop {
            let cells = self.terminal.row_cells(first).ok()?;
            let margin = marker(&cells);
            // Qwen's input viewport has at most ten rows. A wrapped
            // placeholder can leave a blank row at the right margin.
            if margin.is_none()
                && (!cells.starts_with(&[Blank, Blank])
                    || rows.len() + 1 >= usize::from(VIEWPORT_ROWS))
            {
                return None;
            }
            rows.push(cells);
            if let Some(indent) = margin {
                break indent;
            }
            first = first.checked_sub(1)?;
        };
        let rule = |row: &[RowCell]| {
            let is_line = |cell: &RowCell| matches!(cell, Text { text, .. } if text == "─");
            let end = row
                .iter()
                .rposition(|cell| !cell.is_blank())
                .map_or(0, |i| i + 1);
            end >= indent + 4
                && row[..indent].iter().all(RowCell::is_blank)
                && is_line(&row[indent])
                && is_line(&row[end - 1])
        };
        if !rule(&self.terminal.row_cells(first.checked_sub(1)?).ok()?) {
            return None;
        }
        let start = indent + 2;
        let end = usize::from(column);
        let head = rows.last()?;
        let empty = (footer.is_some() || (first == cursor && end == start))
            && qwen_hint(head.get(start..)?);
        let mut below = last.checked_add(1)?;
        // With focus the cursor is on the first row of the placeholder.
        // Without focus we already walked up from its last row.
        loop {
            let row = self.terminal.row_cells(below).ok()?;
            if rule(&row) {
                break;
            }
            if !empty
                || footer.is_some()
                || below - first >= VIEWPORT_ROWS
                || !row.get(..start)?.iter().all(RowCell::is_blank)
            {
                return None;
            }
            below = below.checked_add(1)?;
        }
        if rows.iter().take(rows.len() - 1).any(|row| {
            !row.get(..start)
                .is_some_and(|prefix| prefix.iter().all(RowCell::is_blank))
        }) {
            return None;
        }
        if empty {
            return Some(Editor::Empty);
        }
        if footer.is_some() || rows.iter().flatten().any(RowCell::is_faint_text) {
            return None;
        }
        // calculatePromptWidths in Qwen 0.24 uses 90% of the terminal
        // minus six cells. 0.33 uses the full width minus the same six.
        let columns = head.len();
        let width = if indent == 0 {
            columns * 9 / 10
        } else {
            columns
        }
        .saturating_sub(6)
        .max(2);
        // Ink prints a styled cursor space followed by U+200B. Depending
        // on the terminal the latter is absent or joined to the cursor.
        let tail = super::approval_dialog::text_of(rows.first()?.get(end..)?);
        if end <= start || !matches!(tail.trim_end_matches(' '), "" | " \u{200b}") {
            return None;
        }
        // Keep the visual rows for the same exact word-wrap check as Gemini.
        for (i, row) in rows.iter_mut().enumerate() {
            if i == 0 {
                row.truncate(end);
            } else {
                row.truncate(drawn(Some(row)).len());
            }
            if row.len() <= start {
                return None;
            }
            row.drain(..start);
        }
        Some(Editor::Draft {
            width,
            lines: rows,
            paste_hint: false,
        })
    }
}

// Without a status preset, 0.33 translates the shortcuts hint around
// '?'. Mode hints in 0.24 show Shift + Tab, or Tab alone on Windows.
fn qwen_footer(line: &str) -> bool {
    let Some(line) = line.strip_prefix("  ") else {
        return false;
    };
    // 0.33 can put the same mode hint inside the bottom rule.
    if line.starts_with(['─', '>', '*']) {
        return false;
    }
    line.starts_with("➜ ")
        || line.starts_with("⏸ ")
        || line.starts_with('?')
        || line.split_whitespace().nth(1) == Some("?")
        || line.rsplit_once(" (").is_some_and(|(_, hint)| {
            hint.split_whitespace()
                .take(3)
                .any(|key| key.eq_ignore_ascii_case("tab"))
        })
}

// Qwen's cursor covers a blank cell. Ink draws the hint faint or in a
// muted palette colour with a second padding space. A draft can end in
// Ink's cursor mark even when its first two characters are spaces.
fn qwen_hint(body: &[RowCell]) -> bool {
    let Some((RowCell::Blank, rest)) = body.split_first() else {
        return false;
    };
    let faint = rest.iter().any(RowCell::is_faint_text);
    (faint || rest.first() == Some(&RowCell::Blank))
        && rest.iter().any(|cell| !cell.is_blank())
        && rest.iter().all(|cell| match cell {
            RowCell::Text { text, faint: dim } => *dim == faint && !text.contains('\u{200b}'),
            _ => true,
        })
}

// Banner.tsx and UpdateNotification.tsx use full-width rounded boxes
// with horizontal padding only. Banner text comes from an experiment,
// so identify it by its place directly under AppHeader's version and
// account rows. The update message has a stable or nightly heading.
fn gemini_notice(rows: &[&str], first: usize, bottom: usize, width: u16, text: &str) -> bool {
    let Some(top) = first.checked_sub(1) else {
        return false;
    };
    if !rows[top].starts_with('╭')
        || !rows[top].ends_with('╮')
        || rows[top].chars().count() != usize::from(width)
        || rows[bottom].chars().count() != usize::from(width)
        || text.trim() != text
        || text.is_empty()
        || !rows[first..bottom]
            .iter()
            .all(|row| row.starts_with("│ ") && row.ends_with(" │"))
    {
        return false;
    }
    if text.starts_with("Gemini CLI update available! ")
        || text.starts_with("A new version of Gemini CLI is available! ")
    {
        return text.contains(" → ");
    }
    // AppHeader draws a four-row logo and a bottom margin. At 30
    // columns only the account row may still be visible, and /auth
    // can wrap onto the next row.
    let header = &rows[top.saturating_sub(5)..top];
    header.last() == Some(&"")
        && !rows[first].starts_with("│  ")
        && header
            .iter()
            .rev()
            .take_while(|row| {
                !row.starts_with('╰') && !row.starts_with("Tips for getting started:")
            })
            .any(|row| {
                row.starts_with("Gemini CLI v")
                    || row.starts_with("▝▜▄     Gemini CLI v")
                    || row.starts_with("Authenticated with ")
                    || row.starts_with("Signed in with Google")
            })
}

// Gemini CLI 0.74.1 draws sent messages between the very same two rules.
// With focus, only the box containing the hidden cursor is the editor.
// After CSI O, Ink leaves the cursor below the footer. Only the box
// immediately above that footer can then be the editor.
impl super::TerminalReplay {
    /// A different UI disables the Host's Enter. It says nothing about a
    /// person's input. Only a draft, a queued message or a question holds it.
    pub(super) fn editor_holds_input(&self) -> bool {
        let Some(provider) = self.paste_editor() else {
            return false;
        };
        let editor = provider.read(self);
        matches!(editor, Some(Editor::Draft { .. }))
            || provider.queued(self)
            || (provider == PasteEditor::Gemini
                && (editor.is_none() || self.provider_start != super::ProviderStart::Ready)
                && self.gemini_question())
    }

    // A transcript or tool can quote a bordered row. Require the bottom
    // border too, and join the panel rows so a narrow terminal cannot hide
    // a wrapped question. At 30x18 Ink clips the top and part of the title.
    fn gemini_question(&self) -> bool {
        let screen = self.screen_contents();
        let starting = self.provider_start != super::ProviderStart::Ready;
        if starting {
            // Screen-reader mode drops borders and can wrap inside words.
            // Only at launch can even a quoted question hold the brief.
            let compact: String = screen
                .chars()
                .filter(|c| !c.is_whitespace() && *c != '│')
                .collect();
            if [
                "Doyoutrustthefilesinthisfolder?",
                "?Getstarted",
                "Howwouldyouliketoauthenticateforthisproject?",
                "1.SigninwithGoogle",
                "2.UseGeminiAPIKey",
                "Noauthenticationmethodselected.",
                "EnterGeminiAPIKey",
                "Waitingforauthentication...",
            ]
            .iter()
            .any(|title| compact.contains(title))
            {
                return true;
            }
        }
        // A lone bordered row can be tool output. Look for the lower
        // border and read the panel above it, including clipped dialogs.
        let rows: Vec<_> = screen.lines().map(str::trim).collect();
        let mut above_editor = false;
        for (bottom, row) in rows.iter().enumerate().rev() {
            if row.starts_with('▀') {
                if !starting {
                    break;
                }
                above_editor = true;
            }
            if !row.starts_with('╰') || !row.ends_with('╯') {
                continue;
            }
            let mut first = bottom;
            let mut contents = Vec::new();
            while let Some(inner) = first
                .checked_sub(1)
                .and_then(|i| rows[i].strip_prefix('│')?.strip_suffix('│'))
            {
                contents.push(inner.trim());
                first -= 1;
            }
            // After a trust restart the tail of the old answer can
            // remain at the top of the screen above the new editor.
            if contents.is_empty() || (above_editor && first == 0) {
                continue;
            }
            contents.reverse();
            let text = contents.join(" ");
            if [
                "1. Sign in with Google",
                "Enter Gemini API Key",
                "Waiting for authentication...",
                "Do you trust the files in this folder?",
                "1. Trust folder",
                "Apply this change?",
                "1. Allow once",
            ]
            .iter()
            .any(|question| text.contains(question))
            {
                return true;
            }
            if starting && !gemini_notice(&rows, first, bottom, self.terminal.size().1, &text) {
                return true;
            }
        }
        false
    }

    pub(super) fn at_available_gemini_editor(&self) -> bool {
        matches!(self.gemini_editor(), Some(Editor::Empty)) && !self.gemini_queued()
    }

    fn gemini_footer(&self) -> Option<u16> {
        let (rows, _) = self.terminal.size();
        for row in (1..rows).rev() {
            if self
                .terminal
                .row_cells(row)
                .ok()?
                .iter()
                .all(RowCell::is_blank)
            {
                continue;
            }
            let labels = super::approval_dialog::text_of(&self.terminal.row_cells(row - 1).ok()?);
            return (labels.trim_start().starts_with("workspace (/directory)")
                && labels.contains(" sandbox ")
                && labels.trim_end().ends_with("/model"))
            .then_some(row - 1);
        }
        None
    }

    fn gemini_editor(&self) -> Option<Editor> {
        use super::approval_dialog::text_of;
        use RowCell::{Blank, Text};

        if self.terminal.cursor_visible() || self.synchronized_update.is_open() {
            return None;
        }
        let (cursor, column) = self.terminal.cursor_position();
        let away = column == 0;
        let last = if away {
            self.gemini_footer()?.checked_sub(2)?
        } else {
            cursor
        };
        let rule = |cells: &[RowCell], glyph: &str| matches!(drawn_rule(cells), Some(Text { text, .. }) if text == glyph);
        if !rule(&self.terminal.row_cells(last + 1).ok()?, "▀") {
            return None;
        }
        let mut row = last;
        let mut cells = self.terminal.row_cells(row).ok()?;
        let width = cells.len().checked_sub(6)?;
        let mut lines = Vec::new();
        loop {
            let first = matches!(cells.get(..3)?, [Blank, Text { text, faint: false }, Blank]
                if matches!(text.as_str(), ">" | "*"));
            if !first && cells[..3] != [Blank, Blank, Blank] {
                return None;
            }
            let mut body = cells.split_off(3);
            if first && row == last && (away || column == 3) {
                let hint = text_of(&body);
                if hint.trim_end_matches(' ') == "  Type your message or @path/to/file" {
                    let above = self.terminal.row_cells(row.checked_sub(1)?).ok()?;
                    return rule(&above, "▄").then_some(Editor::Empty);
                }
                // Another placeholder (e.g. Vim INSERT) is not a draft.
                if !away || hint.starts_with("  ") {
                    return None;
                }
            }
            if body.iter().any(RowCell::is_faint_text) {
                return None;
            }
            if row == last {
                let end = if away {
                    body.iter()
                        .rposition(|cell| *cell != Blank)
                        .map_or(0, |i| i + 1)
                } else {
                    usize::from(column).checked_sub(3)?
                };
                if body.get(end..)?.iter().any(|cell| *cell != Blank) {
                    return None;
                }
                // The Enter arriving with the paste can add one blank line.
                if first || end != 0 {
                    body.truncate(end);
                    lines.push(body);
                }
            } else {
                while body.last() == Some(&Blank) {
                    body.pop();
                }
                lines.push(body);
            }
            row = row.checked_sub(1)?;
            cells = self.terminal.row_cells(row).ok()?;
            if first {
                break;
            }
        }
        if !rule(&cells, "▄") {
            return None;
        }
        Some(Editor::Draft {
            width,
            lines,
            paste_hint: false,
        })
    }

    /// Gemini merges everything in this queue into one model request. The
    /// heading and message are faint above the spinner. Screen reader
    /// mode draws them flush left and names the spinner on the next row.
    pub(super) fn gemini_queued(&self) -> bool {
        use super::approval_dialog::text_of;
        const QUEUED: &str = "Queued (press ↑ to edit):";
        let (cursor, column) = self.terminal.cursor_position();
        let row = if column == 0 {
            self.gemini_footer().unwrap_or(cursor)
        } else {
            cursor
        };
        for above in (0..row.saturating_sub(1)).rev() {
            let Ok(cells) = self.terminal.row_cells(above) else {
                break;
            };
            if matches!(drawn_rule(&cells), Some(RowCell::Text { text, .. }) if text == "▀") {
                break;
            }
            let heading = text_of(&cells);
            if heading.trim() != QUEUED {
                continue;
            }
            let Ok(message) = self.terminal.row_cells(above + 1) else {
                return false;
            };
            if heading.starts_with("  ") {
                return cells.iter().any(RowCell::is_faint_text)
                    && text_of(&message).starts_with("    ")
                    && message.iter().any(RowCell::is_faint_text);
            }
            return heading.starts_with(QUEUED)
                && message.iter().any(|cell| !cell.is_blank())
                && self
                    .terminal
                    .row_cells(above + 2)
                    .is_ok_and(|status| text_of(&status).starts_with("responding "));
        }
        false
    }
}

// Keep hard newlines and interior spaces. Gemini wraps before the space
// separating words, or inside a long word at the last column that fits.
// Count the cells Gemini actually drew, including both halves of wide text.
fn editor_rows_match(
    mut text: &str,
    width: usize,
    bottom_up: &[Vec<RowCell>],
    hard_wrap: bool,
) -> bool {
    if width == 0 || text.trim().is_empty() {
        return false;
    }
    let mut rows = bottom_up.iter().rev().peekable();
    while let Some(row) = rows.next() {
        if row.len() > width {
            return false;
        }
        let Some(rest) = text.strip_prefix(&super::approval_dialog::text_of(row)) else {
            return false;
        };
        let Some(next) = rows.peek() else {
            return rest.is_empty();
        };
        text = if let Some(line) = rest.strip_prefix('\n') {
            line
        } else if hard_wrap
            && (row.len() == width
                || (row.len() + 1 == width && next.get(1) == Some(&RowCell::WideTail)))
        {
            // Hermes preserves the leading space after a full row, even
            // in the middle of a paste label (wrap-ansi, trim: false).
            rest
        } else if let Some(word) = rest.strip_prefix(' ') {
            let first_word = next
                .iter()
                .position(|cell| *cell == RowCell::Blank)
                .unwrap_or(next.len());
            if row.len() + 1 + first_word < width {
                return false;
            }
            word
        } else {
            let wide = next.get(1) == Some(&RowCell::WideTail);
            if row.contains(&RowCell::Blank) || row.len() + usize::from(wide) < width {
                return false;
            }
            rest
        };
    }
    false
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
            above: None,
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
    fn qwens_draft_cursor_space_is_not_part_of_a_hint() {
        // A terminal can drop U+200B or attach it to the cursor cell.
        // Check the projected cells directly when the mark survives.
        assert!(!qwen_hint(&cells("  mine \u{200b}", 40).0));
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
    fn a_line_without_a_marker_is_known_between_two_rules() {
        let between = |drawn: &str, above: &str, below: &str| CursorRow {
            above: Some(cells(above, 40).0),
            below: Some(cells(below, 40).0),
            ..row(drawn, 40)
        };
        let rule = "─".repeat(40);
        let anchor = LineAnchor::at(&between("|", &rule, &rule)).expect("the rules mark it");
        assert_eq!(LineAnchor::at(&between("|", &rule, "")), None);
        assert_eq!(LineAnchor::at(&between("|", "", &rule)), None);

        let read = |shown: CursorRow| shown.line_from(&anchor).map(|text| text.preview());
        assert_eq!(
            read(between("ship it|", &rule, &rule)),
            Some("ship it".into())
        );
        // The second row of a longer line, and a list's last row.
        assert_eq!(read(between("then tag v1|", "ship it", &rule)), None);
        assert_eq!(read(between("then tag v1|", "ship it", "")), None);
    }

    #[test]
    fn a_marked_prompt_below_a_rule_and_above_nothing_forms_a_frame() {
        let with_rows = |drawn: &str, above: &str, below: Option<&str>, width: usize| CursorRow {
            above: Some(cells(above, width).0),
            below: below.map(|line| cells(line, width).0),
            ..row(drawn, width)
        };
        let rule_40 = "─".repeat(40);
        let rule_60 = "─".repeat(60);

        // Codex-style prompt: full-width rule above, marker left of cursor, blank row below.
        let codex = with_rows("› |~Ask Codex to do anything", &rule_40, Some(""), 40);
        let anchor = LineAnchor::at(&codex).expect("marker anchors the line");
        let frame = PromptFrame::around(&anchor).expect("top rule + empty below forms a frame");

        // Recognizes the prompt at another width, another row, and at the bottom of the screen.
        let wider = CursorRow {
            row: 18,
            ..with_rows("› |~Ask Codex to do anything", &rule_60, Some(""), 60)
        };
        let matched = frame
            .anchor_on(&wider)
            .expect("frame matches across terminal resize");
        assert_eq!(wider.line_from(&matched).map(|text| text.chars()), Some(0));
        let at_bottom = CursorRow {
            row: 23,
            ..with_rows("› ship|", &rule_60, None, 60)
        };
        let matched_bottom = frame
            .anchor_on(&at_bottom)
            .expect("frame matches with no row below");
        assert_eq!(
            at_bottom
                .line_from(&matched_bottom)
                .map(|text| text.preview()),
            Some("ship".into())
        );

        // Rejects a multi-line draft, a picker with another row below, or a row without the rule.
        assert_eq!(
            frame.anchor_on(&with_rows(
                "› first line|",
                &rule_40,
                Some("  second line"),
                40
            )),
            None
        );
        assert_eq!(frame.anchor_on(&with_rows("› |", "", Some(""), 40)), None);
        assert_eq!(
            frame.anchor_on(&with_rows("  second line|", "› first line", Some(""), 40)),
            None
        );
        let picker_under_rule = with_rows("> 1. Default|", &rule_40, Some("  2. Opus"), 40);
        assert_eq!(frame.anchor_on(&picker_under_rule), None);
        let wrong_marker = with_rows("> |", &rule_40, Some(""), 40);
        assert_eq!(
            frame
                .anchor_on(&wrong_marker)
                .and_then(|matched| wrong_marker.line_from(&matched)),
            None
        );

        // Without a marker, a top rule alone is not a frame (Pi requires both rules).
        let unmarked = with_rows("|", &rule_40, Some(""), 40);
        assert_eq!(LineAnchor::at(&unmarked), None);
    }

    #[test]
    fn the_view_reads_only_once_the_last_key_settled() {
        let start = Instant::now();
        let mut view = LineView::default();
        view.start(Some(anchor()));
        assert!(!view.settled(start), "no key yet");
        assert!(!view.key_reached_line(start, true));
        assert!(!view.settled(start + LINE_SETTLE / 2));
        assert!(view.settled(start + LINE_SETTLE));
        assert!(view.read(&row("> run the release checks|", 40)));
        assert_eq!(
            view.reading().map(DraftText::preview).as_deref(),
            Some("run the release checks")
        );
        assert!(!view.read(&row("> run the release checks|", 40)));
        assert!(view.key_reached_line(start + LINE_SETTLE, true));
        assert_eq!(view.reading(), None);
        assert!(!view.settled(start + LINE_SETTLE));

        // A line started where the Host could not tell is never read.
        view.start(None);
        view.key_reached_line(start, true);
        assert!(!view.settled(start + LINE_SETTLE));
        assert!(!view.read(&row("> run|", 40)));
        // Clearing it forgets the line, but not that its text is undrawn.
        view.clear();
        let cleared = LineView {
            text_undrawn: true,
            ..LineView::default()
        };
        assert_eq!(view, cleared);
    }
}
