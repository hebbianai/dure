//! Engine-neutral structured terminal state records.
//!
//! This leaf crate owns only the bounded binary schema and codec. Transport
//! negotiation, PTY ownership, parsing, and product presentation stay with
//! their respective consumers.

mod codec;
mod generated;
mod interaction;
mod types;
mod validation_primitives;
mod viewport;
mod viewport_frame_parts;

pub use codec::*;
pub use generated::*;
pub use interaction::{
    InputIngressAuthority, MAX_AGENT_PROMPT_ADMISSION_WAIT_MS, MAX_ATTENTION_RESPONSE_KEYS,
    MAX_DRAFT_GUARD_ADMISSION_WAIT_MS, MAX_DRAFT_GUARDED_KEYS, MAX_HELD_MESSAGE_SENDER_BYTES,
    MAX_HELD_MESSAGE_SENDERS, encode_input_at_writer, encodes_lone_escape, validate_input_ingress,
    validate_input_intent, validate_input_receipt, validate_resize_receipt,
};
pub use types::*;
pub use viewport::{
    FIND_PROTOCOL_MINOR, MAX_FIND_HIGHLIGHTS, MAX_FIND_MATCHES, MAX_FIND_QUERY_BYTES,
    ViewportIngressAuthority, validate_viewport_frame, validate_viewport_ingress,
    validate_viewport_intent, validate_wheel_receipt,
};
pub use viewport_frame_parts::*;

use interaction::validate_event;
use validation_primitives::{validate_buffer_id, validate_bytes, validate_geometry, validate_text};

pub const ENVELOPE_MAGIC: [u8; 4] = *b"TSPB";
pub const PROTOCOL_MAJOR: u8 = 1;
pub const PROTOCOL_MINOR: u8 = 7;
pub const ENVELOPE_HEADER_BYTES: usize = 20;
pub const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
pub const MAX_ENVELOPE_BYTES: usize = ENVELOPE_HEADER_BYTES + MAX_PAYLOAD_BYTES;
/// Maximum encoded size of one complete viewport replacement. The frame is
/// rejected rather than truncated when it cannot fit this atomic bound.
pub const MAX_VIEWPORT_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_VIEWPORT_FRAME_PARTS: usize = 32;
/// The all-ones revision is reserved as the explicit epoch-rollover boundary,
/// so no implementation can wrap a state revision back to zero.
pub const MAX_STATE_REVISION: u64 = u64::MAX - 1;

const MAX_TERMINAL_EPOCH_BYTES: usize = 128;
const MAX_BATCH_ID_BYTES: usize = 64;
const MAX_COLUMNS: usize = 1024;
const MAX_GRID_ROWS: usize = 512;
const MAX_PAGE_ROWS: usize = 2048;
/// Maximum graphemes, styles or hyperlinks one frame's tables may hold.
pub const MAX_TABLE_ENTRIES: usize = 65_536;
const MAX_GRAPHEME_BYTES: usize = 1024;
const MAX_URI_BYTES: usize = 4096;
const MAX_EVENT_TEXT_BYTES: usize = 4096;
const MAX_INPUT_BYTES: usize = 64 * 1024;

