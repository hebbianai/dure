// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
/** The app's notices between windows: what this one told, and what listens. */
const app = vi.hoisted(() => ({
	told: [] as unknown[],
	listeners: new Set<(event: { payload: unknown }) => void>(),
}));
vi.mock("@/lib/platform/tauriBridge", () => ({
	emitWhenReady: async (_event: string, payload: unknown) => {
		app.told.push(payload);
	},
	listenWhenReady: async (
		_event: string,
		listener: (event: { payload: unknown }) => void,
	) => {
		app.listeners.add(listener);
		return () => app.listeners.delete(listener);
	},
}));

import {
	followHiddenPanesOfOtherWindows,
	markPaneHidden,
	normalizeHiddenPaneAnchor,
	normalizeHiddenPanes,
	useHiddenPanes,
} from "@/lib/workspace/pane/hiddenPanesStore";

const KEY = "agent-ide-hidden-panes";
/** What another window hid. */
const theirs = { paneId: "pane-b", desktopId: "desk-2", at: 5 };
const stored = (): Record<string, unknown> =>
	JSON.parse(localStorage.getItem(KEY) ?? "null")?.state?.hidden ?? {};
const here = () => useHiddenPanes.getState().hidden;
/** Another window's write. This window hears of it only when told. */
function otherWindowWrites(hidden: Record<string, unknown>, heard = true) {
	localStorage.setItem(KEY, JSON.stringify({ state: { hidden }, version: 1 }));
	if (heard) window.dispatchEvent(new StorageEvent("storage", { key: KEY }));
}
/** The app tells this window that another one saved. */
function toldByApp() {
	for (const listener of app.listeners) {
		listener({ payload: { source: "another", store: KEY } });
	}
}

describe("hidden agent panes in several running windows", () => {
	let stop: () => void;
	beforeEach(async () => {
		localStorage.clear();
		await useHiddenPanes.persist.rehydrate();
		const read = vi.spyOn(useHiddenPanes.persist, "rehydrate");
		stop = followHiddenPanesOfOtherWindows();
		// A window reads once when it starts to follow. What a test writes comes
		// after that, so only what the test tells of can show it.
		await vi.waitFor(() => expect(read).toHaveBeenCalled());
		read.mockRestore();
	});
	afterEach(() => stop());

	it("shows a pane another window hid, and drops one it brought back, without a reload", async () => {
		otherWindowWrites({ "agent-b": theirs });
		await vi.waitFor(() => expect(here()).toEqual({ "agent-b": theirs }));
		otherWindowWrites({});
		await vi.waitFor(() => expect(here()).toEqual({}));
	});

	it("shows a pane another window hid when only the app tells of it", async () => {
		otherWindowWrites({ "agent-b": theirs }, false);
		toldByApp();
		await vi.waitFor(() => expect(here()).toEqual({ "agent-b": theirs }));
	});

	it("tells the other windows when it hides a pane", async () => {
		app.told.length = 0;
		markPaneHidden("agent-a", "desk-1", "pane-a");
		await vi.waitFor(() =>
			expect(app.told).toContainEqual(expect.objectContaining({ store: KEY })),
		);
	});

	it("keeps a pane another window hid when this one hides a pane before it heard", async () => {
		otherWindowWrites({ "agent-b": theirs }, false);
		markPaneHidden("agent-a", "desk-1", "pane-a");
		await expect.poll(() => Object.keys(stored()).sort()).toEqual(["agent-a", "agent-b"]);
	});

	it("keeps a hide that was still on its way out when another window's arrived", async () => {
		markPaneHidden("agent-a", "desk-1", "pane-a");
		otherWindowWrites({ "agent-b": theirs });
		await vi.waitFor(() => expect(Object.keys(here()).sort()).toEqual(["agent-a", "agent-b"]));
		expect(Object.keys(stored()).sort()).toEqual(["agent-a", "agent-b"]);
	});

	it("brings back no pane this window restored before it heard that another window saved it again", async () => {
		markPaneHidden("agent-a", "desk-1", "pane-a");
		await expect.poll(() => Object.keys(stored())).toEqual(["agent-a"]);
		/** Another window of this app: its own state over the same storage. */
		vi.resetModules();
		const other = await import("@/lib/workspace/pane/hiddenPanesStore");
		await other.useHiddenPanes.persist.rehydrate();
		// It saves this window's record too, as it read it.
		other.markPaneHidden("agent-b", "desk-2", "pane-b");
		await expect.poll(() => Object.keys(stored()).sort()).toEqual(["agent-a", "agent-b"]);
		useHiddenPanes.getState().clearHidden("agent-a");
		await expect.poll(() => Object.keys(stored())).toEqual(["agent-b"]);
	});
});

describe("normalizeHiddenPanes", () => {
	it("손상 저장분을 조용히 버린다", () => {
		expect(
			normalizeHiddenPanes({
				ok: { desktopId: "desk-1", at: 5 },
				noDesktop: { at: 5 },
				badAt: { desktopId: "desk-1", at: "x" },
				junk: null,
			}),
		).toEqual({ ok: { desktopId: "desk-1", paneId: "agent:ok", at: 5 } });
		expect(normalizeHiddenPanes(null)).toEqual({});
		expect(normalizeHiddenPanes([1, 2])).toEqual({});
	});
});

describe("normalizeHiddenPaneAnchor", () => {
	it("이웃/floating 두 변형을 받고 손상분은 버린다", () => {
		expect(
			normalizeHiddenPaneAnchor({ referencePanelId: "p", direction: "left" }),
		).toEqual({ referencePanelId: "p", direction: "left" });
		expect(
			normalizeHiddenPaneAnchor({
				floating: { x: 1, y: 2, width: 300, height: 200 },
			}),
		).toEqual({ floating: { x: 1, y: 2, width: 300, height: 200 } });
		expect(
			normalizeHiddenPaneAnchor({ floating: { x: 1, y: 2, width: "w" } }),
		).toBeUndefined();
		expect(
			normalizeHiddenPaneAnchor({ referencePanelId: "p", direction: "sideways" }),
		).toBeUndefined();
		expect(normalizeHiddenPaneAnchor("junk")).toBeUndefined();
	});
});
