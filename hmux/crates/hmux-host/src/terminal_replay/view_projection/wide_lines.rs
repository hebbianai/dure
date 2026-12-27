//! Every row of a line with wide characters is reached by scrolling, at every
//! width, and shows the text the program printed.

use terminal_state_protocol::{FindStep, RowTermination, ViewportFrame, terminal_state_record};

use super::tests::{apply_find_intent, print_lines, replay_of, wait_for_cold_storage};
use super::*;
use crate::terminal_replay::cold_history::ColdMoveStep;

const VIEW_ROWS: usize = 8;
/// More than one scroll of 2,048 rows, on both sides of the lines under test.
const LINES_BEFORE: usize = 2_100;
/// Enough for the lines before these to leave the terminal for cold history.
const LINES_AFTER: usize = 7_000;

/// One row as the terminal wraps it.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Row {
    line: u64,
    offset: u32,
    span: u32,
    wraps: bool,
    text: String,
}

/// The rows `lines` wrap into at `columns`; the first line has id 1.
fn wrapped<'a>(lines: impl IntoIterator<Item = &'a str>, columns: u32) -> Vec<Row> {
    let mut rows = Vec::new();
    for (line, text) in (1..).zip(lines) {
        let mut row = Row {
            line,
            offset: 0,
            span: 0,
            wraps: false,
            text: String::new(),
        };
        for character in text.chars() {
            let width = if character.is_ascii() { 1 } else { 2 };
            if row.span + width > columns {
                let next = Row {
                    offset: row.offset + row.span,
                    span: 0,
                    text: String::new(),
                    ..row
                };
                row.wraps = true;
                rows.push(std::mem::replace(&mut row, next));
            }
            row.span += width;
            row.text.push(character);
        }
        rows.push(row);
    }
    rows
}

/// The rows of a frame, which must be one the Host sends as it is.
fn shown(frame: &ViewportFrame) -> Vec<Row> {
    let tables = frame.tables.as_ref().unwrap();
    frame
        .rows
        .iter()
        .map(|row| {
            let wraps = row.termination == RowTermination::SoftWrap as i32;
            let mut text: String = row
                .cells
                .iter()
                .map(|cell| tables.graphemes[cell.grapheme_index as usize].text.as_str())
                .collect();
            let mut span = row.logical_cell_span;
            if !wraps {
                // The terminal pads the last row of a line, cold history doesn't.
                let padding = text.len() - text.trim_end().len();
                text.truncate(text.len() - padding);
                span -= u32::try_from(padding).unwrap();
            }
            Row {
                line: row.logical_line_id,
                offset: row.logical_cell_offset,
                span,
                wraps,
                text,
            }
        })
        .collect()
}

fn exact_frame(
    source: &CapturedViewportSource,
    projection: &mut ViewProjection,
) -> Result<ViewportFrame, TerminalReplayError> {
    projection.pending_local_change = true;
    let record = source
        .capture_latest_viewport_frame(projection)?
        .expect("a changed view has a frame")
        .finish_exact()?;
    let Some(terminal_state_record::Body::ViewportFrame(frame)) = record.body else {
        panic!("a view is a viewport frame");
    };
    Ok(*frame)
}

fn capture(replay: &mut TerminalReplay, projection: &ViewProjection) -> CapturedViewportSource {
    let request = projection.capture_request().unwrap();
    replay
        .capture_viewport_source(std::slice::from_ref(&request), usize::MAX)
        .unwrap()
}

fn parked_at(replay: &mut TerminalReplay, line: u64, offset: u32) -> ViewProjection {
    let mut projection = replay.attach_view_projection().unwrap();
    projection.follow_tail = false;
    projection.anchor_status = ViewportAnchorStatus::Anchored;
    projection.anchor_buffer = Some(BufferId::Normal as i32);
    projection.anchor_logical = Some(LogicalCellAnchor {
        logical_line_id: line,
        logical_cell_offset: offset,
    });
    projection
}

