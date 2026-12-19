//! A view is shown whatever its size and content: within the memory the Host
//! spends on one view, and within what one frame may carry.

use std::fmt::Write as _;

use terminal_core_ghostty::PROJECTED_LINK_BYTES;
use terminal_state_protocol::{
    MAX_TABLE_ENTRIES, MAX_VIEWPORT_FRAME_BYTES, ProtocolError, TerminalStateRecord, ViewportFrame,
    encode_record, terminal_state_record,
};

use super::ViewProjection;
use super::random_output::RandomOutput;
use crate::local_protocol::SessionFence;
use crate::terminal_replay::{TerminalReplay, TerminalReplayError, TerminalReplayLimits};

/// What hmux-runtime spends on one capture.
const CAPTURE_BYTES: usize = 16 * 1024 * 1024;

fn replay(columns: u16, rows: u16) -> TerminalReplay {
    TerminalReplay::new(
        SessionFence {
            workspace_id: "workspace".into(),
            session_id: "session".into(),
            runner_principal: "runner".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: 1,
            host_instance_id: "host-1".into(),
            terminal_epoch: "terminal-large-view".into(),
        },
        rows,
        columns,
        TerminalReplayLimits::default(),
    )
    .unwrap()
}

fn ingest(replay: &mut TerminalReplay, output: &str) {
    for chunk in output.as_bytes().chunks(32 * 1024) {
        replay.ingest_output(chunk).unwrap();
    }
}

/// One view as hmux-runtime captures it, and the memory it took.
fn view(
    replay: &mut TerminalReplay,
    projection: &mut ViewProjection,
) -> Result<(usize, TerminalStateRecord), TerminalReplayError> {
    let request = projection.capture_request().unwrap();
    let source = replay.capture_viewport_source(&[request], CAPTURE_BYTES)?;
    let record = source
        .capture_latest_viewport_frame(projection)?
        .expect("a fresh capture has a frame")
        .finish()?;
    Ok((source.accounted_capture_bytes(), record))
}

fn frame(record: &TerminalStateRecord) -> &ViewportFrame {
    let Some(terminal_state_record::Body::ViewportFrame(frame)) = record.body.as_ref() else {
        panic!("a view is a viewport frame");
    };
    frame
}

fn sent_bytes(record: &TerminalStateRecord) -> usize {
    match encode_record(1, record) {
        Ok(encoded) => encoded.len(),
        Err(ProtocolError::FrameTooLarge { actual, .. }) => actual,
        Err(error) => panic!("the view does not encode: {error}"),
    }
}

/// The text of every cell that has one.
fn texts(frame: &ViewportFrame) -> Vec<&str> {
    let tables = frame.tables.as_ref().unwrap();
    frame
        .rows
        .iter()
        .flat_map(|row| &row.cells)
        .map(|cell| tables.graphemes[cell.grapheme_index as usize].text.as_str())
        .filter(|text| !text.trim().is_empty())
        .collect()
}

/// Rows with a color pair of their own in every cell; every eighth is emoji.
fn colorful(columns: usize, rows: usize, first: usize) -> String {
    let mut output = String::new();
    for row in 0..rows {
        for column in 0..columns {
            let n = first + row * columns + column;
            let (red, green, blue) = (n & 255, (n >> 8) & 255, (n >> 16) & 255);
            write!(
                output,
                "\x1b[38;2;{red};{green};{blue};48;2;{green};{red};9m"
            )
            .unwrap();
            match column % 8 {
                6 if column + 1 < columns => output.push('😀'),
                7 => {}
                _ => output.push('x'),
            }
        }
        output.push_str("\x1b[0m\r\n");
    }
    output
}

