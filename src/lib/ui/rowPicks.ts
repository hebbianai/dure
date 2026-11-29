// The rows a person picks in a list to act on them together: Cmd/Ctrl-click
// adds or removes one, Shift-click takes every row from the last one clicked,
// and a plain click picks none and goes to that row alone. An action started
// from a picked row acts on every picked row; from any other row, on that row
// alone. Every list with picks (Spaces, Work) follows these rules and draws
// picked rows the same way, adjacent ones as one surface. The module imports
// no store or React.

export interface RowPicks {
	readonly keys: ReadonlySet<string>;
	/** The row a Shift-click ranges from: the last row clicked plainly or with
	 * Cmd/Ctrl. */
	readonly anchor: string | null;
}

export const NO_ROW_PICKS: RowPicks = { keys: new Set(), anchor: null };

/** What a click on a row does. */
export type RowClick = "plain" | "toggle" | "range";

interface ClickModifiers {
	readonly metaKey: boolean;
	readonly ctrlKey: boolean;
	readonly shiftKey: boolean;
}

/** A click's kind among the rows on screen (`order`, as drawn). A range needs
 * its anchor on screen; without one, a Shift-click is a plain click. */
export function rowClickOf(
	event: ClickModifiers,
	picks: RowPicks,
	order: readonly string[],
): RowClick {
	if (event.metaKey || event.ctrlKey) return "toggle";
	if (event.shiftKey && picks.anchor !== null && order.includes(picks.anchor)) {
		return "range";
	}
	return "plain";
}

/** The picks after a click on `key` among the rows on screen (`order`). */
export function rowPicksAfterClick(
	picks: RowPicks,
	key: string,
	click: RowClick,
	order: readonly string[],
): RowPicks {
	switch (click) {
		case "plain":
			return { keys: new Set(), anchor: key };
		case "toggle": {
			const keys = new Set(picks.keys);
			if (keys.has(key)) keys.delete(key);
			else keys.add(key);
			return { keys, anchor: key };
		}
		case "range": {
			const from = order.indexOf(picks.anchor ?? "");
			const to = order.indexOf(key);
			if (from === -1 || to === -1) return picks;
			const [low, high] = from < to ? [from, to] : [to, from];
			return {
				keys: new Set(order.slice(low, high + 1)),
				anchor: picks.anchor,
			};
		}
	}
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
