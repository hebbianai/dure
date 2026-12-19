/** What a Browser pane saves in its panel's parameters. */
export interface BrowserPaneParameters {
	readonly binding: unknown;
	readonly creation: unknown;
}

const same = (left: BrowserPaneParameters, right: BrowserPaneParameters) =>
	left.binding === right.binding && left.creation === right.creation;

/** Tells what a pane saved itself, which a later render brings back, from
 *  what something else asked it to show. By then the pane may have moved on,
 *  so its own words are known by having been saved, not by matching it now. */
export function trackBrowserPaneParameters(initial: BrowserPaneParameters) {
	let received = initial;
	/** Saved here and not yet brought back, oldest first. */
	let saved: readonly BrowserPaneParameters[] = [];
	return {
		save(next: BrowserPaneParameters): void {
			if (!same(saved[saved.length - 1] ?? received, next)) saved = [...saved, next];
		},
		/** Whether `next`, the parameters of this render, came from outside. */
		receive(next: BrowserPaneParameters): boolean {
			if (same(received, next)) return false;
			received = next;
			// A render can bring back several saves at once, as the last of them.
			const own = saved.findIndex((save) => same(save, next));
			saved = own < 0 ? [] : saved.slice(own + 1);
			return own < 0;
		},
	};
}
