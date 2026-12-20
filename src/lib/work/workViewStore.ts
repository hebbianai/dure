// The window-local store for the Work view's presentation state. The main
// window keeps it across restarts in its own Web Storage entry; other windows
// start from the defaults and keep nothing.
import { pageWork } from "@/lib/workspace/performance/pageWork";
import { create } from "zustand";
import {
	browserLocalStorage,
	readPresentationItem,
	writePresentationItem,
} from "@/lib/persistence/windowPresentationStorage";
import { windowSidebarScope } from "@/lib/sidebar/windowSidebarState";
import { withKey } from "@/lib/state/orderedKeys";
import {
	NO_ROW_PICKS,
	type RowAt,
	type RowClick,
	type RowPicks,
	rowPicksAfterClick,
	rowPicksWithin,
} from "@/lib/ui/rowPicks";
import type { WorkDepth, WorkGrouping } from "@/lib/work/workViewList";
import {
	parseWorkViewState,
	serializeWorkViewState,
	type WorkViewState,
	withColumnFollowed,
	withFoldOpen,
	withManagerRowOpen,
	withoutColumn,
	withPinMoved,
} from "@/lib/work/workViewState";

const WORK_VIEW_STORAGE_KEY = "dure-main-window-work-view";

export interface WorkViewStore extends WorkViewState {
	/** The list rows a person picked to act on together (rowPicks.ts). They
	 * belong to this moment, so nothing keeps them. */
	picks: RowPicks;
	/** Selecting only changes what the Work view shows: it opens no pane,
	 * mounts no terminal and acknowledges nothing. It is a plain click: the
	 * picks clear and a range starts from it. */
	select: (key: string | null) => void;
	/** A click on a list row among the rows as drawn (`drawn`): a plain one
	 * selects it; a Cmd/Ctrl- or Shift-click picks and leaves the selection. */
	click: (clicked: RowAt, click: RowClick, drawn: readonly string[]) => void;
	/** Keep only the picks still on screen (`order`). */
	keepPicksWithin: (order: readonly string[]) => void;
	clearPicks: () => void;
	/** Choose how managers' rows open: a different depth puts every row the
	 * person opened or closed back to its default. */
	setDepth: (depth: WorkDepth) => void;
	setGrouping: (grouping: WorkGrouping) => void;
	/** Open or close the fold with this key (WorkListFold.key); `listFolds`
	 * are the folds the list has now. */
	setFoldOpen: (
		foldKey: string,
		open: boolean,
		listFolds: readonly string[],
	) => void;
	/** Open or close the row of the manager with this key; `listManagers`
	 * are the managers the list has now. */
	setManagerRowOpen: (
		key: string,
		open: boolean,
		listManagers: Pick<ReadonlySet<string>, "has">,
	) => void;
	setManagedOpen: (open: boolean) => void;
	pin: (agentId: string) => void;
	movePin: (agentId: string, offset: -1 | 1) => void;
	/** Close `key`'s column (withoutColumn): unpin it, clear the selection,
	 * or both. */
	closeColumn: (key: string) => void;
	/** Show `nextId` in `agentId`'s column (withColumnFollowed). */
	followColumn: (agentId: string, nextId: string) => void;
}

export function createWorkViewStore(
	initial: WorkViewState,
	save?: (state: WorkViewState) => void,
) {
	const store = create<WorkViewStore>()((set) => ({
		...initial,
		picks: NO_ROW_PICKS,
		select: (selected) =>
			set({
				selected,
				picks: {
					keys: new Set(),
					anchor: selected === null ? null : { key: selected },
				},
			}),
		click: (clicked, click, drawn) =>
			set((current) => ({
				...(click === "plain" ? { selected: clicked.key } : {}),
				picks: rowPicksAfterClick(current.picks, clicked, click, drawn),
			})),
		keepPicksWithin: (order) =>
			set((current) => {
				const keys = rowPicksWithin(current.picks.keys, order);
				return keys === current.picks.keys
					? current
					: { picks: { ...current.picks, keys } };
			}),
		clearPicks: () =>
			set((current) =>
				current.picks.keys.size === 0
					? current
					: { picks: { ...current.picks, keys: new Set() } },
			),
		setDepth: (depth) =>
			set((current) =>
				current.depth === depth ? current : { depth, managerRowsOpen: {} },
			),
		setGrouping: (grouping) => set({ grouping }),
		setFoldOpen: (foldKey, open, listFolds) =>
			set((current) => ({
				openFolds: withFoldOpen(current.openFolds, foldKey, open, listFolds),
			})),
		setManagerRowOpen: (key, open, listManagers) =>
			set((current) => ({
				managerRowsOpen: withManagerRowOpen(
					current.managerRowsOpen,
					key,
					open,
					listManagers,
				),
			})),
		setManagedOpen: (managedOpen) => set({ managedOpen }),
		pin: (agentId) =>
			set((current) => ({ pinned: withKey(current.pinned, agentId) })),
		movePin: (agentId, offset) =>
			set((current) => ({
				pinned: withPinMoved(current.pinned, agentId, offset),
			})),
		closeColumn: (key) => set((current) => withoutColumn(current, key)),
		followColumn: (agentId, nextId) =>
			set((current) => withColumnFollowed(current, agentId, nextId)),
	}));
	if (save) {
		store.subscribe((current, previous) => {
			if (
				current.selected === previous.selected &&
				current.depth === previous.depth &&
				current.grouping === previous.grouping &&
				current.openFolds === previous.openFolds &&
				current.managerRowsOpen === previous.managerRowsOpen &&
				current.managedOpen === previous.managedOpen &&
				current.pinned === previous.pinned
			) {
				return;
			}
			save({
				selected: current.selected,
				depth: current.depth,
				grouping: current.grouping,
				openFolds: current.openFolds,
				managerRowsOpen: current.managerRowsOpen,
				managedOpen: current.managedOpen,
				pinned: current.pinned,
			});
		});
	}
	return store;
}

const mainWindow = windowSidebarScope() === "main";
const storage = mainWindow ? browserLocalStorage() : undefined;

export const useWorkViewStore = createWorkViewStore(
	parseWorkViewState(readPresentationItem(storage, WORK_VIEW_STORAGE_KEY)),
	storage
		? (state) =>
				writePresentationItem(
					storage,
					WORK_VIEW_STORAGE_KEY,
					serializeWorkViewState(state),
				)
		: undefined,
);

useWorkViewStore.subscribe(() => {
	pageWork.counts["write.workView"]++;
});
