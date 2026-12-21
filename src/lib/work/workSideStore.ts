// Right-side panel open state and remembered tab for the Work screen in this
// window (#2651).
import { create } from "zustand";
import type { WorkSideTab } from "@/lib/work/workSideState";

interface WorkSideState {
	open: boolean;
	tab: WorkSideTab;
	openTab(tab: WorkSideTab): void;
	selectTab(tab: WorkSideTab): void;
	close(): void;
}

export const useWorkSideStore = create<WorkSideState>()((set) => ({
	open: false,
	tab: "work",
	openTab: (tab) => set({ open: true, tab }),
	selectTab: (tab) => set({ tab }),
	close: () => set({ open: false }),
}));
