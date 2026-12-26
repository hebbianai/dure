import { describe, expect, it } from "vitest";
import type { NeedsPerson } from "@/lib/agents/needsPerson";
import {
	type AgentRelationEdge,
	type AgentRelationSource,
	buildAgentRelations,
	summarizeAgentRelations,
} from "@/lib/agents/relations/agentRelations";

function edge(
	child: string,
	manager: string,
	source: AgentRelationSource = "run_parent_session",
): AgentRelationEdge {
	return { child, manager, source };
}

/** Every node, listed by walking the forest from its roots. */
function walk(relations: ReturnType<typeof buildAgentRelations>): string[] {
	const seen = [...relations.roots];
	for (let index = 0; index < seen.length; index += 1) {
		seen.push(...relations.managedBy(seen[index]));
	}
	return seen;
}

describe("buildAgentRelations", () => {
	it("names missing children of a listed lead without inserting them into the forest", () => {
		const forest = buildAgentRelations(["lead"], [
			edge("child", "lead", "run_parent_agent"),
			edge("moved", "lead", "run_parent_agent"),
			edge("moved", "elsewhere", "person_chosen"),
			edge("top", "lead"),
			edge("other", "elsewhere"),
		], ["top"]);
		expect(forest.unlistedChildren).toEqual(new Map([["child", "lead"]]));
		expect(forest.managedBy("lead")).toEqual([]);
		expect(forest.unlistedManagers).toEqual([]);
	});

	it("resolves a chain of any depth, outermost manager first", () => {
		const nodes = ["a", "b", "c", "d", "e", "f"];
		const relations = buildAgentRelations(nodes, [
			edge("f", "e"),
			edge("b", "a"),
			edge("d", "c"),
			edge("c", "b"),
			edge("e", "d"),
		]);
		expect(relations.roots).toEqual(["a"]);
		expect(relations.chain("f")).toEqual(["a", "b", "c", "d", "e"]);
		expect(relations.chain("a")).toEqual([]);
		expect(relations.managerOf("f")).toBe("e");
		expect(relations.managerOf("a")).toBeUndefined();
		expect(relations.managedBy("c")).toEqual(["d"]);
		expect(relations.managedBy("f")).toEqual([]);
	});

	it("names the path below an agent the chain passes through", () => {
		const relations = buildAgentRelations(
			["a", "b", "c", "d", "x"],
			[edge("b", "a"), edge("c", "b"), edge("d", "c")],
		);
		expect(relations.chain("d", "a")).toEqual(["b", "c"]);
		expect(relations.chain("d", "b")).toEqual(["c"]);
		// Managed directly: nothing between them.
		expect(relations.chain("d", "c")).toEqual([]);
		// Not below it: the whole chain.
		expect(relations.chain("d", "x")).toEqual(["a", "b", "c"]);
		expect(relations.chain("d", "d")).toEqual(["a", "b", "c"]);
	});

	it("lists a wide fan-out in start order whatever order the facts came in", () => {
		const workers = Array.from({ length: 50 }, (_, index) => `w${index}`);
		const relations = buildAgentRelations(
			["lead", ...workers],
			[...workers].reverse().map((worker) => edge(worker, "lead")),
		);
		expect(relations.roots).toEqual(["lead"]);
		expect(relations.managedBy("lead")).toEqual(workers);
	});

	it("breaks a 2-cycle at the member that started first and keeps the dropped fact", () => {
		const relations = buildAgentRelations(
			["a", "b"],
			[edge("b", "a"), edge("a", "b")],
		);
		expect(relations.roots).toEqual(["a"]);
		expect(relations.managerOf("a")).toBeUndefined();
		expect(relations.managerOf("b")).toBe("a");
		expect(relations.managersOf("a")).toEqual([edge("a", "b")]);
		expect(walk(relations)).toEqual(["a", "b"]);
	});

	it("breaks a 3-cycle the same way whichever member a walk starts from", () => {
		const facts = [edge("x", "z"), edge("y", "x"), edge("z", "y")];
		for (const nodes of [
			["y", "x", "z"],
			["y", "z", "x"],
		]) {
			const relations = buildAgentRelations(nodes, facts);
			// y started first, so y loses its display manager.
			expect(relations.roots).toEqual(["y"]);
			expect(relations.chain("x")).toEqual(["y", "z"]);
			expect(walk(relations).sort()).toEqual(["x", "y", "z"]);
			expect(relations.managersOf("y")).toEqual([edge("y", "x")]);
		}
	});

	it("leaves an agent whose only fact is unusable at the top level", () => {
		const relations = buildAgentRelations(
			["self", "orphan", "plain", "plain"],
			[edge("self", "self"), edge("orphan", "gone"), edge("gone", "plain")],
		);
		expect(relations.roots).toEqual(["self", "orphan", "plain"]);
		expect(relations.managersOf("self")).toEqual([]);
		expect(relations.managersOf("orphan")).toEqual([]);
		expect(relations.managedBy("plain")).toEqual([]);
		expect(relations.unlistedManagers).toEqual(["gone"]);
	});

	it("names each manager outside the nodes that a node would stand under", () => {
		const relations = buildAgentRelations(
			["lead", "w1", "w2", "w3", "w4", "w5", "w6"],
			[
				edge("w1", "area-lead", "run_parent_agent"),
				edge("w2", "area-lead", "run_parent_recorded"),
				// A person's choice that is a node is shown above it.
				edge("w3", "lead", "person_chosen"),
				edge("w3", "old-lead", "run_parent_agent"),
				// A shell that is gone can't be listed.
				edge("w4", "shell-gone", "run_parent_shell"),
				// A person put it at the top level.
				edge("w5", "other-lead", "run_parent_agent"),
				// The fact it is shown by ranks below the one outside.
				edge("w6", "lead", "run_parent_session"),
				edge("w6", "chat-lead", "run_parent_agent"),
				// Nothing outside the nodes is climbed.
				edge("area-lead", "top-lead", "run_parent_agent"),
			],
			["w5"],
		);
		expect(relations.unlistedManagers).toEqual(["area-lead", "chat-lead"]);
		expect(relations.roots).toEqual(["lead", "w1", "w2", "w4", "w5"]);
		expect(relations.managedBy("lead")).toEqual(["w3", "w6"]);
	});

	it("names no manager when every fact is usable", () => {
		const relations = buildAgentRelations(["lead", "worker"], [edge("worker", "lead")]);
		expect(relations.unlistedManagers).toEqual([]);
	});

	it("shows the highest-priority fact and keeps every other manager", () => {
		const relations = buildAgentRelations(
			["old-lead", "lead", "worker"],
			[
				edge("worker", "old-lead", "run_parent_recorded"),
				edge("worker", "lead", "run_parent_recorded"),
				edge("worker", "lead", "run_parent_session"),
			],
		);
		expect(relations.managerOf("worker")).toBe("lead");
		expect(relations.managersOf("worker")).toEqual([
			edge("worker", "lead", "run_parent_session"),
			edge("worker", "old-lead", "run_parent_recorded"),
		]);
		expect(relations.managedBy("old-lead")).toEqual([]);
	});

	it("shows the recorded parent Agent above every Session fact", () => {
		const relations = buildAgentRelations(
			["coordinator", "lead", "worker"],
			[
				edge("worker", "lead", "run_parent_session"),
				edge("worker", "coordinator", "run_parent_agent"),
			],
		);
		expect(relations.managerOf("worker")).toBe("coordinator");
		expect(relations.managersOf("worker")).toEqual([
			edge("worker", "coordinator", "run_parent_agent"),
			edge("worker", "lead", "run_parent_session"),
		]);
	});

	it("shows the manager a person chose above every recorded fact", () => {
		const relations = buildAgentRelations(
			["lead", "batch-lead", "worker"],
			[
				edge("worker", "lead", "run_parent_agent"),
				edge("worker", "batch-lead", "person_chosen"),
			],
		);
		expect(relations.managerOf("worker")).toBe("batch-lead");
		expect(relations.managersOf("worker")).toEqual([
			edge("worker", "batch-lead", "person_chosen"),
			edge("worker", "lead", "run_parent_agent"),
		]);
		expect(relations.managedBy("lead")).toEqual([]);
	});

	it("keeps an agent a person put at the top level there, its facts still listed", () => {
		const relations = buildAgentRelations(
			["lead", "worker", "helper"],
			[edge("worker", "lead"), edge("helper", "worker")],
			["worker"],
		);
		expect(relations.roots).toEqual(["lead", "worker"]);
		expect(relations.managerOf("worker")).toBeUndefined();
		expect(relations.managersOf("worker")).toEqual([edge("worker", "lead")]);
		// What it manages moves with it.
		expect(relations.chain("helper")).toEqual(["worker"]);
	});

	it("keeps a person's choice when it breaks a cycle", () => {
		// a started first, but a person chose its manager: b loses instead.
		const relations = buildAgentRelations(
			["a", "b", "c"],
			[edge("b", "a"), edge("a", "b", "person_chosen"), edge("c", "a")],
		);
		expect(relations.roots).toEqual(["b"]);
		expect(relations.managerOf("a")).toBe("b");
		expect(relations.chain("c")).toEqual(["b", "a"]);
		expect(relations.managersOf("b")).toEqual([edge("b", "a")]);
	});

	it("breaks a cycle of a person's choices at the member that started first", () => {
		const relations = buildAgentRelations(
			["a", "b"],
			[edge("b", "a", "person_chosen"), edge("a", "b", "person_chosen")],
		);
		expect(relations.roots).toEqual(["a"]);
		expect(relations.managerOf("b")).toBe("a");
	});

	it("builds a very deep chain without recursion", () => {
		const nodes = Array.from({ length: 20_000 }, (_, index) => `n${index}`);
		const relations = buildAgentRelations(
			nodes,
			nodes.slice(1).map((node, index) => edge(node, nodes[index])),
		);
		expect(relations.roots).toEqual(["n0"]);
		expect(relations.chain("n19999")).toHaveLength(19_999);
		const summary = summarizeAgentRelations(relations, {
			needsPerson: new Map(),
			displayStates: { n19999: "working" },
		});
		expect(summary.get("n0")).toEqual({
			count: 19_999,
			needsPerson: 0,
			working: 1,
		});
		expect(summary.get("n19998")).toEqual({
			count: 1,
			needsPerson: 0,
			working: 1,
		});
	});
});

