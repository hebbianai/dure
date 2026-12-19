import { describe, expect, it } from "vitest";
import {
	fitTerminalGrid,
	REDUCED_TERMINAL_NOTE_HEIGHT_PX,
} from "./terminalCellLimit";

const ROW = 15.75;

describe("a terminal in a pane larger than its Host can show", () => {
	it("leaves a grid within the limit alone", () => {
		const grid = { columns: 583, rows: 137 };
		expect(fitTerminalGrid(grid, 80_000, ROW)).toBe(grid);
	});

	it.each([
		{ columns: 788, rows: 137, maxCells: 80_000, fitted: [597, 134] },
		{ columns: 920, rows: 133, maxCells: 80_000, fitted: [615, 130] },
		{ columns: 512, rows: 512, maxCells: 80_000, fitted: [200, 400] },
		{ columns: 788, rows: 137, maxCells: 39_935, fitted: [298, 134] },
		// Narrower than the width that is kept: only rows are left to give up.
		{ columns: 150, rows: 400, maxCells: 20_000, fitted: [150, 133] },
	])(
		"gives up width before height: $columns×$rows at $maxCells cells",
		({ columns, rows, maxCells, fitted }) => {
			const grid = fitTerminalGrid({ columns, rows }, maxCells, ROW);
			expect([grid.columns, grid.rows]).toEqual(fitted);
			expect(grid.columns * grid.rows).toBeLessThanOrEqual(maxCells);
			// The line below never covers text.
			expect((rows - grid.rows) * ROW).toBeGreaterThanOrEqual(
				REDUCED_TERMINAL_NOTE_HEIGHT_PX,
			);
		},
	);
});
