//! Editors that always need the original writer to finish the submit.
//! Read from the live cursor and the adjacent rules, never a transcript search.
use super::approval_dialog::text_of;
use super::line_reading::{Editor, RowCell};
use super::{AgentProvider, TerminalReplay};
use std::borrow::Cow;
use terminal_state_protocol::ColorKind;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum CliEditor {
    Cline,
    Continue,
    CommandCode,
}

impl TerminalReplay {
    pub(crate) fn submit_requires_editor(&self, provider: Option<AgentProvider>) -> bool {
        provider.and_then(CliEditor::for_provider).is_some()
            || matches!(
                self.paste_editor(),
                Some(super::left_message::PasteEditor::Cli(_))
            )
    }
}

impl CliEditor {
    pub(super) fn for_provider(provider: AgentProvider) -> Option<Self> {
        match provider {
            AgentProvider::Cline => Some(Self::Cline),
            AgentProvider::Continue => Some(Self::Continue),
            AgentProvider::CommandCode => Some(Self::CommandCode),
            _ => None,
        }
    }

    // Match the paste maps before the Enter. In particular, the final CR
    // is not a second line in Continue's label. JS string limits count UTF-16.
    pub(super) fn expected(self, text: &str) -> Box<str> {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let count = text.lines().count();
        let units = text.encode_utf16().count();
        match self {
            // Cline 3.0.77, formatPastedTextSnippetMarker.
            Self::Cline if count >= 5 => {
                let normalized = text
                    .split_whitespace()
                    .take(48)
                    .collect::<Vec<_>>()
                    .join(" ");
                let preview = preview(&normalized, 48);
                format!("[{preview}... Pasted +{count} lines]")
            }
            // Continue 1.5.47, TextBuffer.clear resets the counter.
            Self::Continue if units > 800 => {
                let lines = text.split('\n').count();
                if lines == 1 {
                    "[Paste #1]".to_owned()
                } else {
                    format!("[Paste #1, {lines} lines]")
                }
            }
            // Command Code 1.100.3, pastedTextToken.
            Self::CommandCode if units > 300 => {
                let mut words = text.split_whitespace();
                let first = words.by_ref().take(3).collect::<Vec<_>>().join(" ");
                let head = preview(&first, 10);
                let ellipsis = if words.next().is_some() || first != head {
                    "…"
                } else {
                    ""
                };
                format!("[{head}{ellipsis} +{count}L]")
            }
            _ => text,
        }
        .into_boxed_str()
    }

    // Only the comparison changes. Keep the encoded paste and label
    // thresholds intact. Padding hides spaces before a hard line break,
    // but the cursor tells us exactly where the last line ends.
    pub(super) fn drawn_text<'a>(
        self,
        text: &'a str,
        lines: &[Vec<RowCell>],
    ) -> Option<Cow<'a, str>> {
        if !text.contains('\t') && !text.contains(" \n") {
            return Some(Cow::Borrowed(text));
        }
        let mut result = String::with_capacity(text.len());
        let mut parts = text.split('\n').enumerate().peekable();
        while let Some((i, part)) = parts.next() {
            let part = if parts.peek().is_some() {
                part.trim_end_matches([' ', '\t'])
            } else {
                part
            };
            if i != 0 {
                result.push('\n');
            }
            if !part.contains('\t') {
                result.push_str(part);
            } else if self == Self::Cline {
                // OpenTUI draws two spaces per tab irrespective of column.
                result.push_str(&part.replace('\t', "  "));
            } else {
                let offset = match self {
                    Self::Continue => 4,
                    _ if i == 0 => 2,
                    _ => 0,
                };
                let row = lines.iter().rev().nth(i)?;
                expand_tabs(&mut result, part, row, offset)?;
            }
        }
        Some(Cow::Owned(result))
    }

    pub(super) fn read(self, replay: &TerminalReplay) -> Option<Editor> {
        let (row, column) = replay.terminal.cursor_position();
        let visible = replay.terminal.cursor_visible();
        let width = usize::from(replay.terminal.size().1);
        match self {
            Self::Cline if visible => cline(replay, row, column),
            Self::Continue if !visible && column == 0 => continue_editor(replay, row, width),
            Self::CommandCode if !visible && column == 0 => command_code(replay, row, width),
            _ => None,
        }
    }
}

fn preview(text: &str, limit: usize) -> String {
    let units = text.encode_utf16().take(limit).collect::<Vec<_>>();
    String::from_utf16_lossy(&units).trim_end().to_owned()
}

fn cells(replay: &TerminalReplay, row: u16) -> Option<Vec<RowCell>> {
    let mut cells = replay.terminal.row_cells(row).ok()?;
    trim_padding(&mut cells);
    Some(cells)
}

fn row_text(replay: &TerminalReplay, row: u16) -> Option<String> {
    Some(text_of(&cells(replay, row)?))
}

