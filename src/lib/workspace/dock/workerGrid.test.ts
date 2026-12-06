import { describe, expect, it } from "vitest";
import {
	WORKER_PANE_FLOOR,
	workerColumnHasRoom,
	workerColumnSize,
	workerGridRows,
	workerGridShape,
} from "@/lib/workspace/dock/workerGrid";

describe("workerGridShape", () => {
	it.each([
		[1, 1, 1],
		[2, 1, 2],
		[3, 2, 2],
		[4, 2, 2],
		[5, 2, 3],
		[6, 2, 3],
		[7, 3, 3],
		[9, 3, 3],
		[10, 3, 4],
		[12, 3, 4],
		[13, 4, 4],
		[17, 4, 5],
	])("%i workers take %i columns and %i rows", (count, columns, rows) => {
		expect(workerGridShape(count)).toEqual({ columns, rows });
	});

	it("takes no room without workers", () => {
		expect(workerGridShape(0)).toEqual({ columns: 0, rows: 0 });
	});
});

describe("workerGridRows", () => {
	const workers = (count: number) =>
		Array.from({ length: count }, (_, index) => `work-${index + 1}`);

	it("fills rows in start order and leaves the remainder in the last row", () => {
		expect(workerGridRows(workers(5))).toEqual([
			["work-1", "work-2"],
			["work-3", "work-4"],
			["work-5"],
		]);
		expect(workerGridRows(workers(10))).toEqual([
			["work-1", "work-2", "work-3"],
			["work-4", "work-5", "work-6"],
			["work-7", "work-8", "work-9"],
			["work-10"],
		]);
	});

	it("stacks two workers, one per row", () => {
		expect(workerGridRows(workers(2))).toEqual([["work-1"], ["work-2"]]);
	});

	it.each([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14])(
		"uses exactly the shape's rows for %i workers",
		(count) => {
			const rows = workerGridRows(workers(count));
			const shape = workerGridShape(count);
			expect(rows).toHaveLength(shape.rows);
			expect(rows.every((row) => row.length <= shape.columns)).toBe(true);
			expect(rows.flat()).toEqual(workers(count));
		},
	);

	it("has no rows without workers", () => {
		expect(workerGridRows([])).toEqual([]);
	});
});

describe("workerColumnSize", () => {
	const cell = (width: number, height: number) => ({ width, height });

	it("takes the widest row across and stacks each row's tallest cell", () => {
		expect(
			workerColumnSize([
				[cell(320, 230), cell(318, 230)],
				[cell(320, 228), cell(318, 231)],
				[cell(640, 229)],
			]),
		).toEqual({ width: 640, height: 690 });
	});

	it("takes no room without cells", () => {
		expect(workerColumnSize([])).toEqual({ width: 0, height: 0 });
	});
});

describe("workerColumnHasRoom", () => {
	// The worker column of a 1280×720 window: the right half beside the lead.
	const column = { width: 640, height: 690 };

	it.each([
		[0, true],
		[1, true],
		[3, true],
		[5, true],
		// A seventh worker makes it 3×3: 213 px wide cells.
		[6, false],
		[13, false],
	])("a column of %i workers has room for one more: %s", (count, room) => {
		expect(workerColumnHasRoom(count, column)).toBe(room);
	});

	it("keeps both sides at the floor", () => {
		expect(workerColumnHasRoom(3, { width: 440, height: 320 })).toBe(true);
		expect(workerColumnHasRoom(3, { width: 439, height: 320 })).toBe(false);
		expect(workerColumnHasRoom(3, { width: 440, height: 319 })).toBe(false);
		expect(workerColumnHasRoom(0, WORKER_PANE_FLOOR)).toBe(true);
	});
});
