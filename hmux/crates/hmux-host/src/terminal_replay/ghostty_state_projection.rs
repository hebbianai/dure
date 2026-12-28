use super::TerminalReplayError;
use super::cold_history::{COLD_ROW_ID_MASK, LogicalCellAnchor, cold_row_id};
use super::frame_tables::{FrameTables, default_style};
use super::viewport_source::{BoundedViewportRows, ViewportProjectionWork};
use terminal_core_ghostty::{
    Core, NativeHistoryProjection, Presentation, ProjectedCell, ProjectedColor,
    ProjectedColorOverrides, ProjectedRow, ProjectedStyle, ProjectedTables,
};
use terminal_state_protocol::{
    BufferId, BufferState, CellStyle, ColorKind, CursorShape, CursorState, Grapheme, HistoryAnchor,
    Hyperlink, IndexedColorOverride, InputModes, MouseEncoding, MouseTrackingMode, RowTermination,
    StateSnapshot, TerminalCell, TerminalColor, TerminalColorOverrides, TerminalMediaSupport,
    TerminalPalette, TerminalRow, TerminalTables, UnderlineKind, UnicodeWidthProfile,
};

pub(super) fn viewport_metadata(
    core: &Core,
    through_event_id: u64,
) -> Result<StateSnapshot, TerminalReplayError> {
    let presentation = core
        .presentation()
        .map_err(|error| engine_error("capture viewport metadata", error.0))?;
    let active_buffer = if presentation.alternate_screen {
        BufferId::Alternate
    } else {
        BufferId::Normal
    };
    let buffer = |active: bool| BufferState {
        rows: Vec::new(),
        cursor: Some(CursorState {
            row: u32::from(
                presentation
                    .cursor_row
                    .min(presentation.rows.saturating_sub(1)),
            ),
            column: u32::from(
                presentation
                    .cursor_column
                    .min(presentation.columns.saturating_sub(1)),
            ),
            style_index: 0,
            visible: active && presentation.cursor_visible,
            shape: cursor_shape(presentation.cursor_shape),
            blinking: presentation.cursor_blinking,
            wrap_pending: presentation.cursor_wrap_pending,
        }),
        scroll_top: 0,
        scroll_bottom: u32::from(presentation.rows.saturating_sub(1)),
    };
    Ok(StateSnapshot {
        columns: u32::from(presentation.columns),
        rows: u32::from(presentation.rows),
        active_buffer: active_buffer as i32,
        normal_buffer: Some(buffer(active_buffer == BufferId::Normal)),
        alternate_buffer: Some(buffer(active_buffer == BufferId::Alternate)),
        history: Some(HistoryAnchor::default()),
        tables: Some(TerminalTables::default()),
        history_truncated: true,
        palette: Some(TerminalPalette {
            indexed_rgb: presentation.palette_rgb.clone(),
            default_foreground_rgb: presentation.foreground_rgb,
            default_background_rgb: presentation.background_rgb,
            cursor_rgb: presentation.cursor_rgb,
            selection_background_rgb: presentation.background_rgb,
        }),
        title: presentation.title.clone(),
        input_modes: Some(presentation_input_modes(&presentation)),
        unicode_width: Some(UnicodeWidthProfile {
            unicode_version: "ghostty-pin-47147324".to_string(),
            ambiguous_width: 1,
            emoji_width: 2,
        }),
        through_event_id,
        working_directory_uri: String::new(),
        media_support: TerminalMediaSupport::Unsupported as i32,
    })
}

