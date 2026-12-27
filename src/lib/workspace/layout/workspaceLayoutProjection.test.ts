// @vitest-environment jsdom

import { createDockview } from "dockview-react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
	type PersistedLayoutState,
	WorkspaceLayoutProjection,
} from "./workspaceLayoutProjection";

type Api = ReturnType<typeof createDockview>;
type Layout = ReturnType<Api["toJSON"]>;

const cleanups: (() => void)[] = [];
afterEach(() => {
	for (const cleanup of cleanups.splice(0)) cleanup();
	vi.useRealTimers();
	vi.restoreAllMocks();
});

function makeDockview(): Api {
	const container = document.createElement("div");
	document.body.append(container);
	const api = createDockview(container, {
		createComponent: () => {
			const element = document.createElement("div");
			return { element, init() {}, dispose: () => element.remove() };
		},
	});
	cleanups.push(() => {
		api.dispose();
		container.remove();
	});
	api.layout(1000, 600);
	return api;
}

function twoPanes(direction: "right" | "within" = "right"): Layout {
	const api = makeDockview();
	api.addPanel({ id: "a", component: "launcher" });
	api.addPanel({
		id: "b",
		component: "launcher",
		position: { referencePanel: "a", direction },
	});
	return api.toJSON();
}

function memoryState(layouts: Record<string, unknown> = {}) {
	const state = {
		layouts,
		agents: [],
		projects: [],
		saveLayout: vi.fn((spaceId: string, layout: unknown) => {
			state.layouts = { ...state.layouts, [spaceId]: layout };
		}),
	} satisfies PersistedLayoutState;
	return state;
}

const MOUNT = { live: false, fallback: "stored-then-empty" } as const;
const LIVE = { live: true, fallback: "report" } as const;

