// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import { agentKey } from "@/lib/work/conversationList";
import { createWorkSideStore } from "@/lib/work/workSideStore";

const local = agentKey("local", "agent-a");
const remote = agentKey("server", "agent-a");

describe("Work side panels", () => {
	beforeEach(() => localStorage.clear());

	it("remembers widths across tabs and closing, resetting only the chosen computer's row", () => {
		const first = createWorkSideStore(localStorage).getState();
		first.openTab(local, "files");
		first.setWidth(local, 604);
		first.setWidth(remote, 442);
		first.openTab(local, "work");
		first.close(local);
		const next = createWorkSideStore(localStorage).getState();
		expect(next.byRow.has(local)).toBe(false);
		expect(next.widthByRow.get(local)).toBe(604);
		expect(createWorkSideStore().getState().widthByRow.size).toBe(0);
		next.setWidth(local, undefined);
		expect(createWorkSideStore(localStorage).getState().widthByRow).toEqual(new Map([[remote, 442]]));
	});

	it("opens at the requested tab, switches tabs, and remembers the last tab when closed", () => {
		const store = createWorkSideStore();
		const { openTab, close } = store.getState();
		const panel = () => store.getState().byRow.get(local);
		expect(panel()).toBeUndefined();
		openTab(local, "work");
		expect(panel()).toEqual({ open: true, tab: "work" });
		openTab(local, "about");
		expect(panel()).toEqual({ open: true, tab: "about" });
		close(local);
		expect(panel()).toEqual({ open: false, tab: "about" });
		openTab(local, "about");
		expect(panel()).toEqual({ open: true, tab: "about" });
	});

	it("tracks in-side file preview per row, clears it on close, and restores only the Files tab across reloads", () => {
		const store = createWorkSideStore(localStorage);
		const target = {
			conversation: "org\0dm" as never,
			attachment: {
				id: "f1",
				name: "a.md",
				mediaType: "text/markdown",
				bytes: 10,
				sha256: "a".repeat(64),
			},
			seq: 3,
		};

		store.getState().openFilePreview(local, target);
		expect(store.getState().byRow.get(local)).toEqual({ open: true, tab: "files" });
		expect(store.getState().previewByRow.get(local)).toEqual(target);
		expect(store.getState().previewByRow.has(remote)).toBe(false);

		const restored = createWorkSideStore(localStorage).getState();
		expect(restored.byRow.get(local)).toEqual({ open: true, tab: "files" });
		expect(restored.previewByRow.size).toBe(0);

		store.getState().clearFilePreview(local);
		expect(store.getState().previewByRow.has(local)).toBe(false);

		store.getState().openFilePreview(local, target);
		store.getState().close(local);
		expect(store.getState().byRow.get(local)).toEqual({ open: false, tab: "files" });
		expect(store.getState().previewByRow.has(local)).toBe(false);
	});

	it("restores each open tab by backend and agent, keeping a closed panel closed", () => {
		const first = createWorkSideStore(localStorage).getState();
		first.openTab(local, "terminal");
		first.openTab(remote, "work");

		const next = createWorkSideStore(localStorage).getState();
		expect(next.byRow.get(local)).toEqual({ open: true, tab: "terminal" });
		expect(next.byRow.get(remote)).toEqual({ open: true, tab: "work" });
		next.close(local);

		const restored = createWorkSideStore(localStorage).getState();
		expect(restored.byRow.has(local)).toBe(false);
		expect(restored.byRow.get(remote)).toEqual({ open: true, tab: "work" });
	});

	it("keeps an auxiliary window's choices separate from the saved window", () => {
		createWorkSideStore(localStorage).getState().openTab(local, "work");
		const other = createWorkSideStore();
		expect(other.getState().byRow.size).toBe(0);
		other.getState().openTab(local, "about");
		expect(createWorkSideStore(localStorage).getState().byRow.get(local)?.tab).toBe("work");
	});

	it("ignores damaged preferences and unknown tabs without losing valid rows", () => {
		const key = "dure-main-window-work-side";
		localStorage.setItem(key, "{");
		expect(createWorkSideStore(localStorage).getState().byRow.size).toBe(0);
		localStorage.setItem(key, JSON.stringify({ [local]: "gone", [remote]: "about" }));
		const { byRow } = createWorkSideStore(localStorage).getState();
		expect(byRow.has(local)).toBe(false);
		expect(byRow.get(remote)).toEqual({ open: true, tab: "about" });
	});
});