pub(super) fn structured_viewport_rows(
    rows: &[ProjectedRow],
    source: &ProjectedTables,
    has_more_before: bool,
    has_more_after: bool,
    cursor: Option<(u16, u16)>,
    logical_anchor: LogicalCellAnchor,
    color_overrides: ProjectedColorOverrides,
) -> Result<BoundedViewportRows, TerminalReplayError> {
    let mut tables = TableBuilder::new(source);
    let visited_rows = rows.len();
    let rows = tables.anchored_rows(rows, logical_anchor)?;
    let cells_visited = rows.iter().map(|row| row.cells.len()).sum();
    let chunks_visited = usize::from(!rows.is_empty());
    let (tables, content_reduced) = tables.finish();
    Ok(BoundedViewportRows {
        rows,
        tables,
        content_reduced,
        visited_rows,
        has_more_before,
        has_more_after,
        color_overrides: terminal_color_overrides(color_overrides),
        cursor,
        work: ViewportProjectionWork {
            index_nodes_visited: visited_rows,
            chunks_visited,
            cells_visited,
        },
    })
}

pub(super) fn terminal_color_overrides(
    color_overrides: ProjectedColorOverrides,
) -> TerminalColorOverrides {
    TerminalColorOverrides {
        indexed: color_overrides
            .indexed
            .into_iter()
            .map(|entry| IndexedColorOverride {
                index: u32::from(entry.index),
                rgb: entry.rgb,
            })
            .collect(),
        default_foreground_rgb: color_overrides.default_foreground_rgb,
        default_background_rgb: color_overrides.default_background_rgb,
        cursor_rgb: color_overrides.cursor_rgb,
    }
}

pub(super) fn native_history_viewport_rows(
    projection: NativeHistoryProjection,
) -> Result<BoundedViewportRows, TerminalReplayError> {
    let mut tables = TableBuilder::new(&projection.tables);
    let mut rows = Vec::with_capacity(projection.rows.len());
    for native in projection.rows {
        let mut row = native.row;
        if !row.wraps {
            while row
                .cells
                .last()
                .is_some_and(|cell| is_default_blank(&projection.tables, cell))
            {
                row.cells.pop();
            }
        }
        let (cells, span) = tables.cells(&row)?;
        let anchor = LogicalCellAnchor {
            logical_line_id: native.anchor.logical_line_id,
            logical_cell_offset: native.anchor.logical_cell_offset,
        };
        if anchor.logical_line_id == 0 {
            return Err(TerminalReplayError::ColdHistoryInvariant);
        }
        rows.push(TerminalRow {
            row_id: cold_row_id(anchor, span, projection.columns),
            continues_from_previous: anchor.logical_cell_offset > 0,
            cells,
            termination: if row.wraps {
                RowTermination::SoftWrap
            } else {
                RowTermination::HardBreak
            } as i32,
            logical_line_id: anchor.logical_line_id,
            logical_cell_offset: anchor.logical_cell_offset,
            logical_cell_span: span,
        });
    }
    let visited_rows = rows.len();
    let (tables, content_reduced) = tables.finish();
    Ok(BoundedViewportRows {
        rows,
        tables,
        content_reduced,
        visited_rows,
        has_more_before: projection.has_more_before,
        has_more_after: projection.has_more_after,
        color_overrides: TerminalColorOverrides::default(),
        cursor: None,
        work: ViewportProjectionWork {
            index_nodes_visited: projection.work.index_nodes_visited,
            chunks_visited: projection.work.chunks_visited,
            cells_visited: projection.work.cells_visited,
        },
    })
}

fn is_default_blank(tables: &ProjectedTables, cell: &ProjectedCell) -> bool {
    // One that lost its color only looks like it.
    !cell.reduced
        && is_canonical_blank_grapheme(tables.text(cell), cell.width)
        && *tables.style(cell) == ProjectedStyle::default()
        && tables.link(cell).is_empty()
}

fn is_canonical_blank_grapheme(text: &str, width: u8) -> bool {
    (text.is_empty() || text == " ") && width == 1
}

