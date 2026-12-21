// A Work row identifies the agent and its backend, even before the first message.
import { create } from "zustand";
import { asRecord } from "@/lib/payloadGuards";
import {
	browserLocalStorage,
	readPresentationItem,
	writePresentationItem,
} from "@/lib/persistence/windowPresentationStorage";
import { windowSidebarScope } from "@/lib/sidebar/windowSidebarState";
import { WORK_SIDE_TABS, type WorkSideTab } from "@/lib/work/workSideState";

const STORAGE_KEY = "dure-main-window-work-side";

interface WorkSideSelection {
	open: boolean;
	tab: WorkSideTab;
}

interface WorkSideState {
	byRow: ReadonlyMap<string, WorkSideSelection>;
	openTab(key: string, tab: WorkSideTab): void;
	close(key: string): void;
}

function restoredPanels(storage?: Storage) {
	const panels = new Map<string, WorkSideSelection>();
	const raw = readPresentationItem(storage, STORAGE_KEY);
	if (!raw) return panels;
	try {
		const tabs = asRecord(JSON.parse(raw));
		for (const [key, value] of Object.entries(tabs ?? {})) {
			const tab = WORK_SIDE_TABS.find((candidate) => candidate === value);
			if (tab) panels.set(key, { open: true, tab });
		}
	} catch {
		// A damaged preference leaves the panels closed.
	}
	return panels;
}

export function createWorkSideStore(storage?: Storage) {
	const store = create<WorkSideState>()((set) => ({
		byRow: restoredPanels(storage),
		openTab: (key, tab) => set(({ byRow }) => ({
			byRow: new Map(byRow).set(key, { open: true, tab }),
		})),
		close: (key) => set((state) => {
			const panel = state.byRow.get(key);
			if (!panel?.open) return state;
			return { byRow: new Map(state.byRow).set(key, { ...panel, open: false }) };
		}),
	}));
	if (storage) {
		store.subscribe(({ byRow }) => {
			// Only open panels need restoring. Closing removes the saved entry.
			const tabs = [...byRow].filter(([, panel]) => panel.open).map(([key, panel]) => [key, panel.tab]);
			writePresentationItem(storage, STORAGE_KEY, JSON.stringify(Object.fromEntries(tabs)));
		});
	}
	return store;
}

export const useWorkSideStore = createWorkSideStore(
	windowSidebarScope() === "main" ? browserLocalStorage() : undefined,
);
