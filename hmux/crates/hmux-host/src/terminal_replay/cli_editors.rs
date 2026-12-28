//! Editors that always need the original writer to finish the submit.
//! Read from the live cursor and the adjacent rules, never a transcript search.
use super::approval_dialog::text_of;
use super::line_reading::{Editor, RowCell};
use super::{AgentProvider, TerminalReplay};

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
    while cells.last() == Some(&RowCell::Blank) {
        cells.pop();
    }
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
    if !footer.ends_with("○ Plan ● Act (Tab)") && !footer.ends_with("● Plan ○ Act (Tab)") {
        return None;
    }
    let start = margin + 2;
    let mut lines = Vec::new();
    for row in (cursor.saturating_sub(4)..=cursor).rev() {
        let mut line = cells(replay, row)?;
        let first = matches!(line.get(margin), Some(RowCell::Text { text, .. }) if text == "❯");
        if line
            .iter()
            .take(start)
            .enumerate()
            .any(|(i, c)| *c != RowCell::Blank && !(first && i == margin))
        {
            return None;
        }
        let body = if line.len() > start {
            line.split_off(start)
        } else {
            Vec::new()
        };
        if row == cursor && usize::from(column) != start + body.len() {
            if !first
                || usize::from(column) != start
                || !matches!(
                    text_of(&body).as_str(),
                    "What can I do for you?" | "Ask anything..."
                )
            {
                return None;
            }
            return (cells(replay, row.checked_sub(1)?)? == bottom).then_some(Editor::Empty);
        }
        lines.push(body);
        if first {
            return (cells(replay, row.checked_sub(1)?)? == bottom).then_some(Editor::Draft {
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
    if !row_text(replay, cursor.checked_sub(1)?)?.ends_with("◉ Continue CLI") {
        return None;
    }
    let bottom = cursor.checked_sub(2)?;
    let border = "─".repeat(width.checked_sub(2)?);
    if row_text(replay, bottom)? != format!("╰{border}╯") {
        return None;
    }
    let mut lines = Vec::new();
    for row in (1..bottom).rev() {
        let line = cells(replay, row)?;
        if line.len() != width
            || text_of(line.get(..2)?) != "│ "
            || !matches!(line.last(), Some(RowCell::Text { text, .. }) if text == "│")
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
        if (!first && line.get(2) != Some(&RowCell::Blank))
            || (offset == 4 && line.get(3) != Some(&RowCell::Blank))
        {
            return None;
        }
        // A hard wrap uses the column immediately before the border.
        let mut body = line.get(offset..width - 1)?.to_vec();
        while body.last() == Some(&RowCell::Blank) {
            body.pop();
        }
        lines.push(body);
        if first {
            if row_text(replay, row - 1)? != format!("╭{border}╮") {
                return None;
            }
            let hint = lines
                .iter()
                .rev()
                .map(|line| text_of(line))
                .collect::<Vec<_>>()
                .join(" ");
            if hint.trim_end()
                == "▋Ask anything, @ for context, / for slash commands, ! for shell mode"
            {
                return Some(Editor::Empty);
            }
            return Some(Editor::Draft {
                width: width.checked_sub(5)?,
                lines,
            });
        }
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
    let footer = row_text(replay, bottom + 1)?;
    for row in bottom + 2..=cursor {
        if !cells(replay, row)?.is_empty() {
            return None;
        }
    }
    let mut lines = Vec::new();
    for row in (1..bottom).rev() {
        let mut line = cells(replay, row)?;
        if text_of(&line).starts_with("❯ ") {
            if cells(replay, row - 1)? != bar {
                return None;
            }
            let first = line.split_off(2);
            if !footer.is_empty() {
                return (lines.is_empty()
                    && text_of(&first) == "Ask your question..."
                    && (footer == "  ? for shortcuts"
                        || footer.starts_with("  ? for shortcuts · ")))
                .then_some(Editor::Empty);
            }
            lines.push(first);
            return Some(Editor::Draft {
                width: width.checked_sub(2)?,
                lines,
            });
        }
        if line == bar {
            return None;
        }
        lines.push(line);
    }
    None
}