/// Ghostty can leave an incomplete wide pair in a live grid: shrinking the
/// columns of a screen that does not reflow (the alternate screen) truncates
/// a spacer tail but keeps its wide head in the new last column. The proof
/// shim repairs that case in engine state after each shrink; projecting the
/// same narrow repair Ghostty's own snapshot decoder applies keeps every row
/// column-aligned, with a logical span inside the grid, whatever the source.
pub(super) fn projected_cell_width(cells: &[ProjectedCell], index: usize) -> u8 {
    match cells[index].width {
        2 if cells.get(index + 1).is_some_and(|tail| tail.width == 0) => 2,
        0 if index > 0 && cells[index - 1].width == 2 => 0,
        0 | 2 => 1,
        width => width,
    }
}

/// No table has this many entries.
const UNSET: u32 = u32::MAX;

/// Builds a frame's rows from projected ones. The projection's tables are
/// mapped to the frame's by index, so a text or style is looked up once
/// however many cells show it.
struct TableBuilder<'a> {
    source: &'a ProjectedTables,
    tables: FrameTables,
    /// The frame's grapheme for each projected text, by display width.
    graphemes: Vec<[u32; 3]>,
    styles: Vec<u32>,
    /// A cell of these rows has lost a part.
    reduced: bool,
}

impl<'a> TableBuilder<'a> {
    fn new(source: &'a ProjectedTables) -> Self {
        let mut tables = FrameTables::default();
        // Entry 0 is the blank cell, which most of a screen is.
        tables.grapheme(&Grapheme {
            text: " ".to_string(),
            display_width: 1,
        });
        tables.style(&default_style());
        Self {
            source,
            tables,
            graphemes: vec![[UNSET; 3]; source.text_count()],
            styles: vec![UNSET; source.style_count()],
            reduced: false,
        }
    }

    fn anchored_rows(
        &mut self,
        rows: &[ProjectedRow],
        first_anchor: LogicalCellAnchor,
    ) -> Result<Vec<TerminalRow>, TerminalReplayError> {
        let mut projected = Vec::with_capacity(rows.len());
        let mut line_id = first_anchor.logical_line_id;
        let mut logical_offset = first_anchor.logical_cell_offset;
        for (index, row) in rows.iter().enumerate() {
            if index > 0 && !row_continues(rows, index) {
                line_id = line_id
                    .checked_add(1)
                    .ok_or(TerminalReplayError::ColdHistoryInvariant)?;
                logical_offset = 0;
            }
            let (cells, span) = self.cells(row)?;
            projected.push(TerminalRow {
                row_id: stable_hot_row_id(
                    LogicalCellAnchor {
                        logical_line_id: line_id,
                        logical_cell_offset: logical_offset,
                    },
                    span,
                    u16::try_from(row.cells.len()).unwrap_or(u16::MAX),
                )?,
                continues_from_previous: logical_offset > 0,
                cells,
                termination: row_termination(rows, index) as i32,
                logical_line_id: line_id,
                logical_cell_offset: logical_offset,
                logical_cell_span: span,
            });
            logical_offset = logical_offset
                .checked_add(span)
                .ok_or(TerminalReplayError::ColdHistoryInvariant)?;
        }
        Ok(projected)
    }

    fn cells(
        &mut self,
        row: &ProjectedRow,
    ) -> Result<(Vec<TerminalCell>, u32), TerminalReplayError> {
        let mut cells = Vec::with_capacity(row.cells.len());
        let mut span = 0_u32;
        // The blank where a wide character didn't fit is no part of the line.
        // With it, the row would reach into the next one.
        let line_cells = row.cells.len() - usize::from(row.spacer_head);
        for (column, cell) in row.cells[..line_cells].iter().enumerate() {
            let width = projected_cell_width(&row.cells, column);
            self.reduced |= cell.reduced;
            cells.push(TerminalCell {
                grapheme_index: self.grapheme(cell, width),
                style_index: self.style(cell),
            });
            span = span
                .checked_add(u32::from(width))
                .ok_or_else(|| engine_error("measure projected row", -100))?;
        }
        Ok((cells, span))
    }

