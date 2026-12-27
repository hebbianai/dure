//! Rows of archived history at the width of a view, from any place in a line.
//!
//! The engine keeps history as the rows it was printed in and wraps them anew
//! for a view. It can start in the middle of such a row, but then it moves the
//! row's cells to the left and wraps the blanks behind them as if they were
//! part of the line. So a projection starts where a stored row does, and the
//! cells before the wanted place are left out here.

use crate::projected_cells::{ProjectedCell, ProjectedRow};
use crate::{NativeHistoryAnchor, NativeHistoryProjectedRow, NativeHistoryProjection};

const MAGIC: &[u8] = b"GHPAGE01";
const VERSION: u16 = 2;
const HEADER_BYTES: usize = 48;
const PAGE_BYTES: usize = 32;
const ROW_BYTES: usize = 32;

/// Where the stored rows start that continue a line, in order. All others
/// start their line.
#[derive(Default)]
pub(crate) struct StoredRowStarts(Vec<NativeHistoryAnchor>);

impl StoredRowStarts {
    /// Reads the row index of one archive chunk, which the engine wrote and
    /// checks when it adopts the chunk. `None` when it is no such index.
    pub(crate) fn read(chunk: &[u8]) -> Option<Self> {
        let header = chunk.get(..HEADER_BYTES)?;
        if !header.starts_with(MAGIC)
            || u16_at(header, 8)? != VERSION
            || usize::from(u16_at(header, 10)?) != HEADER_BYTES
        {
            return None;
        }
        let pages = usize::try_from(u32_at(header, 12)?).ok()?;
        let rows = usize::try_from(u64_at(header, 16)?).ok()?;
        let first = HEADER_BYTES.checked_add(pages.checked_mul(PAGE_BYTES)?)?;
        let end = first.checked_add(rows.checked_mul(ROW_BYTES)?)?;
        let mut starts = Vec::new();
        for row in chunk.get(first..end)?.chunks_exact(ROW_BYTES) {
            let logical_cell_offset = u32_at(row, 8)?;
            if logical_cell_offset > 0 {
                starts.push(NativeHistoryAnchor {
                    logical_line_id: u64_at(row, 0)?,
                    logical_cell_offset,
                });
            }
        }
        Some(Self(starts))
    }

    pub(crate) fn append(&mut self, mut later: Self) {
        self.0.append(&mut later.0);
    }

    /// The start of the stored row that holds `anchor`.
    pub(crate) fn start_of(&self, anchor: NativeHistoryAnchor) -> NativeHistoryAnchor {
        let place = |row: &NativeHistoryAnchor| (row.logical_line_id, row.logical_cell_offset);
        self.0
            .partition_point(|row| place(row) <= place(&anchor))
            .checked_sub(1)
            .map(|index| self.0[index])
            .filter(|row| row.logical_line_id == anchor.logical_line_id)
            .unwrap_or(NativeHistoryAnchor {
                logical_cell_offset: 0,
                ..anchor
            })
    }
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// How many rows more a projection needs that starts `cells` too early. Each
/// row holds all its columns, or one less where a wide character didn't fit.
pub(crate) fn rows_to_skip(cells: u32, columns: u16) -> usize {
    if cells == 0 {
        return 0;
    }
    let least = u32::from(columns).saturating_sub(1).max(1);
    usize::try_from(cells.div_ceil(least)).map_or(usize::MAX, |rows| rows.saturating_add(1))
}

/// Leaves out what is before `anchor` in the projection's first line, which
/// must hold it, and wraps the rest of that line from there. False when the
/// projection has nothing of the line from `anchor` on.
pub(crate) fn wrap_from(
    projection: &mut NativeHistoryProjection,
    anchor: NativeHistoryAnchor,
) -> bool {
    let line = anchor.logical_line_id;
    let line_rows = projection
        .rows
        .iter()
        .take_while(|row| row.anchor.logical_line_id == line)
        .count();
    let mut rest = projection.rows.split_off(line_rows);
    let stored = std::mem::take(&mut projection.rows);
    let ends = stored.last().is_some_and(|row| !row.row.wraps);
    let Some(mut offset) = stored.first().map(|row| row.anchor.logical_cell_offset) else {
        return false;
    };

    let mut wrapped = WrappedLine {
        line,
        columns: usize::from(projection.columns),
        rows: Vec::with_capacity(stored.len()),
        cells: Vec::new(),
        start: 0,
        used: 0,
    };
    for native in stored {
        let row = native.row;
        let mut cells = row.cells.len() - usize::from(row.spacer_head);
        while !row.wraps && cells > 0 && row.cells[cells - 1] == ProjectedCell::BLANK {
            cells -= 1;
        }
        for cell in &row.cells[..cells] {
            let end = offset + u32::from(cell.width);
            if end > anchor.logical_cell_offset {
                wrapped.push(*cell, offset);
            }
            offset = end;
        }
    }
    if ends && wrapped.used > 0 {
        wrapped.finish_row(false);
    }
    let found = !wrapped.rows.is_empty();
    projection.has_more_before = true;
    projection.rows = wrapped.rows;
    projection.rows.append(&mut rest);
    found
}

/// The last row of a line that holds nothing but blanks.
pub(crate) fn blank_row(anchor: NativeHistoryAnchor, columns: u16) -> NativeHistoryProjectedRow {
    NativeHistoryProjectedRow {
        anchor,
        row: ProjectedRow {
            wraps: false,
            continues: anchor.logical_cell_offset > 0,
            spacer_head: false,
            cells: vec![ProjectedCell::BLANK; usize::from(columns)],
        },
    }
}

struct WrappedLine {
    line: u64,
    columns: usize,
    rows: Vec<NativeHistoryProjectedRow>,
    cells: Vec<ProjectedCell>,
    /// The offset of the current row, and the columns it uses.
    start: u32,
    used: usize,
}

impl WrappedLine {
    fn push(&mut self, cell: ProjectedCell, offset: u32) {
        if self.used + usize::from(cell.width) > self.columns {
            self.finish_row(true);
        }
        if self.used == 0 {
            self.start = offset;
        }
        self.used += usize::from(cell.width);
        self.cells.push(cell);
    }

    fn finish_row(&mut self, wraps: bool) {
        let mut cells = std::mem::take(&mut self.cells);
        cells.resize(self.columns, ProjectedCell::BLANK);
        self.rows.push(NativeHistoryProjectedRow {
            anchor: NativeHistoryAnchor {
                logical_line_id: self.line,
                logical_cell_offset: self.start,
            },
            row: ProjectedRow {
                wraps,
                continues: self.start > 0,
                spacer_head: wraps && self.used < self.columns,
                cells,
            },
        });
        self.used = 0;
    }
}