fn cold_lines_end(replay: &TerminalReplay) -> u64 {
    replay
        .history_transfer
        .store()
        .capture_projection_source()
        .unwrap()
        .visible_history_state()
        .end_boundary
        .as_ref()
        .and_then(|boundary| boundary.adjacent_anchor)
        .map_or(0, |anchor| anchor.logical_line_id)
}

/// A terminal with `lines` in cold history, between short ones.
struct History {
    replay: TerminalReplay,
    lines: Vec<String>,
}

impl History {
    fn new(columns: u16, lines: &[String]) -> Self {
        let mut replay = replay_of(VIEW_ROWS as u16, columns);
        print_lines(&mut replay, LINES_BEFORE, "before");
        for line in lines {
            print_long_line(&mut replay, line);
        }
        print_lines(&mut replay, LINES_AFTER, "after");
        wait_for_cold_storage(&mut replay);
        let mut all = vec!["before".to_string(); LINES_BEFORE];
        all.extend_from_slice(lines);
        all.resize(all.len() + LINES_AFTER, "after".into());
        let end = (LINES_BEFORE + lines.len()) as u64;
        assert!(
            cold_lines_end(&replay) > end + 100,
            "the lines must be cold"
        );
        Self { replay, lines: all }
    }

    /// A view just below the lines under test.
    fn view(&mut self, columns: u32) -> View {
        let below = self.lines.len() - LINES_AFTER + 11;
        self.view_at(columns, below as u64, 0)
    }

    fn view_at(&mut self, columns: u32, line: u64, offset: u32) -> View {
        let projection = parked_at(&mut self.replay, line, offset);
        let source = capture(&mut self.replay, &projection);
        let rows = wrapped(self.lines.iter().map(String::as_str), columns);
        let at = rows
            .iter()
            .rposition(|row| (row.line, row.offset) <= (line, offset))
            .unwrap();
        let mut view = View {
            source,
            projection,
            rows,
            at,
            name: format!("{columns} columns"),
        };
        view.scroll(0);
        view
    }
}

/// The short lines around are printed a block at a time, this one whole.
fn print_long_line(replay: &mut TerminalReplay, line: &str) {
    let characters: Vec<char> = line.chars().collect();
    for part in characters.chunks(8_000) {
        let part: String = part.iter().collect();
        replay.ingest_output(part.as_bytes()).unwrap();
    }
    replay.ingest_output(b"\r\n").unwrap();
}

/// A view and the row it must show at its top.
struct View {
    source: CapturedViewportSource,
    projection: ViewProjection,
    rows: Vec<Row>,
    at: usize,
    name: String,
}

impl View {
    /// Scrolls `rows` up, or down when negative, and compares every row shown.
    fn scroll(&mut self, rows: i32) {
        let from = self.at;
        self.at = from.checked_add_signed(-(rows as isize)).unwrap_or(0);
        self.projection.pending_scroll_rows = i64::from(rows);
        let frame = exact_frame(&self.source, &mut self.projection).unwrap_or_else(|error| {
            panic!(
                "{}: {rows} rows from {:?}: {error}",
                self.name, self.rows[from]
            )
        });
        assert_eq!(
            shown(&frame),
            self.rows[self.at..self.at + VIEW_ROWS],
            "{}: {rows} rows from {:?}",
            self.name,
            self.rows[from]
        );
        assert!(!frame.content_reduced);
        assert_eq!(frame.has_more_before, self.at != 0, "{}", self.name);
    }

    /// Scrolls up past every line under test and back to where it started.
    fn there_and_back(&mut self, step: i32) {
        let start = self.at;
        let mut steps = 0;
        while self.rows[self.at].line > LINES_BEFORE as u64 - 3 {
            self.scroll(step);
            steps += 1;
        }
        for _ in 0..steps {
            self.scroll(-step);
        }
        assert_eq!(self.at, start);
    }
}

