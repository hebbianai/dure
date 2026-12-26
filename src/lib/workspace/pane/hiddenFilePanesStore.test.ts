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
	clearFilePaneHidden,
	followHiddenFilePanesOfOtherWindows,
	markFilePaneHidden,
	normalizeHiddenFilePanes,
	useHiddenFilePanes,
} from "@/lib/workspace/pane/hiddenFilePanesStore";

const KEY = "agent-ide-hidden-file-panes";
const hiddenAt = (path: string, desktopId = "desk-1") => ({
	desktopId,
	file: { path, source: "local" as const },
});
/** What another window hid. */
const theirs = { desktopId: "desk-2", at: 5, file: { path: "/b.ts", source: "local" } };
const stored = (): Record<string, unknown> =>
	JSON.parse(localStorage.getItem(KEY) ?? "null")?.state?.hidden ?? {};
const here = () => useHiddenFilePanes.getState().hidden;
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

describe("hidden file panes in several running windows", () => {
	let stop: () => void;
	beforeEach(async () => {
		localStorage.clear();
		await useHiddenFilePanes.persist.rehydrate();
		const read = vi.spyOn(useHiddenFilePanes.persist, "rehydrate");
		stop = followHiddenFilePanesOfOtherWindows();
		// A window reads once when it starts to follow. What a test writes comes
		// after that, so only what the test tells of can show it.
		await vi.waitFor(() => expect(read).toHaveBeenCalled());
		read.mockRestore();
	});
	afterEach(() => stop());

	it("shows a pane another window hid, and drops one it brought back, without a reload", async () => {
		otherWindowWrites({ "pane-b": theirs });
		await vi.waitFor(() => expect(here()).toEqual({ "pane-b": theirs }));
		otherWindowWrites({});
		await vi.waitFor(() => expect(here()).toEqual({}));
	});

	it("shows a pane another window hid when only the app tells of it", async () => {
		otherWindowWrites({ "pane-b": theirs }, false);
		toldByApp();
		await vi.waitFor(() => expect(here()).toEqual({ "pane-b": theirs }));
	});

	it("tells the other windows when it hides a pane", async () => {
		app.told.length = 0;
		markFilePaneHidden("pane-a", hiddenAt("/a.ts"));
		await vi.waitFor(() =>
			expect(app.told).toContainEqual(expect.objectContaining({ store: KEY })),
		);
	});

	it("keeps a pane another window hid when this one hides a pane before it heard", async () => {
		otherWindowWrites({ "pane-b": theirs }, false);
		markFilePaneHidden("pane-a", hiddenAt("/a.ts"));
		await expect.poll(() => Object.keys(stored()).sort()).toEqual(["pane-a", "pane-b"]);
	});

	it("keeps a hide that was still on its way out when another window's arrived", async () => {
		markFilePaneHidden("pane-a", hiddenAt("/a.ts"));
		otherWindowWrites({ "pane-b": theirs });
		await vi.waitFor(() => expect(Object.keys(here()).sort()).toEqual(["pane-a", "pane-b"]));
		expect(Object.keys(stored()).sort()).toEqual(["pane-a", "pane-b"]);
	});

	it("keeps the record a click holds when another window hides a different pane", async () => {
		markFilePaneHidden("pane-a", hiddenAt("/a.ts"));
		await expect.poll(() => Object.keys(stored())).toEqual(["pane-a"]);
		const held = here()["pane-a"];
		otherWindowWrites({ ...stored(), "pane-b": theirs });
		await vi.waitFor(() => expect(Object.keys(here()).sort()).toEqual(["pane-a", "pane-b"]));
		expect(here()["pane-a"]).toBe(held);
	});

	it("brings back no pane this window restored before it heard that another window saved it again", async () => {
		markFilePaneHidden("pane-a", hiddenAt("/a.ts"));
		await expect.poll(() => Object.keys(stored())).toEqual(["pane-a"]);
		/** Another window of this app: its own state over the same storage. */
		vi.resetModules();
		const other = await import("@/lib/workspace/pane/hiddenFilePanesStore");
		await other.useHiddenFilePanes.persist.rehydrate();
		// It saves this window's record too, as it read it.
		other.markFilePaneHidden("pane-b", hiddenAt("/b.ts", "desk-2"));
		await expect.poll(() => Object.keys(stored()).sort()).toEqual(["pane-a", "pane-b"]);
		clearFilePaneHidden("pane-a");
		await expect.poll(() => Object.keys(stored())).toEqual(["pane-b"]);
	});
});

describe("normalizeHiddenFilePanes", () => {
	it("preserves opaque and historical pane IDs with explicit file coordinates", () => {
		expect(
			normalizeHiddenFilePanes({
				"file:local::/a.png": {
					desktopId: "desk-1",
					at: 5,
					file: { path: "/a.png", source: "local" },
					anchor: { floating: { x: 1, y: 2, width: 300, height: 200 } },
				},
				"file:ssh:h1:/b.ts": {
					desktopId: "desk-1",
					at: 6,
					file: { path: "/b.ts", source: "ssh", hostId: "h1" },
				},
				"agent:x": { desktopId: "desk-1", at: 7, file: { path: "/c", source: "local" } },
				"pane-view": { desktopId: "desk-2", at: 7, file: { path: "/c", source: "local" } },
				"file:bad": { desktopId: "desk-1", at: 8, file: { path: "", source: "local" } },
				"file:bad2": { desktopId: "desk-1", at: 9, file: { path: "/d", source: "ftp" } },
				"file:bad3": { desktopId: "desk-1", at: 10 },
			}),
		).toEqual({
			"file:local::/a.png": {
				desktopId: "desk-1",
				at: 5,
				file: { path: "/a.png", source: "local" },
				anchor: { floating: { x: 1, y: 2, width: 300, height: 200 } },
			},
			"file:ssh:h1:/b.ts": {
				desktopId: "desk-1",
				at: 6,
				file: { path: "/b.ts", source: "ssh", hostId: "h1" },
			},
			"agent:x": { desktopId: "desk-1", at: 7, file: { path: "/c", source: "local" } },
			"pane-view": { desktopId: "desk-2", at: 7, file: { path: "/c", source: "local" } },
		});
		expect(normalizeHiddenFilePanes(null)).toEqual({});
		expect(normalizeHiddenFilePanes([1])).toEqual({});
	});

	it("does not turn malformed explicit coordinates into another file target", () => {
		const record = { desktopId: "desk", at: 1, file: { path: "/a", source: "ssh", hostId: 7 } };
		expect(normalizeHiddenFilePanes({ "file:legacy": record })).toEqual({});
	});

	it("retains long historical IDs and prototype-shaped opaque IDs as own keys", () => {
		const record = { desktopId: "desk", at: 1, file: { path: "/a", source: "local" } };
		const longId = `file:local::/${"a/".repeat(300)}file.txt`;
		const entries = [[longId, record], ["__proto__", record]] as const;
		const result = normalizeHiddenFilePanes(Object.fromEntries(entries));
		expect(Object.entries(result)).toEqual(entries);
		expect(Object.getPrototypeOf(result)).toBe(Object.prototype);
	});
});