pub fn validate_record(record: &TerminalStateRecord) -> Result<(), ProtocolError> {
    if record.schema_minor > u32::from(PROTOCOL_MINOR) {
        return Err(ProtocolError::InvalidRecord("unsupported schema minor"));
    }
    validate_text(
        &record.terminal_epoch,
        1,
        MAX_TERMINAL_EPOCH_BYTES,
        "terminal epoch is empty or oversized",
    )?;
    if record.state_revision == 0 {
        return Err(ProtocolError::InvalidRecord(
            "state revision must be nonzero",
        ));
    }
    if record.state_revision > MAX_STATE_REVISION {
        return Err(ProtocolError::InvalidRecord(
            "state revision is exhausted; roll terminal epoch",
        ));
    }

    match record.body.as_ref() {
        Some(terminal_state_record::Body::Event(event)) => validate_event(event),
        Some(terminal_state_record::Body::InputIntent(intent)) => validate_input_intent(intent),
        Some(terminal_state_record::Body::ViewportFrame(frame)) => {
            validate_viewport_frame(record.schema_minor, frame)?;
            if frame
                .input_output_timing
                .as_ref()
                .is_some_and(|timing| timing.first_output_sequence > record.through_output_seq)
            {
                return Err(ProtocolError::InvalidRecord(
                    "viewport input/output timing exceeds its output high-water",
                ));
            }
            Ok(())
        }
        Some(terminal_state_record::Body::ViewportIntent(intent)) => {
            viewport::validate_viewport_intent_for_minor(record.schema_minor, intent)
        }
        Some(terminal_state_record::Body::InputReceipt(receipt)) => {
            validate_input_receipt(receipt)?;
            if matches!(
                receipt.outcome.as_ref(),
                Some(input_receipt::Outcome::WrittenToPty(InputWrittenToPty {
                    input_baseline_output_sequence: Some(baseline),
                    ..
                })) if *baseline > record.through_output_seq
            ) {
                return Err(ProtocolError::InvalidRecord(
                    "input receipt write baseline exceeds its output high-water",
                ));
            }
            Ok(())
        }
        Some(terminal_state_record::Body::ResizeReceipt(receipt)) => {
            validate_resize_receipt(receipt)
        }
        Some(terminal_state_record::Body::ViewportFramePart(part)) => {
            validate_viewport_frame_part(record.schema_minor, part)
        }
        Some(terminal_state_record::Body::WheelReceipt(receipt)) => {
            if record.schema_minor < 5 {
                return Err(ProtocolError::InvalidRecord(
                    "wheel receipt requires schema minor 5",
                ));
            }
            validate_wheel_receipt(receipt)
        }
        None => Err(ProtocolError::InvalidRecord("record body is required")),
    }
}

fn validate_tables(tables: &TerminalTables) -> Result<(), ProtocolError> {
    if tables.graphemes.is_empty() || tables.styles.is_empty() {
        return Err(ProtocolError::InvalidRecord(
            "grapheme and style tables must be nonempty",
        ));
    }
    if tables.graphemes.len() > MAX_TABLE_ENTRIES
        || tables.styles.len() > MAX_TABLE_ENTRIES
        || tables.hyperlinks.len() > MAX_TABLE_ENTRIES
    {
        return Err(ProtocolError::InvalidRecord(
            "terminal table exceeds entry cap",
        ));
    }
    for grapheme in &tables.graphemes {
        validate_grapheme(grapheme)?;
    }
    for style in &tables.styles {
        validate_style(style, tables.hyperlinks.len())?;
    }
    for hyperlink in &tables.hyperlinks {
        validate_hyperlink(hyperlink)?;
    }
    Ok(())
}

fn validate_grapheme(grapheme: &Grapheme) -> Result<(), ProtocolError> {
    validate_text(
        &grapheme.text,
        0,
        MAX_GRAPHEME_BYTES,
        "grapheme is oversized",
    )?;
    if grapheme.display_width > 2 {
        return Err(ProtocolError::InvalidRecord(
            "grapheme width exceeds two cells",
        ));
    }
    Ok(())
}

/// The `CellStyle.flags` bit for text a program hides.
const STYLE_INVISIBLE: u64 = 1 << 5;

/// A style without its colors, decorations and link, for a frame that has no
/// room for them. Text the program hid stays hidden.
#[must_use]
pub fn plain_style(style: &CellStyle) -> CellStyle {
    CellStyle {
        flags: style.flags & STYLE_INVISIBLE,
        underline: UnderlineKind::None as i32,
        ..CellStyle::default()
    }
}

