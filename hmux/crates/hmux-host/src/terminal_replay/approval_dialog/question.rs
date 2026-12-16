//! Whether the live screen shows a question's dialog as its adapter says the
//! program draws it (`AgentQuestionDialogDrawing`), whole, untouched and
//! taking the keys, as the last thing on it:
//!
//! ```text
//! ──────────────────────────────
//!   Ask · Database
//!
//!   Which database should the service use?
//!   ❯ 1. PostgreSQL
//!        Relational, with the team's tooling
//!     2. SQLite
//!        One file, no server to run
//!     3. Type something else
//!
//!   ↑/↓ to navigate · enter to select · esc to cancel
//! ```
//!
//! A question that takes more than one row stands behind a gutter (`│`). Each
//! option stands on one row, numbered in the question's order, with its
//! description on the rows under it, and the answer in the person's own words
//! comes after them. The pointer is on the first option, and the terminal's
//! cursor on the pointer. Whatever is cut, scrolled, half drawn, moved, worded
//! or ordered otherwise is not the question's dialog: its answer is refused,
//! and the person gives it in the terminal.
use super::{
    POINTER, Row, RowCell, TOP_RULE, text_of, unspaced, without_blank_end, without_spaces,
};
use crate::local_protocol::{AgentQuestion, AgentQuestionDialogDrawing};

/// The columns before the dialog's texts.
const INDENT: usize = 2;
/// The columns before an option's number: the pointer's, and a blank.
const NUMBER_INDENT: usize = INDENT + 2;
/// The columns before an option's description: its number's too.
const DESCRIPTION_INDENT: usize = NUMBER_INDENT + 3;

/// Whether `rows`, the live screen with its cursor at `cursor` (row, column),
/// shows `question` in the dialog `drawing` describes, whole, untouched and
/// taking the keys.
pub(in super::super) fn shown(
    question: &AgentQuestion,
    drawing: &AgentQuestionDialogDrawing,
    rows: &[Vec<RowCell>],
    cursor: (u16, u16),
) -> bool {
    let rows: Vec<Row> = rows.iter().map(|cells| Row::new(cells)).collect();
    let cursor = (usize::from(cursor.0), usize::from(cursor.1));
    pointer(question, drawing, &rows) == Some(cursor)
}

/// Where the pointer of the dialog stands, when the screen shows it.
fn pointer(
    question: &AgentQuestion,
    drawing: &AgentQuestionDialogDrawing,
    rows: &[Row],
) -> Option<(usize, usize)> {
    let top = rows.iter().rposition(|row| row.is_rule(TOP_RULE))?;
    let [title, blank, rest @ ..] = &rows[top + 1..] else {
        return None;
    };
    let asked = rest.iter().position(|row| row.is_pointed_at(INDENT))?;
    let is_asked = title.text_after(INDENT)? == drawing.title
        && blank.is_blank()
        && text_behind_gutter(&rest[..asked])? == without_spaces(&question.question);
    if !is_asked {
        return None;
    }
    let options = question
        .options
        .iter()
        .map(|option| (option.label.as_str(), option.description.as_str()))
        .chain(drawing.other_option.as_deref().map(|other| (other, "")));
    let mut below = &rest[asked..];
    for (index, (label, description)) in options.enumerate() {
        let (row, rest) = below.split_first()?;
        let number = format!("{}. {label}", index + 1);
        let is_numbered = if index == 0 {
            row.text_after(INDENT)? == format!("{POINTER} {number}")
        } else {
            row.text_after(NUMBER_INDENT)? == number
        };
        let lines = rest
            .iter()
            .take_while(|row| row.text_after(DESCRIPTION_INDENT).is_some())
            .count();
        let (described, rest) = rest.split_at(lines);
        if !is_numbered || unspaced(described, DESCRIPTION_INDENT)? != without_spaces(description) {
            return None;
        }
        below = rest;
    }
    let (blank, hints) = below.split_first()?;
    let hints = without_blank_end(hints);
    let hint = without_spaces(&drawing.hint);
    let is_hinted = !hints.is_empty()
        && unspaced(hints, INDENT)?
            .split('·')
            .any(|shown| shown == hint);
    (blank.is_blank() && is_hinted).then_some((top + 3 + asked, INDENT))
}

/// The text of `rows` without its spaces, when it starts at the dialog's
/// first column on each of them, behind a gutter where the first has one.
fn text_behind_gutter(rows: &[Row]) -> Option<String> {
    let gutter = rows.first()?.has_gutter(INDENT);
    rows.iter()
        .map(|row| {
            let cells = row.block(gutter, INDENT)?;
            (!matches!(cells.first(), None | Some(RowCell::Blank)))
                .then(|| without_spaces(&text_of(cells)))
        })
        .collect()
}

#[cfg(test)]
mod tests;
