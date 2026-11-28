import { describe, expect, it } from "vitest";
import {
	isShellNodeKey,
	shellNodeKey,
	shellRelationNodeIndexOf,
} from "@/lib/agents/relations/shellRelationNodes";

const leaf = (views: readonly string[]) => ({
	grid: {
		root: {
			type: "branch",
			data: [{ type: "leaf", data: { views, id: `g-${views[0]}` } }],
		},
	},
	panels: {} as Record<string, unknown>,
});

function terminal(sessionId: string, hmuxSessionId?: string) {
	return {
		contentComponent: "terminal",
		params: {
			sessionId,
			cwd: "/work/app",
			...(hmuxSessionId
				? {
						binding: {
							runtime: "hmux_session_v1",
							sessionId: hmuxSessionId,
							workspaceId: "ws",
						},
					}
				: {}),
		},
	};
}

function space(panels: Record<string, unknown>) {
	const layout = leaf(Object.keys(panels));
	for (const [id, panel] of Object.entries(panels)) {
		layout.panels[id] = { id, ...(panel as object) };
	}
	return layout;
}

describe("shell nodes", () => {
	it("keys a shell by the Session it shows, printably", () => {
		const key = shellNodeKey({ sessionId: "s1", workspaceId: "ws" });
		expect(isShellNodeKey(key)).toBe(true);
		expect(key).not.toContain("\u0000");
		expect(key).not.toBe(shellNodeKey({ sessionId: "s1", workspaceId: "other" }));
		expect(isShellNodeKey("agent-1")).toBe(false);
	});

	it("is one node per Session, with every pane that shows it", () => {
		const index = shellRelationNodeIndexOf({
			layouts: {
				a: space({ "p-1": terminal("t-1", "s-shell"), "p-2": terminal("t-2", "s-other") }),
				b: space({ "p-3": terminal("t-3", "s-shell") }),
			},
			spaces: [
				{ id: "a", name: "A" },
				{ id: "b", name: "B" },
			],
		});
		const key = shellNodeKey({ sessionId: "s-shell", workspaceId: "ws" });
		expect(index.nodes.map((node) => node.key)).toEqual([
			key,
			shellNodeKey({ sessionId: "s-other", workspaceId: "ws" }),
		]);
		expect(
			index.byKey.get(key)?.panes.map((pane) => [pane.desktopId, pane.key]),
		).toEqual([
			["a", "p-1"],
			["b", "p-3"],
		]);
	});

	it("leaves out Agent panes and panes with no Hmux Session", () => {
		const index = shellRelationNodeIndexOf({
			layouts: {
				a: space({
					"p-unbound": terminal("t-1"),
					"agent:a1": {
						contentComponent: "agent",
						params: { agentId: "a1" },
					},
				}),
			},
			spaces: [{ id: "a", name: "A" }],
		});
		expect(index.nodes).toEqual([]);
	});

	it("keeps the same index while the shells stay the same", () => {
		const spaces = [{ id: "a", name: "A" }];
		const first = shellRelationNodeIndexOf({
			layouts: { a: space({ "p-1": terminal("t-1", "s-shell") }) },
			spaces,
		});
		const again = shellRelationNodeIndexOf({
			layouts: { a: space({ "p-1": terminal("t-1", "s-shell") }) },
			spaces,
		});
		expect(again).toBe(first);
		const moved = shellRelationNodeIndexOf({
			layouts: { a: space({ "p-2": terminal("t-1", "s-shell") }) },
			spaces,
		});
		expect(moved).not.toBe(first);
		expect(moved.nodes.map((node) => node.key)).toEqual(
			first.nodes.map((node) => node.key),
		);
	});
});