    fn grapheme(&mut self, cell: &ProjectedCell, width: u8) -> u32 {
        let text = self.source.text(cell);
        if is_canonical_blank_grapheme(text, width) {
            return 0;
        }
        let known = &mut self.graphemes[cell.text_index()][usize::from(width.min(2))];
        if *known == UNSET {
            *known = self.tables.grapheme(&Grapheme {
                text: text.to_string(),
                display_width: u32::from(width),
            });
        }
        *known
    }

    fn style(&mut self, cell: &ProjectedCell) -> u32 {
        let known = self.styles[cell.style_index()];
        if known != UNSET {
            return known;
        }
        let address = self.source.link(cell);
        let hyperlink_index = if address.is_empty() {
            0
        } else {
            self.tables.hyperlink(&Hyperlink {
                uri: address.to_string(),
                params: String::new(),
            })
        };
        let index = self
            .tables
            .style(&cell_style(self.source.style(cell), hyperlink_index));
        self.styles[cell.style_index()] = index;
        index
    }

    fn finish(self) -> (TerminalTables, bool) {
        let (tables, reduced) = self.tables.finish();
        (tables, reduced || self.reduced)
    }
}

/// The identity of a row the terminal still holds, with the high bit clear.
/// It is the row's place, except past a million cells into one line, where a
/// digest of that place stands in: a long line is no reason to refuse a view.
fn stable_hot_row_id(
    anchor: LogicalCellAnchor,
    span: u32,
    columns: u16,
) -> Result<u64, TerminalReplayError> {
    const LOGICAL_CELL_OFFSET_LIMIT: u32 = 1 << 20;

    if anchor.logical_cell_offset >= LOGICAL_CELL_OFFSET_LIMIT {
        return Ok((cold_row_id(anchor, span, columns) & !COLD_ROW_ID_MASK).max(1));
    }
    anchor
        .logical_line_id
        .checked_mul(u64::from(LOGICAL_CELL_OFFSET_LIMIT))
        .and_then(|base| base.checked_add(u64::from(anchor.logical_cell_offset)))
        .and_then(|value| value.checked_add(1))
        .filter(|value| value & COLD_ROW_ID_MASK == 0)
        .ok_or(TerminalReplayError::ColdHistoryInvariant)
}

pub(super) fn row_continues(rows: &[ProjectedRow], index: usize) -> bool {
    let row = &rows[index];
    index == 0 && row.continues || index > 0 && rows[index - 1].wraps && row.continues
}

fn row_termination(rows: &[ProjectedRow], index: usize) -> RowTermination {
    let row = &rows[index];
    if row.wraps && rows.get(index + 1).is_none_or(|next| next.continues) {
        RowTermination::SoftWrap
    } else {
        RowTermination::HardBreak
    }
}

pub(super) fn cell_style(style: &ProjectedStyle, hyperlink_index: u32) -> CellStyle {
    CellStyle {
        foreground: terminal_color(&style.foreground),
        background: terminal_color(&style.background),
        underline_color: terminal_color(&style.underline_color),
        flags: u64::from(style.flags),
        underline: match style.underline {
            1 => UnderlineKind::Single,
            2 => UnderlineKind::Double,
            3 => UnderlineKind::Curly,
            4 => UnderlineKind::Dotted,
            5 => UnderlineKind::Dashed,
            _ => UnderlineKind::None,
        } as i32,
        hyperlink_index,
    }
}

fn terminal_color(color: &ProjectedColor) -> Option<TerminalColor> {
    match color {
        ProjectedColor::Default => None,
        ProjectedColor::Palette(value) => Some(TerminalColor {
            kind: ColorKind::Palette as i32,
            value: u32::from(*value),
        }),
        ProjectedColor::Rgb(red, green, blue) => Some(TerminalColor {
            kind: ColorKind::Rgb as i32,
            value: u32::from_be_bytes([0, *red, *green, *blue]),
        }),
    }
}

