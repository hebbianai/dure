import { describe, expect, it, vi } from "vitest";
import {
	AUXILIARY_WINDOW_SIDEBAR_DEFAULT,
	initialWindowSidebarState,
	MAIN_WINDOW_SIDEBAR_DEFAULT,
	serializeWindowSidebarState,
	windowSidebarScope,
} from "@/lib/sidebar/windowSidebarState";
import { createWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";

describe("window sidebar state", () => {
	it("returns to Spaces from Work for an old plugin tab with no saved container", () => {
		const saved = JSON.stringify({
			state: { open: true, width: 360, tab: "plugin" },
			version: 1,
		});
		expect(initialWindowSidebarState("main", saved, null)).toMatchObject({
			open: true,
			width: 360,
			tab: "work",
			spacesTab: "spaces",
		});
	});
	it("persists plugin container and view changes only through its own window writer", () => {
		const save = vi.fn();
		const main = createWindowSidebarStore(MAIN_WINDOW_SIDEBAR_DEFAULT, save);
		const auxiliary = createWindowSidebarStore(
			AUXILIARY_WINDOW_SIDEBAR_DEFAULT,
		);
		const selection = { containerKey: "tracker", viewId: "claims" };
		main.getState().openPluginView(selection);
		expect(main.getState()).toMatchObject({
			open: true,
			tab: "plugin",
			pluginSelection: selection,
		});
		expect(auxiliary.getState().pluginSelection).toBeNull();
		expect(auxiliary.getState().open).toBe(false);
		expect(save).toHaveBeenLastCalledWith({
			...MAIN_WINDOW_SIDEBAR_DEFAULT,
			tab: "plugin",
			spacesTab: "plugin",
			pluginSelection: selection,
		});
		main.getState().selectPluginView({ ...selection, viewId: "other" });
		expect(save).toHaveBeenCalledTimes(2);
		expect(save).toHaveBeenLastCalledWith({
			...MAIN_WINDOW_SIDEBAR_DEFAULT,
			tab: "plugin",
			spacesTab: "plugin",
			pluginSelection: { ...selection, viewId: "other" },
		});
		main.getState().selectPluginView({ ...selection, viewId: "other" });
		expect(save).toHaveBeenCalledTimes(2);
		main.getState().openPluginView({ containerKey: "second", viewId: "inbox" });
		const persisted = serializeWindowSidebarState(
			save.mock.calls[save.mock.calls.length - 1][0],
		);
		expect(initialWindowSidebarState("main", persisted, null)).toMatchObject({
			tab: "plugin",
			pluginSelection: { containerKey: "second", viewId: "inbox" },
		});
		expect(initialWindowSidebarState("auxiliary", persisted, null)).toEqual(
			AUXILIARY_WINDOW_SIDEBAR_DEFAULT,
		);
	});
	it("retires a missing plugin route and active tab in one saved snapshot", () => {
		const save = vi.fn();
		const store = createWindowSidebarStore(
			{
				open: false,
				width: 412,
				tab: "plugin",
				spacesTab: "plugin",
				pluginSelection: { containerKey: "missing", viewId: null },
			},
			save,
		);
		store.getState().selectPluginView(null);
		expect(save).toHaveBeenCalledExactlyOnceWith({
			open: false,
			width: 412,
			tab: "spaces",
			spacesTab: "spaces",
			pluginSelection: null,
		});
		store.getState().setTab("files");
		store.getState().selectPluginView(null);
		expect(store.getState().tab).toBe("files");
	});
	it.each([
		null,
		{},
		{ containerKey: "", viewId: null },
		{ containerKey: "tracker", viewId: 3 },
	])("does not restore an incomplete plugin route: %j", (pluginSelection) => {
		const saved = JSON.stringify({
			state: { open: false, width: 360, tab: "plugin", pluginSelection },
		});
		expect(initialWindowSidebarState("main", saved, null)).toEqual({
			open: false,
			width: 360,
			tab: "work",
			spacesTab: "spaces",
			pluginSelection: null,
		});
	});
	it("does not migrate a legacy plugin tab into an arbitrary plugin", () => {
		const legacy = JSON.stringify({
			state: { sidebarTab: "plugin", sidebarOpen: true, sidebarWidth: 400 },
		});
		expect(initialWindowSidebarState("main", null, legacy)).toEqual({
			open: true,
			width: 400,
			tab: "work",
			spacesTab: "spaces",
			pluginSelection: null,
		});
	});
	it("keeps the saved sidebar for the main window only", () => {
		expect(windowSidebarScope({ kind: "main" })).toBe("main");
		expect(
			windowSidebarScope({ kind: "desktop", desktopId: "desk-2" }),
		).toBe("auxiliary");
		expect(
			windowSidebarScope({
				kind: "sessionWindow",
				agentId: "agent-1",
				source: { windowLabel: "main" },
			}),
		).toBe("auxiliary");
	});

	it("starts a newly created Desktop window with only the activity rail visible", () => {
		expect(initialWindowSidebarState("auxiliary", null, null)).toEqual(
			AUXILIARY_WINDOW_SIDEBAR_DEFAULT,
		);
		expect(AUXILIARY_WINDOW_SIDEBAR_DEFAULT.open).toBe(false);
	});

	it("migrates the main window's legacy shared presentation values", () => {
		const legacy = JSON.stringify({
			state: {
				sidebarOpen: false,
				sidebarWidth: 412,
				sidebarTab: "files",
			},
			version: 3,
		});

		expect(initialWindowSidebarState("main", null, legacy)).toEqual({
			open: false,
			width: 412,
			tab: "work",
			spacesTab: "files",
			pluginSelection: null,
		});
	});

	it("prefers the dedicated main-window state after migration", () => {
		const dedicated = serializeWindowSidebarState({
			open: true,
			width: 360,
			tab: "github",
			spacesTab: "github",
			pluginSelection: null,
		});
		const legacy = JSON.stringify({
			state: {
				sidebarOpen: false,
				sidebarWidth: 240,
				sidebarTab: "files",
			},
		});

		expect(initialWindowSidebarState("main", dedicated, legacy)).toEqual({
			open: true,
			width: 360,
			tab: "github",
			spacesTab: "github",
			pluginSelection: null,
		});
	});

	it.each(["ssh", "recovery", "extension"] as const)(
		"normalizes legacy persisted %s sidebar tab to a valid default (#4620)",
		(retired) => {
			const dedicated = JSON.stringify({
				state: { open: true, width: 320, tab: retired, spacesTab: retired },
				version: 2,
			});
			expect(initialWindowSidebarState("main", dedicated, null)).toEqual({
				open: true,
				width: 320,
				tab: "spaces",
				spacesTab: "spaces",
				pluginSelection: null,
			});

			const legacy = JSON.stringify({
				state: { sidebarOpen: true, sidebarWidth: 320, sidebarTab: retired },
				version: 3,
			});
			expect(initialWindowSidebarState("main", null, legacy)).toEqual({
				open: true,
				width: 320,
				tab: "work",
				spacesTab: "spaces",
				pluginSelection: null,
			});
		},
	);

	it("keeps each window store independent and persists only through its own writer", () => {
		const saveMain = vi.fn();
		const main = createWindowSidebarStore(
			MAIN_WINDOW_SIDEBAR_DEFAULT,
			saveMain,
		);
		const auxiliary = createWindowSidebarStore(
			AUXILIARY_WINDOW_SIDEBAR_DEFAULT,
		);

		auxiliary.getState().toggle();
		auxiliary.getState().setTab("files");
		auxiliary.getState().setWidth(420);

		expect(auxiliary.getState()).toMatchObject({
			open: true,
			width: 420,
			tab: "files",
		});
		expect(main.getState()).toMatchObject(MAIN_WINDOW_SIDEBAR_DEFAULT);
		expect(saveMain).not.toHaveBeenCalled();

		main.getState().toggle();
		expect(main.getState().open).toBe(false);
		expect(auxiliary.getState().open).toBe(true);
		expect(saveMain).toHaveBeenCalledWith({
			open: false,
			width: MAIN_WINDOW_SIDEBAR_DEFAULT.width,
			tab: MAIN_WINDOW_SIDEBAR_DEFAULT.tab,
			spacesTab: "spaces",
			pluginSelection: null,
		});
	});

	it("writes a migrated main-window snapshot before shared state can drop legacy fields", () => {
		const saveMain = vi.fn();
		createWindowSidebarStore(
			{
				open: false,
				width: 412,
				tab: "files",
				spacesTab: "files",
				pluginSelection: null,
			},
			saveMain,
			true,
		);

		expect(saveMain).toHaveBeenCalledOnce();
		expect(saveMain).toHaveBeenCalledWith({
			open: false,
			width: 412,
			tab: "files",
			spacesTab: "files",
			pluginSelection: null,
		});
	});
});

describe("window main view", () => {
	it.each([
		["spaces", "spaces"],
		["files", "files"],
		["plugin", "plugin"],
		["channels", "spaces"],
		["work", "spaces"],
	] as const)(
		"opens on Work once from %s, keeping the Spaces tab",
		(tab, spacesTab) => {
			const pluginSelection = { containerKey: "tracker", viewId: "issues" };
			const previous = { open: false, width: 375, tab, pluginSelection };
			const raw = JSON.stringify({ state: previous, version: 2 });
			const first = initialWindowSidebarState("main", raw, null);
			expect(first).toEqual({ ...previous, tab: "work", spacesTab });
			const saved = serializeWindowSidebarState({ ...first, tab });
			expect(initialWindowSidebarState("main", saved, null)).toEqual({
				...previous,
				spacesTab,
			});
			expect(initialWindowSidebarState("auxiliary", raw, null)).toEqual(
				AUXILIARY_WINDOW_SIDEBAR_DEFAULT,
			);
		},
	);

	it("opens on Work with a clean Spaces tab for a broken record", () => {
		expect(initialWindowSidebarState("main", "{", null)).toEqual({
			...MAIN_WINDOW_SIDEBAR_DEFAULT,
			spacesTab: "spaces",
		});
	});

	it("keeps a saved Work tab, so a window that showed Work opens on it", () => {
		const saved = serializeWindowSidebarState({
			...MAIN_WINDOW_SIDEBAR_DEFAULT,
			tab: "work",
		});
		expect(initialWindowSidebarState("main", saved, null).tab).toBe("work");
	});

	it("opens new and tabless windows on Work and respects a subsequent choice of Spaces", () => {
		expect(initialWindowSidebarState("main", null, null).tab).toBe("work");
		// A saved window keeps its tab, Spaces included.
		const spaces = serializeWindowSidebarState({
			...MAIN_WINDOW_SIDEBAR_DEFAULT,
			tab: "spaces",
		});
		expect(initialWindowSidebarState("main", spaces, null).tab).toBe("spaces");
		// Both older formats without a tab start on Work, with Spaces to return to.
		const tabless = JSON.stringify({
			state: { open: false, width: 320 },
			version: 2,
		});
		expect(initialWindowSidebarState("main", tabless, null)).toMatchObject({
			tab: "work",
			spacesTab: "spaces",
		});
		const legacy = JSON.stringify({ state: { sidebarOpen: true } });
		expect(initialWindowSidebarState("main", null, legacy)).toMatchObject({
			tab: "work",
			spacesTab: "spaces",
		});
		// Other windows have no Work view to open on.
		expect(initialWindowSidebarState("auxiliary", null, null).tab).toBe(
			"spaces",
		);
	});

	it("returns from Work to the tab Spaces was last shown with", () => {
		const store = createWindowSidebarStore(MAIN_WINDOW_SIDEBAR_DEFAULT);
		store.getState().setTab("github");
		store.getState().setTab("work");
		store.getState().showSpaces();
		expect(store.getState().tab).toBe("github");
		// Any other tab already shows Spaces and stays.
		store.getState().showSpaces();
		expect(store.getState().tab).toBe("github");
	});

	it("brings the deck back from Channels as from Work, to the tab it came from", () => {
		const store = createWindowSidebarStore(MAIN_WINDOW_SIDEBAR_DEFAULT);
		store.getState().setTab("files");
		store.getState().setTab("channels");
		store.getState().showSpaces();
		expect(store.getState().tab).toBe("files");
		// Channels then Work: still back to the deck's own tab.
		store.getState().setTab("channels");
		store.getState().setTab("work");
		store.getState().showSpaces();
		expect(store.getState().tab).toBe("files");
	});

	it("returns to Spaces when the tab it came from was a retired plugin view", () => {
		const store = createWindowSidebarStore(MAIN_WINDOW_SIDEBAR_DEFAULT);
		store.getState().openPluginView({ containerKey: "tracker", viewId: null });
		store.getState().setTab("work");
		store.getState().selectPluginView(null);
		store.getState().showSpaces();
		expect(store.getState().tab).toBe("spaces");
	});

	it("keeps a person in place whose saved tabs this build doesn't know", () => {
		const saved = JSON.stringify({
			state: { open: true, width: 300, tab: "later", spacesTab: "later" },
			version: 2,
		});
		expect(initialWindowSidebarState("main", saved, null)).toMatchObject({
			tab: "spaces",
			spacesTab: "spaces",
		});
	});
	it("opens on Work once more after an older version rewrote the record", () => {
		const { spacesTab: _, ...older } = MAIN_WINDOW_SIDEBAR_DEFAULT;
		const saved = JSON.stringify({
			state: { ...older, tab: "files" },
			version: 2,
		});
		const next = initialWindowSidebarState("main", saved, null);
		expect(next).toMatchObject({ tab: "work", spacesTab: "files" });
		expect(
			initialWindowSidebarState(
				"main",
				serializeWindowSidebarState({ ...next, tab: "files" }),
				null,
			).tab,
		).toBe("files");
	});
	it("starts a window restored on Work with Spaces to return to", () => {
		const store = createWindowSidebarStore({
			...MAIN_WINDOW_SIDEBAR_DEFAULT,
			tab: "work",
		});
		store.getState().showSpaces();
		expect(store.getState().tab).toBe("spaces");
	});
});
