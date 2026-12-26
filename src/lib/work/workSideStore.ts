// A Work row identifies the agent and its backend, even before the first message.
import { create } from "zustand";
import { asRecord } from "@/lib/payloadGuards";
import {
	browserLocalStorage,
	readPresentationItem,
	writePresentationItem,
} from "@/lib/persistence/windowPresentationStorage";
import { windowSidebarScope } from "@/lib/sidebar/windowSidebarState";
import type { ConversationKey, TeamAttachment } from "@/lib/team/teamModel";
import { WORK_SIDE_TABS, type WorkSideTab } from "@/lib/work/workSideState";

const STORAGE_KEY = "dure-main-window-work-side";

export interface WorkSidePreviewTarget {
	readonly conversation: ConversationKey;
	readonly attachment: TeamAttachment;
	readonly seq: number;
}

interface WorkSideSelection {
	open: boolean;
	tab: WorkSideTab;
	dismissedDialog?: string;
}

interface WorkSideState {
	byRow: ReadonlyMap<string, WorkSideSelection>;
	previewByRow: ReadonlyMap<string, WorkSidePreviewTarget>;
	/** Rows whose agent's terminal the person opened in the column itself, and
	 * whether the keyboard was in it when that column went away. It outlives
	 * the column, which the agent's first message replaces. */
	columnTerminals: ReadonlyMap<string, boolean>;
	setColumnTerminal(key: string, keyboard: boolean | undefined): void;
	openTab(key: string, tab: WorkSideTab): void;
	openFilePreview(key: string, target: WorkSidePreviewTarget): void;
	clearFilePreview(key: string): void;
	close(key: string, dialog?: string): void;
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
		previewByRow: new Map(),
		columnTerminals: new Map(),
		setColumnTerminal: (key, keyboard) =>
			set((state) => {
				if (state.columnTerminals.get(key) === keyboard) return state;
				const columnTerminals = new Map(state.columnTerminals);
				if (keyboard === undefined) columnTerminals.delete(key);
				else columnTerminals.set(key, keyboard);
				return { columnTerminals };
			}),
		openTab: (key, tab) =>
			set(({ byRow }) => ({
				byRow: new Map(byRow).set(key, { open: true, tab }),
			})),
		openFilePreview: (key, target) =>
			set(({ byRow, previewByRow }) => ({
				byRow: new Map(byRow).set(key, { open: true, tab: "files" }),
				previewByRow: new Map(previewByRow).set(key, target),
			})),
		clearFilePreview: (key) =>
			set((state) => {
				if (!state.previewByRow.has(key)) return state;
				const next = new Map(state.previewByRow);
				next.delete(key);
				return { previewByRow: next };
			}),
		close: (key, dialog) =>
			set((state) => {
				const panel = state.byRow.get(key);
				const hasPreview = state.previewByRow.has(key);
				if (!panel?.open && !hasPreview && !dialog) return state;
				const byRow = panel?.open || dialog
					? new Map(state.byRow).set(key, {
							open: false,
							tab: panel?.tab ?? "work",
							...(dialog ? { dismissedDialog: dialog } : {}),
						})
					: state.byRow;
				let previewByRow = state.previewByRow;
				if (hasPreview) {
					const next = new Map(state.previewByRow);
					next.delete(key);
					previewByRow = next;
				}
				return { byRow, previewByRow };
			}),
	}));
	if (storage) {
		store.subscribe(({ byRow }) => {
			// Only open panels need restoring. Closing removes the saved entry.
			const tabs = [...byRow]
				.filter(([, panel]) => panel.open)
				.map(([key, panel]) => [key, panel.tab]);
			writePresentationItem(storage, STORAGE_KEY, JSON.stringify(Object.fromEntries(tabs)));
		});
	}
	return store;
}

export const useWorkSideStore = createWorkSideStore(
	windowSidebarScope() === "main" ? browserLocalStorage() : undefined,
);
