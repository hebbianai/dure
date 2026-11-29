// Keyboard focus in the Work list, by entry key. Every row is an AgentRow,
// which carries its entry's key (data-agent-row-key); the list itself is the
// element marked data-slot="work-list". Detail columns render rows too, so
// lookups stay inside the list. The module imports no store or React.

const ROW_KEY_ATTRIBUTE = "data-agent-row-key";

/** The Work list in `document`, or null while this window does not show it. */
export function workListIn(document: Document): Element | null {
	return document.querySelector('[data-slot="work-list"]');
}

/** Focus the row of the first of `keys` that `list` shows; false when it
 * shows none of them (folded away, or gone). */
export function focusWorkListRow(
	list: ParentNode | null | undefined,
	keys: Iterable<string>,
): boolean {
	if (!list) return false;
	for (const key of keys) {
		const row = list.querySelector<HTMLElement>(
			`[${ROW_KEY_ATTRIBUTE}="${CSS.escape(key)}"]`,
		);
		if (row) {
			row.focus();
			return true;
		}
	}
	return false;
}

/** The key of the row an event came from, when it came from a row. */
export function workListRowKey(target: EventTarget | null): string | undefined {
	if (!(target instanceof Element)) return undefined;
	return (
		target.closest(`[${ROW_KEY_ATTRIBUTE}]`)?.getAttribute(ROW_KEY_ATTRIBUTE) ??
		undefined
	);
}
