use std::env;
use std::fs;
use std::path::PathBuf;

use terminal_state_protocol::{
    BufferId, CellStyle, ColorKind, CursorShape, CursorState, Grapheme, Hyperlink, InputModes,
    MAX_PAYLOAD_BYTES, MouseEncoding, MouseTrackingMode, RowTermination, TerminalCell,
    TerminalColor, TerminalColorOverrides, TerminalRow, TerminalTables, UnderlineKind,
    UnicodeWidthProfile, ViewportAnchorStatus, ViewportFrame, ViewportFrameBatch, decode_record,
    encode_viewport_frame_parts, terminal_state_record,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let hmux_dir = manifest_dir
        .parent()
        .and_then(|path| path.parent())
        .ok_or("fixture xtask must remain directly below hmux/xtask")?;
    let protocol_dir = hmux_dir.join("crates/terminal-state-protocol");
    let out_dir = env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| protocol_dir.join("fixtures"));
    fs::create_dir_all(&out_dir)?;

    let frame = viewport_frame();
    let probe = encode_viewport_frame_parts(ViewportFrameBatch {
        record_id_start: 41,
        schema_minor: 5,
        terminal_epoch: "epoch-viewport-parts",
        through_output_seq: 43,
        state_revision: 47,
        batch_id: b"viewport-fixture-batch",
        frame: &frame,
        max_chunk_bytes: MAX_PAYLOAD_BYTES - 1024,
    })?;
    let decoded = decode_record(&probe[0])?;
    let terminal_state_record::Body::ViewportFramePart(part) = decoded.record.body.unwrap() else {
        return Err("viewport fixture probe did not encode a part".into());
    };
    let parts = encode_viewport_frame_parts(ViewportFrameBatch {
        record_id_start: 41,
        schema_minor: 5,
        terminal_epoch: "epoch-viewport-parts",
        through_output_seq: 43,
        state_revision: 47,
        batch_id: b"viewport-fixture-batch",
        frame: &frame,
        max_chunk_bytes: (part.total_frame_bytes as usize).div_ceil(2),
    })?;
    if parts.len() != 2 {
        return Err("viewport fixture must remain exactly two parts".into());
    }
    for (index, encoded) in parts.iter().enumerate() {
        fs::write(
            out_dir.join(format!("terminal-viewport-frame-part-{index}-v1.bin")),
            encoded,
        )?;
    }

    Ok(())
}

fn viewport_frame() -> ViewportFrame {
    ViewportFrame {
        projection_revision: 53,
        damage_base_projection_revision: 0,
        canonical_columns: 4,
        viewport_rows: 2,
        active_buffer: BufferId::Normal as i32,
        rows: vec![row(101, 1, 1), row(102, 2, 1)],
        tables: Some(tables()),
        cursor: Some(CursorState {
            row: 0,
            column: 0,
            style_index: 0,
            visible: true,
            shape: CursorShape::Block as i32,
            blinking: false,
            wrap_pending: true,
        }),
        input_modes: Some(InputModes {
            application_cursor_keys: true,
            bracketed_paste: true,
            mouse_tracking: MouseTrackingMode::Any as i32,
            mouse_encoding: MouseEncoding::Sgr as i32,
            auto_wrap: true,
            ..InputModes::default()
        }),
        color_overrides: Some(TerminalColorOverrides::default()),
        unicode_width: Some(UnicodeWidthProfile {
            unicode_version: "15.1.0".into(),
            ambiguous_width: 1,
            emoji_width: 2,
        }),
        through_event_id: 7,
        title: "fixture title".into(),
        working_directory_uri: "file:///tmp/fixture".into(),
        follow_tail: true,
        has_more_before: true,
        has_more_after: false,
        changed_row_indices: Vec::new(),
        applied_intent_seq: 59,
        anchor_status: ViewportAnchorStatus::FollowTail as i32,
        rows_from_tail: Some(0),
        input_output_timing: None,
        find: None,
        content_reduced: false,
        exit_tail: None,
    }
}

fn tables() -> TerminalTables {
    TerminalTables {
        graphemes: vec![
            Grapheme {
                text: " ".into(),
                display_width: 1,
            },
            Grapheme {
                text: "A".into(),
                display_width: 1,
            },
            Grapheme {
                text: "계".into(),
                display_width: 2,
            },
        ],
        styles: vec![
            CellStyle {
                underline: UnderlineKind::None as i32,
                ..CellStyle::default()
            },
            CellStyle {
                foreground: Some(TerminalColor {
                    kind: ColorKind::Rgb as i32,
                    value: 0x12_34_56,
                }),
                flags: 1,
                underline: UnderlineKind::Single as i32,
                hyperlink_index: 1,
                ..CellStyle::default()
            },
        ],
        hyperlinks: vec![Hyperlink {
            uri: "https://example.invalid/terminal".into(),
            params: "id=fixture".into(),
        }],
    }
}

fn row(row_id: u64, grapheme_index: u32, style_index: u32) -> TerminalRow {
    TerminalRow {
        row_id,
        continues_from_previous: false,
        cells: vec![TerminalCell {
            grapheme_index,
            style_index,
        }],
        termination: RowTermination::HardBreak as i32,
        logical_line_id: row_id,
        logical_cell_offset: 0,
        logical_cell_span: if grapheme_index == 2 { 2 } else { 1 },
    }
}
