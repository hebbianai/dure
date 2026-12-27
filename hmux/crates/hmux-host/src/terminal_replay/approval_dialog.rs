//! Whether the live screen shows the dialog an answer would be typed into.
//!
//! The program's status names the dialog that waits, also while something
//! else is drawn over it or holds its keys: a menu, the message the person is
//! writing, a transcript view. So before the Host types an answer it reads
//! its own screen, and the whole dialog must stand there as its adapter says
//! the program draws it (`AgentApprovalDialogDrawing`), as the last thing on it:
//!
//! ```text
//! ──────────────────────────────
//!  Bash command
//!  Run the tests
//!
//! ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌
//!  cargo test
//! ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌
//!
//!  Do you want to proceed?
//!  ❯ 1. Yes
//!    2. No
//!
//!  esc to cancel
//! ```
//!
//! Only the rules start at the first column, so no text inside can pass for
//! one. A text that takes more than one row stands behind a gutter (`│`). The
//! terminal's cursor stands on the pointer, where the dialog takes its keys.
//! Whatever is cut, scrolled, half drawn or worded otherwise is not the
//! dialog: its answer is refused, and the person gives it in the terminal.
//! So is a dialog that counts more requests waiting (`1 of 3`) than the Host
//! knows of: the answer might go to one it does not know.
//!
//! An option that saves a rule (`AgentApprovalDialogDrawing::always`) shows
//! the rule the program chose, which nothing else says, so the Host reads it
//! from that option's row. Only an option on one row says all of its rule.
//!
//! The program may say why it asks, also only on the screen: the first text
//! under the request, such as Claude Code's safety check (`reason_of`).
//!
//! A question's dialog is read the same way (`question`).
use super::line_reading::RowCell;
use crate::local_protocol::{AgentApprovalDialogAlways, AgentApprovalDialogDrawing};

const TOP_RULE: &str = "─";
const REQUEST_RULE: &str = "╌";
const POINTER: &str = "❯";
const GUTTER: &str = "│";

/// The columns before a dialog's text, and after it.
const INDENT: usize = 1;
const MARGIN: usize = 1;
/// The gutter and the blank after it.
const GUTTER_COLUMNS: usize = 2;
/// The columns before the rest of an option that takes more than one row:
/// the pointer's, and the number's.
const OPTION_INDENT: usize = 6;

/// What the screen shows of a dialog that takes the keys.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ShownDialog {
    /// The rule its option that saves one shows, when that stands whole on
    /// one row.
    pub(super) always: Option<String>,
    /// Why the program asks, as it says under the request, when it does.
    pub(super) reason: Option<String>,
}

/// What `rows`, the live screen with its cursor at `cursor` (row, column),
/// shows of `dialog`, when it shows it whole, untouched and taking the keys,
/// with no more requests waiting than `known` (any number when `None`).
pub(super) fn shown(
    dialog: &AgentApprovalDialogDrawing,
    rows: &[Vec<RowCell>],
    cursor: (u16, u16),
    known: Option<usize>,
) -> Option<ShownDialog> {
    let rows: Vec<Row> = rows.iter().map(|cells| Row::new(cells)).collect();
    let cursor = (usize::from(cursor.0), usize::from(cursor.1));
    let (waiting, shown) = find(dialog, &rows, cursor)?;
    known.is_none_or(|known| waiting <= known).then_some(shown)
}

/// How many requests wait, by the dialog's count, and what it shows, when
/// the screen shows it.
fn find(
    dialog: &AgentApprovalDialogDrawing,
    rows: &[Row],
    cursor: (usize, usize),
) -> Option<(usize, ShownDialog)> {
    let top = rows.iter().rposition(|row| row.is_rule(TOP_RULE))?;
    let mut parts = rows[top + 1..].splitn(3, |row| row.is_rule(REQUEST_RULE));
    let (head, request, asks) = (parts.next()?, parts.next()?, parts.next()?);

    let (title, under) = head.split_first()?;
    let (title, waiting) = without_count(title.text_after(INDENT)?);
    let under = without_blank_end(under);
    let is_titled = dialog.titles.contains(&title);
    let is_about_it = dialog.subjects.is_empty()
        || dialog
            .subjects
            .iter()
            .any(|subject| rows_of(std::slice::from_ref(subject), under) == Some(under.len()));
    let lines = rows_of(&dialog.lines, request)?;
    let asks_it = is_titled && is_about_it && (dialog.more_lines || lines == request.len());
    if !asks_it {
        return None;
    }

    let first = asks.iter().position(|row| row.is_pointed_at(INDENT))?;
    let pointer = (rows.len() - asks.len() + first, INDENT);
    let (before, options) = asks.split_at(first);
    let blank = before.iter().rposition(Row::is_blank);
    let question = blank.map_or(before, |blank| &before[blank + 1..]);
    let notes = blank.map_or(&before[..0], |blank| &before[..blank]);
    let question = unspaced(question, INDENT)?;
    let is_asked = dialog
        .questions
        .iter()
        .any(|way| without_spaces(way) == question);
    let is_untouched =
        options[0].text_after(INDENT)? == format!("{POINTER} {}", dialog.first_option);
    let hints = after_options(&options[1..])?;
    let hint = without_spaces(&dialog.hint);
    let is_hinted = unspaced(without_blank_end(hints), INDENT)?
        .split('·')
        .any(|shown| shown == hint);
    let others = &options[1..options.len() - hints.len() - 1];
    let shown = ShownDialog {
        always: dialog
            .always
            .as_ref()
            .and_then(|always| rule_of(always, others)),
        reason: reason_of(notes),
    };
    (is_asked && is_untouched && is_hinted && pointer == cursor).then_some((waiting, shown))
}

