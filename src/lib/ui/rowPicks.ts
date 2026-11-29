// The rows a person picks in a list to act on them together: Cmd/Ctrl-click
// adds or removes one, Shift-click takes every row from the last one clicked,
// and a plain click picks none and goes to that row alone. An action started
// from a picked row acts on every picked row; from any other row, on that row
// alone. Every list with picks (Spaces, Work) follows these rules and draws
// picked rows the same way, adjacent ones as one surface. The module imports
// no store or React.

/** A row a click landed on: its key, and its place among the rows as drawn
 * when the list draws a row more than once (Work shows a waiting agent under
 * Needs you and again in its group). Without a place, it is the row's first. */
export interface RowAt {
	readonly key: string;
	readonly at?: number;
}

export interface RowPicks {
	readonly keys: ReadonlySet<string>;
	/** The row a Shift-click ranges from: the last row clicked plainly or with
	 * Cmd/Ctrl. */
	readonly anchor: RowAt | null;
}

export const NO_ROW_PICKS: RowPicks = { keys: new Set(), anchor: null };

/** What a click on a row does. */
export type RowClick = "plain" | "toggle" | "range";

interface ClickModifiers {
	readonly metaKey: boolean;
	readonly ctrlKey: boolean;
	readonly shiftKey: boolean;
}

/** Where a row is among the rows as drawn (`drawn`, keys in order, a key
 * once per place it is drawn): its own place while that still shows it,
 * otherwise the key's first place; -1 when it is off screen. */
function placeOf(row: RowAt | null, drawn: readonly string[]): number {
	if (!row) return -1;
	return row.at !== undefined && drawn[row.at] === row.key
		? row.at
		: drawn.indexOf(row.key);
}

/** A click's kind among the rows as drawn. A range needs its anchor on
 * screen; without one, a Shift-click is a plain click. */
export function rowClickOf(
	event: ClickModifiers,
	anchor: RowAt | null,
	drawn: readonly string[],
): RowClick {
	if (event.metaKey || event.ctrlKey) return "toggle";
	if (event.shiftKey && placeOf(anchor, drawn) !== -1) return "range";
	return "plain";
}

/** The picked keys after a click on `clicked` among the rows as drawn: none
 * after a plain click, one more or one fewer after a toggle, and every row
 * drawn from the anchor's place to the clicked one after a range. */
export function rowKeysAfterClick(
	keys: ReadonlySet<string>,
	anchor: RowAt | null,
	clicked: RowAt,
	click: RowClick,
	drawn: readonly string[],
): ReadonlySet<string> {
	switch (click) {
		case "plain":
			return new Set();
		case "toggle": {
			const next = new Set(keys);
			if (next.has(clicked.key)) next.delete(clicked.key);
			else next.add(clicked.key);
			return next;
		}
		case "range": {
			const from = placeOf(anchor, drawn);
			const to = placeOf(clicked, drawn);
			if (from === -1 || to === -1) return keys;
			const [low, high] = from < to ? [from, to] : [to, from];
			return new Set(drawn.slice(low, high + 1));
		}
	}
}

/** The anchor after a click: the row clicked, except that a range keeps the
 * row it ranged from. */
export function rowAnchorAfterClick(
	anchor: RowAt | null,
	clicked: RowAt,
	click: RowClick,
): RowAt | null {
	return click === "range" ? anchor : clicked;
}

/** The picks after a click on `clicked` among the rows as drawn. */
export function rowPicksAfterClick(
	picks: RowPicks,
	clicked: RowAt,
	click: RowClick,
	drawn: readonly string[],
): RowPicks {
	const keys = rowKeysAfterClick(
		picks.keys,
		picks.anchor,
		clicked,
		click,
		drawn,
	);
	const anchor = rowAnchorAfterClick(picks.anchor, clicked, click);
	return keys === picks.keys && anchor === picks.anchor
		? picks
		: { keys, anchor };
}

/** The picked keys still on screen: a row folded away, filtered out or gone
 * leaves the picks, so an action acts only on what the person sees. The same
 * set when every one is still there. */
export function rowPicksWithin(
	keys: ReadonlySet<string>,
	order: readonly string[],
): ReadonlySet<string> {
	if (keys.size === 0) return keys;
	const shown = new Set(order);
	const kept = [...keys].filter((key) => shown.has(key));
	return kept.length === keys.size ? keys : new Set(kept);
}

/** What an action started from `key`'s row acts on: every picked row when it
 * is one of them, otherwise that row alone. */
export function rowPicksTargets(
	keys: ReadonlySet<string>,
	key: string,
): ReadonlySet<string> {
	return keys.has(key) ? keys : new Set([key]);
}

/** Where a picked row sits among the picked rows drawn next to it. A run of
 * adjacent picked rows is one surface: rounded at its outer corners, with no
 * hairline or gap inside it. */
export type PickedRun = "alone" | "first" | "middle" | "last";

/** One line a list draws, in order: a row, with how far it is indented, or
 * anything else between rows (a heading, a fold's summary, an inline
 * question), which ends a run. */
export type PickRunLine = {
	readonly key: string;
	readonly level: number;
} | null;

/** Each picked row's place in its run. Rows join a run only when they are
 * drawn one after the other at the same indent. */
export function pickedRuns(
	lines: readonly PickRunLine[],
	picked: ReadonlySet<string>,
): ReadonlyMap<string, PickedRun> {
	const runs = new Map<string, PickedRun>();
	const isPicked = (
		line: PickRunLine | undefined,
	): line is NonNullable<PickRunLine> => Boolean(line && picked.has(line.key));
	lines.forEach((line, index) => {
		if (!isPicked(line)) return;
		const previous = lines[index - 1];
		const next = lines[index + 1];
		const before = isPicked(previous) && previous.level === line.level;
		const after = isPicked(next) && next.level === line.level;
		runs.set(
			line.key,
			before ? (after ? "middle" : "last") : after ? "first" : "alone",
		);
	});
	return runs;
}

/** The pane's hairline drawn only on the sides a run shows. Tailwind reads
 * classes as written, so each run spells its own. */
const PICKED_RUN_EDGES: Readonly<Record<PickedRun, string>> = {
	alone: "inset-ring-1 inset-ring-glass-pane-border",
	first:
		"rounded-b-none shadow-[inset_0_1px_0_var(--color-glass-pane-border),inset_1px_0_0_var(--color-glass-pane-border),inset_-1px_0_0_var(--color-glass-pane-border)]",
	middle:
		"rounded-none shadow-[inset_1px_0_0_var(--color-glass-pane-border),inset_-1px_0_0_var(--color-glass-pane-border)]",
	last: "rounded-t-none shadow-[inset_0_-1px_0_var(--color-glass-pane-border),inset_1px_0_0_var(--color-glass-pane-border),inset_-1px_0_0_var(--color-glass-pane-border)]",
};

/** A picked row's surface: one step above the selection's tint, so it reads
 * as picked over the row in focus. Light lays the pane's face and hairline on
 * the glass, dark a brighter tint (the rail's active chip, railTone.ts). A
 * run shares one face and one outline. It holds under the pointer. */
export function pickedRowSurface(run: PickedRun): string {
	return `bg-glass-pane/75 hover:bg-glass-pane/75 dark:bg-foreground/[0.13] dark:hover:bg-foreground/[0.13] dark:inset-ring-0 dark:shadow-none ${PICKED_RUN_EDGES[run]}`;
}
