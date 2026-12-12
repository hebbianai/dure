// @vitest-environment jsdom
import { createDockview, type DockviewApi } from "dockview-react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
	registerDockview,
	unregisterDockview,
} from "@/lib/workspace/dock/dockRegistry";
import {
	type ShellRelationNode,
	shellNodeKey,
} from "@/lib/agents/relations/shellRelationNodes";
import {
	openAgentPanelOnDockview,
	presentAgentPanelOnDockview,
} from "@/lib/workspace/dock/openAgentPanel";
import { WORKER_COLUMN_FULL } from "@/lib/workspace/dock/workerColumnPlacement";
import { closePanelById } from "@/lib/workspace/pane/paneCloseCoordinator";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

vi.mock("@tauri-apps/api/window", () => ({
	getCurrentWindow: () => ({ label: "main" }),
}));

const disposers: (() => void)[] = [];
const initial = useStore.getState();
afterEach(() => {
	for (const dispose of disposers.splice(0).reverse()) dispose();
	useStore.setState(initial, true);
});

const leadSession = { sessionId: "session-lead", workspaceId: "workspace-1" };

function lead(): Agent {
	return agentFixture({
		id: "lead",
		name: "lead",
		runtimeBinding: managedBindingFixture(leadSession),
	});
}

function worker(id: string): Agent {
	return agentFixture({
		id,
		name: id,
		runtimeBinding: managedBindingFixture({
			sessionId: `session-${id}`,
			createIdempotencyKey: `create-${id}`,
		}),
		runParent: { ...leadSession, leadAgentId: "lead" },
	});
}

function fixture(width = 1600, height = 900) {
	const element = document.createElement("div");
	document.body.append(element);
	const api = createDockview(element, {
		createComponent: () => ({
			element: document.createElement("textarea"),
			init() {},
		}),
	});
	const desktopId = `worker-column-${disposers.length}`;
	registerDockview(desktopId, api);
	api.layout(width, height);
	disposers.push(() => {
		unregisterDockview(desktopId, api);
		api.dispose();
		element.remove();
	});
	const agents: Agent[] = [];
	const shells: ShellRelationNode[] = [];
	/** Project the Agent into the store order, as a Run presentation does. */
	const project = (agent: Agent) => {
		if (!agents.some((known) => known.id === agent.id)) agents.push(agent);
		useStore.setState({ agents: [...agents] });
		return {
			api,
			desktopId,
			agent,
			relationFacts: {
				agents,
				shells: {
					nodes: shells,
					byKey: new Map(shells.map((node) => [node.key, node])),
					pastSessions: [],
				},
			},
		};
	};
	/** Project the Agent, then open its pane, as an explicit open does. */
	const open = (agent: Agent, preferredPanelId?: string) => {
		const panelId = openAgentPanelOnDockview({
			...project(agent),
			preferredPanelId,
		});
		expect(panelId).not.toBe(false);
		return api.getPanel(String(panelId))!;
	};
	/** Project the Agent, then present it as a `dure run` that asked for a
	 * readable worker cell does. */
	const presentReadable = (agent: Agent) =>
		presentAgentPanelOnDockview({ ...project(agent), admission: "readable" });
	/** A plain shell pane holding the lead's Hmux Session. */
	const openShell = (panelId: string, besidePanelId: string) => {
		const panel = api.addPanel({
			id: panelId,
			component: "terminal",
			title: panelId,
			position: { referencePanel: besidePanelId, direction: "right" },
		});
		const node: ShellRelationNode = {
			key: shellNodeKey(leadSession),
			session: leadSession,
			panes: [
				{
					key: panelId,
					desktopId,
					sessionId: `term-${panelId}`,
					kind: "term",
					hmuxIdentity: { ...leadSession, runtime: "hmux_session_v1" },
				},
			],
		};
		shells.push(node);
		return panel;
	};
	return { api, desktopId, open, openShell, presentReadable };
}

type Tree = string[] | Tree[];