/// The rule `always` shows among `options`, the rows of the options after the
/// first: the rest of its row, which no row of its own follows. A row that
/// reaches the end of the screen may be cut, as a pane that shrank cuts what
/// the program drew before it draws again, and the program cuts a row too
/// long for the pane with `…`: neither says all of its rule.
fn rule_of(always: &AgentApprovalDialogAlways, options: &[Row]) -> Option<String> {
    let number = format!("{}. ", always.key);
    let at = OPTION_INDENT.saturating_sub(number.len());
    let row = options.iter().position(|row| {
        row.text_after(at)
            .is_some_and(|text| text.starts_with(&number))
    })?;
    let continues = options
        .get(row + 1)
        .is_some_and(|next| next.text_after(OPTION_INDENT).is_some());
    let fits = options[row].end + MARGIN < options[row].columns();
    let text = options[row].text_after(at)?;
    let rule = text.strip_prefix(&number)?.strip_prefix(&always.before)?;
    (fits && !continues && !rule.trim().is_empty() && !rule.ends_with('…')).then(|| rule.to_owned())
}

/// Why the program asks, from `notes`, the rows between the request and the
/// question: the first text there, such as Claude Code's safety check
/// (`Dangerous rm operation on '*': …`), or the rule that says to ask. The
/// program wraps a text where its next word does not fit, dropping the blank
/// there. So a row whose first word would have fitted on the row above
/// starts another text, such as a hint to change the rules, or how long the
/// program waits before it refuses on its own, which are no part of the
/// reason. One whose first word would not have fitted goes on the text behind
/// the gutter the program draws beside it. Without a gutter it may start
/// another, so where the text ends is unclear, as it is after a full row,
/// where the program may have broken a word, or one that reaches the end of
/// the screen, which may be cut, and at a row that starts elsewhere than the
/// text. A blank row, or a gutter that starts or stops, ends the text. A
/// reason that is unclear is none.
fn reason_of(notes: &[Row]) -> Option<String> {
    let notes = &notes[notes.iter().position(|row| !row.is_blank())?..];
    let gutter = notes[0].has_gutter(INDENT);
    let start = INDENT + if gutter { GUTTER_COLUMNS } else { 0 };
    let width = notes[0].columns().saturating_sub(start + MARGIN);
    let mut rows: Vec<&[RowCell]> = Vec::new();
    for row in notes {
        if row.is_blank() || row.has_gutter(INDENT) != gutter {
            break;
        }
        let cells = row.block(gutter, INDENT)?;
        let word = cells
            .iter()
            .take_while(|cell| **cell != RowCell::Blank)
            .count();
        if word == 0 {
            return None;
        }
        if let Some(last) = rows.last() {
            if word < width.saturating_sub(last.len()) {
                break;
            }
            if !gutter {
                return None;
            }
        }
        if row.end + MARGIN >= row.columns() {
            return None;
        }
        rows.push(cells);
    }
    Some(
        rows.iter()
            .map(|row| text_of(row))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// `title` without the count of the dialogs that wait (`1 of 2`), which stands
/// apart at the end of its row when there are more, and how many wait.
fn without_count(title: String) -> (String, usize) {
    let number = |text: &str| {
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<usize>().ok())
            .flatten()
    };
    let counted = title.rsplit_once("  ").and_then(|(title, count)| {
        let (at, all) = count.split_once(" of ")?;
        number(at)?;
        Some((title.trim_end().to_owned(), number(all)?))
    });
    counted.unwrap_or((title, 1))
}

/// What follows the options after the first, which stand numbered on their
/// own rows with no pointer, and the blank row below them.
fn after_options<'a, 'b>(rows: &'b [Row<'a>]) -> Option<&'b [Row<'a>]> {
    let end = rows.iter().position(Row::is_blank)?;
    let mut number = 1;
    for row in &rows[..end] {
        let next = format!("{}.", number + 1);
        if row
            .text_after(OPTION_INDENT.saturating_sub(next.len() + 1))
            .is_some_and(|text| text.starts_with(&next))
        {
            number += 1;
        } else if number == 1 || row.text_after(OPTION_INDENT).is_none() {
            return None;
        }
    }
    (number > 1).then_some(&rows[end + 1..])
}

