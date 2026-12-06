// The shape of a lead's worker column as data: how many columns and rows its
// workers take, which worker sits in which row, and whether one more worker
// still gets a readable cell. Dockview is applied elsewhere
// (workerColumnPlacement.ts); this module only decides.

export interface WorkerGridShape {
	readonly columns: number;
	readonly rows: number;
}

/** A pane's size in CSS pixels. */
export interface PaneSize {
	readonly width: number;
	readonly height: number;
}

/** About the smallest worker pane that still reads: its header keeps the
 * agent's name and its body a few lines of output (#1304). */
export const WORKER_PANE_FLOOR: PaneSize = { width: 220, height: 160 };

/** The balanced grid for `count` workers. It grows a row before a column, so
 * the column beside the lead stays taller than it is wide:
 * 1 → 1×1, 2 → 1×2, 3–4 → 2×2, 5–6 → 2×3, 7–9 → 3×3, 10–12 → 3×4
 * (columns × rows). */
export function workerGridShape(count: number): WorkerGridShape {
	if (count <= 0) return { columns: 0, rows: 0 };
	const rows = Math.ceil(Math.sqrt(count));
	return { columns: Math.ceil(count / rows), rows };
}

/** Workers in start order, row by row: every row but the last is full, and
 * the last holds whoever is left. */
export function workerGridRows<Worker>(workers: readonly Worker[]): Worker[][] {
	const { columns } = workerGridShape(workers.length);
	const rows: Worker[][] = [];
	for (let start = 0; start < workers.length; start += columns) {
		rows.push(workers.slice(start, start + columns));
	}
	return rows;
}

/** The room a worker column takes, from its cells' sizes in the rows
 * workerGridRows lays out: the widest row across, and each row's tallest
 * cell stacked. */
export function workerColumnSize(
	rows: readonly (readonly PaneSize[])[],
): PaneSize {
	let width = 0;
	let height = 0;
	for (const row of rows) {
		width = Math.max(
			width,
			row.reduce((sum, cell) => sum + cell.width, 0),
		);
		height += Math.max(0, ...row.map((cell) => cell.height));
	}
	return { width, height };
}

/** Whether a column of `count` workers that takes `size` has a readable cell
 * left for one more: the next grid shape over the same room keeps every
 * cell at least `floor`. */
export function workerColumnHasRoom(
	count: number,
	size: PaneSize,
	floor: PaneSize = WORKER_PANE_FLOOR,
): boolean {
	const next = workerGridShape(count + 1);
	return (
		size.width / next.columns >= floor.width &&
		size.height / next.rows >= floor.height
	);
}
