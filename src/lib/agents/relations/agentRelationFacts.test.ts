import { describe, expect, it } from "vitest";
import {
	type AgentRelationFacts,
	agentRelationEdges,
	agentRelationsOf,
	agentRelationsOfState,
	isManagedByAnAgent,
} from "@/lib/agents/relations/agentRelationFacts";
import {
	type PastSession,
	type ShellRelationNode,
	shellNodeKey,
} from "@/lib/agents/relations/shellRelationNodes";
import { projectHmuxManagedAgentPaneLayout } from "@/lib/hmux/conversion/hmuxAgentPanePromotion";
import { replacePaneBinding } from "@/lib/terminal/paneBindingLineage";
import {
	hmuxManagedBinding,
	hmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

function facts(
	agents: readonly Agent[],
	shells: readonly ShellRelationNode[] = [],
	pastSessions: readonly PastSession[] = [],
): AgentRelationFacts {
	return {
		agents,
		shells: {
			nodes: shells,
			byKey: new Map(shells.map((node) => [node.key, node])),
			pastSessions,
		},
	};
}

/** Hmux Session `sessionId`, shown by plain shell panes in Space `d1`. */
function shell(sessionId: string, ...panelIds: string[]): ShellRelationNode {
	const session = { sessionId, workspaceId: "ws" };
	return {
		key: shellNodeKey(session),
		session,
		panes: (panelIds.length > 0 ? panelIds : ["p-shell"]).map((panelId) => ({
			key: panelId,
			desktopId: "d1",
			sessionId: `term-${panelId}`,
			kind: "term",
			hmuxIdentity: { ...session, runtime: "hmux_session_v1" },
		})),
	};
}

/** The `shown` Sessions a pane showed before, held by what it is now. */
function past(
	holder: PastSession["holder"],
	...shown: string[]
): PastSession[] {
	return shown.map((sessionId) => ({
		session: { sessionId, workspaceId: "ws" },
		holder,
	}));
}

function agent(
	id: string,
	sessionId: string | undefined,
	runParent?: Agent["runParent"],
): Agent {
	return agentFixture({
		id,
		name: id,
		...(sessionId
			? {
					runtimeBinding: managedBindingFixture({
						sessionId,
						workspaceId: "ws",
					}),
				}
			: {}),
		...(runParent ? { runParent } : {}),
	});
}

const parent = { sessionId: "s-lead", workspaceId: "ws", leadAgentId: "lead" };

describe("agentRelationEdges", () => {
	it("names the Agent bound to the parent Session, then the recorded lead", () => {
		const lead = agent("lead", "s-lead");
		const worker = agent("worker", "s-worker", parent);
		expect(agentRelationEdges(facts([lead, worker]))).toEqual([
			{ child: "worker", manager: "lead", source: "run_parent_session" },
		]);
		const successor = agent("successor", "s-lead");
		expect(agentRelationEdges(facts([lead, successor, worker].slice(1)))).toEqual([
			{ child: "worker", manager: "successor", source: "run_parent_session" },
		]);
		const rehosted = agent("lead", "s-lead-2");
		expect(agentRelationEdges(facts([rehosted, successor, worker]))).toEqual([
			{ child: "worker", manager: "successor", source: "run_parent_session" },
			{ child: "worker", manager: "lead", source: "run_parent_recorded" },
		]);
	});

	it("keeps the recorded lead after a rehost", () => {
		const rehosted = agent("lead", "s-lead-2");
		const worker = agent("worker", "s-worker", parent);
		expect(agentRelationEdges(facts([rehosted, worker]))).toEqual([
			{ child: "worker", manager: "lead", source: "run_parent_recorded" },
		]);
		expect(agentRelationsOf(facts([rehosted, worker])).managerOf("worker")).toBe(
			"lead",
		);
	});

	it("gives no edge for a Session several Agents claim, the worker itself, or no parent", () => {
		const worker = agent("worker", "s-worker", parent);
		const twins = [agent("lead", "s-lead"), agent("twin", "s-lead"), worker];
		expect(agentRelationEdges(facts(twins))).toEqual([]);
		const self = agent("worker", "s-lead", {
			...parent,
			leadAgentId: "worker",
		});
		expect(agentRelationEdges(facts([self]))).toEqual([]);
		expect(agentRelationEdges(facts([agent("plain", "s-plain")]))).toEqual([]);
	});
});

describe("a Chat agent's Runs", () => {
	it("records the parent Agent itself, above any Session fact", () => {
		const coordinator = agent("coordinator", undefined);
		const worker = agent("worker", "s-worker", { agentId: "coordinator" });
		expect(agentRelationEdges(facts([coordinator, worker]))).toEqual([
			{ child: "worker", manager: "coordinator", source: "run_parent_agent" },
		]);
		const relations = agentRelationsOf(facts([coordinator, worker]));
		expect(relations.managerOf("worker")).toBe("coordinator");
		expect(relations.managedBy("coordinator")).toEqual(["worker"]);
	});

	it("nests a Chat coordinator's terminal lead's workers below it", () => {
		const agents = [
			agent("coordinator", undefined),
			agent("lead", "s-lead", { agentId: "coordinator" }),
			agent("worker", "s-worker", { sessionId: "s-lead", workspaceId: "ws" }),
		];
		expect(agentRelationsOf(facts(agents)).chain("worker")).toEqual([
			"coordinator",
			"lead",
		]);
	});

	it("leaves the worker a root when its parent Agent is unknown or itself", () => {
		const orphan = agent("worker", "s-worker", { agentId: "gone" });
		expect(agentRelationsOf(facts([orphan])).managerOf("worker")).toBeUndefined();
		const self = agent("worker", "s-worker", { agentId: "worker" });
		expect(agentRelationsOf(facts([self])).roots).toEqual(["worker"]);
	});
});

describe("a person's manager choice", () => {
	const lead = agent("lead", "s-lead");
	const batchLead = agent("batch-lead", "s-batch");

	it("nests an agent with no recorded parent under the Agent a person chose", () => {
		const imported = {
			...agent("imported", "s-imported"),
			managerChoice: { agentId: "batch-lead" },
		};
		expect(agentRelationEdges(facts([batchLead, imported]))).toEqual([
			{ child: "imported", manager: "batch-lead", source: "person_chosen" },
		]);
		expect(
			agentRelationsOf(facts([batchLead, imported])).managedBy("batch-lead"),
		).toEqual(["imported"]);
	});

	it("wins over the Run parent, which stays listed", () => {
		const worker = {
			...agent("worker", "s-worker", parent),
			managerChoice: { agentId: "batch-lead" },
		};
		const relations = agentRelationsOf(facts([lead, batchLead, worker]));
		expect(relations.managerOf("worker")).toBe("batch-lead");
		expect(relations.managersOf("worker").map((edge) => edge.source)).toEqual([
			"person_chosen",
			"run_parent_session",
		]);
	});

	it("keeps an agent a person put at the top level there over its Run parent", () => {
		const worker = {
			...agent("worker", "s-worker", parent),
			managerChoice: { topLevel: true as const },
		};
		const relations = agentRelationsOf(facts([lead, worker]));
		expect(relations.roots).toEqual(["lead", "worker"]);
		expect(relations.managersOf("worker")).toEqual([
			{ child: "worker", manager: "lead", source: "run_parent_session" },
		]);
	});

	it("falls back to the recorded facts when the chosen Agent is gone", () => {
		const worker = {
			...agent("worker", "s-worker", parent),
			managerChoice: { agentId: "removed" },
		};
		expect(agentRelationsOf(facts([lead, worker])).managerOf("worker")).toBe(
			"lead",
		);
		const imported = {
			...agent("imported", "s-imported"),
			managerChoice: { agentId: "removed" },
		};
		expect(agentRelationsOf(facts([imported])).roots).toEqual(["imported"]);
	});

	it("keeps the choice when a removal leaves a recorded fact closing a cycle", () => {
		// The person put a under b and b under c. Once c is gone, b falls back
		// to its Run parent a, which closes a cycle; a started first, but the
		// person's choice for a stays and b becomes the root.
		const a = { ...agent("a", "s-a"), managerChoice: { agentId: "b" } };
		const b = {
			...agent("b", "s-b", { agentId: "a" }),
			managerChoice: { agentId: "c" },
		};
		const relations = agentRelationsOf(facts([a, b]));
		expect(relations.roots).toEqual(["b"]);
		expect(relations.managerOf("a")).toBe("b");
	});

	it("rebuilds the forest when the choice changes", () => {
		const worker = agent("worker", "s-worker");
		const before = agentRelationsOf(facts([batchLead, worker]));
		const chosen = { ...worker, managerChoice: { agentId: "batch-lead" } };
		const after = agentRelationsOf(facts([batchLead, chosen]));
		expect(after).not.toBe(before);
		expect(after.managerOf("worker")).toBe("batch-lead");
		const topLevel = { ...worker, managerChoice: { topLevel: true as const } };
		expect(
			agentRelationsOf(facts([batchLead, topLevel])).managerOf("worker"),
		).toBeUndefined();
	});
});

describe("agentRelationsOf", () => {
	it("nests Runs started from Runs to any depth", () => {
		const agents = [
			agent("coordinator", "s-0"),
			agent("lead", "s-1", { sessionId: "s-0", workspaceId: "ws" }),
			agent("worker", "s-2", { sessionId: "s-1", workspaceId: "ws" }),
		];
		const relations = agentRelationsOf(facts(agents));
		expect(relations.chain("worker")).toEqual(["coordinator", "lead"]);
		expect(relations.roots).toEqual(["coordinator"]);
	});

	it("keeps the forest while the Agents' relation facts stay the same", () => {
		const agents = [
			agent("lead", "s-lead"),
			agent("worker", "s-worker", parent),
		];
		const relations = agentRelationsOf(facts(agents));
		expect(agentRelationsOf(facts(agents))).toBe(relations);
		const renamed = agents.map((entry) => ({
			...entry,
			displayName: `${entry.id} renamed`,
			conversationId: "conversation",
		}));
		expect(agentRelationsOf(facts(renamed))).toBe(relations);

		const reparented = [agents[0], { ...agents[1], runParent: undefined }];
		const next = agentRelationsOf(facts(reparented));
		expect(next).not.toBe(relations);
		expect(next.managerOf("worker")).toBeUndefined();

		const rebound = [
			{
				...agents[0],
				runtimeBinding: managedBindingFixture({ sessionId: "s-new" }),
			},
			agents[1],
		];
		expect(agentRelationsOf(facts(rebound)).managerOf("worker")).toBe("lead");
		expect(agentRelationsOf(facts([...agents].reverse())).roots).toEqual(["lead"]);
	});
});

describe("a lead in a plain shell pane", () => {
	// `dure run` in a shell records the shell's own Hmux Session.
	const fromShell = { sessionId: "s-shell", workspaceId: "ws" };

	it("nests the Run under the shell showing its parent Session", () => {
		const worker = agent("worker", "s-worker", fromShell);
		const lead = shell("s-shell");
		expect(agentRelationEdges(facts([worker], [lead]))).toEqual([
			{ child: "worker", manager: lead.key, source: "run_parent_shell" },
		]);
		const relations = agentRelationsOf(facts([worker], [lead]));
		expect(relations.managerOf("worker")).toBe(lead.key);
		expect(relations.managedBy(lead.key)).toEqual(["worker"]);
		expect(relations.roots).toEqual([lead.key]);
	});

	it("names no shell when none shows the Session, and one for two panes showing it", () => {
		const worker = agent("worker", "s-worker", fromShell);
		expect(agentRelationEdges(facts([worker], [shell("s-other")]))).toEqual([]);
		const twoPanes = shell("s-shell", "p-a", "p-b");
		expect(agentRelationsOf(facts([worker], [twoPanes])).managerOf("worker")).toBe(
			shellNodeKey(fromShell),
		);
	});

	it("leaves the Session to an Agent bound to it, and a recorded lead outranks the shell", () => {
		const worker = agent("worker", "s-worker", fromShell);
		const terminal = shell("s-shell");
		expect(
			agentRelationEdges(facts([agent("lead", "s-shell"), worker], [terminal])),
		).toEqual([
			{ child: "worker", manager: "lead", source: "run_parent_session" },
		]);
		const recorded = agent("worker", "s-worker", {
			...fromShell,
			leadAgentId: "lead",
		});
		const relations = agentRelationsOf(
			facts([agent("lead", "s-lead-2"), recorded], [terminal]),
		);
		expect(relations.managerOf("worker")).toBe("lead");
		expect(relations.managersOf("worker").map((edge) => edge.source)).toEqual([
			"run_parent_recorded",
			"run_parent_shell",
		]);
	});

	it("nests a shell lead's worker's own workers below it", () => {
		const relations = agentRelationsOf(
			facts(
				[
					agent("lead", "s-lead", fromShell),
					agent("worker", "s-worker", { sessionId: "s-lead", workspaceId: "ws" }),
				],
				[shell("s-shell")],
			),
		);
		expect(relations.chain("worker")).toEqual([shellNodeKey(fromShell), "lead"]);
	});

	it("keeps the Run under the shell after its pane's Session is replaced", () => {
		const worker = agent("worker", "s-worker", fromShell);
		const lead = shell("s-shell-3");
		const shown = past({ shell: lead }, "s-shell", "s-shell-2");
		expect(agentRelationEdges(facts([worker], [lead], shown))).toEqual([
			{ child: "worker", manager: lead.key, source: "run_parent_shell" },
		]);
		expect(
			agentRelationsOf(facts([worker], [lead], shown)).managerOf("worker"),
		).toBe(lead.key);
	});

	it("keeps the Run under the Agent its shell was converted into", () => {
		const worker = agent("worker", "s-worker", fromShell);
		const converted = agent("converted", "s-managed");
		const shown = past({ agentId: "converted" }, "s-shell");
		expect(agentRelationEdges(facts([converted, worker], [], shown))).toEqual([
			{ child: "worker", manager: "converted", source: "run_parent_shell" },
		]);
		// A provider ran in that shell: an agent follows the Run.
		const relations = agentRelationsOf(facts([converted, worker], [], shown));
		expect(relations.managerOf("worker")).toBe("converted");
		// Never the worker itself, and never twice beside its recorded lead.
		expect(
			agentRelationEdges(
				facts(
					[agent("worker", "s-worker", fromShell)],
					[],
					past({ agentId: "worker" }, "s-shell"),
				),
			),
		).toEqual([]);
		const recorded = agent("worker", "s-worker", {
			...fromShell,
			leadAgentId: "converted",
		});
		expect(agentRelationEdges(facts([converted, recorded], [], shown))).toEqual(
			[
				{
					child: "worker",
					manager: "converted",
					source: "run_parent_recorded",
				},
			],
		);
	});

	it("leaves a Session a pane showed before to an Agent bound to it", () => {
		const worker = agent("worker", "s-worker", fromShell);
		const lead = shell("s-shell-2");
		expect(
			agentRelationEdges(
				facts(
					[agent("bound", "s-shell"), worker],
					[lead],
					past({ shell: lead }, "s-shell"),
				),
			),
		).toEqual([
			{ child: "worker", manager: "bound", source: "run_parent_session" },
		]);
	});

	it("rebuilds the forest when the past Sessions change", () => {
		const agents = [agent("worker", "s-worker", fromShell)];
		const lead = shell("s-shell-2");
		const before = agentRelationsOf(facts(agents, [lead]));
		expect(before.managerOf("worker")).toBeUndefined();
		const after = agentRelationsOf(
			facts(agents, [lead], past({ shell: lead }, "s-shell")),
		);
		expect(after).not.toBe(before);
		expect(after.managerOf("worker")).toBe(lead.key);
		expect(
			agentRelationsOf(facts(agents, [lead], past({ shell: lead }, "s-shell"))),
		).toBe(after);
	});

	it("keeps the forest while the shells' Sessions stay the same, wherever their panes move", () => {
		const agents = [agent("worker", "s-worker", fromShell)];
		const relations = agentRelationsOf(facts(agents, [shell("s-shell", "p-shell")]));
		expect(agentRelationsOf(facts(agents, [shell("s-shell", "p-moved")]))).toBe(
			relations,
		);
		const closed = agentRelationsOf(facts(agents));
		expect(closed).not.toBe(relations);
		expect(closed.managerOf("worker")).toBeUndefined();
	});
});

describe("relation facts read from the store", () => {
	const fromShell = { sessionId: "s-shell", workspaceId: "ws" };
	const state = (patch: Partial<Parameters<typeof isManagedByAnAgent>[0]> = {}) => ({
		agents: [
			agent("lead", "s-lead"),
			agent("managed", "s-managed", { sessionId: "s-lead", workspaceId: "ws" }),
			agent("worker", "s-worker", fromShell),
			agent("solo", "s-solo"),
		],
		layouts: {
			d1: {
				grid: {
					root: {
						type: "branch",
						data: [{ type: "leaf", data: { views: ["p-shell"], id: "g" } }],
					},
				},
				panels: {
					"p-shell": {
						id: "p-shell",
						contentComponent: "terminal",
						params: {
							sessionId: "term-1",
							binding: { runtime: "hmux_session_v1", ...fromShell },
						},
					},
				},
			},
		},
		spaces: [{ id: "d1", name: "Space" }],
		sessionAgentPin: {},
		sessionAgent: {},
		...patch,
	});

	it("reads the shells from every Space's saved layout", () => {
		expect(agentRelationsOfState(state()).managerOf("worker")).toBe(
			shellNodeKey(fromShell),
		);
	});

	it("keeps the shell's Runs under it through a rehost and a managed shell upgrade", () => {
		const shellPane = (params: Record<string, unknown>) =>
			state({
				layouts: {
					d1: {
						grid: {
							root: {
								type: "branch",
								data: [{ type: "leaf", data: { views: ["p-shell"], id: "g" } }],
							},
						},
						panels: {
							"p-shell": {
								id: "p-shell",
								contentComponent: "terminal",
								params,
							},
						},
					},
				},
			});
		const rehosted = replacePaneBinding(
			{ sessionId: "s-shell", binding: hmuxStandaloneBinding("s-shell", "ws") },
			hmuxStandaloneBinding("s-shell-2", "ws"),
		);
		const upgraded = replacePaneBinding(
			rehosted,
			hmuxManagedBinding("s-shell-3", "ws"),
		);
		const relations = agentRelationsOfState(shellPane(upgraded));
		expect(relations.managerOf("worker")).toBe(
			shellNodeKey({ sessionId: "s-shell-3", workspaceId: "ws" }),
		);
		// A Run started between the two replacements stays the shell's too.
		const between = agentRelationsOfState({
			...shellPane(upgraded),
			agents: [
				agent("later", "s-later", {
					sessionId: "s-shell-2",
					workspaceId: "ws",
				}),
			],
		});
		expect(between.managerOf("later")).toBe(
			shellNodeKey({ sessionId: "s-shell-3", workspaceId: "ws" }),
		);
	});

	it("loses the link, never makes a false one, when a write bypasses the lineage owner", () => {
		const shellPane = (params: Record<string, unknown>) =>
			state({
				layouts: {
					d1: {
						grid: {
							root: {
								type: "branch",
								data: [{ type: "leaf", data: { views: ["p-shell"], id: "g" } }],
							},
						},
						panels: {
							"p-shell": {
								id: "p-shell",
								contentComponent: "terminal",
								params,
							},
						},
					},
				},
			});
		// Recorded as the pane went on from s-shell (S0) in s-shell-1 (S1).
		const recorded = replacePaneBinding(
			{ sessionId: "s-shell", binding: hmuxStandaloneBinding("s-shell", "ws") },
			hmuxStandaloneBinding("s-shell-1", "ws"),
		);
		expect(agentRelationsOfState(shellPane(recorded)).managerOf("worker")).toBe(
			shellNodeKey({ sessionId: "s-shell-1", workspaceId: "ws" }),
		);
		// An older client attaches S2 by writing the binding directly.
		const direct = {
			...recorded,
			sessionId: "s-other",
			binding: hmuxStandaloneBinding("s-other", "ws"),
		};
		expect(
			agentRelationsOfState(shellPane(direct)).managerOf("worker"),
		).toBeUndefined();
	});

	it("keeps the shell's Runs under the Agent the shell was converted into", () => {
		const source = hmuxStandaloneBinding("s-shell", "ws");
		const target = hmuxManagedBinding("s-managed", "ws");
		const layout = {
			grid: {
				root: {
					type: "branch",
					data: [{ type: "leaf", data: { views: ["p-shell"], id: "g" } }],
				},
			},
			panels: {
				"p-shell": {
					id: "p-shell",
					contentComponent: "terminal",
					params: { sessionId: "s-shell", binding: source },
				},
			},
		};
		const promoted = projectHmuxManagedAgentPaneLayout(
			layout,
			{
				agentId: "agent-converted",
				agentName: "converted",
				projectId: "project-1",
				branch: "agent/converted",
				sourcePanelId: "p-shell",
				targetPanelId: "p-shell",
				conversionId: "convert-1",
				terminalEnvironment: {},
			},
			source,
			target,
		);
		expect(promoted.state).toBe("source");
		const relations = agentRelationsOfState(
			state({
				agents: [
					agent("agent-converted", "s-managed"),
					agent("worker", "s-worker", fromShell),
				],
				layouts: { d1: promoted.layout },
			}),
		);
		expect(relations.managerOf("worker")).toBe("agent-converted");
	});

	it("counts an agent as managed by an agent only when one follows it", () => {
		expect(isManagedByAnAgent(state(), "managed")).toBe(true);
		expect(isManagedByAnAgent(state(), "solo")).toBe(false);
		// A person typed `dure run` into the plain shell: they lead it.
		expect(isManagedByAnAgent(state(), "worker")).toBe(false);
		// A provider running in the shell started it.
		expect(
			isManagedByAnAgent(state({ sessionAgent: { "term-1": "claude" } }), "worker"),
		).toBe(true);
		expect(
			isManagedByAnAgent(state({ sessionAgentPin: { "term-1": "codex" } }), "worker"),
		).toBe(true);
	});
});