fn validate_style(style: &CellStyle, hyperlink_count: usize) -> Result<(), ProtocolError> {
    if style.hyperlink_index as usize > hyperlink_count {
        return Err(ProtocolError::InvalidRecord(
            "style hyperlink index is invalid",
        ));
    }
    if style.flags > 0x1ff {
        return Err(ProtocolError::InvalidRecord(
            "style decoration flags contain unknown bits",
        ));
    }
    if UnderlineKind::try_from(style.underline).is_err()
        || style.underline == UnderlineKind::Unspecified as i32
    {
        return Err(ProtocolError::InvalidRecord("underline kind is invalid"));
    }
    for color in [
        style.foreground.as_ref(),
        style.background.as_ref(),
        style.underline_color.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if color.kind == ColorKind::Rgb as i32 && color.value > 0x00ff_ffff {
            return Err(ProtocolError::InvalidRecord("RGB color exceeds 24 bits"));
        }
        if color.kind == ColorKind::Palette as i32 && color.value > 255 {
            return Err(ProtocolError::InvalidRecord(
                "palette color index exceeds 255",
            ));
        }
        if ColorKind::try_from(color.kind).is_err() || color.kind == ColorKind::Unspecified as i32 {
            return Err(ProtocolError::InvalidRecord("unknown color kind"));
        }
    }
    Ok(())
}

fn validate_hyperlink(hyperlink: &Hyperlink) -> Result<(), ProtocolError> {
    validate_text(
        &hyperlink.uri,
        1,
        MAX_URI_BYTES,
        "hyperlink URI is empty or oversized",
    )?;
    validate_text(
        &hyperlink.params,
        0,
        MAX_EVENT_TEXT_BYTES,
        "hyperlink params are oversized",
    )
}

fn validate_input_modes(modes: &InputModes) -> Result<(), ProtocolError> {
    if MouseTrackingMode::try_from(modes.mouse_tracking).is_err()
        || modes.mouse_tracking == MouseTrackingMode::Unspecified as i32
        || MouseEncoding::try_from(modes.mouse_encoding).is_err()
        || modes.mouse_encoding == MouseEncoding::Unspecified as i32
    {
        return Err(ProtocolError::InvalidRecord(
            "terminal input modes contain an invalid enum",
        ));
    }
    Ok(())
}

fn validate_unicode_width(profile: &UnicodeWidthProfile) -> Result<(), ProtocolError> {
    validate_text(
        &profile.unicode_version,
        1,
        32,
        "Unicode width version is empty or oversized",
    )?;
    if !(1..=2).contains(&profile.ambiguous_width) || !(1..=2).contains(&profile.emoji_width) {
        return Err(ProtocolError::InvalidRecord(
            "Unicode width values must be one or two cells",
        ));
    }
    Ok(())
}

fn validate_row(
    row: &TerminalRow,
    columns: usize,
    tables: &TerminalTables,
    schema_minor: u32,
) -> Result<(), ProtocolError> {
    validate_row_bounds(row, columns, schema_minor)?;
    let mut display_columns = 0usize;
    for cell in &row.cells {
        let grapheme = tables.graphemes.get(cell.grapheme_index as usize).ok_or(
            ProtocolError::InvalidRecord("cell grapheme index is invalid"),
        )?;
        if cell.style_index as usize >= tables.styles.len() {
            return Err(ProtocolError::InvalidRecord("cell style index is invalid"));
        }
        display_columns += grapheme.display_width as usize;
    }
    if display_columns > columns {
        return Err(ProtocolError::InvalidRecord(
            "row display width exceeds grid",
        ));
    }
    if schema_minor >= 2 && display_columns != row.logical_cell_span as usize {
        return Err(ProtocolError::InvalidRecord(
            "logical cell span does not match row cells",
        ));
    }
    Ok(())
}

fn validate_row_bounds(
    row: &TerminalRow,
    columns: usize,
    schema_minor: u32,
) -> Result<(), ProtocolError> {
    if row.row_id == 0 {
        return Err(ProtocolError::InvalidRecord("row id must be nonzero"));
    }
    if row.cells.len() > columns {
        return Err(ProtocolError::InvalidRecord("row has too many cells"));
    }
    if schema_minor >= 2 && row.logical_cell_span as usize > columns {
        return Err(ProtocolError::InvalidRecord(
            "logical cell span exceeds the grid",
        ));
    }
    if row.logical_line_id == 0 {
        return Err(ProtocolError::InvalidRecord(
            "logical line id must be nonzero",
        ));
    }
    if row.continues_from_previous != (row.logical_cell_offset > 0) {
        return Err(ProtocolError::InvalidRecord(
            "logical continuation and cell offset disagree",
        ));
    }
    if RowTermination::try_from(row.termination).is_err()
        || row.termination == RowTermination::Unspecified as i32
    {
        return Err(ProtocolError::InvalidRecord("row termination is invalid"));
    }
    if row.cells.iter().any(|cell| {
        cell.grapheme_index as usize >= MAX_TABLE_ENTRIES
            || cell.style_index as usize >= MAX_TABLE_ENTRIES
    }) {
        return Err(ProtocolError::InvalidRecord(
            "row table index exceeds entry cap",
        ));
    }
    Ok(())
}