fn a_long_wide_line_is_scrolled_through(characters: usize) {
    let mut history = History::new(80, &["\u{754c}".repeat(characters)]);
    let mut view = history.view(80);
    for step in [1, 40, 2_048] {
        view.there_and_back(step);
    }
}

#[test]
fn every_row_of_4_000_wide_characters_is_reached_up_and_down() {
    a_long_wide_line_is_scrolled_through(4_000);
}

#[test]
fn every_row_of_20_000_wide_characters_is_reached_up_and_down() {
    a_long_wide_line_is_scrolled_through(20_000);
}

/// Narrow and wide characters, so that at most widths some wide character
/// doesn't fit at the end of a row, and short lines of the same.
fn mixed_lines() -> Vec<String> {
    let mut lines = Vec::new();
    for unit in [
        "a\u{754c}",
        "\u{754c}",
        "ab\u{754c}\u{754c}c\u{754c}",
        "\u{754c}abc ",
    ] {
        lines.push(format!("{}.", unit.repeat(600)));
        lines.push(format!("{}.", unit.repeat(40)));
        lines.push("short".into());
        lines.extend(["".into(), "".into()]);
    }
    lines.push(format!("{}.", "narrow".repeat(200)));
    lines.push("\u{754c}".into());
    lines
}

#[test]
fn every_row_of_mixed_lines_is_reached_at_each_width() {
    for columns in [80, 77, 61] {
        let mut view = History::new(columns, &mixed_lines()).view(columns.into());
        for step in [1, 40, 2_048] {
            view.there_and_back(step);
        }
    }
}

#[test]
fn every_row_of_mixed_lines_is_reached_after_a_resize() {
    for (printed, columns) in [(80, 77), (80, 61), (77, 80), (61, 120), (80, 7)] {
        let mut history = History::new(printed, &mixed_lines());
        history.replay.resize(VIEW_ROWS as u16, columns).unwrap();
        let mut view = history.view(columns.into());
        view.name = format!("{printed} to {columns} columns");
        for step in [1, 40, 2_048] {
            view.there_and_back(step);
        }
    }
}

/// The top row of a view inside a long line is no row at another width. The
/// view then starts at the row that holds its first character.
#[test]
fn a_view_inside_a_wide_line_stays_there_through_a_resize() {
    let mut history = History::new(80, &mixed_lines());
    for columns in [77, 61, 80] {
        history.replay.resize(VIEW_ROWS as u16, columns).unwrap();
        for line in [1, 6, 11, 16] {
            let rows = wrapped([mixed_lines()[line - 1].as_str()], 80);
            let offset = rows[rows.len() - 2].offset;
            let line = (LINES_BEFORE + line) as u64;
            for step in [1, -1, 9, 40] {
                let mut view = history.view_at(columns.into(), line, offset);
                let start = view.at;
                for rows in [step, step, -step, -step] {
                    view.scroll(rows);
                }
                assert_eq!(view.at, start);
            }
        }
    }
}

/// A narrow line may start anywhere in a view after a resize. The text of the
/// rows still follows on without a gap.
#[test]
fn a_view_inside_a_narrow_line_shows_its_text_whole_after_a_resize() {
    let line: String = ('a'..='z').cycle().take(1_200).collect();
    let mut history = History::new(80, std::slice::from_ref(&line));
    for columns in [77, 61, 120] {
        history.replay.resize(VIEW_ROWS as u16, columns).unwrap();
        for offset in [80, 400] {
            let mut view = parked_at(&mut history.replay, LINES_BEFORE as u64 + 1, offset);
            let frame = exact_frame(&capture(&mut history.replay, &view), &mut view).unwrap();
            let expected = wrapped([&line[offset as usize..]], columns.into());
            let text = |rows: &[Row]| rows.iter().map(|row| row.text.clone()).collect::<Vec<_>>();
            let end = expected.len().min(VIEW_ROWS);
            assert_eq!(
                text(&shown(&frame))[..end],
                text(&expected)[..end],
                "{columns} columns from {offset}"
            );
        }
    }
}