fn rule(row: &[RowCell]) -> bool {
    row.len() >= 8
        && row
            .iter()
            .all(|cell| matches!(cell, RowCell::Text { text, .. } if text == "─"))
}

// Ink sends literal HTs. Count the actual cells before each stop, including
// wide tails, without guessing the width of a grapheme from its UTF-8 bytes.
fn expand_tabs(result: &mut String, line: &str, row: &[RowCell], offset: usize) -> Option<()> {
    let mut column = 0;
    for part in line.split_inclusive('\t') {
        let Some(mut prefix) = part.strip_suffix('\t') else {
            result.push_str(part);
            break;
        };
        result.push_str(prefix);
        while !prefix.is_empty() {
            let shown = match row.get(column)? {
                RowCell::Blank => " ",
                RowCell::Text { text, .. } => text.as_str(),
                RowCell::WideTail => return None,
            };
            prefix = prefix.strip_prefix(shown)?;
            column += 1;
            if row.get(column) == Some(&RowCell::WideTail) {
                column += 1;
            }
        }
        let spaces = 8 - (offset + column) % 8;
        result.extend(std::iter::repeat_n(' ', spaces));
        column += spaces;
    }
    Some(())
}

// The cursor in Ink is a single inverse cell, often a space. Retain it
// before trimming the unused right-hand padding. Only these three readers
// treat a muted foreground like dim text. Other providers use SGR 2 alone.
fn painted(replay: &TerminalReplay, row: u16) -> Option<(Vec<RowCell>, Option<usize>)> {
    let mut styles = Vec::new();
    let mut line = replay.terminal.read_row(row, Some(&mut styles)).ok()?;
    const INVERSE: u64 = 1 << 4;
    let mut cursor = None;
    for (i, (cell, style)) in line.iter_mut().zip(styles).enumerate() {
        if style.flags & INVERSE != 0 && *cell != RowCell::WideTail {
            if cursor.is_some() {
                return None;
            }
            cursor = Some(i);
        }
        if let RowCell::Text { faint, .. } = cell
            && let Some(fg) = style.foreground
        {
            *faint |= match fg.kind() {
                ColorKind::Palette => fg.value == 8,
                ColorKind::Rgb => {
                    // OpenTUI blends its placeholder toward the background.
                    // Command Code uses the same muted tone as its rules.
                    let [_, r, g, b] = fg.value.to_be_bytes();
                    let low = r.min(g).min(b);
                    let high = r.max(g).max(b);
                    low >= 80 && high <= 180 && high - low <= 40
                }
                _ => false,
            }
        }
    }
    trim_padding(&mut line);
    Some((line, cursor))
}

fn trim_padding(line: &mut Vec<RowCell>) {
    while line.last() == Some(&RowCell::Blank) {
        line.pop();
    }
}

fn hint(body: &[RowCell]) -> bool {
    body.iter()
        .all(|cell| !matches!(cell, RowCell::Text { faint: false, .. }))
}

// Preserve the blank cells before the cursor. A cursor in the middle of
// visible text cannot authorize Enter.
fn end_at(body: &mut Vec<RowCell>, column: usize) -> Option<()> {
    if column < body.len() {
        return None;
    }
    body.resize(column, RowCell::Blank);
    Some(())
}

// OpenTUI puts the real cursor after the draft. A scrolled five-row
// textarea can still show the chevron. Never accept a suffix as the body.
fn cline(replay: &TerminalReplay, cursor: u16, column: u16) -> Option<Editor> {
    let bottom = cells(replay, cursor.checked_add(1)?)?;
    let margin = bottom.iter().position(|cell| *cell != RowCell::Blank)?;
    let bar = bottom.get(margin..)?;
    if !rule(bar) || bottom.len() + margin != usize::from(replay.terminal.size().1) {
        return None;
    }
    let mut footer = row_text(replay, cursor.checked_add(2)?)?;
    if footer.is_empty() {
        footer = row_text(replay, cursor.checked_add(3)?)?;
    }
    if !footer.contains('○') || !footer.contains('●') {
        return None;
    }
    let start = margin + 2;
    let end = usize::from(column).checked_sub(start)?;
    let mut lines = Vec::new();
    for row in (cursor.saturating_sub(4)..=cursor).rev() {
        let (mut line, inverse) = painted(replay, row)?;
        let first = matches!(line.get(margin), Some(RowCell::Text { text, .. }) if text == "❯");
        if inverse.is_some()
            || line
                .iter()
                .take(start)
                .enumerate()
                .any(|(i, c)| *c != RowCell::Blank && !(first && i == margin))
        {
            return None;
        }
        let mut body = if line.len() > start {
            line.split_off(start)
        } else {
            Vec::new()
        };
        if first && cells(replay, row.checked_sub(1)?)? != bottom {
            return None;
        }
        if row == cursor {
            if first && end == 0 {
                return hint(&body).then_some(Editor::Empty);
            }
            end_at(&mut body, end)?;
        }
        lines.push(body);
        if first {
            return Some(Editor::Draft {
                width: bar.len() - 2,
                lines,
            });
        }
    }
    None
}