fn validate_rows(
    rows: &[TerminalRow],
    columns: usize,
    tables: &TerminalTables,
    schema_minor: u32,
) -> Result<(), ProtocolError> {
    let mut physical_ids = std::collections::HashSet::with_capacity(rows.len());
    let mut previous: Option<&TerminalRow> = None;
    for row in rows {
        if !physical_ids.insert(row.row_id) {
            return Err(ProtocolError::InvalidRecord("duplicate physical row id"));
        }
        validate_row(row, columns, tables, schema_minor)?;
        if let Some(previous) = previous {
            if row.logical_line_id < previous.logical_line_id {
                return Err(ProtocolError::InvalidRecord(
                    "logical line ids are out of order",
                ));
            }
            if row.logical_line_id == previous.logical_line_id {
                if previous.termination != RowTermination::SoftWrap as i32 {
                    return Err(ProtocolError::InvalidRecord(
                        "logical line segments are duplicated or discontinuous",
                    ));
                }
                if schema_minor >= 2 {
                    if previous
                        .logical_cell_offset
                        .checked_add(previous.logical_cell_span)
                        != Some(row.logical_cell_offset)
                    {
                        return Err(ProtocolError::InvalidRecord(
                            "logical line segments are not contiguous",
                        ));
                    }
                } else if row.logical_cell_offset <= previous.logical_cell_offset {
                    return Err(ProtocolError::InvalidRecord(
                        "logical line segments are duplicated or discontinuous",
                    ));
                }
            } else if previous.termination == RowTermination::SoftWrap as i32
                || row.logical_cell_offset != 0
                || row.continues_from_previous
            {
                return Err(ProtocolError::InvalidRecord(
                    "logical line boundary is inconsistent",
                ));
            }
        }
        previous = Some(row);
    }
    Ok(())
}

fn validate_viewport_frame_part(
    schema_minor: u32,
    part: &ViewportFramePart,
) -> Result<(), ProtocolError> {
    if schema_minor < 5 {
        return Err(ProtocolError::InvalidRecord(
            "viewport frame parts require schema minor 5",
        ));
    }
    validate_bytes(
        &part.batch_id,
        1,
        MAX_BATCH_ID_BYTES,
        "viewport frame batch id is empty or oversized",
    )?;
    if part.part_count == 0
        || part.part_count as usize > MAX_VIEWPORT_FRAME_PARTS
        || part.part_index >= part.part_count
    {
        return Err(ProtocolError::InvalidRecord(
            "viewport frame part index or count is invalid",
        ));
    }
    if part.total_frame_bytes == 0 || part.total_frame_bytes as usize > MAX_VIEWPORT_FRAME_BYTES {
        return Err(ProtocolError::InvalidRecord(
            "viewport frame batch total is outside caps",
        ));
    }
    validate_bytes(
        &part.frame_chunk,
        1,
        MAX_PAYLOAD_BYTES,
        "viewport frame chunk is empty or oversized",
    )?;
    if part.frame_chunk.len() > part.total_frame_bytes as usize {
        return Err(ProtocolError::InvalidRecord(
            "viewport frame chunk exceeds its declared total",
        ));
    }
    if part.projection_revision == 0 || part.projection_revision > MAX_STATE_REVISION {
        return Err(ProtocolError::InvalidRecord(
            "viewport frame part projection revision is invalid",
        ));
    }
    if part.applied_intent_seq > MAX_STATE_REVISION {
        return Err(ProtocolError::InvalidRecord(
            "viewport frame part intent sequence is invalid",
        ));
    }
    Ok(())
}
