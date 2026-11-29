// The rows a person picks in a list to act on them together: Cmd/Ctrl-click
// adds or removes one, Shift-click takes every row from the last one clicked,
// and a plain click picks none and goes to that row alone. An action started
// from a picked row acts on every picked row; from any other row, on that row
// alone. Every list with picks (Spaces, Work) follows these rules and shows a
// picked row the same way. The module imports no store or React.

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

/** A picked row's surface: one step above the selection's tint, so it reads
 * as picked over the row in focus. Light lays the pane's face and hairline on
 * the glass, dark a brighter tint (the rail's active chip, railTone.ts). It
 * holds under the pointer. */
export const PICKED_ROW_SURFACE =
	"bg-glass-pane/75 inset-ring-1 inset-ring-glass-pane-border hover:bg-glass-pane/75 hover:inset-ring-glass-pane-border dark:bg-foreground/[0.13] dark:inset-ring-0 dark:hover:bg-foreground/[0.13] dark:hover:inset-ring-0";