// Ink parks the cursor one row below the Continue footer. Only the local
// chat bullet qualifies. The shell and remote modes have different markers.
fn continue_editor(replay: &TerminalReplay, cursor: u16, width: usize) -> Option<Editor> {
    if !row_text(replay, cursor.checked_sub(1)?)?.contains('◉') {
        return None;
    }
    let bottom = cursor.checked_sub(2)?;
    let border = "─".repeat(width.checked_sub(2)?);
    if row_text(replay, bottom)? != format!("╰{border}╯") {
        return None;
    }
    let mut lines: Vec<Vec<RowCell>> = Vec::new();
    let mut draft_cursor = false;
    let mut rows = (1..bottom).rev();
    while let Some(mut row) = rows.next() {
        let (mut line, mut inverse) = painted(replay, row)?;
        // Ink pads as if HT took one cell. A literal tab may push just
        // the right border onto a row of its own. No other text may spill.
        if line.len() < width && text_of(&line).trim_start_matches(' ') == "│" && inverse.is_none()
        {
            row = rows.next()?;
            (line, inverse) = painted(replay, row)?;
            if line.len() >= width {
                return None;
            }
        } else {
            if line.len() != width
                || !matches!(line.pop(), Some(RowCell::Text { text, .. }) if text == "│")
            {
                return None;
            }
            trim_padding(&mut line);
        }
        if !matches!(line.first(), Some(RowCell::Text { text, .. }) if text == "│")
            || line.get(1).is_some_and(|c| *c != RowCell::Blank)
        {
            return None;
        }
        let first = matches!(line.get(2), Some(RowCell::Text { text, .. }) if text == "●");
        let offset =
            if first && matches!(line.get(3), Some(RowCell::Text { text, .. }) if text == "▋") {
                3
            } else {
                4
            };
        if (!first && line.get(2).is_some_and(|c| *c != RowCell::Blank))
            || (offset == 4 && line.get(3).is_some_and(|c| *c != RowCell::Blank))
        {
            return None;
        }
        let mut body = if line.len() > offset {
            line.split_off(offset)
        } else {
            Vec::new()
        };
        if let Some(col) = inverse {
            if !lines.is_empty() {
                return None;
            }
            end_at(&mut body, col.checked_sub(offset)?)?;
            draft_cursor = true;
        }
        if first {
            if row_text(replay, row - 1)? != format!("╭{border}╮") {
                return None;
            }
            if let Some((RowCell::Text { text, .. }, rest)) = body.split_first()
                && text == "▋"
                && !draft_cursor
                && hint(rest)
                && lines.iter().all(|row| hint(row))
            {
                return Some(Editor::Empty);
            }
            lines.push(body);
            return Some(Editor::Draft {
                width: width.checked_sub(5)?,
                lines,
            });
        }
        lines.push(body);
    }
    None
}

// Command Code reserves four footer rows even when the shortcuts vanish.
// Its subsequent input lines start in column zero, without a hanging indent.
fn command_code(replay: &TerminalReplay, cursor: u16, width: usize) -> Option<Editor> {
    let bottom = cursor.checked_sub(5)?;
    let bar = cells(replay, bottom)?;
    if !rule(&bar) || bar.len() != width {
        return None;
    }
    let footer = cells(replay, bottom + 1)?;
    for row in bottom + 2..=cursor {
        if !cells(replay, row)?.is_empty() {
            return None;
        }
    }
    let mut lines = Vec::new();
    for row in (1..bottom).rev() {
        let (mut line, inverse) = painted(replay, row)?;
        let first = matches!(line.first(), Some(RowCell::Text { text, .. }) if text == "❯")
            && line.get(1).is_none_or(|cell| *cell == RowCell::Blank);
        if first {
            if cells(replay, row - 1)? != bar {
                return None;
            }
            line.drain(..2.min(line.len()));
            // The first glyph of the suggestion is under the inverse
            // cursor. A real draft has an inverse space at its end.
            if lines.is_empty()
                && inverse == Some(2)
                && (line.is_empty() || (line.len() > 1 && hint(&line[1..])))
            {
                return Some(Editor::Empty);
            }
            if !footer.is_empty() {
                return None;
            }
        } else if rule(&line) && line.len() == width {
            return None;
        }
        if let Some(col) = inverse {
            if !lines.is_empty() {
                return None;
            }
            end_at(&mut line, col.checked_sub(if first { 2 } else { 0 })?)?;
        }
        lines.push(line);
        if first {
            return Some(Editor::Draft {
                width: width.checked_sub(2)?,
                lines,
            });
        }
    }
    None
}