/** The grid as nested arrays of each group's panel titles. */
function tree(api: DockviewApi): Tree {
	const walk = (node: { type: string; data: unknown }): Tree | string[] =>
		node.type === "leaf"
			? (node.data as { views: string[] }).views.map(
					(id) => api.getPanel(id)?.title ?? id,
				)
			: ((node.data as { type: string; data: unknown }[]).map(walk) as Tree);
	return walk(api.toJSON().grid.root as never);
}

/** A Dockview group is one pane in Dure: its header is that pane's one
 * full-width tab, and a second panel collapses both tabs to empty stubs. */
function panelsPerGroup(api: DockviewApi): number[] {
	return api.groups.map((group) => group.panels.length);
}

describe("worker column placement", () => {
	it("lays a lead's four workers out as a 2×2 grid beside it and leaves an unrelated terminal alone", () => {
		const { api, open } = fixture();
		const leadPanel = open(lead());
		const terminal = api.addPanel({
			id: "terminal",
			component: "terminal",
			title: "terminal",
			position: { referencePanel: leadPanel.id, direction: "right" },
		});
		const terminalGroup = terminal.group;
		const terminalElement = terminalGroup.element;
		const terminalSize = [terminalGroup.api.width, terminalGroup.api.height];
		// The terminal is the active pane: placement must not follow it.
		terminal.api.setActive();

		for (const id of ["work-1", "work-2", "work-3", "work-4"]) {
			open(worker(id), terminal.id);
		}

		expect(tree(api)).toEqual([
			["lead"],
			[
				[["work-1"], ["work-2"]],
				[["work-3"], ["work-4"]],
			],
			["terminal"],
		]);
		expect(panelsPerGroup(api)).toEqual([1, 1, 1, 1, 1, 1]);
		expect(api.getPanel("terminal")?.group).toBe(terminalGroup);
		expect(terminalGroup.element).toBe(terminalElement);
		expect(terminalGroup.panels.map((panel) => panel.id)).toEqual(["terminal"]);
		expect([terminalGroup.api.width, terminalGroup.api.height]).toEqual(
			terminalSize,
		);
	});

	it.each([
		[1, [["work-1"]]],
		[2, [["work-1"], ["work-2"]]],
		[3, [[["work-1"], ["work-2"]], ["work-3"]]],
		[
			6,
			[
				[["work-1"], ["work-2"]],
				[["work-3"], ["work-4"]],
				[["work-5"], ["work-6"]],
			],
		],
		[
			7,
			[
				[["work-1"], ["work-2"], ["work-3"]],
				[["work-4"], ["work-5"], ["work-6"]],
				["work-7"],
			],
		],
	])(
		"fills the grid in start order, row by row, for %i workers",
		(count, column) => {
			const { api, open } = fixture(1600, 900);
			open(lead());
			for (let index = 1; index <= count; index += 1) {
				open(worker(`work-${index}`));
			}
			expect(tree(api)).toEqual([
				["lead"],
				...(count === 1 ? column : [column]),
			]);
			expect(panelsPerGroup(api)).toEqual(Array(count + 1).fill(1));
		},
	);

	it("gives every pane of the grid the same share of the column", () => {
		const { api, open } = fixture(1600, 900);
		open(lead());
		for (let index = 1; index <= 6; index += 1) open(worker(`work-${index}`));
		const sizes = api.groups
			.filter((group) => group.panels[0]?.title !== "lead")
			.map((group) => [group.api.width, group.api.height]);
		const [width, height] = sizes[0];
		for (const [w, h] of sizes) {
			expect(Math.abs(w - width)).toBeLessThanOrEqual(1);
			expect(Math.abs(h - height)).toBeLessThanOrEqual(1);
		}
		expect(height).toBeGreaterThan(900 / 3 - 10);
	});

	it("keeps the newly opened worker active while the column is laid out", () => {
		const { api, open } = fixture(1600, 900);
		open(lead());
		open(worker("work-1"));
		open(worker("work-2"));
		const opened = open(worker("work-3"));
		expect(api.activePanel?.id).toBe(opened.id);
	});

	it("lays the column out again for the workers left when a person closes one", async () => {
		const { api, desktopId, open } = fixture(1600, 900);
		open(lead());
		const panels = ["work-1", "work-2", "work-3", "work-4", "work-5"].map(
			(id) => open(worker(id)),
		);
		await closePanelById(panels[1].id, desktopId);
		expect(tree(api)).toEqual([
			["lead"],
			[
				[["work-1"], ["work-3"]],
				[["work-4"], ["work-5"]],
			],
		]);
		expect(panelsPerGroup(api)).toEqual([1, 1, 1, 1, 1]);
	});

	it("lays the column out where its latest worker is when the user moved it", () => {
		const { api, open } = fixture();
		const leadPanel = open(lead());
		open(worker("work-1"));
		const moved = open(worker("work-2"));
		// The user drags work-2 to the far left of the Space.
		moved.api.moveTo({ position: "left", group: leadPanel.group });
		leadPanel.api.setActive();
		open(worker("work-3"));
		expect(tree(api)).toEqual([
			[[["work-1"], ["work-2"]], ["work-3"]],
			["lead"],
		]);
	});

	it("stacks the workers of a lead in a plain shell pane beside that pane", () => {
		const { api, open, openShell } = fixture();
		const other = open(agentFixture({ id: "other", name: "other" }));
		openShell("shell", other.id);
		other.api.setActive();
		// `dure run` in the shell records its Session, which no Agent owns.
		const shellWorker = (id: string) => ({
			...worker(id),
			runParent: { ...leadSession },
		});
		open(shellWorker("work-1"), other.id);
		open(shellWorker("work-2"), other.id);
		expect(tree(api)).toEqual([["other"], ["shell"], [["work-1"], ["work-2"]]]);
	});

	it("leaves a new worker without a pane once the next grid step passes the floor", () => {
		// The column beside the lead of a 1280×720 window is 640 px wide: six
		// workers take 320×240 cells, and a seventh would make them 213 px wide.
		const { api, open, presentReadable } = fixture(1280, 720);
		open(lead());
		for (let index = 1; index <= 6; index += 1) {
			expect(presentReadable(worker(`work-${index}`))).toMatchObject({
				paneOwnership: "created_by_request",
			});
		}
		const before = api.toJSON();

		expect(presentReadable(worker("work-7"))).toBe(WORKER_COLUMN_FULL);

		expect(api.toJSON()).toEqual(before);
		expect(api.panels.map((panel) => panel.title)).not.toContain("work-7");
		// An explicit open still takes a (smaller) cell.
		open(worker("work-7"));
		expect(tree(api)).toEqual([
			["lead"],
			[
				[["work-1"], ["work-2"], ["work-3"]],
				[["work-4"], ["work-5"], ["work-6"]],
				["work-7"],
			],
		]);
	});

	it("leaves the first worker without a pane beside a lead too narrow to split", () => {
		const { api, open, presentReadable } = fixture(400, 720);
		open(lead());
		expect(presentReadable(worker("work-1"))).toBe(WORKER_COLUMN_FULL);
		expect(tree(api)).toEqual([["lead"]]);
	});

	it("reopens a worker that already has a pane even when the column is full", () => {
		const { api, open, presentReadable } = fixture(1280, 720);
		open(lead());
		const panels = Array.from({ length: 7 }, (_, index) =>
			open(worker(`work-${index + 1}`)),
		);
		expect(presentReadable(worker("work-7"))).toMatchObject({
			panel: panels[6],
			paneOwnership: "pre_existing",
		});
		expect(api.panels).toHaveLength(8);
	});

	it("keeps ordinary placement for an Agent without a lead pane in this Space", () => {
		const { api, open, presentReadable } = fixture();
		const other = open(agentFixture({ id: "other", name: "other" }));
		open(worker("orphan"), other.id);
		open(agentFixture({ id: "plain", name: "plain" }), other.id);
		expect(tree(api)).toEqual([[["other"], ["plain"]], ["orphan"]]);
		// The floor is the lead column's; a worker with no column here opens.
		expect(presentReadable(worker("orphan-2"))).toMatchObject({
			paneOwnership: "created_by_request",
		});
	});
});