/// How many of `rows` the program wraps `lines` into, from the first. It
/// breaks a line only where the next word does not fit any more, and puts the
/// blank before that word and all of it on the next row. A word too long for
/// that starts where it stands and breaks where the row is full. Any other end
/// of a row ends its line.
fn rows_of(lines: &[String], rows: &[Row]) -> Option<usize> {
    let gutter = rows.first().is_some_and(|row| row.has_gutter(INDENT));
    let start = INDENT + if gutter { GUTTER_COLUMNS } else { 0 };
    let mut taken = 0;
    for line in lines {
        let mut rest = line.as_str();
        loop {
            let row = rows.get(taken)?.block(gutter, INDENT)?;
            taken += 1;
            rest = rest.strip_prefix(text_of(row).as_str())?;
            if rest.is_empty() {
                break;
            }
            let next = rows.get(taken)?;
            let width = next.columns().saturating_sub(start + MARGIN);
            let next = next.block(gutter, INDENT)?;
            let starts_a_word = rest.starts_with(' ');
            if row.len() + columns_of_next_word(next) <= width
                || (starts_a_word && first_word(rest) != first_word(&text_of(next)))
            {
                return None;
            }
        }
    }
    Some(taken)
}

/// The columns the start of a wrapped row would have needed on the row above:
/// its blanks and its first word, or, inside a word, one character.
fn columns_of_next_word(cells: &[RowCell]) -> usize {
    let blanks = cells
        .iter()
        .take_while(|cell| **cell == RowCell::Blank)
        .count();
    let word = if blanks > 0 {
        cells[blanks..]
            .iter()
            .take_while(|cell| **cell != RowCell::Blank)
            .count()
    } else {
        1 + usize::from(cells.get(1) == Some(&RowCell::WideTail))
    };
    blanks + word
}

fn first_word(text: &str) -> Option<&str> {
    text.trim_start_matches(' ').split(' ').next()
}

fn without_blank_end<'a, 'b>(rows: &'b [Row<'a>]) -> &'b [Row<'a>] {
    let end = rows.iter().rposition(|row| !row.is_blank());
    &rows[..end.map_or(0, |last| last + 1)]
}

/// The text of rows of one wrapped text that starts at `column`, without its
/// spaces: the program drops the one it breaks at.
fn unspaced(rows: &[Row], column: usize) -> Option<String> {
    rows.iter()
        .map(|row| row.text_after(column).map(|text| without_spaces(&text)))
        .collect()
}

fn without_spaces(text: &str) -> String {
    text.split(' ').collect()
}

pub(super) fn text_of(cells: &[RowCell]) -> String {
    cells
        .iter()
        .map(|cell| match cell {
            RowCell::Blank => " ",
            RowCell::Text { text, .. } => text,
            RowCell::WideTail => "",
        })
        .collect()
}

/// One row of the screen.
struct Row<'a> {
    cells: &'a [RowCell],
    /// The columns up to its last character.
    end: usize,
}

impl<'a> Row<'a> {
    fn new(cells: &'a [RowCell]) -> Self {
        let end = cells
            .iter()
            .rposition(|cell| *cell != RowCell::Blank)
            .map_or(0, |last| last + 1);
        Self { cells, end }
    }

    fn columns(&self) -> usize {
        self.cells.len()
    }

    fn is_blank(&self) -> bool {
        self.end == 0
    }

    fn shows(&self, column: usize, mark: &str) -> bool {
        matches!(self.cells.get(column), Some(RowCell::Text { text, .. }) if text == mark)
    }

    /// `mark` all across it.
    fn is_rule(&self, mark: &str) -> bool {
        !self.cells.is_empty() && (0..self.columns()).all(|column| self.shows(column, mark))
    }

    /// Its cells from `column` on, if nothing stands before that.
    fn after(&self, column: usize) -> Option<&'a [RowCell]> {
        let start = column.min(self.end);
        self.cells[..start]
            .iter()
            .all(|cell| *cell == RowCell::Blank)
            .then(|| &self.cells[start..self.end])
    }

    /// Its text, if it starts at `column`.
    fn text_after(&self, column: usize) -> Option<String> {
        self.after(column)
            .filter(|cells| !matches!(cells.first(), None | Some(RowCell::Blank)))
            .map(text_of)
    }

    /// Whether a gutter stands at `indent`, the dialog's first column.
    fn has_gutter(&self, indent: usize) -> bool {
        self.after(indent).is_some() && self.shows(indent, GUTTER)
    }

    /// Its cells of a text wrapped behind `gutter`, or behind none, in a
    /// dialog whose texts start at `indent`.
    fn block(&self, gutter: bool, indent: usize) -> Option<&'a [RowCell]> {
        if !gutter {
            return self.after(indent);
        }
        let start = (indent + GUTTER_COLUMNS).min(self.end);
        (self.has_gutter(indent)
            && self.cells[indent + 1..start.max(indent + 1)]
                .iter()
                .all(|cell| *cell == RowCell::Blank))
        .then(|| &self.cells[start..self.end])
    }

    /// Whether the pointer stands at `indent`, the dialog's first column.
    fn is_pointed_at(&self, indent: usize) -> bool {
        self.after(indent).is_some() && self.shows(indent, POINTER)
    }
}

pub(super) mod question;
#[cfg(test)]
mod tests;
