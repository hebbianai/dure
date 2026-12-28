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
use super::left_message::{ExpectedPaste, HermesLabel, PasteEditor, SenderEditor};
use terminal_core_ghostty::{ProjectedColor, ProjectedStyle};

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
    /// A character with any combining marks, and whether it is drawn bold or faint.
    Text {
        text: String,
        bold: bool,
        faint: bool,
    },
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
pub(super) fn drawn_rule(row: &[RowCell]) -> Option<&RowCell> {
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

    /// A menu can have a cursor too. Check the frame around the insertion
    /// point without depending on the language of the placeholder.
    pub(super) fn at_launch_prompt(&self, agent: super::AgentProvider) -> bool {
        use super::AgentProvider::*;

        match agent {
            // Its briefs wait for its report or its settled editor instead
            // (`follow_startup_editor`).
            Gemini => false,
            // Pi has no marker and allows up to three columns of padding.
            Pi => {
                self.column <= 3
                    && self.cells.iter().all(RowCell::is_blank)
                    && self.rule_above_line().is_some()
            }
            Codex => self.empty_prompt_with_placeholder().is_some(),
            Claude => {
                self.column == 2
                    && matches!(self.cells.first(), Some(RowCell::Text { text, .. }) if text == "❯")
                    && self.rule_above_line().is_some()
            }
            Opencode => {
                // OpenCode's input has a left border and two columns of padding.
                let Some(edge) = usize::from(self.column).checked_sub(3) else {
                    return false;
                };
                [self.above.as_ref(), Some(&self.cells), self.below.as_ref()].into_iter().all(|row| {
                    matches!(row.and_then(|r| r.get(edge..)),
                        Some([RowCell::Text { text, .. }, RowCell::Blank, RowCell::Blank, ..]) if text == "┃")
                })
            }
            _ => false,
        }
    }

    /// An empty Codex prompt, recognizable even without a known `PromptFrame`
    /// or surrounding horizontal rules: its bold marker (`›`, or `»` for Ultra)
    /// and a space, the cursor immediately after them, a faint placeholder
    /// starting at the cursor, and blank rows or full-width rules directly
    /// above and below. Codex's text-input panels (`CustomPromptView` for
    /// `/rename` and `/review` custom instructions) draw a non-bold `›`, and
    /// search fields inside pickers have list rows below them instead.
    pub(super) fn empty_prompt_with_placeholder(&self) -> Option<LineAnchor> {
        let separated =
            |row: &[RowCell]| row.iter().all(RowCell::is_blank) || drawn_rule(row).is_some();
        let [
            RowCell::Text {
                text,
                bold: true,
                faint: false,
            },
            RowCell::Blank,
        ] = self.cells.get(..usize::from(self.column))?
        else {
            return None;
        };
        if !matches!(text.as_str(), "›" | "»")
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
                    ..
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
    pub(super) startup: super::startup_editors::Startup,
    /// SessionStart and a complete empty editor can precede folder trust
    /// by about 100 ms. Require a settled editor for the first brief
    /// while waiting for the launch layout to become clear.
    gemini_start: SteadyLooks,
    /// Time with a nonblank, unrecognized layout, excluding the spinner.
    pub(super) gemini_drawn: SteadyLooks,
    /// A finished redraw can take the editor away between Ready and the
    /// first write. Keep the current frame's decision for the writer.
    pub(super) gemini_brief_pending: bool,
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
            startup: std::mem::take(&mut self.startup),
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
        self.startup = Default::default();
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

    /// Counts one look at `now` for whether the program's prompt showed empty
    /// after an Enter. Returns whether every look for `TURNLESS_SUBMIT_SETTLE`
    /// found it empty.
    pub(super) fn note_empty_prompt_look(&mut self, empty: bool, now: Instant) -> bool {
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

    /// An empty Codex prompt with its faint placeholder on `row`, once the
    /// screen shows all text typed or submitted so far.
    #[must_use]
    pub(super) fn empty_prompt_with_placeholder(&self, row: &CursorRow) -> Option<LineAnchor> {
        (!self.text_undrawn)
            .then(|| row.empty_prompt_with_placeholder())
            .flatten()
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
    // Continuation rows reach the very top. They can confirm an owned
    // paste but can never admit a new write or bind a paste label.
    Scrolled {
        width: usize,
        lines: Vec<Vec<RowCell>>,
        cursor: usize,
    },
    Draft {
        width: usize,
        lines: Vec<Vec<RowCell>>,
        layout: DraftLayout,
    },
}

pub(super) enum DraftLayout {
    Complete,
    FullViewport,
    // At the right edge OpenTUI can wrap one cell beyond the pane.
    ClineAtEdge,
    Hermes(HermesLayout),
}

impl Editor {
    pub(super) fn line(
        &self,
        expected: Option<&ExpectedPaste>,
        allow_partial: bool,
    ) -> MessageLine {
        let matches = match (self, expected) {
            (Self::Empty, _) => return MessageLine::Empty,
            (
                Self::Scrolled {
                    width,
                    lines,
                    cursor,
                },
                Some(
                    ExpectedPaste::Hermes { text, .. }
                    | ExpectedPaste::Exact(text)
                    | ExpectedPaste::CliText {
                        text,
                        close_picker: false,
                    },
                ),
            ) => {
                allow_partial
                    && lines.first().is_some_and(|row| row.len() == *cursor)
                    && scrolled_rows_match(text, *width, lines)
            }
            (
                Self::Draft {
                    width,
                    lines,
                    layout: DraftLayout::Hermes(layout),
                },
                Some(ExpectedPaste::Hermes { text, label }),
            ) => {
                if layout.paste_hint {
                    layout.label_matches(label, *width, lines)
                } else {
                    layout.rows_match(text, *width, lines)
                        || (allow_partial
                            && layout.clamped
                            && hermes_clamped_rows_match(text, *width, lines, layout.cursor))
                }
            }
            (
                Self::Draft {
                    width,
                    lines,
                    layout,
                },
                Some(ExpectedPaste::Exact(text)),
            ) => {
                editor_rows_match(text, *width, lines)
                    || (allow_partial
                        && matches!(layout, DraftLayout::FullViewport)
                        && scrolled_rows_match(text, *width, lines))
            }
            (
                Self::Draft {
                    width,
                    lines,
                    layout,
                },
                Some(ExpectedPaste::CliText { text, close_picker }),
            ) => {
                super::cli_editors::matches_text(lines, text, *close_picker)
                    || (allow_partial
                        && !close_picker
                        && matches!(layout, DraftLayout::FullViewport | DraftLayout::ClineAtEdge)
                        && (scrolled_rows_match(text, *width, lines)
                            || (matches!(layout, DraftLayout::ClineAtEdge)
                                && super::cli_editors::cline_edge_matches(text, *width, lines))))
            }
            (Self::Draft { lines, .. }, Some(ExpectedPaste::OpenClaudeLabel { breaks }))
                if lines.len() == 1 =>
            {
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
            Self::Cli(editor) => editor.read(replay),
            Self::Startup(_) => replay.line_view.startup.started.then_some(Editor::Empty),
        }
    }
}

impl super::TerminalReplay {
    pub(super) fn editor_row(&self, row: u16) -> Option<String> {
        Some(super::approval_dialog::text_of(
            &self.terminal.row_cells(row).ok()?,
        ))
    }

    // Both programs enable bracketed paste at their input line. Goose
    // turns it off between answers. Only its empty readline has a dim
    // suggestion at column two. A bare "> " may be a question. Hermes
    // hides the composer for blocking dialogs and replaces it with the
    // picker. Its own prefix, gap, cursor and hint must agree. A person's
    // ordinary text (even after Home or focus-out) is never a suggestion.
    // Reported dialogs and questions independently veto both writes.
    fn goose_editor(&self) -> Option<Editor> {
        let (row, column) = self.terminal.cursor_position();
        if !self.terminal.bracketed_paste() || !self.terminal.cursor_visible() || column != 2 {
            return None;
        }
        let cells = self.terminal.row_cells(row).ok()?;
        let [
            RowCell::Text {
                text, faint: false, ..
            },
            RowCell::Blank,
            hint @ ..,
        ] = cells.as_slice()
        else {
            return None;
        };
        (text == ">"
            && hint.iter().any(RowCell::is_faint_text)
            && hint
                .iter()
                .all(|cell| cell.is_blank() || cell.is_faint_text()))
        .then_some(Editor::Empty)
    }

    fn hermes_editor(&self) -> Option<Editor> {
        if !self.terminal.bracketed_paste() {
            return None;
        }
        let (rows, cols) = self.terminal.size();
        let (cursor, column) = self.terminal.cursor_position();
        let visible = self.terminal.cursor_visible();
        let bottom = rows.checked_sub(1)?;
        let footer = self.editor_row(bottom)?;
        let bar_below = footer.starts_with(" ─ ");
        let last = bottom.checked_sub(u16::from(bar_below))?;
        if cursor > bottom || (!visible && (cursor != bottom || column != 0)) {
            return None;
        }
        let end = if visible { cursor } else { last };
        if end > last {
            return None;
        }
        let mut row = end;
        let mut lines = Vec::new();
        let mut styles = Vec::new();
        let start = loop {
            styles.clear();
            let cells = self
                .terminal
                .row_cells_with_styles(row, Some(&mut styles))
                .ok()?;
            if cells.first()? != &RowCell::Blank {
                return None;
            }
            let continuation = cells.get(1)? == &RowCell::Blank;
            lines.push(cells);
            if !continuation {
                break hermes_prefix(lines.last()?, &styles)?;
            }
            if !visible || lines.last()?.get(2)? != &RowCell::Blank {
                return None;
            }
            if row == 0 {
                // The default continuation indent is all that remains
                // when the prompt has scrolled out of the pane.
                break 3;
            }
            row -= 1;
        };
        let above = if row == 0 {
            String::new()
        } else {
            self.editor_row(row - 1)?
        };
        let bar = if bar_below { &footer } else { &above };
        // Before startNewSession the status has an empty model field.
        // The compact layout pads it up to the right-hand separator.
        // With the status off the composer has a blank spacer instead.
        let status = bar.strip_prefix(" ─ ");
        if let Some(status) = status {
            let mut fields = status.split(" ─ ").next()?.split(" │ ");
            let first = fields.next()?;
            if first.starts_with(['⚡', '🔋']) && first.ends_with('%') {
                fields.next()?; // The battery precedes the status or notice.
            }
            let model = fields.next()?.trim();
            if model.is_empty() || model.starts_with(['│', '─']) {
                return None;
            }
            // Match a whole field before the title. Focus and cache time
            // use the same dots. With the status bar off or voice omitted,
            // streaming dictation is indistinguishable from a styled hint.
            if fields.any(|field| matches!(field.trim_end(), "● REC" | "◉ STT")) {
                return None;
            }
        } else if !above.trim().is_empty() {
            return None;
        }

        let prompt = start.checked_sub(1)?;
        let available = usize::from(cols).checked_sub(prompt)?;
        let width = available.checked_sub(if available >= 24 { 4 } else { 2 })?;
        let paste_hint = end < last;
        if row == 0 && (!visible || paste_hint) {
            return None;
        }
        if paste_hint {
            // The translated expansion affordance always starts with
            // Ctrl+P. It can wrap at narrow widths, aligned to the input.
            for hint in end + 1..=last {
                let cells = self.terminal.row_cells(hint).ok()?;
                if !cells.get(..start)?.iter().all(|c| *c == RowCell::Blank) {
                    return None;
                }
                let text = super::approval_dialog::text_of(&cells[start..]);
                if text.trim().is_empty()
                    || (hint == end + 1 && !text.trim_end().starts_with("Ctrl+P "))
                {
                    return None;
                }
            }
        }

        let count = lines.len();
        for (i, line) in lines.iter_mut().enumerate() {
            if i + 1 != count && !line.get(..start)?.iter().all(|c| *c == RowCell::Blank) {
                return None;
            }
            line.drain(..start);
            // stableComposerColumns excludes the transcript gutter.
            // Its scrollbar can outlive the row the composer replaced.
            line.truncate(width);
            while line.last() == Some(&RowCell::Blank) {
                line.pop();
            }
        }
        if row == 0 {
            return Some(Editor::Scrolled {
                width,
                lines,
                cursor: usize::from(column).checked_sub(start)?,
            });
        }
        if !visible || (count == 1 && lines[0].is_empty()) {
            let empty = if visible {
                usize::from(column) == start && !paste_hint
            } else {
                hermes_suggestion(&lines[0], styles.get(start..)?, width)
            };
            return (empty && (status.is_some() || self.hermes_session_started()))
                .then_some(Editor::Empty);
        }
        let cursor = usize::from(column).checked_sub(start)?;
        Some(Editor::Draft {
            width,
            lines,
            layout: DraftLayout::Hermes(HermesLayout {
                start,
                cursor,
                paste_hint,
                // Hermes v1.1.2 leaves two blank rows and the status
                // above the prompt. Ink clips the bottom of a tall input
                // but parks the cursor at its logical final column.
                clamped: row == 3
                    && end == bottom
                    && status.is_some()
                    && self.editor_row(0)?.trim().is_empty()
                    && self.editor_row(1)?.trim().is_empty(),
            }),
        })
    }

    // With the status bar disabled, useMainApp sets OSC 0 to "Hermes"
    // until session info supplies the model for OSC 2. Windows can use
    // process.title instead. Only in the absence of that signal, give
    // the first empty composer two seconds without another redraw.
    fn hermes_session_started(&self) -> bool {
        let Ok(frame) = self.terminal.viewport_metadata(self.terminal_event_id) else {
            return false;
        };
        match frame.title.as_str() {
            "Hermes" => false,
            title if title.starts_with("✓ ") || title.starts_with("⏳ ") => true,
            _ => {
                self.fresh_agent_prompt_consumed
                    || self
                        .last_output_at
                        .is_some_and(|at| at.elapsed() >= Duration::from_secs(2))
            }
        }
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
            let first = matches!(cells.get(..2)?, [Text { text, faint: false, .. }, Text { text: space, .. }] if text == "❯" && space == "\u{a0}");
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
            if row == 0 && !first && column != 0 {
                return Some(Editor::Scrolled {
                    width,
                    lines,
                    cursor: usize::from(column).checked_sub(2)?,
                });
            }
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
                layout: DraftLayout::Complete,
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
        self.starting_editor().is_some()
            || (self.sender_editor().is_some() && !self.deferred_paste_ready())
    }

    // Until the process is identified, another provider's frame cannot
    // admit a message intended for the launch editor.
    fn required_sender_editor(&self) -> Option<(PasteEditor, SenderEditor)> {
        let launched = self
            .launch_provider
            .filter(|_| self.current_agent_provider().is_none())
            .and_then(PasteEditor::for_provider);
        [launched, self.paste_editor()]
            .into_iter()
            .flatten()
            .find_map(|editor| Some((editor, editor.sender_editor()?)))
    }

    pub(crate) fn sender_editor(&self) -> Option<SenderEditor> {
        self.required_sender_editor().map(|(_, kind)| kind)
    }

    pub(crate) fn deferred_paste_ready(&self) -> bool {
        let Some((required, kind)) = self.required_sender_editor() else {
            return self.at_empty_paste_editor();
        };
        // Check the same gate as the eventual Enter. A provider error
        // can only stay open across this paste at its original revision.
        let open = match self.agent_runtime_state.as_ref() {
            Some(state) => self.enter_reaches_agents_line(Some(state.revision)),
            None => {
                kind == SenderEditor::Bracketed
                    && self.launch_provider.and_then(PasteEditor::for_provider) == Some(required)
                    && self.keys_reach_line_editor()
                    && !self.start_held()
            }
        };
        open && self.paste_editor() == Some(required) && self.at_empty_paste_editor()
    }

    // 0.24 frames the entire width. 0.33 can inset both rules two cells.
    // Either rule may contain text (conversation title or localised mode).
    fn qwen_editor(&self) -> Option<Editor> {
        use RowCell::{Blank, Text};
        const VIEWPORT_ROWS: u16 = 10;
        let marker = |row: &[RowCell]| {
            let indent = row.iter().take_while(|cell| **cell == Blank).count();
            (matches!(indent, 0 | 2)
                && matches!(row.get(indent..), Some([Text { text, faint: false, .. }, Blank, ..])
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
            layout: DraftLayout::Complete,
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
            RowCell::Text {
                text, faint: dim, ..
            } => *dim == faint && !text.contains('\u{200b}'),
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

// DefaultAppLayout and ScreenReaderAppLayout put either DialogManager
// or Composer below history. A tool result can have the same rounded
// border as a dialog. Only use the prompt to bound the search for a
// question, never to authorize an Enter.
fn gemini_input_prompt(above: &str, row: &str) -> bool {
    // In screen-reader mode the approval mode can replace the marker.
    let row = row.strip_prefix("🎤 ").unwrap_or(row);
    let Some(input) = [
        "> ",
        "* ",
        "! ",
        "YOLO mode ",
        "Plan mode ",
        "Accepting edits ",
        "Shell mode ",
    ]
    .iter()
    .find_map(|marker| row.strip_prefix(marker)) else {
        return false;
    };
    // NO_COLOR and ui.useBackgroundColor=false draw a thin rule. The
    // screen reader puts the mode hint immediately above the input.
    // Both survive typing. Block bars alone can also frame a sent message.
    (!above.is_empty() && above.chars().all(|c| c == '─'))
        || above.starts_with("Shift+Tab ")
        || (input.starts_with("  ")
            && ["Type your ", "Press 'Esc' ", "Press 'i' "]
                .iter()
                .any(|prefix| input.trim_start().starts_with(prefix)))
}

/// In 0.74.1 useSessionResume awaits resumeChat before restoring history
/// and clearing isResuming. Composer unmounts InputPrompt in the meantime.
/// The first editor can precede all of this, even with SessionStart.
#[derive(Default)]
pub(super) struct GeminiResume {
    saw_spinner: bool,
    drawn: SteadyLooks,
}

// A PTY read can contain the entire spinner and its replacement. Give
// slow starts five editor settling intervals to show the transition, then
// use the usual start checks. Neither a blank screen nor a live spinner
// counts toward the grace.
const GEMINI_RESUME_GRACE: Duration = Duration::from_secs(5);

impl super::TerminalReplay {
    pub(super) fn gemini_resume_pending(&mut self, screen: &str, now: Instant) -> bool {
        if self.gemini_resume.is_none() && !screen.contains(" Resuming session...") {
            return false;
        }
        let rows: Vec<_> = screen.lines().map(str::trim).collect();
        let prompt = rows
            .windows(2)
            .any(|pair| gemini_input_prompt(pair[0], pair[1]));
        // A spinner quoted in restored history above a prompt is not live.
        if !prompt
            && rows.iter().any(|row| {
                row.strip_prefix(|c| matches!(c, '\u{2800}'..='\u{28ff}'))
                    == Some(" Resuming session...")
            })
        {
            let resume = self.gemini_resume.get_or_insert_default();
            resume.saw_spinner = true;
            resume.drawn = SteadyLooks::default();
            self.line_view.gemini_drawn = SteadyLooks::default();
            self.held_brief_start_moved(now);
            return true;
        }
        let Some(resume) = &mut self.gemini_resume else {
            return false;
        };
        // Once the missed-spinner grace admitted the editor, a later
        // dialog need not pay it again. A real spinner still wins above.
        if !resume.saw_spinner && self.provider_start == super::ProviderStart::Ready {
            return false;
        }
        let overdue = resume
            .drawn
            .seen_for(!screen.trim().is_empty(), GEMINI_RESUME_GRACE, now);
        // Ink commits the transcript separately from the composer. Wait
        // through both that gap and the startup hooks still running over it.
        !overdue
            && (!resume.saw_spinner
                || !prompt
                || rows.iter().any(|row| {
                    row.starts_with("Executing Hook:") || row.starts_with("Executing Hooks:")
                }))
    }
}

// Gemini CLI 0.74.1 draws sent messages between the very same two rules.
// With focus, only the box containing the hidden cursor is the editor.
// After CSI O, Ink leaves the cursor below the footer. Only the box
// immediately above that footer can then be the editor.
impl super::TerminalReplay {
    /// An unknown frame cannot authorize Enter. It says nothing about a
    /// person's input. Only a draft, a queued message or a question holds it.
    pub(super) fn editor_holds_input(&self) -> bool {
        let Some(provider) = self.paste_editor() else {
            return false;
        };
        if matches!(provider, PasteEditor::Startup(_)) {
            return false;
        }
        let editor = provider.read(self);
        matches!(editor, Some(Editor::Draft { .. }))
            || provider.queued(self)
            || (provider == PasteEditor::Gemini
                && (editor.is_none() || self.provider_start != super::ProviderStart::Ready)
                && self.gemini_question())
    }

    /// A startup answer can go to a question on screen or one a
    /// provider reports. A draft or a queued message is neither.
    pub(super) fn gemini_start_question(&self) -> bool {
        self.terminal_dialog_open()
            || self.has_open_provider_prompt()
            || self.agent_startup_gate().is_some()
            || self.gemini_question()
    }

    fn gemini_question(&self) -> bool {
        let screen = self.screen_contents();
        let rows: Vec<_> = screen.lines().map(str::trim).collect();
        let rows = match rows
            .windows(2)
            .rposition(|pair| gemini_input_prompt(pair[0], pair[1]))
        {
            Some(prompt) => &rows[prompt + 2..],
            None => &rows[..],
        };
        let starting = self.provider_start != super::ProviderStart::Ready;
        if starting {
            // Screen-reader mode drops borders and can wrap inside words.
            let compact: String = rows
                .iter()
                .flat_map(|row| row.chars())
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
        for (bottom, row) in rows.iter().enumerate().rev() {
            if !starting && row.starts_with('▀') {
                break;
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
            if contents.is_empty() {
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
            if starting && !gemini_notice(rows, first, bottom, self.terminal.size().1, &text) {
                return true;
            }
        }
        false
    }

    pub(super) fn at_available_gemini_editor(&self) -> bool {
        matches!(self.gemini_editor(), Some(Editor::Empty)) && !self.gemini_queued()
    }

    /// The footer's row of labels. The columns after the first come and go:
    /// "quota" with a Google account, others in a narrow terminal.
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
            let labels = self.editor_row(row - 1)?;
            let wide = labels.trim_start().starts_with("workspace (/directory)");
            // At 40 columns Gemini shortens the headers and elides the model.
            let compact = labels.split_whitespace().eq(["workspace", "sandbox"])
                && self.editor_row(row)?.trim_end().ends_with("no sandbox   …");
            return (wide || compact).then_some(row - 1);
        }
        None
    }

    /// The cursor where it marks Gemini's insertion point: hidden, inside
    /// the editor. `None` means the footer says where the editor is: after
    /// CSI O Ink leaves the cursor below the footer, and Windows' console,
    /// which repaints the screen itself, at the right margin, or shows it.
    fn gemini_cursor(&self) -> Option<(u16, u16)> {
        let (row, column) = self.terminal.cursor_position();
        let (_, columns) = self.terminal.size();
        (!self.terminal.cursor_visible() && column != 0 && column + 1 != columns)
            .then_some((row, column))
    }

    fn gemini_editor(&self) -> Option<Editor> {
        use super::approval_dialog::text_of;
        use RowCell::{Blank, Text};

        if self.synchronized_update.is_open() {
            return None;
        }
        let cursor = self.gemini_cursor();
        let away = cursor.is_none();
        let column = cursor.map_or(0, |(_, column)| column);
        let last = match cursor {
            Some((row, _)) => row,
            None => self.gemini_footer()?.checked_sub(2)?,
        };
        // A cursor shown outside the editor belongs to something else.
        let shown = self
            .terminal
            .cursor_visible()
            .then(|| self.terminal.cursor_position().0);
        let rule = |cells: &[RowCell], glyph: &str| matches!(drawn_rule(cells), Some(Text { text, .. }) if text == glyph);
        if !rule(&self.terminal.row_cells(last + 1).ok()?, "▀") {
            return None;
        }
        let mut row = last;
        let mut cells = self.terminal.row_cells(row).ok()?;
        let width = cells.len().checked_sub(6)?;
        let mut lines = Vec::new();
        loop {
            let first = matches!(cells.get(..3)?, [Blank, Text { text, faint: false, .. }, Blank]
                if matches!(text.as_str(), ">" | "*"));
            if !first && cells[..3] != [Blank, Blank, Blank] {
                return None;
            }
            let mut body = cells.split_off(3);
            if first && row == last && (away || column == 3) {
                let hint = text_of(&body);
                if hint.trim_end_matches(' ') == "  Type your message or @path/to/file" {
                    let above = self.terminal.row_cells(row.checked_sub(1)?).ok()?;
                    return (rule(&above, "▄") && shown.is_none_or(|at| at == last))
                        .then_some(Editor::Empty);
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
        // Gemini 0.74.1's useTextBuffer scrolls inside a ten-row box.
        // The marker stays at the top. Count the physical rows between
        // the rules, including a blank cursor row omitted from lines.
        const VIEWPORT_ROWS: u16 = 10;
        if !rule(&cells, "▄")
            || last - row > VIEWPORT_ROWS
            || shown.is_some_and(|at| at <= row || at > last)
        {
            return None;
        }
        Some(Editor::Draft {
            width,
            lines,
            layout: if last - row == VIEWPORT_ROWS {
                DraftLayout::FullViewport
            } else {
                DraftLayout::Complete
            },
        })
    }

    /// Gemini merges everything in this queue into one model request. The
    /// heading and message are faint above the spinner. Screen reader
    /// mode draws them flush left and names the spinner on the next row.
    pub(super) fn gemini_queued(&self) -> bool {
        use super::approval_dialog::text_of;
        const QUEUED: &str = "Queued (press ↑ to edit):";
        let row = match self.gemini_cursor() {
            Some((row, _)) => row,
            None => self
                .gemini_footer()
                .unwrap_or_else(|| self.terminal.cursor_position().0),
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

// PromptPrefix prints the profile and skin symbol in bold, then
// a one-cell gap. A multi-part symbol may contain its own spaces.
// Never absorb a question, a shell "$" or ordinary input into it.
fn hermes_prefix(cells: &[RowCell], styles: &[ProjectedStyle]) -> Option<usize> {
    use RowCell::{Blank, Text, WideTail};
    let end = 1 + cells.get(1..)?.iter().position(|c| *c == Blank)?;
    let prefix = super::approval_dialog::text_of(&cells[1..end]);
    let profile = prefix.len() <= 64
        && prefix.starts_with(|c: char| c.is_ascii_alphanumeric())
        && prefix
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'));
    let marker = if profile { end + 1 } else { 1 };
    let Text {
        text, faint: false, ..
    } = cells.get(marker)?
    else {
        return None;
    };
    if text == "$" {
        return None;
    }
    let bold = |i: usize| styles.get(i).is_some_and(|style| style.flags & 1 != 0);
    let mut gap = marker + 1 + usize::from(cells.get(marker + 1) == Some(&WideTail));
    if bold(marker) {
        while bold(gap) && (cells.get(gap) != Some(&Blank) || bold(gap + 1)) {
            gap += 1;
        }
        let symbol = super::approval_dialog::text_of(&cells[marker..gap]);
        if symbol.chars().count() > 1
            && symbol.contains(|ch: char| ch.is_alphanumeric() || ch == '$')
        {
            return None;
        }
    } else if text != "❯" {
        return None;
    }
    (cells.get(gap)? == &Blank).then_some(gap + 1)
}

// textInput draws a block in the hint color, then uses it for the
// following text. A single foreground color alone can be a draft.
fn hermes_suggestion(cells: &[RowCell], styles: &[ProjectedStyle], width: usize) -> bool {
    if cells.iter().all(|c| c.is_blank() || c.is_faint_text()) {
        return true;
    }
    let color = styles[0].background;
    if color != ProjectedColor::Default
        && cells.iter().zip(styles).skip(1).all(|(cell, style)| {
            cell.is_blank()
                || (style.foreground == color && style.background == ProjectedColor::Default)
        })
    {
        return true;
    }

    // FORCE_COLOR=0 removes the hint's distinguishing style. Accept only
    // the eight English hints at the parked cursor. Other languages and
    // arbitrary predictions without color remain refused.
    if styles.iter().take(cells.len()).any(|s| {
        s.foreground != ProjectedColor::Default
            || s.background != ProjectedColor::Default
            || s.flags != 0
    }) {
        return false;
    }
    let hint = super::approval_dialog::text_of(cells);
    matches!(
        hint.as_str(),
        "Ctrl+C to interrupt…"
            | "Ask me anything…"
            | "Try \"explain this codebase\""
            | "Try \"write a test for…\""
            | "Try \"refactor the auth module\""
            | "Try \"/help\" for commands"
            | "Try \"fix the lint errors\""
            | "Try \"how does the config loader work?\""
    ) || (hint == "Try \"how does the config loader"
        && (hint.len().."Try \"how does the config loader work?\"".len()).contains(&width))
}

// Only an owned paste has expected text. Each reader must establish the
// end cursor and the top of a full editor (the pane edge or a viewport
// limit). Anchor every visible row to the end and check all its wraps.
fn scrolled_rows_match(text: &str, width: usize, lines: &[Vec<RowCell>]) -> bool {
    if width == 0 || lines.len() < 5 {
        return false;
    }
    let mut rest = text;
    for (i, row) in lines.iter().enumerate() {
        if row.is_empty() || row.iter().any(RowCell::is_faint_text) {
            return false;
        }
        if i > 0 {
            rest = rest.strip_suffix([' ', '\n']).unwrap_or(rest);
        }
        let Some(before) = rest.strip_suffix(&super::approval_dialog::text_of(row)) else {
            return false;
        };
        rest = before;
    }
    // A repeated single-cell word can match even with a missing final
    // character. Its hidden prefix must occupy an integral number of rows.
    if text.bytes().all(|b| b.is_ascii_graphic()) && rest.len() % width != 0 {
        return false;
    }
    !rest.is_empty() && editor_rows_match(&text[rest.len()..], width, lines)
}

// In the opposite layout the prompt is still visible. Prove that the
// uncollapsed paste overflows, that every visible row matches and that
// Ink parked the cursor at the end. Refuse ambiguous hidden cell widths.
fn hermes_clamped_rows_match(
    text: &str,
    width: usize,
    lines: &[Vec<RowCell>],
    cursor: usize,
) -> bool {
    if width == 0
        || lines.len() < 5
        || text.len() >= 2000
        || !text
            .bytes()
            .all(|b| b == b'\n' || (b' '..=b'~').contains(&b))
    {
        return false;
    }
    // inputMetrics uses wrap-ansi with hard wrapping and no trimming.
    // A long word uses the remaining columns only when doing so saves
    // a row. Spaces belong to the row on which they were drawn.
    let mut rows = Vec::new();
    for line in text.split('\n') {
        let mut start = 0;
        let mut end = 0;
        for word in line.split_inclusive(' ') {
            let len = word.trim_end().len();
            if len > 0 && (len - 1) % width + 1 > width - (end - start) {
                rows.push(&line[start..end]);
                start = end;
            }
            end += word.len();
            while end - start > width {
                rows.push(&line[start..start + width]);
                start += width;
            }
        }
        rows.push(&line[start..]);
    }
    if rows.len() <= lines.len() || rows.last().is_none_or(|row| row.len() != cursor) {
        return false;
    }
    lines.iter().rev().zip(rows).all(|(row, expected)| {
        !row.is_empty()
            && !row.iter().any(RowCell::is_faint_text)
            && super::approval_dialog::text_of(row) == expected.trim_end()
    })
}

pub(super) struct HermesLayout {
    start: usize,
    cursor: usize,
    paste_hint: bool,
    clamped: bool,
}

impl HermesLayout {
    // The preview and compact count are ours. Translation affects only
    // the word inside the chip, with no space before it in some locales.
    fn label_matches(&self, label: &HermesLabel, width: usize, lines: &[Vec<RowCell>]) -> bool {
        let shown: String = lines
            .iter()
            .rev()
            .map(|row| super::approval_dialog::text_of(row))
            .collect();
        let chip = format!("[{}", label.count);
        shown.match_indices(&chip).any(|(at, _)| {
            let Some((unit, _)) = shown[at + chip.len()..].split_once(']') else {
                return false;
            };
            let word = unit.strip_prefix(' ').unwrap_or(unit);
            if word.is_empty() || !word.chars().all(char::is_alphabetic) {
                return false;
            }
            // A wrap can hide the separator. Only a non-ASCII unit
            // can touch the number (otherwise 7k could match 7).
            let spaced = format!("{}{chip} {word}]{}", label.before, label.after);
            self.rows_match(&spaced, width, lines)
                || (!word.starts_with(|c: char| c.is_ascii())
                    && self.rows_match(
                        &format!("{}{chip}{word}]{}", label.before, label.after),
                        width,
                        lines,
                    ))
        })
    }

    // The writer owned an empty composer immediately before the paste.
    // Ink expands tabs to eight-column stops on the physical screen,
    // while inputMetrics counts a tab as one cursor cell. Row projection
    // loses trailing spaces, including those immediately before a wrap.
    fn rows_match(&self, mut text: &str, width: usize, lines: &[Vec<RowCell>]) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        let mut rows = lines.iter().rev().peekable();
        while let Some(row) = rows.next() {
            let mut i = 0;
            let mut extra = 0;
            while i < row.len() {
                if let Some(rest) = text.strip_prefix('\t') {
                    let spaces = 8 - (self.start + i) % 8;
                    if !row
                        .get(i..i + spaces)
                        .is_some_and(|cells| cells.iter().all(|c| *c == RowCell::Blank))
                    {
                        return false;
                    }
                    extra += spaces - 1;
                    i += spaces;
                    text = rest;
                    continue;
                }
                let cell = match &row[i] {
                    RowCell::Blank => " ",
                    RowCell::WideTail => "",
                    RowCell::Text { text, .. } => text.as_str(),
                };
                let Some(rest) = text.strip_prefix(cell) else {
                    return false;
                };
                text = rest;
                i += 1;
            }
            let trimmed = text.trim_start_matches([' ', '\t']);
            let blanks = text.len() - trimmed.len();
            let used = row.len() - extra;
            let Some(next) = rows.peek() else {
                return trimmed.is_empty() && self.cursor == used + blanks;
            };
            if let Some(rest) = trimmed.strip_prefix('\n') {
                text = rest;
                continue;
            }
            // wrap-ansi preserves spaces on both sides of a soft wrap.
            // Consume only the invisible suffix, leaving the indentation
            // for the next row's exact comparison.
            let leading = next
                .iter()
                .take_while(|cell| **cell == RowCell::Blank)
                .count();
            let Some(hidden) = blanks.checked_sub(leading) else {
                return false;
            };
            let first_word = next
                .iter()
                .take_while(|cell| **cell != RowCell::Blank)
                .count();
            if used + hidden > width || used + hidden + first_word < width {
                return false;
            }
            text = &text[hidden..];
        }
        false
    }
}

// Keep hard newlines and interior spaces. Gemini wraps before the space
// separating words, or inside a long word at the last column that fits.
// Count the cells Gemini actually drew, including both halves of wide text.
fn editor_rows_match(mut text: &str, width: usize, bottom_up: &[Vec<RowCell>]) -> bool {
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

    /// One row of `width` columns from `drawn`, where `~` marks faint text,
    /// `*` toggles bold text, and `|` marks the cursor: `"> |~run tests"` is a
    /// prompt, the cursor, and a faint suggestion after it.
    fn cells(drawn: &str, width: usize) -> (Vec<RowCell>, Option<usize>) {
        let mut cells = Vec::new();
        let mut cursor = None;
        let mut bold = false;
        let mut faint = false;
        for character in drawn.chars() {
            match character {
                '|' => cursor = Some(cells.len()),
                '*' => bold = !bold,
                '~' => faint = true,
                ' ' => cells.push(RowCell::Blank),
                '你' => {
                    cells.push(RowCell::Text {
                        text: character.to_string(),
                        bold,
                        faint,
                    });
                    cells.push(RowCell::WideTail);
                }
                character => cells.push(RowCell::Text {
                    text: character.to_string(),
                    bold,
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
            bold: false,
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
            bold: false,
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

    #[test]
    fn empty_prompt_with_placeholder_recognizes_codex_markers_and_rejects_pickers() {
        let with_rows = |drawn: &str, above: &str, below: &str| CursorRow {
            above: Some(cells(above, 40).0),
            below: Some(cells(below, 40).0),
            ..row(drawn, 40)
        };
        let rule = "─".repeat(40);
        for marker in ["›", "»"] {
            let bold_line = format!("*{marker}* |~Ask Codex to do anything");
            assert!(
                with_rows(&bold_line, &rule, &rule)
                    .empty_prompt_with_placeholder()
                    .is_some(),
                "bold {marker} between rules"
            );
            assert!(
                with_rows(&bold_line, &rule, "")
                    .empty_prompt_with_placeholder()
                    .is_some(),
                "bold {marker} top rule"
            );
            assert!(
                with_rows(&bold_line, "", "")
                    .empty_prompt_with_placeholder()
                    .is_some(),
                "bold {marker} shaded blank rows"
            );
            // Non-bold markers (such as Codex CustomPromptView for /rename or
            // /review custom instructions) must not match.
            let plain_line = format!("{marker} |~Type instructions and press Enter");
            assert_eq!(
                with_rows(&plain_line, "", "").empty_prompt_with_placeholder(),
                None,
                "non-bold {marker} between blank rows"
            );
            assert_eq!(
                with_rows(&plain_line, &rule, &rule).empty_prompt_with_placeholder(),
                None,
                "non-bold {marker} between rules"
            );
        }
        // Rejects other markers, non-empty lines, and search fields above list items.
        assert_eq!(
            with_rows("*>* |~Search", "", "").empty_prompt_with_placeholder(),
            None
        );
        assert_eq!(
            with_rows("*»* hi|", &rule, &rule).empty_prompt_with_placeholder(),
            None
        );
        assert_eq!(
            with_rows("*»* |~Search", "", "  1. Default").empty_prompt_with_placeholder(),
            None
        );
    }
}
