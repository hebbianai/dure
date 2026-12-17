// The Work view's own presentation state: which row is selected, how deep
// the list goes, whether it groups by project, which folds and which
// managers' rows are open, whether the details' managed agents are unfolded,
// and which agents are pinned as columns beside the selection. It belongs to one window; the main window
// keeps it across restarts. Nothing here records an answer or an
// acknowledgement. The module imports no store, i18n or React.
import { isShellNodeKey } from "@/lib/agents/relations/shellRelationNodes";
import { asRecord } from "@/lib/payloadGuards";
import { withKey, withoutKey } from "@/lib/state/orderedKeys";
import {
	RESULTS_TODAY_FOLD_KEY,
	type WorkDepth,
	type WorkGrouping,
} from "@/lib/work/workViewList";

export interface WorkViewState {
	/** The selected entry's key (an Agent id, or a shell pane's key). Drilling
	 * into an agent from any column selects it. */
	readonly selected: string | null;
	readonly depth: WorkDepth;
	readonly grouping: WorkGrouping;
	/** Keys of the folds the person opened (WorkListFold.key): today's
	 * results, each group's or manager's idle and ended agents. Every fold
	 * starts closed. */
	readonly openFolds: readonly string[];
	/** The managers' rows the person opened (true) or closed (false) in the
	 * list, by key; one they left alone opens by its depth's default
	 * (WorkListManaged.openByDefault). Choosing another depth clears them. */
	readonly managerRowsOpen: Readonly<Record<string, boolean>>;
	/** Whether a detail's agents it manages are unfolded: one setting for the
	 * selection's column and every pinned one. */
	readonly managedOpen: boolean;
	/** Agent ids the person pinned as detail columns, left to right. A pin
	 * stays until the person removes it, even after its agent is gone. */
	readonly pinned: readonly string[];
}

export const WORK_VIEW_DEFAULT: WorkViewState = {
	selected: null,
	depth: "top",
	grouping: "project",
	openFolds: [],
	managerRowsOpen: {},
	managedOpen: true,
	pinned: [],
};

const VERSION = 1;

/** An ordered set of keys, each once, in the order first saved. */
function normalizeKeys(value: unknown): readonly string[] {
	if (!Array.isArray(value)) return [];
	const keys = new Set<string>();
	for (const key of value) {
		if (typeof key === "string" && key.length > 0) keys.add(key);
	}
	return [...keys];
}

/** Each key's saved open state, a key once. */
function normalizeOpenStates(
	value: unknown,
): Readonly<Record<string, boolean>> {
	const states = asRecord(value);
	if (!states) return {};
	const kept: Record<string, boolean> = {};
	for (const [key, open] of Object.entries(states)) {
		if (key.length > 0 && typeof open === "boolean") kept[key] = open;
	}
	return kept;
}

/** Builds before folds were keyed saved one flag for today's results. */
function normalizeOpenFolds(state: Record<string, unknown>): readonly string[] {
	if (state.openFolds !== undefined) return normalizeKeys(state.openFolds);
	return state.resultsOpen === true ? [RESULTS_TODAY_FOLD_KEY] : [];
}

function normalizeWorkViewState(value: unknown): WorkViewState {
	const state = asRecord(value);
	if (!state) return WORK_VIEW_DEFAULT;
	return {
		selected:
			typeof state.selected === "string" && state.selected.length > 0
				? state.selected
				: null,
		depth: state.depth === "all" ? "all" : "top",
		grouping: state.grouping === "none" ? "none" : "project",
		openFolds: normalizeOpenFolds(state),
		// Absent in what builds before pins, the managed fold and managers'
		// rows saved; older builds ignore all three.
		managerRowsOpen: normalizeOpenStates(state.managerRowsOpen),
		managedOpen: state.managedOpen !== false,
		pinned: normalizeKeys(state.pinned),
	};
}

/** A saved state, or the defaults when it is absent, corrupt or from a
 * version this build does not know. */
export function parseWorkViewState(raw: string | null): WorkViewState {
	if (!raw) return WORK_VIEW_DEFAULT;
	try {
		const envelope = asRecord(JSON.parse(raw));
		return envelope?.version === VERSION
			? normalizeWorkViewState(envelope.state)
			: WORK_VIEW_DEFAULT;
	} catch {
		return WORK_VIEW_DEFAULT;
	}
}

export function serializeWorkViewState(state: WorkViewState): string {
	return JSON.stringify({ state: normalizeWorkViewState(state), version: VERSION });
}

/** `openFolds` with `foldKey` opened or closed, keeping only the folds the
 * list has now (`listFolds`): a fold gone with its project is forgotten. */
export function withFoldOpen(
	openFolds: readonly string[],
	foldKey: string,
	open: boolean,
	listFolds: readonly string[],
): readonly string[] {
	const next = (open ? withKey : withoutKey)(openFolds, foldKey);
	const kept = next.filter((key) => listFolds.includes(key));
	return kept.length === next.length ? next : kept;
}

