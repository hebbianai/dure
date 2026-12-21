// Right-side panel open state, remembered tab, and in-side file preview target
// for the Work screen in this window (#2651).
import { create } from "zustand";
import type { ConversationKey, TeamAttachment } from "@/lib/team/teamModel";
import type { WorkSideTab } from "@/lib/work/workSideState";

export interface WorkSidePreviewTarget {
	readonly conversation: ConversationKey;
	readonly attachment: TeamAttachment;
	readonly seq: number;
}

interface WorkSideState {
	open: boolean;
	tab: WorkSideTab;
	previewFile: WorkSidePreviewTarget | null;
	openTab(tab: WorkSideTab): void;
	selectTab(tab: WorkSideTab): void;
	openFilePreview(target: WorkSidePreviewTarget): void;
	clearFilePreview(): void;
	close(): void;
}

export const useWorkSideStore = create<WorkSideState>()((set) => ({
	open: false,
	tab: "work",
	previewFile: null,
	openTab: (tab) => set({ open: true, tab }),
	selectTab: (tab) => set({ tab }),
	openFilePreview: (target) =>
		set({ open: true, tab: "files", previewFile: target }),
	clearFilePreview: () => set({ previewFile: null }),
	close: () => set({ open: false, previewFile: null }),
}));
