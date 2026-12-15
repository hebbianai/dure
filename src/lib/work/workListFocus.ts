// Keyboard focus in the Work list, by entry key, and where its rows stand.
// Every row is an AgentRow, which carries its entry's key
// (data-agent-row-key); each line of the list, a row or a fold, says its
// level (data-work-list-level); the list itself is the element marked
// data-slot="work-list". Detail columns render rows too, so lookups stay
// inside the list. The module imports no store or React.

const ROW_KEY_ATTRIBUTE = "data-agent-row-key";

/** The attribute each line of the list (a row or a fold) carries its level
 * in: how many steps it is indented below its group's top level. */
export const WORK_LIST_LEVEL_ATTRIBUTE = "data-work-list-level";

/** The Work list in `document`, or null while this window does not show it. */
export function workListIn(document: Document): Element | null {
	return document.querySelector('[data-slot="work-list"]');
}

/** Focus the first of `keys` the list holds: its row, or the summary of the
 * fold that holds it closed, which is what a person sees in its place.
 * False when the list holds none of them (left out at this depth, or gone)
 * or none could take focus. */
export function focusWorkListRow(
	list: ParentNode | null | undefined,
	keys: Iterable<string>,
): boolean {
	if (!list) return false;
	for (const key of keys) {
		const row = list.querySelector<HTMLElement>(
			`[${ROW_KEY_ATTRIBUTE}="${CSS.escape(key)}"]`,
		);
		if (!row) continue;
		const target = closedFoldSummary(row, list) ?? row;
		target.focus();
		if (target.ownerDocument.activeElement === target) return true;
	}
	return false;
}

/** The summary of the outermost closed fold around `row` inside `list`. A
 * closed fold keeps its rows in the document but renders none, so they
 * cannot take focus. */
function closedFoldSummary(row: Element, list: ParentNode): HTMLElement | null {
	let summary: HTMLElement | null = null;
	for (
		let fold = row.parentElement?.closest("details");
		fold && list.contains(fold);
		fold = fold.parentElement?.closest("details")
	) {
		if (!fold.open) summary = fold.querySelector(":scope > summary");
	}
	return summary;
}

/** The key of the row an event came from, when it came from a row. */
export function workListRowKey(target: EventTarget | null): string | undefined {
	if (!(target instanceof Element)) return undefined;
	return (
		target.closest(`[${ROW_KEY_ATTRIBUTE}]`)?.getAttribute(ROW_KEY_ATTRIBUTE) ??
		undefined
	);
}

/** The level of the list line that holds `element`: 0 at its group's top
 * level, or outside any line. */
export function workListLevel(element: Element): number {
	const level = element
		.closest(`[${WORK_LIST_LEVEL_ATTRIBUTE}]`)
		?.getAttribute(WORK_LIST_LEVEL_ATTRIBUTE);
	return level ? Number(level) : 0;
}