describe("WorkspaceLayoutProjection", () => {
	it("saves the layout once in its stored form, without a maximized pane", () => {
		const api = makeDockview();
		api.addPanel({ id: "a", component: "launcher" });
		api.addPanel({
			id: "b",
			component: "launcher",
			position: { referencePanel: "a", direction: "right" },
		});
		const state = memoryState();
		const projection = new WorkspaceLayoutProjection(() => state);

		expect(projection.persist(api, "space")).toBe(true);
		expect(state.saveLayout).toHaveBeenCalledOnce();
		api.getPanel("b")!.api.maximize();
		expect(projection.persist(api, "space")).toBe(true);
		expect(state.saveLayout).toHaveBeenCalledOnce();
		expect(
			(state.layouts.space as Layout).grid as Record<string, unknown>,
		).not.toHaveProperty("maximizedNode");

		const unreadable = {
			toJSON: () => {
				throw new Error("detached");
			},
		};
		expect(projection.persist(unreadable, "space")).toBe(false);
	});

	it("does not save a layout marked shown until it changes", () => {
		const api = makeDockview();
		const state = memoryState();
		const projection = new WorkspaceLayoutProjection(() => state);
		projection.markShown(api);
		expect(projection.persist(api, "space")).toBe(true);
		expect(state.saveLayout).not.toHaveBeenCalled();
		api.addPanel({ id: "a", component: "launcher" });
		projection.persist(api, "space");
		expect(state.saveLayout).toHaveBeenCalledOnce();
	});

	it("restores a new Dockview with stacked panes split into their own groups", () => {
		const stacked = twoPanes("within");
		expect(Object.keys(stacked.panels)).toEqual(["a", "b"]);
		const state = memoryState({ space: stacked });
		const api = makeDockview();
		const projection = new WorkspaceLayoutProjection(() => state);

		expect(projection.project(api, "space", MOUNT)).toBe("projected");
		expect(api.panels.map((panel) => panel.id).sort()).toEqual(["a", "b"]);
		expect(api.groups).toHaveLength(2);
		// The store keeps the layout as saved; only Dockview sees it split.
		expect(state.saveLayout).not.toHaveBeenCalled();
		expect(projection.projecting).toBe(false);
	});

	it("saves a stored layout that needed repair before projecting it", () => {
		const layout = twoPanes();
		const root = layout.grid.root as { data: unknown[] };
		root.data.push({ type: "leaf", data: { views: [], id: "empty" }, size: 0 });
		const state = memoryState({ space: layout });
		const view = { fromJSON: vi.fn() };
		const projection = new WorkspaceLayoutProjection(() => state);

		expect(projection.project(view, "space", MOUNT)).toBe("projected");
		const repaired = state.layouts.space as Layout;
		expect(repaired).not.toBe(layout);
		expect(JSON.stringify(repaired)).not.toContain('"empty"');
		expect(view.fromJSON).toHaveBeenCalledWith(repaired, undefined);
	});

	it("falls back to the layout as stored, then to an empty Space that gives it up", () => {
		const stacked = twoPanes("within");
		const state = memoryState({ space: stacked });
		const refused = new Error("refused");
		const view = {
			fromJSON: vi.fn().mockImplementationOnce(() => {
				throw refused;
			}),
		};
		const projection = new WorkspaceLayoutProjection(() => state);

		expect(projection.project(view, "space", MOUNT)).toBe("projected");
		expect(view.fromJSON).toHaveBeenCalledTimes(2);
		expect(view.fromJSON.mock.calls[1]).toEqual([stacked, undefined]);

		view.fromJSON.mockImplementation(() => {
			throw refused;
		});
		const error = vi.spyOn(console, "error").mockImplementation(() => {});
		expect(projection.project(view, "space", MOUNT)).toBe("failed");
		expect(error).not.toHaveBeenCalled();
		// The given-up layout counts as shown: a live projection leaves the
		// empty Space alone and its first save replaces that layout.
		view.fromJSON.mockClear();
		expect(projection.project(view, "space", LIVE)).toBe("shown");
		expect(view.fromJSON).not.toHaveBeenCalled();
	});

	it("keeps live panes, skips the layout already shown and projects a changed one", () => {
		const api = makeDockview();
		api.addPanel({ id: "target", component: "launcher" });
		const panel = api.getPanel("target")!;
		const state = memoryState();
		const projection = new WorkspaceLayoutProjection(() => state);
		projection.persist(api, "space");
		const restore = vi.spyOn(api, "fromJSON");

		expect(projection.project(api, "space", LIVE)).toBe("shown");
		expect(restore).not.toHaveBeenCalled();

		const external = api.toJSON();
		external.panels.target.title = "Projected";
		state.layouts = { space: external };
		expect(projection.project(api, "space", LIVE)).toBe("projected");
		expect(restore).toHaveBeenCalledWith(external, {
			reuseExistingPanels: true,
		});
		expect(api.getPanel("target")).toBe(panel);
		expect(panel.title).toBe("Projected");
		expect(projection.project(api, "space", LIVE)).toBe("shown");
	});

	it("holds `projecting` from a live replay through the current task", () => {
		vi.useFakeTimers();
		const state = memoryState({ space: twoPanes() });
		const during: boolean[] = [];
		const projection = new WorkspaceLayoutProjection(() => state);
		const view = { fromJSON: vi.fn(() => during.push(projection.projecting)) };

		expect(projection.project(view, "space", MOUNT)).toBe("projected");
		expect(during).toEqual([false]);

		state.layouts = { space: twoPanes("within") };
		expect(projection.project(view, "space", LIVE)).toBe("projected");
		expect(during).toEqual([false, true]);
		expect(projection.projecting).toBe(true);
		vi.runAllTimers();
		expect(projection.projecting).toBe(false);

		state.layouts = { space: twoPanes() };
		projection.project(view, "space", LIVE);
		projection.settle();
		expect(projection.projecting).toBe(false);
		expect(vi.getTimerCount()).toBe(0);
	});

	it("reports a refused live projection and tries the same layout again", () => {
		const state = memoryState({ space: twoPanes() });
		const projection = new WorkspaceLayoutProjection(() => state);
		const refused = new Error("refused");
		const view = {
			fromJSON: vi.fn().mockImplementationOnce(() => {
				throw refused;
			}),
		};
		const error = vi.spyOn(console, "error").mockImplementation(() => {});

		expect(projection.project(view, "space", LIVE)).toBe("failed");
		expect(view.fromJSON).toHaveBeenCalledOnce();
		expect(error).toHaveBeenCalledWith("[workspace sync:space]", refused);
		expect(projection.project(view, "space", LIVE)).toBe("projected");
		expect(view.fromJSON).toHaveBeenCalledTimes(2);
	});

	it("projects nothing for a Space without a stored layout", () => {
		const state = memoryState();
		const projection = new WorkspaceLayoutProjection(() => state);
		const view = { fromJSON: vi.fn() };
		expect(projection.project(view, "space", MOUNT)).toBe("empty");
		expect(projection.project(view, "space", LIVE)).toBe("empty");
		expect(view.fromJSON).not.toHaveBeenCalled();
		expect(state.saveLayout).not.toHaveBeenCalled();
	});

	it("drops retired GitHub panels before projecting into Dockview so fromJSON never sees an unknown component", () => {
		const sourceApi = makeDockview();
		sourceApi.addPanel({ id: "keep", component: "launcher" });
		sourceApi.addPanel({
			id: "gh-ws",
			component: "github",
			position: { referencePanel: "keep", direction: "right" },
		});
		sourceApi.addPanel({
			id: "gh-issue",
			component: "githubissue",
			position: { referencePanel: "gh-ws", direction: "below" },
		});
		const saved = sourceApi.toJSON();
		const state = memoryState({ space: saved });

		const container = document.createElement("div");
		document.body.append(container);
		const strictApi = createDockview(container, {
			createComponent: (options) => {
				if (options.name !== "launcher") {
					throw new Error(`Unknown component: ${options.name}`);
				}
				const element = document.createElement("div");
				return { element, init() {}, dispose: () => element.remove() };
			},
		});
		cleanups.push(() => {
			strictApi.dispose();
			container.remove();
		});
		strictApi.layout(1000, 600);

		const projection = new WorkspaceLayoutProjection(() => state);
		expect(projection.project(strictApi, "space", MOUNT)).toBe("projected");
		expect(strictApi.panels.map((panel) => panel.id)).toEqual(["keep"]);
		expect(Object.keys((state.layouts.space as Layout).panels)).toEqual(["keep"]);
		expect(state.saveLayout).toHaveBeenCalledOnce();
	});
});