#[test]
fn every_window_people_use_fits_with_full_color_emoji_and_history() {
    // A 6K display, a 5K one, 4K, an ultrawide and 5120×2160, each at the
    // text size that used to lose the terminal; then the largest grids.
    let grids = [
        (608, 211),
        (575, 166),
        (591, 171),
        (920, 133),
        (788, 137),
        (512, 512),
        (1024, 256),
    ];
    std::thread::scope(|scope| {
        for (columns, rows) in grids {
            scope.spawn(move || {
                let mut replay = replay(columns, rows);
                let cells = usize::from(columns) * usize::from(rows);
                // The oldest rows the Host keeps are copied with the current
                // ones, so both are full.
                ingest(&mut replay, &colorful(columns.into(), rows.into(), 0));
                ingest(&mut replay, &"between\r\n".repeat(40));
                ingest(&mut replay, &colorful(columns.into(), rows.into(), cells));
                let mut projection = replay.attach_view_projection().unwrap();
                let (memory, record) = view(&mut replay, &mut projection)
                    .unwrap_or_else(|error| panic!("{columns}x{rows} is refused: {error}"));
                let frame = frame(&record);

                assert_eq!(frame.canonical_columns, u32::from(columns));
                assert_eq!(frame.rows.len(), usize::from(rows));
                assert!(frame.content_reduced, "these are too many color pairs");
                assert!(memory <= CAPTURE_BYTES, "{columns}x{rows}: {memory}");
                let shown = texts(frame);
                // The cursor's own row is empty, and an emoji fills two cells.
                assert!(
                    shown.len() >= (cells - usize::from(columns)) / 8 * 7 - usize::from(rows),
                    "{columns}x{rows} shows {} of {cells} cells",
                    shown.len()
                );
                assert!(shown.contains(&"😀"));
                assert!(frame.tables.as_ref().unwrap().styles.len() > 1_000);
            });
        }
    });
}

/// Every cell has a color, and there are fewer pairs than a frame holds.
#[test]
fn a_full_color_screen_of_the_largest_size_is_whole() {
    let (columns, rows) = (512_usize, 512_usize);
    let mut replay = replay(columns as u16, rows as u16);
    for _ in 0..8 {
        ingest(&mut replay, &colorful(columns, rows / 8, 0));
    }
    let mut projection = replay.attach_view_projection().unwrap();

    let (_, record) = view(&mut replay, &mut projection).unwrap();
    let frame = frame(&record);
    assert!(texts(frame).len() > columns * rows / 8 * 7 - 2 * rows);
    assert!(frame.tables.as_ref().unwrap().styles.len() > 20_000);
    assert!(!frame.content_reduced);
    assert!(sent_bytes(&record) < MAX_VIEWPORT_FRAME_BYTES);
}

#[test]
fn plain_lines_are_whole_also_right_after_too_many_colors() {
    let (columns, rows) = (760_usize, 120_usize);
    let mut replay = replay(columns as u16, rows as u16);
    ingest(&mut replay, &colorful(columns, rows - 5, 0));
    // The view is copied together with the oldest rows, which it touches.
    ingest(&mut replay, &"plain\r\n".repeat(rows));
    let mut projection = replay.attach_view_projection().unwrap();
    let (_, record) = view(&mut replay, &mut projection).unwrap();
    assert!(
        texts(frame(&record))
            .iter()
            .all(|text| "plain".contains(*text))
    );
    assert!(!frame(&record).content_reduced);

    super::tests::scroll(&mut replay, &mut projection, 1, rows as i32);
    let (_, record) = view(&mut replay, &mut projection).unwrap();
    assert!(texts(frame(&record)).contains(&"x"));
    assert!(frame(&record).content_reduced);
}