/// A program can erase a row and leave it wrapped. After a resize its blanks are
/// rows of their own, and scrolling up one row at a time goes past them.
#[test]
fn one_row_at_a_time_goes_past_erased_rows_after_a_resize() {
    let mut replay = replay_of(VIEW_ROWS as u16, 80);
    print_lines(&mut replay, 100, "before");
    let erased = format!("{}\x1b[A\x1b[80G\x1b[1K\x1b[B\r\x1b[K\r\n", "x".repeat(81));
    replay.ingest_output(erased.as_bytes()).unwrap();
    print_lines(&mut replay, LINES_AFTER, "after");
    wait_for_cold_storage(&mut replay);
    assert!(cold_lines_end(&replay) > 200);
    replay.resize(VIEW_ROWS as u16, 40).unwrap();

    let mut view = parked_at(&mut replay, 102, 0);
    let source = capture(&mut replay, &view);
    let mut place = (102, 0);
    let mut blank_rows = 0;
    while place > (100, 0) {
        view.pending_scroll_rows = 1;
        let top = shown(&exact_frame(&source, &mut view).unwrap()).swap_remove(0);
        assert!((top.line, top.offset) < place, "stuck at {place:?}");
        place = (top.line, top.offset);
        if top.line == 101 {
            assert_eq!(top.text.trim_end(), "");
            blank_rows += 1;
        }
    }
    assert_eq!(place, (100, 0));
    assert!(blank_rows > 1, "{blank_rows}");
}

/// The rows of a line are found once, in steps that each read a bounded part
/// of the line and then let go of the store. After that no step reads it again.
#[test]
fn the_last_row_of_a_long_wide_line_is_found_in_bounded_steps_and_remembered() {
    let mut history = History::new(80, &["\u{754c}".repeat(20_000)]);
    let line = LINES_BEFORE as u64 + 1;
    let mut view = parked_at(&mut history.replay, line, 0);
    let source = capture(&mut history.replay, &view);
    exact_frame(&source, &mut view).unwrap();
    let geometry = viewport_geometry(&source.source, VIEW_ROWS as u16).unwrap();
    let cold = history
        .replay
        .history_transfer
        .store()
        .capture_projection_source()
        .unwrap();
    let last_row = LogicalCellAnchor {
        logical_line_id: line,
        logical_cell_offset: 499 * 80,
    };
    let mut searches = Vec::new();
    for _ in 0..2 {
        let mut anchor = cold
            .resolve_anchor(LogicalCellAnchor {
                logical_line_id: line + 1,
                logical_cell_offset: 0,
            })
            .unwrap_or_else(|_| panic!("the line below must be cold"));
        let mut searched = 0;
        loop {
            let step = anchor
                .move_rows_step(-1, &geometry)
                .unwrap_or_else(|_| panic!("the last row must be reachable"));
            let work = anchor.take_pending_work();
            assert!(work.index_nodes_visited <= 256, "{work:?}");
            assert!(work.chunks_visited <= 4, "{work:?}");
            assert!(work.cells_visited <= 128 * 1024, "{work:?}");
            match step {
                ColdMoveStep::Searched => searched += 1,
                step => {
                    assert_eq!(step, ColdMoveStep::Moved(-1));
                    break;
                }
            }
        }
        assert_eq!(anchor.logical_anchor(), Some(last_row));
        searches.push(searched);
    }
    assert!((40..=60).contains(&searches[0]), "{searches:?}");
    assert_eq!(searches[1], 0);
}

/// The Host copies the hot rows first and moves the view afterwards.
#[test]
fn every_row_is_reached_when_history_goes_cold_after_the_copy() {
    for columns in [80, 77] {
        let mut history = History::new(columns, &mixed_lines());
        let mut view = history.view(columns.into());
        view.name += ", later history";
        let before = cold_lines_end(&history.replay);
        print_lines(&mut history.replay, 2_000, "later");
        wait_for_cold_storage(&mut history.replay);
        assert!(cold_lines_end(&history.replay) > before);
        for step in [1, 40, 2_048] {
            view.there_and_back(step);
        }
    }
}