/** `managerRowsOpen` with the row of `key` opened or closed, keeping only the
 * managers the list has now (`listManagers`): a choice for a row that no
 * longer manages agents, or is gone, is forgotten. */
export function withManagerRowOpen(
	managerRowsOpen: Readonly<Record<string, boolean>>,
	key: string,
	open: boolean,
	listManagers: Pick<ReadonlySet<string>, "has">,
): Readonly<Record<string, boolean>> {
	const next: Record<string, boolean> = {};
	for (const [kept, state] of Object.entries(managerRowsOpen)) {
		if (listManagers.has(kept)) next[kept] = state;
	}
	next[key] = open;
	return next;
}

/** `pinned` with `agentId` moved one column left (-1) or right (1);
 * unchanged at either end or when it is not pinned. */
export function withPinMoved(
	pinned: readonly string[],
	agentId: string,
	offset: -1 | 1,
): readonly string[] {
	const from = pinned.indexOf(agentId);
	const to = from + offset;
	if (from === -1 || to < 0 || to >= pinned.length) return pinned;
	const moved = [...pinned];
	moved[from] = moved[to];
	moved[to] = agentId;
	return moved;
}

/** What a column shows: an Agent, or a plain shell, which has no Agent
 * record and so cannot be pinned. */
type WorkDetailColumnKind = "agent" | "shell";

export interface WorkDetailColumn {
	readonly key: string;
	readonly kind: WorkDetailColumnKind;
	readonly pinned: boolean;
	readonly selected: boolean;
}

function columnKind(key: string): WorkDetailColumnKind {
	return isShellNodeKey(key) ? "shell" : "agent";
}

/** The detail columns side by side: the pinned agents in the person's order,
 * then the selection unless it is pinned already. Pinning the selection
 * keeps its column where it is, and selecting a pinned agent marks its
 * column instead of adding a second one. */
export function workDetailColumns(
	state: Pick<WorkViewState, "selected" | "pinned">,
): readonly WorkDetailColumn[] {
	const columns: WorkDetailColumn[] = state.pinned.map((key) => ({
		key,
		kind: columnKind(key),
		pinned: true,
		selected: key === state.selected,
	}));
	if (state.selected !== null && !state.pinned.includes(state.selected)) {
		columns.push({
			key: state.selected,
			kind: columnKind(state.selected),
			pinned: false,
			selected: true,
		});
	}
	return columns;
}

/** The state without `key`'s column: closing a pinned column unpins it,
 * closing the selection's clears the selection, and closing a pinned column
 * that is also selected does both, so the column is gone either way. The
 * list keeps its place and nothing else changes; a field that does not
 * change keeps its identity. */
export function withoutColumn(
	state: Pick<WorkViewState, "selected" | "pinned">,
	key: string,
): Pick<WorkViewState, "selected" | "pinned"> {
	return {
		selected: state.selected === key ? null : state.selected,
		pinned: withoutKey(state.pinned, key),
	};
}

/** The columns with `agentId`'s turned into `nextId`'s where it stands: the
 * selection, and a pin in its place in the order. One already pinned is not
 * pinned twice. */
export function withColumnFollowed(
	state: Pick<WorkViewState, "selected" | "pinned">,
	agentId: string,
	nextId: string,
): Pick<WorkViewState, "selected" | "pinned"> {
	return {
		selected: state.selected === agentId ? nextId : state.selected,
		pinned: state.pinned.includes(nextId)
			? withoutKey(state.pinned, agentId)
			: state.pinned.includes(agentId)
				? state.pinned.map((key) => (key === agentId ? nextId : key))
				: state.pinned,
	};
}

/** One control in a column's action row. Every column ends with the one
 * that closes it: `unpin` on a pinned column, `close` on the selection's. */
export type WorkColumnActionKind =
	| "moveLeft"
	| "moveRight"
	| "pin"
	| "unpin"
	| "close";

export interface WorkColumnAction {
	readonly kind: WorkColumnActionKind;
	readonly disabled: boolean;
}

/** Which kinds of column a person can pin. */
const PINNABLE: Readonly<Record<WorkDetailColumnKind, boolean>> = {
	agent: true,
	shell: false,
};

/** A column's controls, left to right. A pinned column moves among the
 * pinned ones (when there are others) and closes by unpinning; the
 * selection's column offers a pin when its kind can be pinned, then
 * closes. */
export function workColumnActions(
	column: Pick<WorkDetailColumn, "key" | "kind" | "pinned">,
	pinned: readonly string[],
): readonly WorkColumnAction[] {
	const action = (
		kind: WorkColumnActionKind,
		disabled = false,
	): WorkColumnAction => ({ kind, disabled });
	if (!column.pinned) {
		return PINNABLE[column.kind]
			? [action("pin"), action("close")]
			: [action("close")];
	}
	const index = pinned.indexOf(column.key);
	const moves =
		pinned.length > 1
			? [
					action("moveLeft", index <= 0),
					action("moveRight", index === -1 || index >= pinned.length - 1),
				]
			: [];
	return [...moves, action("unpin")];
}
