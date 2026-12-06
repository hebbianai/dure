// The shape of a lead's worker column as data: how many columns and rows its
// workers take, and which worker sits in which row. Dockview is applied
// elsewhere (workerColumnPlacement.ts); this module only decides.

export interface WorkerGridShape {
	readonly columns: number;
	readonly rows: number;
}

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
