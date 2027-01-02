//! Editors that always need the original writer to finish the submit.
//! Read the nearest framed editor, never search the transcript for a draft.
use super::approval_dialog::text_of;
use super::left_message::{DeferredPaste, ExpectedPaste, PastePadding};
use super::line_reading::{DraftLayout, Editor, RowCell};
use super::{AgentProvider, ProgramStatusState, TerminalReplay, turn_rows};
use crate::local_protocol::ProgramStatusBlockedKind;
use terminal_core_ghostty::ProjectedColor;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum CliEditor {
    Cline,
    Continue,
    CommandCode,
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
    pub(super) fn deferred(self, text: &str) -> Option<DeferredPaste> {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let count = text.lines().count();
        let units = text.encode_utf16().count();
        let label = match self {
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
            _ => {
                let end = text.trim_end_matches(' ');
                let command = end.trim_start().starts_with('/');
                let last = end.split_whitespace().next_back().unwrap_or_default();
                let close_picker = match self {
                    // Cline keeps searching across tabs and newlines.
                    // Only a literal space ends a word starting with @.
                    Self::Cline => {
                        last.starts_with('/')
                            || end
                                .rsplit(' ')
                                .next()?
                                .split_whitespace()
                                .any(|word| word.starts_with('@'))
                    }
                    Self::Continue => {
                        end.encode_utf16().count() < 50
                            && end.rsplit([' ', '\n']).next()?.starts_with('@')
                    }
                    Self::CommandCode => last == "@" || (command && last == end.trim_start()),
                };
                // Continue 1.5.47 trims its slash query. A single space
                // leaves /cle selecting /clear. TextBuffer buffers a paste
                // of at least 50 UTF-16 units without invoking that picker.
                let padding = if self == Self::Continue && command && units < 50 {
                    Some(PastePadding::Inside(50 - units))
                } else if !close_picker || text.ends_with(' ') {
                    None
                } else if self == Self::CommandCode && units == 300 {
                    // Unit 301 creates a label whose expansion retains
                    // the extra space. Leave it outside the brackets.
                    Some(PastePadding::After)
                } else {
                    Some(PastePadding::Inside(1))
                };
                return (!text.trim().is_empty()).then(|| DeferredPaste {
                    expected: ExpectedPaste::CliText {
                        text: text.into_boxed_str(),
                        // Ink can drop Command Code's cursor. Its menus
                        // are checked below the lower rule instead.
                        close_picker: close_picker && self != Self::CommandCode,
                    },
                    padding,
                });
            }
        };
        Some(DeferredPaste {
            expected: ExpectedPaste::Exact(label.into_boxed_str()),
            padding: None,
        })
    }

    pub(super) fn dialog_kind(self, replay: &TerminalReplay) -> Option<ProgramStatusBlockedKind> {
        if replay.terminal.cursor_visible() {
            return None;
        }
        let (row, column) = replay.terminal.cursor_position();
        match self {
            Self::Cline
                if column == 2
                    && replay.terminal.alternate_screen()
                    && replay.terminal.bracketed_paste() =>
            {
                cline_dialog(replay, row)
            }
            Self::Continue
                if column == 0
                    && row + 1 == replay.terminal.size().0
                    && !replay.terminal.alternate_screen()
                    && !replay.terminal.bracketed_paste() =>
            {
                continue_dialog(replay, row)
            }
            Self::CommandCode
                if column == 0
                    && row + 1 == replay.terminal.size().0
                    && !replay.terminal.alternate_screen()
                    && replay.terminal.bracketed_paste() =>
            {
                command_code_dialog(replay, row)
            }
            _ => None,
        }
    }

    // Ink writes the status line last. Before that even a complete
    // line break can be in the middle of a repaint of the same box.
    pub(super) fn repainting_dialog(self, replay: &TerminalReplay) -> bool {
        let (row, column) = replay.terminal.cursor_position();
        self == Self::Continue
            && !replay.terminal.cursor_visible()
            && (row, column) != (0, 0)
            && (column != 0 || !continue_footer(replay, row))
    }

    pub(super) fn read(self, replay: &TerminalReplay) -> Option<Editor> {
        self.with_top(replay).map(|(editor, _)| editor)
    }

    // Return the top rule from the same read that verified the cursor,
    // styles and both borders. A clipped draft has no rule to read above.
    fn with_top(self, replay: &TerminalReplay) -> Option<(Editor, u16)> {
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

    pub(super) fn turn(
        self,
        replay: &TerminalReplay,
        provider: AgentProvider,
    ) -> Option<ProgramStatusState> {
        let (cursor, _) = replay.terminal.cursor_position();
        let height = replay.terminal.size().0;
        let alternate = replay.terminal.alternate_screen();
        let paste = replay.terminal.bracketed_paste();
        let (editor, top) = self.with_top(replay)?;
        let draft = match editor {
            Editor::Empty => None,
            Editor::Draft {
                layout: DraftLayout::Complete,
                lines,
                ..
            } => Some(lines.len()),
            _ => return None,
        };
        let known = match self {
            Self::Cline => {
                alternate
                    && paste
                    && height.checked_sub(cursor) == Some(5)
                    && row_text(replay, height - 1)?.ends_with(" (Shift+Tab)")
                    && row_text(replay, height - 3)?.ends_with(" (Tab)")
            }
            Self::Continue => !alternate && !paste && continue_footer(replay, cursor),
            Self::CommandCode => {
                !alternate && paste && command_code_footer(replay, top, cursor, draft)
            }
        };
        if !known {
            return None;
        }
        turn_rows::read(provider, top, |row| {
            let line = row_text(replay, row)?;
            let mut styles = Vec::new();
            let error = self == Self::Cline
                && line.starts_with(" * Error: ")
                && replay
                    .terminal
                    .row_cells_with_styles(row, Some(&mut styles))
                    .is_ok()
                && styles.get(1)?.foreground == ProjectedColor::Palette(203);
            Some((line, error))
        })
    }
}

impl TerminalReplay {
    /// A verified Continue working row contains only a spinner, a clock and
    /// key hints. Compare the transcript above it at load-sampling pace,
    /// keeping no text. For unrecognized or large screens count every write.
    pub(super) fn drawn_transcript(&self) -> Option<u64> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let (rows, cols) = self.terminal.size();
        if !self.program_status.drawn_work()
            || self.program_status.turn_state() != Some(ProgramStatusState::Working)
            || usize::from(rows) * usize::from(cols) > 32_768
        {
            return None;
        }
        let (_, CliEditor::Continue) = self.drawn_editor()? else {
            return None;
        };
        let (_, top) = CliEditor::Continue.with_top(self)?;
        let mut transcript = DefaultHasher::new();
        for row in 0..top.checked_sub(1)? {
            row_text(self, row)?.hash(&mut transcript);
        }
        Some(transcript.finish())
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

// Cline 3.0.77 parks the hidden cursor just after the spinner. The
// controls replace the composer immediately above its mode and project
// rows. At narrow widths the meter gets its own row.
fn cline_dialog(replay: &TerminalReplay, cursor: u16) -> Option<ProgramStatusBlockedKind> {
    let progress = row_text(replay, cursor)?;
    let spinner = progress.strip_prefix(' ')?.chars().next()?;
    if !('\u{2800}'..='\u{28ff}').contains(&spinner) {
        return None;
    }
    let mut rows = (cursor + 1..replay.terminal.size().0)
        .rev()
        .map(|r| row_text(replay, r));
    rows.next()??.strip_suffix(" (Shift+Tab)")?;
    rows.next()??.strip_prefix(' ')?;
    let mut mode = rows.next()??;
    if mode.starts_with(" █") {
        mode = rows.next()??;
    }
    mode.strip_suffix(" (Tab)")?.split_once(" ● ")?;
    let mut controls = rows
        .take(10)
        .filter_map(|line| line.filter(|s| !s.is_empty()));
    let last = controls.next()?;
    if progress
        .strip_prefix(' ')?
        .strip_prefix(spinner)?
        .starts_with(" ask_question(")
    {
        last.strip_suffix("...")?;
        let options = std::iter::once(last)
            .chain(controls)
            .take_while(|line| line.starts_with("  "));
        return (options.filter(|line| line.starts_with("  > ")).count() == 1)
            .then_some(ProgramStatusBlockedKind::Question);
    }
    last.strip_prefix("  [y] ")?.split_once("   [n] ")?;
    controls.next()?.strip_prefix("   ")?;
    Some(ProgramStatusBlockedKind::Permission)
}

fn rule(row: &[RowCell]) -> bool {
    row.len() >= 8
        && row
            .iter()
            .all(|cell| matches!(cell, RowCell::Text { text, .. } if text == "─"))
}

// Compare only the glyphs the Host wrote. Indentation, wraps, tabs and
// padding belong to the renderer. When closing a picker we also need proof
// that the cursor passed the separator, even if the words already match.
pub(super) fn matches_text(lines: &[Vec<RowCell>], text: &str, close_picker: bool) -> bool {
    if close_picker && lines.first().and_then(|row| row.last()) != Some(&RowCell::Blank) {
        return false;
    }
    lines
        .iter()
        .rev()
        .flatten()
        .filter_map(|cell| match cell {
            RowCell::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .flat_map(str::chars)
        .filter(|c| !c.is_whitespace())
        .eq(text.chars().filter(|c| !c.is_whitespace()))
}

// The cursor in Ink is a single inverse cell, often a space. Retain it
// before trimming the unused right-hand padding. Only these three readers
// treat a muted foreground like dim text. Other providers use SGR 2 alone.
pub(super) fn painted(replay: &TerminalReplay, row: u16) -> Option<(Vec<RowCell>, Option<usize>)> {
    let mut styles = Vec::new();
    let mut line = replay
        .terminal
        .row_cells_with_styles(row, Some(&mut styles))
        .ok()?;
    const INVERSE: u16 = 1 << 4;
    let mut cursor = None;
    for (i, (cell, style)) in line.iter_mut().zip(styles).enumerate() {
        if style.flags & INVERSE != 0 && *cell != RowCell::WideTail {
            if cursor.is_some() {
                return None;
            }
            cursor = Some(i);
        }
        if let RowCell::Text { faint, .. } = cell {
            *faint |= match style.foreground {
                ProjectedColor::Palette(8) => true,
                ProjectedColor::Rgb(r, g, b) => {
                    // OpenTUI blends its placeholder toward the background.
                    // Command Code uses the same muted tone as its rules.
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

pub(super) fn hint(body: &[RowCell]) -> bool {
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

// A Cline completion box can sit against either rule. The selected row
// can still be present in the frame that first shows the trailing space.
fn cline_picker(replay: &TerminalReplay, rule: u16, step: i16) -> bool {
    let mut row = rule;
    while let Some(next) = row.checked_add_signed(step) {
        let Some(line) = row_text(replay, next) else {
            break;
        };
        let line = line.trim_start();
        if line.starts_with("│ ❯") {
            return true;
        }
        if !(line.starts_with('│') || (row == rule && line.starts_with(['╭', '╰']))) {
            break;
        }
        row = next;
    }
    false
}

// Cline 3.0.77 keeps the chevron when its five-row textarea scrolls.
// Its wrap width includes the column that can extend past the right edge.
fn cline(replay: &TerminalReplay, cursor: u16, column: u16) -> Option<(Editor, u16)> {
    let bottom = cells(replay, cursor.checked_add(1)?)?;
    let margin = bottom.iter().position(|cell| *cell != RowCell::Blank)?;
    let bar = bottom.get(margin..)?;
    if !rule(bar) || (bottom.len() + margin).abs_diff(usize::from(replay.terminal.size().1)) > 1 {
        return None;
    }
    let start = margin + 2;
    let end = usize::from(column).checked_sub(start)?;
    let mut lines = Vec::new();
    for row in (1..=cursor).rev() {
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
        if first
            && (cells(replay, row - 1)? != bottom
                || cline_picker(replay, row - 1, -1)
                || cline_picker(replay, cursor + 1, 1))
        {
            return None;
        }
        if row == cursor {
            if first && end == 0 {
                return hint(&body).then_some((Editor::Empty, row - 1));
            }
            end_at(&mut body, end)?;
        }
        lines.push(body);
        if first {
            let (width, layout) = if lines.len() == 5 {
                let at_edge = bottom.len() == usize::from(replay.terminal.size().1);
                let layout = if at_edge {
                    DraftLayout::ClineAtEdge
                } else {
                    DraftLayout::FullViewport
                };
                (bar.len() - 1, layout)
            } else {
                (bar.len() - 2, DraftLayout::Complete)
            };
            return Some((
                Editor::Draft {
                    width,
                    layout,
                    lines,
                },
                row - 1,
            ));
        }
    }
    None
}

// With no side margin, a hard-wrapped word loses the last cell of
// each full row. Only single-cell ASCII has unambiguous offsets. Compare
// every painted cell at its original offset, including the entire last row.
pub(super) fn cline_edge_matches(text: &str, width: usize, lines: &[Vec<RowCell>]) -> bool {
    if !text.bytes().all(|byte| byte.is_ascii_graphic()) {
        return false;
    }
    let rows = text.as_bytes().chunks(width);
    rows.len() > lines.len()
        && lines
            .iter()
            .zip(rows.rev())
            .enumerate()
            .all(|(i, (line, row))| {
                let visible = if i == 0 { row } else { &row[..width - 1] };
                line.len() == visible.len() && line.iter().zip(visible).all(|(cell, byte)| {
                    matches!(cell, RowCell::Text { text, faint: false, .. } if text.as_bytes() == [*byte])
                })
            })
}

// Ink parks the terminal cursor below a variable amount of status text.
// Take the nearest frame only. A second cursor, selection or partial box
// below it makes an older frame unsafe to use.
fn ink_bottom(
    replay: &TerminalReplay,
    cursor: u16,
    editor: CliEditor,
) -> Option<(u16, Vec<RowCell>)> {
    for row in (1..cursor).rev() {
        let (line, inverse) = painted(replay, row)?;
        if inverse.is_some() {
            return None;
        }
        if rule(&line) || matches!(line.first(), Some(RowCell::Text { text, .. }) if text == "╰")
        {
            return Some((row, line));
        }
        let raw = text_of(&line);
        let text = raw.trim_start();
        // Command Code indents CommandMenu by one cell and its status
        // line by two. A directory and a right-aligned item can otherwise
        // look just like a command and its description.
        let slash_choice = if editor == CliEditor::CommandCode {
            raw.starts_with(" /")
        } else {
            text.strip_prefix('/')
                .and_then(|choice| choice.split_once("  "))
                .is_some_and(|(command, _)| !command.contains('/'))
        };
        if text.starts_with(['❯', '│', '╭', '▋'])
            || text.starts_with("↑/↓")
            || text.starts_with("↑↓")
            || slash_choice
        {
            return None;
        }
    }
    None
}

fn continue_footer(replay: &TerminalReplay, cursor: u16) -> bool {
    // Ink puts the project and context on the left. Only the local
    // badge on the right identifies the footer. It can wrap at the space
    // before CLI, keeping both parts in the same column.
    let width = usize::from(replay.terminal.size().1);
    let ends = |above, label: &str, padding| {
        cursor
            .checked_sub(above)
            .and_then(|row| cells(replay, row))
            .is_some_and(|line| line.len() + padding == width && text_of(&line).ends_with(label))
    };
    ends(1, " ◉ Continue CLI", 2) || (ends(2, " ◉ Continue", 3) && ends(1, " CLI", 10))
}

// Continue 1.5.47 replaces the input box with the choices. Ink can
// clip the top, so read up from the local status line. A narrow box
// wraps labels and puts some shortcut hints on a continuation row.
fn continue_dialog(replay: &TerminalReplay, cursor: u16) -> Option<ProgramStatusBlockedKind> {
    let width = usize::from(replay.terminal.size().1);
    if !continue_footer(replay, cursor) || !row_text(replay, cursor)?.is_empty() {
        return None;
    }
    let (bottom, edge) = ink_bottom(replay, cursor, CliEditor::Continue)?;
    if text_of(&edge) != format!("╰{}╯", "─".repeat(width.checked_sub(2)?)) {
        return None;
    }
    let mut lines = Vec::new();
    for row in (0..bottom).rev() {
        let line = row_text(replay, row)?;
        let Some(body) = line.strip_prefix("│  ").and_then(|s| s.strip_suffix("  │")) else {
            break;
        };
        lines.push(body.trim_end().to_owned());
    }
    // Both controls have an empty row above the lower border.
    if !lines.first()?.is_empty() {
        return None;
    }
    lines.reverse();
    let mut choices = lines.iter().filter(|s| !s.is_empty());
    if lines.iter().rev().nth(1)?.starts_with("↑/↓ ") {
        choices.find(|s| s.starts_with("? "))?;
        return (choices.filter(|s| s.starts_with("  ❯ ")).count() == 1)
            .then_some(ProgramStatusBlockedKind::Question);
    }
    let options = lines.iter().rposition(|s| s.ends_with("(tab)"))?;
    let controls = &lines[options..];
    let keys = controls.iter().filter_map(|line| {
        line.split_whitespace()
            .last()
            .filter(|s| s.starts_with('('))
    });
    (keys.eq(["(tab)", "(shift+tab)", "(esc)"])
        && controls.iter().filter(|s| s.starts_with("> ")).count() == 1)
        .then_some(ProgramStatusBlockedKind::Permission)
}

// Only the local chat bullet qualifies. Shell and remote modes have
// different markers.
fn continue_editor(replay: &TerminalReplay, cursor: u16, width: usize) -> Option<(Editor, u16)> {
    let (bottom, edge) = ink_bottom(replay, cursor, CliEditor::Continue)?;
    let border = "─".repeat(width.checked_sub(2)?);
    if text_of(&edge) != format!("╰{border}╯") {
        return None;
    }
    let mut lines: Vec<Vec<RowCell>> = Vec::new();
    let mut draft_cursor = false;
    let mut rows = (0..bottom).rev();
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
            // A full row can leave a spare blank line inside the box.
            if draft_cursor || lines.iter().any(|row| !row.is_empty()) {
                return None;
            }
            lines.clear();
            end_at(&mut body, col.checked_sub(offset)?)?;
            draft_cursor = true;
        }
        if first {
            if row_text(replay, row.checked_sub(1)?)? != format!("╭{border}╮") {
                return None;
            }
            if let Some((RowCell::Text { text, .. }, rest)) = body.split_first()
                && text == "▋"
                && !draft_cursor
                && hint(rest)
                && lines.iter().all(|row| hint(row))
            {
                return Some((Editor::Empty, row - 1));
            }
            if !draft_cursor {
                return None;
            }
            lines.push(body);
            return Some((
                Editor::Draft {
                    width: width.checked_sub(5)?,
                    lines,
                    layout: DraftLayout::Complete,
                },
                row - 1,
            ));
        }
        lines.push(body);
    }
    // Without a top border or bullet, every row through row zero must
    // still be inside the box. A full wrap parks the cursor on a new row.
    let width = width.checked_sub(5)?;
    if !draft_cursor {
        return None;
    }
    if lines.first().is_some_and(Vec::is_empty) && lines.get(1)?.len() == width {
        lines.remove(0);
    }
    // A word ending exactly at the border moves the separator to
    // the following row. The shared matcher counts it between rows.
    for i in 1..lines.len() {
        if lines[i].len() == width
            && matches!(
                lines[i - 1].as_slice(),
                [RowCell::Blank, RowCell::Text { .. }, ..]
            )
        {
            lines[i - 1].remove(0);
        }
    }
    Some((
        Editor::Scrolled {
            width,
            cursor: lines.first()?.len(),
            lines,
        },
        0,
    ))
}

// The shortcuts disappear beside a draft. The model and permission
// rows are optional, but must occupy their slots below the lower rule.
fn command_code_footer(
    replay: &TerminalReplay,
    top: u16,
    cursor: u16,
    draft: Option<usize>,
) -> bool {
    let bottom = top + 1 + draft.unwrap_or(1) as u16;
    matches!(cursor.checked_sub(bottom), Some(5..=7))
        && row_text(replay, cursor - 4).is_some_and(|line| {
            if draft.is_some() {
                line.is_empty()
            } else {
                line.starts_with("  ? for shortcuts")
            }
        })
        && (bottom + 1..cursor - 4)
            .all(|row| row_text(replay, row).is_some_and(|line| line.starts_with("  ")))
}

// Command Code 1.100.3 leaves the cursor on an empty row under its
// numbered menu. Questions have a progress strip above the choices,
// and a sequence adds a wrapping shortcut line below them.
fn command_code_dialog(replay: &TerminalReplay, cursor: u16) -> Option<ProgramStatusBlockedKind> {
    if !row_text(replay, cursor)?.is_empty() {
        return None;
    }
    let mut lines = Vec::new();
    for row in (0..cursor).rev() {
        let line = row_text(replay, row)?;
        if line.starts_with('─') {
            break;
        }
        lines.push(line);
    }
    lines.reverse();
    let rows = lines.as_slice();
    let rows = if rows.last()?.is_empty() {
        &rows[..rows.len() - 1]
    } else {
        rows
    };
    let start = rows
        .iter()
        .rposition(|s| s.starts_with("❯ 1. ") || s.starts_with("  1. "))?;
    let (head, options) = rows.split_at(start);
    if !head.last()?.is_empty() {
        return None;
    }
    let end = options
        .iter()
        .position(String::is_empty)
        .unwrap_or(options.len());
    let (choices, footer) = options.split_at(end);
    let mut number = 0;
    let mut selected = 0;
    for line in choices {
        let label = line.trim_start_matches([' ', '❯']);
        if let Some((digit, _)) = label.split_once(". ")
            && digit.len() == 1
            && digit.as_bytes()[0].is_ascii_digit()
        {
            number += 1;
            if digit.as_bytes()[0] != b'0' + number {
                return None;
            }
            selected += usize::from(line.starts_with("❯ "));
        }
    }
    if selected != 1 {
        return None;
    }
    if let [_, nav, ..] = footer
        && number == 3
        && nav.starts_with("↑/↓ ")
        && nav.contains(" · enter ")
        && footer.len() <= 3
    {
        let shell = nav.contains(" · ctrl+e") && head.iter().any(|line| line.contains("[ctrl+e]"));
        return (shell || choices.iter().any(|line| line.ends_with("[shift+tab]")))
            .then_some(ProgramStatusBlockedKind::Permission);
    }

    // The rule and its blank row may both have scrolled off. Completed
    // steps precede exactly one current step. Review is always last.
    let strip = if head.first()?.is_empty() {
        head.get(1)?
    } else {
        head.first()?
    };
    let mut steps = strip.split(" | ").skip_while(|step| step.starts_with("✔ "));
    steps.next()?.strip_prefix("● ")?;
    let Some(next) = steps.next() else {
        return (strip.starts_with("✔ ")
            && number == 2
            && matches!(footer, [_, back] if back.starts_with("← ")))
        .then_some(ProgramStatusBlockedKind::Question);
    };
    next.strip_prefix("◯ ")?;
    if !steps.all(|step| step.starts_with("◯ ")) || number < 3 || !choices.last()?.ends_with("...")
    {
        return None;
    }
    if !footer.is_empty() {
        let hints = footer[1..].join(" ");
        let mut keys = hints.split('|').map(str::trim);
        keys.next()?.strip_prefix("Enter ")?;
        keys.nth(1)?.strip_prefix("1-9 ")?;
        keys.next_back()?.strip_prefix("Esc ")?;
    }
    Some(ProgramStatusBlockedKind::Question)
}

fn command_code(replay: &TerminalReplay, cursor: u16, width: usize) -> Option<(Editor, u16)> {
    let (bottom, bar) = ink_bottom(replay, cursor, CliEditor::CommandCode)?;
    if !rule(&bar) || bar.len() != width {
        return None;
    }
    let mut lines = Vec::new();
    for row in (1..bottom).rev() {
        let (mut line, inverse) = painted(replay, row)?;
        let first = matches!(line.first(), Some(RowCell::Text { text, .. }) if text == "❯")
            && line.get(1).is_none_or(|cell| *cell == RowCell::Blank);
        if first {
            let top = cells(replay, row - 1)?;
            if top.len() != width || !rule(&top) {
                return None;
            }
            line.drain(..2.min(line.len()));
            // The first glyph of the suggestion is under the inverse
            // cursor. Never infer an empty editor without that cursor.
            if lines.is_empty()
                && inverse == Some(2)
                && (line.is_empty() || (line.len() > 1 && hint(&line[1..])))
            {
                return Some((Editor::Empty, row - 1));
            }
        } else if rule(&line) && line.len() == width {
            return None;
        }
        // Ink can lose the inverse span when wrapWithIndent splits it.
        // The two rules and marker delimit the draft. Enter still needs
        // every glyph of the expected paste, and a visible cursor must end it.
        if let Some(col) = inverse {
            if !lines.is_empty() {
                return None;
            }
            end_at(&mut line, col.checked_sub(if first { 2 } else { 0 })?)?;
        }
        lines.push(line);
        if first {
            if inverse.is_none() && lines.iter().all(Vec::is_empty) {
                return None;
            }
            return Some((
                Editor::Draft {
                    width: width.checked_sub(2)?,
                    lines,
                    layout: DraftLayout::Complete,
                },
                row - 1,
            ));
        }
    }
    None
}
