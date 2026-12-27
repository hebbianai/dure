import { describe, expect, it } from "vitest";
import {
	normalizePersistedPaneLayout,
	normalizePersistedPaneLayouts,
} from "@/lib/workspace/layout/persistedPaneLayout";

function layoutWith(panels: Record<string, unknown>) {
	return { grid: { root: { type: "branch", data: [] } }, panels };
}

function panelsOf(layout: unknown): Record<string, Record<string, unknown>> {
	return (layout as { panels: Record<string, Record<string, unknown>> }).panels;
}

describe("normalizePersistedPaneLayout", () => {
	it.each([
		{ contentComponent: "terminal", params: {} },
		{ contentComponent: "browser", params: { browserPurpose: "resource" } },
		{ contentComponent: "browser", params: { browserPurpose: null } },
		{ contentComponent: "browser", params: { browserPurpose: "unknown" } },
	])(
		"does not infer a Browser role over current content or explicit purpose: %j",
		(panel) => {
			const layout = layoutWith({ "browser:main": panel });
			expect(normalizePersistedPaneLayout(layout)).toBe(layout);
		},
	);
	it("preserves only the explicit Agent reference independently of pane identity", () => {
		const layout = layoutWith({
			"agent:previous": {
				contentComponent: "agent",
				params: {
					agentRef: { agentId: "current", sessionId: "copied-session" },
					agentId: "stale",
					binding: { sessionId: "stale-session" },
				},
			},
			"pane:opaque": {
				contentComponent: "agent",
				params: { agentRef: { agentId: "current" } },
			},
		});
		const normalized = normalizePersistedPaneLayout(layout);
		for (const pane of Object.values(panelsOf(normalized))) {
			expect(pane.params).toEqual({ agentRef: { agentId: "current" } });
		}
		expect(Object.keys(panelsOf(normalized))).toEqual(
			Object.keys(panelsOf(layout)),
		);
		expect(normalizePersistedPaneLayout(normalized)).toBe(normalized);
	});

	it("keeps the Sessions a converted shell showed beside the Agent reference", () => {
		const shown = [{ sessionId: "s-shell", workspaceId: "ws" }];
		const lineage = { through: { agentId: "converted" }, sessions: shown };
		const clean = layoutWith({
			"agent:converted": {
				contentComponent: "agent",
				params: { agentRef: { agentId: "converted" }, bindingLineage: lineage },
			},
		});
		expect(normalizePersistedPaneLayout(clean)).toBe(clean);
		const messy = layoutWith({
			"agent:converted": {
				contentComponent: "agent",
				params: {
					agentRef: { agentId: "converted" },
					bindingLineage: {
						through: { agentId: "converted" },
						sessions: [...shown, { sessionId: "" }, "s-other"],
					},
					binding: { sessionId: "stale-session", workspaceId: "ws" },
				},
			},
		});
		expect(
			panelsOf(normalizePersistedPaneLayout(messy))["agent:converted"].params,
		).toEqual({
			agentRef: { agentId: "converted" },
			bindingLineage: lineage,
		});
	});

	it("keeps explicit unresolved references unresolved after repeated restores", () => {
		for (const agentRef of [null, {}, { agentId: "" }, { agentId: 123 }]) {
			const layout = layoutWith({
				"agent:previous": { contentComponent: "agent", params: { agentRef } },
			});
			const normalized = normalizePersistedPaneLayout(layout);
			expect(panelsOf(normalized)["agent:previous"].params).toEqual({
				agentRef: null,
			});
			expect(normalizePersistedPaneLayout(normalized)).toBe(normalized);
		}
	});

	it("preserves current non-Agent content even when the stable ID looks like an Agent", () => {
		const params = {
			sessionId: "current-session",
			binding: { sessionId: "current-session" },
		};
		const layout = layoutWith({
			"agent:previous": { contentComponent: "terminal", params },
			"agent:unknown": { contentComponent: "extension-view", params },
			"agent:selector": { component: "launcher", params: { cwd: "/chosen" } },
		});
		const panels = panelsOf(normalizePersistedPaneLayout(layout));
		expect(panels["agent:previous"].params).toBe(params);
		expect(panels["agent:unknown"].params).toBe(params);
		expect(panels["agent:selector"]).toEqual({
			contentComponent: "launcher",
			params: { cwd: "/chosen" },
		});
		expect(Object.keys(panels)).toEqual(Object.keys(panelsOf(layout)));
	});

	it("renames addPanel's `component` key to `contentComponent` in place", () => {
		const layout = layoutWith({
			"term:remote": {
				id: "term:remote",
				component: "terminal",
				title: "remote",
				params: { sessionId: "standalone_x" },
			},
		});

		const panel = panelsOf(normalizePersistedPaneLayout(layout))["term:remote"];

		expect(panel).toEqual({
			id: "term:remote",
			contentComponent: "terminal",
			title: "remote",
			params: { sessionId: "standalone_x" },
		});
		expect(Object.keys(panel)).toEqual([
			"id",
			"contentComponent",
			"title",
			"params",
		]);
	});

	it("drops a stray `component` key beside an existing `contentComponent`", () => {
		const layout = layoutWith({
			"term:both": {
				id: "term:both",
				contentComponent: "terminal",
				component: "terminal",
				params: {},
			},
		});

		expect(panelsOf(normalizePersistedPaneLayout(layout))["term:both"]).toEqual(
			{
				id: "term:both",
				contentComponent: "terminal",
				params: {},
			},
		);
	});

	it("does not invent a view name from a non-string `component`", () => {
		const layout = layoutWith({
			"term:junk": { id: "term:junk", component: 42, params: {} },
		});

		expect(panelsOf(normalizePersistedPaneLayout(layout))["term:junk"]).toEqual(
			{
				id: "term:junk",
				params: {},
			},
		);
	});

	it("migrates legacy Agent locators without retaining copied runtime parameters", () => {
		const layout = layoutWith({
			"agent:by-id": {
				id: "agent:by-id",
				contentComponent: "agent",
				params: { agentId: "x" },
			},
			"pane:by-view": { id: "pane:by-view", contentComponent: "agent" },
			"pane:legacy-key": {
				id: "pane:legacy-key",
				component: "agent",
				params: { agentId: "y" },
			},
			"term:keep": {
				id: "term:keep",
				contentComponent: "terminal",
				params: { sessionId: "s" },
			},
		});

		const panels = panelsOf(normalizePersistedPaneLayout(layout));

		expect(panels["agent:by-id"]?.params).toEqual({
			agentRef: { agentId: "by-id" },
		});
		expect(panels["pane:by-view"]?.params).toEqual({ agentRef: null });
		expect(panels["pane:legacy-key"]).toEqual({
			id: "pane:legacy-key",
			contentComponent: "agent",
			params: { agentRef: null },
		});
		expect(panels["term:keep"]?.params).toEqual({ sessionId: "s" });
	});

	it("returns the same references when nothing needs repair", () => {
		const layout = layoutWith({
			"agent:clean": {
				id: "agent:clean",
				contentComponent: "agent",
				params: { agentRef: { agentId: "clean" } },
			},
			"term:clean": {
				id: "term:clean",
				contentComponent: "terminal",
				params: { sessionId: "s" },
			},
		});
		const layouts = { main: layout, other: "not a layout" };

		expect(normalizePersistedPaneLayout(layout)).toBe(layout);
		expect(normalizePersistedPaneLayouts(layouts)).toBe(layouts);
	});

	it("drops a maximized pane so a saved layout reopens unmaximized", () => {
		const root = {
			type: "branch",
			data: [
				{ type: "leaf", size: 600, data: { id: "1", views: ["a"] } },
				{ type: "leaf", size: 600, data: { id: "2", views: ["b"] } },
			],
		};
		const layout = {
			grid: {
				root,
				width: 1200,
				height: 800,
				orientation: "HORIZONTAL",
				maximizedNode: { location: [1] },
			},
			panels: { a: { contentComponent: "terminal" } },
			activeGroup: "2",
		};

		const normalized = normalizePersistedPaneLayout(layout) as typeof layout;

		expect(normalized.grid).not.toHaveProperty("maximizedNode");
		expect(normalized).toEqual({
			...layout,
			grid: { root, width: 1200, height: 800, orientation: "HORIZONTAL" },
		});
		expect(layout.grid.maximizedNode).toEqual({ location: [1] });
		expect(normalizePersistedPaneLayouts({ main: layout }).main).toEqual(
			normalized,
		);
	});

	it.each([
		["contentComponent", "github"],
		["contentComponent", "githubissue"],
		["contentComponent", "githubWorkspace"],
		["contentComponent", "githubIssue"],
		["component", "github"],
		["component", "githubissue"],
		["component", "githubWorkspace"],
		["component", "githubIssue"],
	])(
		"drops retired GitHub panels written with %s=%s and prunes empty groups",
		(key, component) => {
			const layout = {
				grid: {
					root: {
						type: "branch",
						data: [
							{
								type: "leaf",
								size: 500,
								data: {
									id: "group-keep",
									views: ["term:keep"],
									activeView: "term:keep",
								},
							},
							{
								type: "leaf",
								size: 500,
								data: {
									id: "group-retired",
									views: ["pane-gh"],
									activeView: "pane-gh",
								},
							},
						],
					},
					width: 1000,
					height: 600,
					orientation: "HORIZONTAL",
				},
				panels: {
					"term:keep": {
						id: "term:keep",
						contentComponent: "terminal",
						params: { sessionId: "s" },
					},
					"pane-gh": {
						id: "pane-gh",
						[key]: component,
						params: { projectId: "project-1" },
					},
				},
				activeGroup: "group-retired",
			};

			const normalized = normalizePersistedPaneLayout(layout) as {
				grid: { root: { data: Array<{ data: { id: string; views: string[] }; size: number }> } };
				panels: Record<string, unknown>;
				activeGroup?: string;
			};

			expect(Object.keys(normalized.panels)).toEqual(["term:keep"]);
			expect(normalized.grid.root.data).toHaveLength(1);
			expect(normalized.grid.root.data[0].data.id).toBe("group-keep");
			expect(normalized.grid.root.data[0].size).toBe(1000);
			expect(normalized.activeGroup).toBeUndefined();
			expect(normalizePersistedPaneLayout(normalized)).toBe(normalized);
		},
	);

	it("keeps a surviving sibling in a shared group and updates activeView when dropping a retired GitHub panel", () => {
		const layout = {
			grid: {
				root: {
					type: "branch",
					data: [
						{
							type: "leaf",
							size: 1000,
							data: {
								id: "group-shared",
								views: ["term:keep", "pane-gh-issue"],
								activeView: "pane-gh-issue",
							},
						},
					],
				},
				width: 1000,
				height: 600,
				orientation: "HORIZONTAL",
			},
			panels: {
				"term:keep": {
					id: "term:keep",
					contentComponent: "terminal",
					params: { sessionId: "s" },
				},
				"pane-gh-issue": {
					id: "pane-gh-issue",
					contentComponent: "githubissue",
					params: { row: { number: 42 } },
				},
			},
			floatingGroups: [
				{
					data: {
						id: "float-gh",
						views: ["pane-gh-float"],
						activeView: "pane-gh-float",
					},
					position: { left: 20, top: 20, width: 400, height: 300 },
				},
			],
			activeGroup: "group-shared",
		};
		(layout.panels as Record<string, unknown>)["pane-gh-float"] = {
			id: "pane-gh-float",
			contentComponent: "githubWorkspace",
			params: {},
		};

		const normalized = normalizePersistedPaneLayout(layout) as {
			grid: {
				root: {
					data: Array<{ data: { views: string[]; activeView: string } }>;
				};
			};
			panels: Record<string, unknown>;
			floatingGroups: unknown[];
			activeGroup: string;
		};

		expect(Object.keys(normalized.panels)).toEqual(["term:keep"]);
		expect(normalized.grid.root.data[0].data.views).toEqual(["term:keep"]);
		expect(normalized.grid.root.data[0].data.activeView).toBe("term:keep");
		expect(normalized.floatingGroups).toEqual([]);
		expect(normalized.activeGroup).toBe("group-shared");
	});

	it("leaves an empty valid root branch when a layout contained only retired GitHub panels", () => {
		const layout = {
			grid: {
				root: {
					type: "branch",
					data: [
						{
							type: "leaf",
							size: 1000,
							data: {
								id: "group-only",
								views: ["pane-gh"],
								activeView: "pane-gh",
							},
						},
					],
				},
				width: 1000,
				height: 600,
				orientation: "HORIZONTAL",
			},
			panels: {
				"pane-gh": {
					id: "pane-gh",
					contentComponent: "github",
					params: {},
				},
			},
			activeGroup: "group-only",
		};

		const normalized = normalizePersistedPaneLayout(layout) as {
			grid: { root: { type: string; data: unknown[] } };
			panels: Record<string, unknown>;
			activeGroup?: string;
		};

		expect(normalized.panels).toEqual({});
		expect(normalized.grid.root).toEqual({ type: "branch", data: [] });
		expect(normalized.activeGroup).toBeUndefined();
	});
});
