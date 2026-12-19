import { create } from "zustand";

/** Hosts started before #2522 was fixed show a terminal only up to a number of
 * cells. A pane that is larger keeps its terminal below that number and says
 * so in a line at its lower edge. */

export interface TerminalGrid {
	readonly columns: number;
	readonly rows: number;
}

interface TerminalCellLimit {
	readonly maxCells: number;
	/** The pane is larger than that, so the terminal doesn't fill it. */
	readonly reduced: boolean;
	readonly dismissed: boolean;
}

/** What the line may take of the pane. A smaller terminal leaves it free, so
 * the line never covers text. */
export const REDUCED_TERMINAL_NOTE_HEIGHT_PX = 44;

/** Width goes first, down to this: lines end long before it, and the height
 * holds what a person came to read. */
const KEPT_COLUMNS = 200;

const useTerminalCellLimits = create<{
	readonly bySurface: ReadonlyMap<string, TerminalCellLimit>;
}>(() => ({ bySurface: new Map() }));

function update(
	surfaceId: string,
	change: (limit: TerminalCellLimit) => TerminalCellLimit | undefined,
): void {
	useTerminalCellLimits.setState((state) => {
		const limit = state.bySurface.get(surfaceId);
		const next = limit && change(limit);
		if (next === limit) return state;
		const bySurface = new Map(state.bySurface);
		if (next) bySurface.set(surfaceId, next);
		else bySurface.delete(surfaceId);
		return { bySurface };
	});
}

/** What the attached Host shows at most; `undefined` for one that shows it all. */
export function setTerminalCellLimit(
	surfaceId: string,
	maxCells: number | undefined,
): void {
	if (maxCells === undefined) {
		update(surfaceId, () => undefined);
		return;
	}
	if (!useTerminalCellLimits.getState().bySurface.has(surfaceId)) {
		useTerminalCellLimits.setState(({ bySurface }) => ({
			bySurface: new Map(bySurface).set(surfaceId, {
				maxCells,
				reduced: false,
				dismissed: false,
			}),
		}));
		return;
	}
	update(surfaceId, (limit) =>
		limit.maxCells === maxCells ? limit : { ...limit, maxCells },
	);
}

/** `grid` as large as `maxCells` lets it be, and the line's height free below
 * it. A grid within the limit stays as it is. */
export function fitTerminalGrid(
	grid: TerminalGrid,
	maxCells: number,
	rowHeight: number,
): TerminalGrid {
	if (grid.columns * grid.rows <= maxCells) return grid;
	const height = Math.max(
		1,
		grid.rows - Math.ceil(REDUCED_TERMINAL_NOTE_HEIGHT_PX / rowHeight),
	);
	const columns = Math.min(
		grid.columns,
		Math.max(Math.floor(maxCells / height), KEPT_COLUMNS),
	);
	return { columns, rows: Math.min(height, Math.floor(maxCells / columns)) };
}

/** The grid the pane may ask its Host for, out of the one it has room for. */
export function terminalGridForHost(
	surfaceId: string,
	grid: TerminalGrid,
	rowHeight: number,
): TerminalGrid {
	const limit = useTerminalCellLimits.getState().bySurface.get(surfaceId);
	if (!limit) return grid;
	const fitted = fitTerminalGrid(grid, limit.maxCells, rowHeight);
	const reduced = fitted !== grid;
	update(surfaceId, (current) =>
		current.reduced === reduced
			? current
			: { ...current, reduced, dismissed: false },
	);
	return fitted;
}

/** Closes the line until the terminal is drawn smaller the next time. */
export function dismissReducedTerminalNote(surfaceId: string): void {
	update(surfaceId, (limit) =>
		limit.dismissed ? limit : { ...limit, dismissed: true },
	);
}

export function useReducedTerminalNote(surfaceId: string): boolean {
	return useTerminalCellLimits(({ bySurface }) => {
		const limit = bySurface.get(surfaceId);
		return limit !== undefined && limit.reduced && !limit.dismissed;
	});
}
