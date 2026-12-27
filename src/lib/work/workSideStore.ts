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
const WIDTHS_KEY = `${STORAGE_KEY}-widths`;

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
	widthByRow: ReadonlyMap<string, number>;
	setWidth(key: string, width: number | undefined): void;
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

function savedEntries(storage: Storage | undefined, key: string) {
	const raw = readPresentationItem(storage, key);
	try {
		return raw ? Object.entries(asRecord(JSON.parse(raw)) ?? {}) : [];
	} catch {
		return [];
	}
}

export function createWorkSideStore(storage?: Storage) {
	const panels = new Map<string, WorkSideSelection>();
	for (const [key, value] of savedEntries(storage, STORAGE_KEY)) {
		const tab = WORK_SIDE_TABS.find((candidate) => candidate === value);
		if (tab) panels.set(key, { open: true, tab });
	}
	// A closed panel retains its chosen width, independently of which tabs reopen.
	const widths = new Map<string, number>();
	for (const [key, value] of savedEntries(storage, WIDTHS_KEY)) {
		if (typeof value === "number" && Number.isSafeInteger(value) && value > 0) widths.set(key, value);
	}
	const store = create<WorkSideState>()((set) => ({
		byRow: panels,
		widthByRow: widths,
		setWidth: (key, width) =>
			set((state) => {
				if (state.widthByRow.get(key) === width) return state;
				const widthByRow = new Map(state.widthByRow);
				if (width === undefined) widthByRow.delete(key);
				else widthByRow.set(key, width);
				return { widthByRow };
			}),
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
		store.subscribe(({ byRow, widthByRow }, previous) => {
			if (widthByRow !== previous.widthByRow) {
				writePresentationItem(storage, WIDTHS_KEY, JSON.stringify(Object.fromEntries(widthByRow)));
			}
			if (byRow === previous.byRow) return;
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