#[test]
fn a_screen_with_a_different_long_link_in_every_cell_keeps_all_its_text() {
    let (columns, rows) = (232_usize, 62_usize);
    let mut output = String::new();
    for n in 0..columns * rows {
        write!(
            output,
            "\x1b]8;;https://example.invalid/{n:05}/{}\x1b\\x",
            "a".repeat(1_950)
        )
        .unwrap();
    }
    output.push_str("\x1b]8;;\x1b\\");
    let mut replay = replay(columns as u16, rows as u16);
    ingest(&mut replay, &output);
    let mut projection = replay.attach_view_projection().unwrap();

    let (memory, record) = view(&mut replay, &mut projection).unwrap();
    let frame = frame(&record);
    let shown = texts(frame);
    assert_eq!(shown.len(), columns * rows);
    assert!(shown.iter().all(|text| *text == "x"));
    let links = &frame.tables.as_ref().unwrap().hyperlinks;
    assert!(!links.is_empty(), "the first links still work");
    assert!(frame.content_reduced);
    assert!(links.iter().map(|link| link.uri.len()).sum::<usize>() <= PROJECTED_LINK_BYTES);
    assert!(memory < CAPTURE_BYTES / 4, "{memory}");
    assert!(sent_bytes(&record) < MAX_VIEWPORT_FRAME_BYTES);
}

#[test]
fn a_screen_with_many_combining_marks_in_every_cell_keeps_its_characters() {
    let (columns, rows) = (232_usize, 62_usize);
    let mut output = String::new();
    for n in 0..columns * rows {
        output.push('e');
        let mut rest = n;
        for _ in 0..400 {
            output.push(char::from_u32(0x300 + (rest % 64) as u32).unwrap());
            rest = rest / 64 + n;
        }
    }
    let mut replay = replay(columns as u16, rows as u16);
    ingest(&mut replay, &output);
    let mut projection = replay.attach_view_projection().unwrap();

    let (memory, record) = view(&mut replay, &mut projection).unwrap();
    let shown = texts(frame(&record));
    assert_eq!(shown.len(), columns * rows);
    assert!(shown.iter().all(|text| text.starts_with('e')));
    assert!(memory < CAPTURE_BYTES / 4, "{memory}");
    assert!(sent_bytes(&record) < MAX_VIEWPORT_FRAME_BYTES);
}

#[test]
fn a_picture_with_more_colors_than_a_frame_holds_is_still_shown() {
    let (columns, rows) = (640_usize, 120_usize);
    let mut output = String::from("\x1b[?1049h\x1b[H");
    output.push_str(colorful(columns, rows, 0).trim_end_matches("\r\n"));
    let mut replay = replay(columns as u16, rows as u16);
    ingest(&mut replay, &output);
    let mut projection = replay.attach_view_projection().unwrap();

    let (_, record) = view(&mut replay, &mut projection).unwrap();
    let frame = frame(&record);
    let tables = frame.tables.as_ref().unwrap();
    assert!(texts(frame).len() > columns * rows / 8 * 7 - rows);
    assert!(tables.styles.len() <= MAX_TABLE_ENTRIES);
    let colored = frame
        .rows
        .iter()
        .flat_map(|row| &row.cells)
        .filter(|cell| cell.style_index != 0)
        .count();
    assert!(colored > 60_000, "{colored} cells kept their colors");
    assert!(frame.content_reduced);

    // It describes the frame that is sent, so a screen that fits is whole again.
    ingest(&mut replay, "\x1b[0m\x1b[2J\x1b[Hdone");
    let (_, record) = view(&mut replay, &mut projection).unwrap();
    assert!(!self::frame(&record).content_reduced);
}

#[test]
fn a_scroll_too_long_for_one_step_can_be_given_up_where_it_started() {
    let mut replay = replay(1_000, 60);
    ingest(
        &mut replay,
        &format!("{}\r\n", "x".repeat(990)).repeat(6_000),
    );
    let mut projection = replay.attach_view_projection().unwrap();
    view(&mut replay, &mut projection).unwrap();
    for step in 1..=3 {
        super::tests::scroll(&mut replay, &mut projection, step, 1_900);
        view(&mut replay, &mut projection).unwrap();
    }
    let (_, before) = {
        super::tests::scroll(&mut replay, &mut projection, 4, 1);
        view(&mut replay, &mut projection).unwrap()
    };

    super::tests::scroll(&mut replay, &mut projection, 5, -2_000);
    assert!(matches!(
        view(&mut replay, &mut projection),
        Err(TerminalReplayError::ViewportCaptureBudgetExceeded { .. })
    ));
    assert!(projection.discard_pending_scroll());
    assert!(!projection.discard_pending_scroll());
    let (_, after) = view(&mut replay, &mut projection).unwrap();
    let place = |record| {
        frame(record)
            .rows
            .iter()
            .map(|row| (row.logical_line_id, row.logical_cell_offset))
            .collect::<Vec<_>>()
    };
    assert_eq!(place(&before), place(&after));
}

