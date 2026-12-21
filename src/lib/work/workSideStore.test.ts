// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import { agentKey } from "@/lib/work/conversationList";
import { createWorkSideStore } from "@/lib/work/workSideStore";

const local = agentKey("local", "agent-a");
const remote = agentKey("server", "agent-a");

describe("Work side panels", () => {
	beforeEach(() => localStorage.clear());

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

	it("restores each open tab by backend and agent, keeping a closed panel closed", () => {
		const first = createWorkSideStore(localStorage).getState();
		first.openTab(local, "about");
		first.openTab(remote, "work");

		const next = createWorkSideStore(localStorage).getState();
		expect(next.byRow.get(local)).toEqual({ open: true, tab: "about" });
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
