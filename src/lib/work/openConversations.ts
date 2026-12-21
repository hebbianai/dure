// The conversations the new Work screen (#2651) shows side by side in one
// window: their keys from left to right, and the one a click on a row of the
// list replaces.

export interface OpenConversations {
	/** The open ones' keys, left to right. None until one is chosen. */
	readonly columns: readonly string[];
	/** Where a click on a row shows; one of `columns`. */
	readonly selected: string | null;
}

export const NONE_OPEN: OpenConversations = { columns: [], selected: null };

/** A click on a row. One that is open already is selected where it stands;
 * another takes the selected one's place. */
export function withShown(state: OpenConversations, key: string): OpenConversations {
	if (state.columns.includes(key)) return state.selected === key ? state : { ...state, selected: key };
	const at = state.selected === null ? -1 : state.columns.indexOf(state.selected);
	return {
		columns: at === -1 ? [...state.columns, key] : state.columns.map((each, index) => (index === at ? key : each)),
		selected: key,
	};
}

/** "Open beside": before the open one at `at`, at the right end without it.
 * One that is open already moves there; it is never open twice. */
export function withOpenedBeside(state: OpenConversations, key: string, at?: number): OpenConversations {
	const from = state.columns.indexOf(key);
	const rest = state.columns.filter((each) => each !== key);
	// The places after the one it leaves moved one to the left with it.
	const asked = at === undefined ? rest.length : from !== -1 && from < at ? at - 1 : at;
	const place = Math.max(0, Math.min(rest.length, asked));
	return { columns: [...rest.slice(0, place), key, ...rest.slice(place)], selected: key };
}

/** Closed. Where it was the selected one, the one that takes its place is,
 * else the one before it. */
export function withClosed(state: OpenConversations, key: string): OpenConversations {
	const at = state.columns.indexOf(key);
	if (at === -1) return state;
	const columns = state.columns.filter((each) => each !== key);
	return { columns, selected: state.selected === key ? (columns[at] ?? columns[at - 1] ?? null) : state.selected };
}

/** Whether dropping `key` before the open one at `at` changes anything: not
 * on either side of where it stands. */
export function opensElsewhere(state: OpenConversations, key: string, at: number): boolean {
	const from = state.columns.indexOf(key);
	return from === -1 || (at !== from && at !== from + 1);
}
