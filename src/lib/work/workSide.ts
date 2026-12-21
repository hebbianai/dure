// The right side of a Work conversation (#2651) in this window: whether it
// shows, and at which of its tabs.
import { create } from "zustand";

/** The side's tabs, in the order they stand. */
export const WORK_SIDE_TABS = ["work", "about"] as const;

export type WorkSideTab = (typeof WORK_SIDE_TABS)[number];

/** The tab `step` places from `tab`, round the ends. */
export function workSideTabBeside(tab: WorkSideTab, step: 1 | -1): WorkSideTab {
	const count = WORK_SIDE_TABS.length;
	return WORK_SIDE_TABS[(WORK_SIDE_TABS.indexOf(tab) + step + count) % count];
}

interface WorkSide {
	/** It shows beside the conversation, whichever one the list selects. */
	open: boolean;
	/** The tab it shows, and comes back at. */
	tab: WorkSideTab;
	/** Opens it at `tab`, or moves it there. */
	show(tab: WorkSideTab): void;
	close(): void;
}

export const useWorkSideStore = create<WorkSide>()((set) => ({
	open: false,
	tab: "work",
	show: (tab) => set({ open: true, tab }),
	close: () => set({ open: false }),
}));