describe("summarizeAgentRelations", () => {
	const relations = buildAgentRelations(
		["coordinator", "lead", "w1", "w2", "w3", "solo"],
		[
			edge("lead", "coordinator"),
			edge("w1", "lead"),
			edge("w2", "lead"),
			edge("w3", "coordinator"),
		],
	);
	const approval: NeedsPerson = { reason: "approval" };

	it("sums each subtree, a person needed for nobody counted as working too", () => {
		const summary = summarizeAgentRelations(relations, {
			needsPerson: new Map([
				["w1", approval],
				["w2", { reason: "unexpected_exit" }],
			]),
			displayStates: { w1: "working", w3: "working", lead: "working" },
		});
		expect(summary.get("coordinator")).toEqual({
			count: 4,
			needsPerson: 2,
			working: 2,
		});
		expect(summary.get("lead")).toEqual({
			count: 2,
			needsPerson: 2,
			working: 0,
		});
		expect(summary.has("w1")).toBe(false);
		expect(summary.has("solo")).toBe(false);
	});

	it("counts a cycle's members once", () => {
		const cycle = buildAgentRelations(
			["a", "b", "c"],
			[edge("b", "a"), edge("c", "b"), edge("a", "c")],
		);
		const summary = summarizeAgentRelations(cycle, {
			needsPerson: new Map([["c", approval]]),
			displayStates: {},
		});
		expect(summary.get("a")).toEqual({ count: 2, needsPerson: 1, working: 0 });
	});
});