fn cursor_shape(shape: u8) -> i32 {
    (match shape {
        0 => CursorShape::Bar,
        2 => CursorShape::Underline,
        _ => CursorShape::Block,
    }) as i32
}

fn presentation_input_modes(presentation: &Presentation) -> InputModes {
    InputModes {
        application_cursor_keys: presentation.application_cursor,
        application_keypad: presentation.application_keypad,
        bracketed_paste: presentation.bracketed_paste,
        focus_reporting: presentation.focus_reporting,
        mouse_tracking: (match presentation.mouse_tracking {
            1 => MouseTrackingMode::X10,
            2 => MouseTrackingMode::Button,
            3 => MouseTrackingMode::Any,
            _ => MouseTrackingMode::None,
        }) as i32,
        mouse_encoding: (match presentation.mouse_encoding {
            2 => MouseEncoding::Utf8,
            3 => MouseEncoding::Sgr,
            4 => MouseEncoding::Urxvt,
            5 => MouseEncoding::PixelSgr,
            _ => MouseEncoding::Default,
        }) as i32,
        insert: presentation.insert_mode,
        origin: presentation.origin_mode,
        auto_wrap: presentation.auto_wrap,
        newline: presentation.newline_mode,
        reverse_wraparound: presentation.reverse_wrap,
        synchronized_output: presentation.synchronized_output,
    }
}

fn engine_error(operation: &'static str, code: i32) -> TerminalReplayError {
    TerminalReplayError::TerminalEngineFailure { operation, code }
}

#[cfg(test)]
mod tests {
    use super::*;
    use terminal_core_ghostty::{
        NativeHistoryAnchor, NativeHistoryProjectedRow, NativeHistoryProjectionWork,
        ProjectedTablesBuilder,
    };

    const FIRST_LINE: LogicalCellAnchor = LogicalCellAnchor {
        logical_line_id: 1,
        logical_cell_offset: 0,
    };

    fn row(cells: Vec<ProjectedCell>) -> ProjectedRow {
        ProjectedRow {
            wraps: false,
            continues: false,
            spacer_head: false,
            cells,
        }
    }

    fn project(
        source: &ProjectedTables,
        rows: &[ProjectedRow],
    ) -> (Vec<TerminalRow>, TerminalTables) {
        let mut tables = TableBuilder::new(source);
        let rows = tables.anchored_rows(rows, FIRST_LINE).unwrap();
        let (tables, reduced) = tables.finish();
        assert!(!reduced);
        (rows, tables)
    }

    fn emphasized() -> ProjectedStyle {
        ProjectedStyle {
            foreground: ProjectedColor::Palette(4),
            flags: 1,
            ..ProjectedStyle::default()
        }
    }

    #[test]
    fn projects_live_wrap_flags_by_the_following_row_boundary() {
        let mut source = ProjectedTablesBuilder::default();
        let mut row = |text: &str, wraps, continues| ProjectedRow {
            wraps,
            continues,
            spacer_head: false,
            cells: vec![source.cell(text, 1, ProjectedStyle::default(), "")],
        };
        let rows = vec![
            row("a", true, false),
            row("b", true, true),
            row("c", false, false),
        ];
        let (projected, _) = project(&source.finish(), &rows);

        assert_eq!(projected[0].termination, RowTermination::SoftWrap as i32);
        assert_eq!(projected[1].termination, RowTermination::HardBreak as i32);
        assert_eq!(projected[0].logical_line_id, projected[1].logical_line_id);
        assert_ne!(projected[1].logical_line_id, projected[2].logical_line_id);
    }

