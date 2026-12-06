import { describe, expect, it } from "vitest";
import {
	NO_SHELL_RELATION_NODES,
	type ShellRelationNode,
} from "@/lib/agents/relations/shellRelationNodes";
import {
	paneRelationKey,
	workersWithoutPane,
} from "@/lib/agents/relations/workersWithoutPane";

describe("paneRelationKey", () => {
	const shell = {
		key: "shell:workspace-1/session-lead",
		session: { sessionId: "session-lead", workspaceId: "workspace-1" },
		panes: [{ key: "pane-shell", desktopId: "space-1" }],
	} as unknown as ShellRelationNode;
	const shells = {
		nodes: [shell],
		byKey: new Map([[shell.key, shell]]),
		pastSessions: [],
	};

	it("is the Agent of an Agent's pane", () => {
		expect(
			paneRelationKey(shells, {
				desktopId: "space-1",
				panelId: "pane-shell",
				agentId: "lead",
			}),
		).toBe("lead");
	});

	it("is the shell node a plain shell pane shows, in that Space only", () => {
		expect(
			paneRelationKey(shells, { desktopId: "space-1", panelId: "pane-shell" }),
		).toBe(shell.key);
		expect(
			paneRelationKey(shells, { desktopId: "space-2", panelId: "pane-shell" }),
		).toBeUndefined();
		expect(
			paneRelationKey(NO_SHELL_RELATION_NODES, {
				desktopId: "space-1",
				panelId: "pane-shell",
			}),
		).toBeUndefined();
	});
});

describe("workersWithoutPane", () => {
	it("keeps the live workers with no pane, in start order", () => {
		const paned = new Set(["work-2"]);
		expect(
			workersWithoutPane(
				["work-1", "work-2", "work-3", "work-4"],
				(agentId) => paned.has(agentId),
				{ "work-1": "working", "work-3": "exited" },
			),
		).toEqual(["work-1", "work-4"]);
	});

	it("has none without workers", () => {
		expect(workersWithoutPane([], () => false, {})).toEqual([]);
	});
});