/// A row keeps its place and its text when its line leaves the terminal.
#[test]
fn a_view_inside_a_wide_line_shows_the_same_rows_once_the_line_is_cold() {
    for columns in [80, 77, 61] {
        let mut replay = replay_of(VIEW_ROWS as u16, columns);
        let lines = mixed_lines();
        for line in &lines {
            print_long_line(&mut replay, line);
        }
        print_lines(&mut replay, 40, "after");
        let rows = wrapped(lines.iter().map(String::as_str), columns.into());
        let inside: Vec<usize> = (0..rows.len()).step_by(7).collect();
        let mut views: Vec<_> = inside
            .iter()
            .map(|at| parked_at(&mut replay, rows[*at].line, rows[*at].offset))
            .collect();
        let mut compare = |replay: &mut TerminalReplay| {
            for (at, view) in inside.iter().zip(&mut views) {
                let frame = exact_frame(&capture(replay, view), view).unwrap();
                let end = rows.len().min(at + VIEW_ROWS);
                assert_eq!(
                    shown(&frame)[..end - at],
                    rows[*at..end],
                    "{columns} columns"
                );
            }
        };
        compare(&mut replay);
        print_lines(&mut replay, LINES_AFTER, "after");
        wait_for_cold_storage(&mut replay);
        assert!(cold_lines_end(&replay) > lines.len() as u64);
        compare(&mut replay);
    }
}

/// A match and a link that go on after a wide character that didn't fit are
/// whole, in the terminal and in cold history.
#[test]
fn a_match_and_a_link_reach_over_a_wide_character_that_does_not_fit() {
    const ADDRESS: &str = "https://example.invalid/wide";
    // Column 80 stays empty: the character after 79 columns needs two.
    let lead = "x".repeat(77);
    let mut replay = replay_of(VIEW_ROWS as u16, 80);
    replay
        .ingest_output(
            format!("{lead}\x1b]8;;{ADDRESS}\x1b\\\u{ac00}\u{b098}\u{b2e4}\x1b]8;;\x1b\\.\r\n")
                .as_bytes(),
        )
        .unwrap();
    print_lines(&mut replay, 20, "after");
    for cold in [false, true] {
        if cold {
            print_lines(&mut replay, LINES_AFTER, "after");
            wait_for_cold_storage(&mut replay);
            assert!(cold_lines_end(&replay) > 1);
        }
        let mut projection = replay.attach_view_projection().unwrap();
        exact_frame(&capture(&mut replay, &projection), &mut projection).unwrap();
        apply_find_intent(
            &mut replay,
            &mut projection,
            1,
            "\u{ac00}\u{b098}\u{b2e4}",
            FindStep::Restart,
        );
        let frame = exact_frame(&capture(&mut replay, &projection), &mut projection).unwrap();
        assert_eq!(
            shown(&frame)[..2],
            wrapped([format!("{lead}\u{ac00}\u{b098}\u{b2e4}.").as_str()], 80),
            "cold: {cold}"
        );
        let highlights: Vec<_> = frame
            .find
            .as_ref()
            .unwrap()
            .highlights
            .iter()
            .map(|highlight| (highlight.row, highlight.start_column, highlight.end_column))
            .collect();
        assert_eq!(highlights, [(0, 77, 79), (1, 0, 4)], "cold: {cold}");

        let tables = frame.tables.as_ref().unwrap();
        let linked: String = frame
            .rows
            .iter()
            .flat_map(|row| &row.cells)
            .filter(|cell| {
                let link = tables.styles[cell.style_index as usize].hyperlink_index;
                link != 0 && tables.hyperlinks[link as usize - 1].uri == ADDRESS
            })
            .map(|cell| tables.graphemes[cell.grapheme_index as usize].text.as_str())
            .collect();
        assert_eq!(linked, "\u{ac00}\u{b098}\u{b2e4}", "cold: {cold}");
    }
}