    #[test]
    fn incomplete_wide_pairs_project_as_narrow_cells_within_the_grid() {
        let mut source = ProjectedTablesBuilder::default();
        // An orphan tail, a head followed by a narrow cell, one intact pair,
        // a second tail after that pair, and a head truncated at the edge.
        let cells = [
            ("", 0),
            ("A", 2),
            ("B", 1),
            ("C", 2),
            ("", 0),
            ("", 0),
            ("D", 2),
        ]
        .map(|(text, width)| source.cell(text, width, ProjectedStyle::default(), ""));
        let (projected, tables) = project(&source.finish(), &[row(cells.to_vec())]);

        let widths = projected[0]
            .cells
            .iter()
            .map(|cell| {
                let grapheme = &tables.graphemes[cell.grapheme_index as usize];
                (grapheme.text.as_str(), grapheme.display_width)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            widths,
            vec![
                (" ", 1),
                ("A", 1),
                ("B", 1),
                ("C", 2),
                ("", 0),
                (" ", 1),
                ("D", 1),
            ]
        );
        assert_eq!(projected[0].logical_cell_span, 7);
    }

    #[test]
    fn one_text_shown_in_two_widths_has_an_entry_for_each() {
        let mut source = ProjectedTablesBuilder::default();
        let cells = [("C", 2), ("", 0), ("C", 2)]
            .map(|(text, width)| source.cell(text, width, ProjectedStyle::default(), ""));
        let (projected, tables) = project(&source.finish(), &[row(cells.to_vec())]);

        let shown = |index: usize| {
            let cell = &projected[0].cells[index];
            &tables.graphemes[cell.grapheme_index as usize]
        };
        assert_eq!((shown(0).text.as_str(), shown(0).display_width), ("C", 2));
        assert_eq!((shown(2).text.as_str(), shown(2).display_width), ("C", 1));
    }

    #[test]
    fn blank_default_cells_are_entry_zero_and_add_none() {
        const ROWS: usize = 80;
        const COLUMNS: usize = 160;

        let mut source = ProjectedTablesBuilder::default();
        let rows = (0..ROWS)
            .map(|_| {
                row((0..COLUMNS)
                    .map(|column| {
                        let text = if column % 2 == 0 { "" } else { " " };
                        source.cell(text, 1, ProjectedStyle::default(), "")
                    })
                    .collect())
            })
            .collect::<Vec<_>>();
        let (projected, tables) = project(&source.finish(), &rows);

        assert_eq!(projected.len(), ROWS);
        assert!(projected.iter().all(|row| row.cells.len() == COLUMNS));
        assert!(
            projected
                .iter()
                .flat_map(|row| &row.cells)
                .all(|cell| { cell.grapheme_index == 0 && cell.style_index == 0 })
        );
        assert_eq!(tables.graphemes.len(), 1);
        assert_eq!(tables.styles.len(), 1);
    }

    #[test]
    fn cells_of_one_style_share_its_entry() {
        const ROWS: usize = 80;
        const COLUMNS: usize = 160;

        let mut source = ProjectedTablesBuilder::default();
        let rows = (0..ROWS)
            .map(|_| {
                row((0..COLUMNS)
                    .map(|_| source.cell(" ", 1, emphasized(), ""))
                    .collect())
            })
            .collect::<Vec<_>>();
        let (projected, tables) = project(&source.finish(), &rows);

        assert_eq!(projected.len(), ROWS);
        assert!(projected.iter().all(|row| row.cells.len() == COLUMNS));
        assert!(
            projected
                .iter()
                .flat_map(|row| &row.cells)
                .all(|cell| cell.grapheme_index == 0 && cell.style_index == 1)
        );
        assert_eq!(tables.graphemes.len(), 1);
        assert_eq!(tables.styles.len(), 2);
    }

    #[test]
    fn adjacent_style_reuse_preserves_run_boundaries_and_hyperlinks() {
        const FIRST: &str = "https://example.invalid/first";
        const SECOND: &str = "https://example.invalid/second";

        let mut source = ProjectedTablesBuilder::default();
        let mut cells = |styles: &[(ProjectedStyle, &str)]| {
            row(styles
                .iter()
                .map(|(style, link)| source.cell(" ", 1, *style, link))
                .collect())
        };
        let plain = (ProjectedStyle::default(), "");
        let rows = vec![
            cells(&[
                plain,
                plain,
                (emphasized(), ""),
                (emphasized(), ""),
                (emphasized(), FIRST),
                (emphasized(), FIRST),
                (emphasized(), ""),
                plain,
            ]),
            cells(&[
                (emphasized(), FIRST),
                (emphasized(), FIRST),
                (emphasized(), SECOND),
                (emphasized(), SECOND),
            ]),
        ];
        let (projected, tables) = project(&source.finish(), &rows);

        assert_eq!(
            projected
                .iter()
                .map(|row| row
                    .cells
                    .iter()
                    .map(|cell| cell.style_index)
                    .collect::<Vec<_>>())
                .collect::<Vec<_>>(),
            vec![vec![0, 0, 1, 1, 2, 2, 1, 0], vec![2, 2, 3, 3]]
        );
        assert_eq!(tables.styles.len(), 4);
        assert_eq!(tables.styles[1].hyperlink_index, 0);
        assert_eq!(tables.styles[2].hyperlink_index, 1);
        assert_eq!(tables.styles[3].hyperlink_index, 2);
        assert_eq!(
            tables
                .hyperlinks
                .iter()
                .map(|link| link.uri.as_str())
                .collect::<Vec<_>>(),
            vec![FIRST, SECOND]
        );
    }

    #[test]
    fn a_view_is_reduced_by_the_rows_it_shows_and_by_no_other() {
        let mut source = ProjectedTablesBuilder::default();
        let too_long = "a".repeat(5_000);
        let rows = ["", too_long.as_str(), ""]
            .map(|link| row(vec![source.cell("x", 1, ProjectedStyle::default(), link)]));
        let source = source.finish();
        let reduced = |rows: &[ProjectedRow]| {
            structured_viewport_rows(
                rows,
                &source,
                false,
                false,
                None,
                FIRST_LINE,
                ProjectedColorOverrides::default(),
            )
            .unwrap()
            .content_reduced
        };

        assert!(reduced(&rows));
        assert!(reduced(&rows[1..2]));
        assert!(!reduced(&rows[..1]) && !reduced(&rows[2..]));
    }

    #[test]
    fn a_kept_row_that_ends_in_lost_detail_says_so() {
        let mut source = ProjectedTablesBuilder::default();
        let cells = ["", &"a".repeat(5_000), ""]
            .map(|link| source.cell(" ", 1, ProjectedStyle::default(), link));
        let view = native_history_viewport_rows(NativeHistoryProjection {
            columns: 3,
            rows: vec![NativeHistoryProjectedRow {
                anchor: NativeHistoryAnchor {
                    logical_line_id: 1,
                    logical_cell_offset: 0,
                },
                row: row(cells.to_vec()),
            }],
            tables: source.finish(),
            work: NativeHistoryProjectionWork::default(),
            has_more_before: false,
            has_more_after: false,
        })
        .unwrap();

        assert!(view.content_reduced);
        assert_eq!(view.rows[0].cells.len(), 2, "only the plain blank goes");
    }

    #[test]
    fn an_rgb_color_keeps_its_value() {
        let mut source = ProjectedTablesBuilder::default();
        let cell = source.cell(
            "x",
            1,
            ProjectedStyle {
                foreground: ProjectedColor::Rgb(0x0c, 0x22, 0x38),
                ..ProjectedStyle::default()
            },
            "",
        );
        let (_, tables) = project(&source.finish(), &[row(vec![cell])]);

        let shown = tables.styles[1].foreground.unwrap();
        assert_eq!(
            (shown.kind, shown.value),
            (ColorKind::Rgb as i32, 0x0c_22_38)
        );
    }
}