/// The rows of a view as text, one per line.
fn lines(frame: &ViewportFrame) -> String {
    let tables = frame.tables.as_ref().unwrap();
    let mut lines = String::new();
    for row in &frame.rows {
        for cell in &row.cells {
            lines.push_str(&tables.graphemes[cell.grapheme_index as usize].text);
        }
        lines.push('\n');
    }
    lines
}

/// Whatever a program prints, a person who attaches sees the terminal.
#[test]
fn no_output_keeps_a_new_attach_from_showing_the_terminal() {
    const SEEDS: u64 = 400;
    const ROUNDS: usize = 12;

    std::thread::scope(|scope| {
        for worker in 0..4 {
            scope.spawn(move || {
                for seed in (1 + worker..=SEEDS).step_by(4) {
                    let mut random = RandomOutput::new(seed);
                    let mut columns = 20 + random.below(180);
                    let mut rows = 3 + random.below(60);
                    let mut replay = replay(columns as u16, rows as u16);
                    for round in 0..ROUNDS {
                        // Someone else's window decides the size.
                        if round % 4 == 3 {
                            (columns, rows) = (20 + random.below(180), 3 + random.below(60));
                            replay.resize(rows as u16, columns as u16).unwrap();
                        }
                        let marker = format!("SHOWN-{seed}-{round}-END");
                        let output = random.round(8, columns * rows, &marker);
                        for chunk in output.chunks(32 * 1024) {
                            replay.ingest_output(chunk).unwrap();
                        }
                        let mut projection = replay.attach_view_projection().unwrap();
                        let (_, record) =
                            view(&mut replay, &mut projection).unwrap_or_else(|error| {
                                panic!("seed {seed} round {round} closes the view: {error}")
                            });
                        assert!(sent_bytes(&record) < MAX_VIEWPORT_FRAME_BYTES);
                        let lines = lines(frame(&record));
                        assert!(
                            lines.contains(&marker),
                            "seed {seed} round {round} at {columns}x{rows} hides {marker}:\n{lines}"
                        );
                    }
                }
            });
        }
    });
}

#[test]
fn a_line_of_more_than_a_million_characters_is_shown() {
    let mut replay = replay(300, 40);
    ingest(&mut replay, &"y".repeat(1_100_000));
    let mut projection = replay.attach_view_projection().unwrap();
    let (_, record) = view(&mut replay, &mut projection).unwrap();

    let frame = frame(&record);
    assert_eq!(frame.rows.len(), 40);
    assert!(frame.rows[0].logical_cell_offset > 1 << 20);
    assert!(texts(frame).len() >= 39 * 300);
}

/// A file that is one line, shown in a wide window and then on a phone. The
/// line is never finished, so the terminal holds all of it.
#[test]
fn a_long_unfinished_line_is_shown_after_the_terminal_gets_narrow() {
    let mut replay = replay(240, 50);
    ingest(&mut replay, &"y".repeat(4_000_000));
    for (columns, rows) in [(45, 40), (80, 24), (240, 50), (132, 50)] {
        replay.resize(rows, columns).unwrap();
        let mut projection = replay.attach_view_projection().unwrap();
        let (_, record) = view(&mut replay, &mut projection)
            .unwrap_or_else(|error| panic!("{columns} columns close the view: {error}"));
        let frame = frame(&record);
        assert_eq!(frame.canonical_columns, u32::from(columns));
        assert!(texts(frame).len() >= usize::from(columns) * (usize::from(rows) - 1));
    }
}
