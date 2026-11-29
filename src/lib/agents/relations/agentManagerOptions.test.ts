import { describe, expect, it } from "vitest";
import {
	type AgentManagerCandidateFacts,
	agentManagerCandidateDetails,
	agentManagerCandidates,
	agentManagerChoiceRefusal,
} from "@/lib/agents/relations/agentManagerOptions";
import { buildAgentRelations } from "@/lib/agents/relations/agentRelations";

describe("agentManagerCandidates", () => {
	const agents = [
		{ id: "lead", projectId: "catchtype" },
		{ id: "worker", projectId: "catchtype" },
		{ id: "helper", projectId: "catchtype" },
		{ id: "other", projectId: "dure" },
		{ id: "solo", projectId: "catchtype" },
		{ id: "busy", projectId: "catchtype" },
	];
	const relations = buildAgentRelations(
		agents.map((agent) => agent.id),
		[
			{ child: "worker", manager: "lead", source: "run_parent_session" },
			{ child: "helper", manager: "worker", source: "run_parent_session" },
		],
	);
	const ids = (list: readonly { id: string }[]) =>
		list.map((agent) => agent.id);

	it("lists agents that manage others and working agents first, the rest after, each in start order", () => {
		const options = agentManagerCandidates(["solo"], agents, relations, {
			busy: "working",
			helper: "waiting",
		});
		expect(options.manager).toBeUndefined();
		expect(ids(options.likely)).toEqual(["lead", "worker", "busy"]);
		expect(ids(options.rest)).toEqual(["helper"]);
	});

	it("keeps the current manager among the likely ones", () => {
		const options = agentManagerCandidates(["worker"], agents, relations, {});
		expect(options.manager).toBe("lead");
		expect(ids(options.likely)).toEqual(["lead"]);
		expect(ids(options.rest)).toEqual(["solo", "busy"]);
	});

	it("never offers an agent below it, which would close a cycle", () => {
		const options = agentManagerCandidates(["lead"], agents, relations, {});
		expect([...ids(options.likely), ...ids(options.rest)]).toEqual([
			"solo",
			"busy",
		]);
	});

	it("offers nothing for an agent alone in its project or unknown", () => {
		for (const agentId of ["other", "gone"]) {
			const options = agentManagerCandidates([agentId], agents, relations, {});
			expect([...options.likely, ...options.rest]).toEqual([]);
		}
	});

	it("moves the known agents, in start order, and offers none below any of them", () => {
		const options = agentManagerCandidates(
			["busy", "shell:pane", "worker", "gone"],
			agents,
			relations,
			{},
		);
		expect(options.moving).toEqual(["worker", "busy"]);
		expect([...ids(options.likely), ...ids(options.rest)]).toEqual([
			"lead",
			"solo",
		]);
	});

	it("marks the manager they all share, and none for different managers", () => {
		const shared = agentManagerCandidates(["worker"], agents, relations, {});
		expect(shared.manager).toBe("lead");
		expect(shared.topLevel).toBe(false);
		const mixed = agentManagerCandidates(
			["worker", "helper"],
			agents,
			relations,
			{},
		);
		expect(mixed.manager).toBeUndefined();
		expect(mixed.topLevel).toBe(false);
		const top = agentManagerCandidates(["solo", "busy"], agents, relations, {});
		expect(top.manager).toBeUndefined();
		expect(top.topLevel).toBe(true);
	});

	it("offers nothing for agents of different projects", () => {
		const options = agentManagerCandidates(
			["solo", "other"],
			agents,
			relations,
			{},
		);
		expect(options.moving).toEqual(["other", "solo"]);
		expect([...options.likely, ...options.rest]).toEqual([]);
		expect(options.topLevel).toBe(true);
	});
});

describe("agentManagerChoiceRefusal", () => {
	const agents = [
		{ id: "lead", projectId: "catchtype" },
		{ id: "worker", projectId: "catchtype" },
		{ id: "helper", projectId: "catchtype" },
		{ id: "other", projectId: "dure" },
		{ id: "solo", projectId: "catchtype" },
	];
	const relations = buildAgentRelations(
		agents.map((agent) => agent.id),
		[
			{ child: "worker", manager: "lead", source: "run_parent_session" },
			{ child: "helper", manager: "worker", source: "run_parent_session" },
		],
	);
	const refusal = (agentIds: string[], manager: string) =>
		agentManagerChoiceRefusal(
			agentIds,
			{ agentId: manager },
			agents,
			relations,
		);

	it("accepts every manager the menu offers", () => {
		for (const manager of ["lead", "worker", "helper"]) {
			expect(refusal(["solo"], manager)).toBeUndefined();
		}
		expect(refusal(["solo", "helper"], "lead")).toBeUndefined();
	});

	it("puts any Agent at the top level, and refuses one that is gone", () => {
		const top = { topLevel: true } as const;
		expect(
			agentManagerChoiceRefusal(["helper", "other"], top, agents, relations),
		).toBeUndefined();
		for (const agentIds of [["gone"], ["solo", "gone"], []]) {
			expect(agentManagerChoiceRefusal(agentIds, top, agents, relations)).toBe(
				"agent_not_found",
			);
		}
		expect(refusal(["solo", "gone"], "lead")).toBe("agent_not_found");
	});

	it("names why the menu would not offer a manager", () => {
		expect(refusal(["solo"], "gone")).toBe("manager_not_found");
		expect(refusal(["solo"], "solo")).toBe("manager_is_moving");
		expect(refusal(["solo", "lead"], "lead")).toBe("manager_is_moving");
		expect(refusal(["solo"], "other")).toBe("manager_other_project");
		expect(refusal(["solo", "other"], "lead")).toBe("manager_other_project");
		// Under an agent below it would close a cycle.
		expect(refusal(["lead"], "helper")).toBe("manager_below");
		expect(refusal(["solo", "worker"], "helper")).toBe("manager_below");
	});
});

describe("agentManagerCandidateDetails", () => {
	function candidate(
		id: string,
		title: string,
		extra: Partial<AgentManagerCandidateFacts> = {},
	): AgentManagerCandidateFacts {
		return {
			id,
			title,
			name: id,
			branch: `branch-${id}`,
			worktreePath: `/work/${id}`,
			...extra,
		};
	}

	it("tells a title apart by when it was last active, and shows nothing unseen", () => {
		const details = agentManagerCandidateDetails([
			candidate("lead", "Lead the batch", { activityAt: 1_000 }),
			candidate("quiet", "Quiet"),
		]);
		expect(details.get("lead")).toEqual({ kind: "active", at: 1_000 });
		expect(details.has("quiet")).toBe(false);
	});

	it("tells shared titles apart by branch, then folder, then name", () => {
		const byBranch = agentManagerCandidateDetails([
			candidate("a", "hanyeong", { activityAt: 1 }),
			candidate("b", "hanyeong", { activityAt: 2 }),
			candidate("c", "corpus"),
		]);
		expect(byBranch.get("a")).toEqual({ kind: "where", text: "branch-a" });
		expect(byBranch.get("b")).toEqual({ kind: "where", text: "branch-b" });
		expect(byBranch.has("c")).toBe(false);

		const byFolder = agentManagerCandidateDetails([
			candidate("a", "hanyeong", { branch: "main" }),
			candidate("b", "hanyeong", { branch: "main" }),
		]);
		expect(byFolder.get("a")).toEqual({ kind: "where", text: "a" });

		const byName = agentManagerCandidateDetails([
			candidate("a", "hanyeong", { branch: "main", worktreePath: "/repo" }),
			candidate("b", "hanyeong", { branch: "", worktreePath: "/repo" }),
		]);
		expect(byName.get("a")).toEqual({ kind: "where", text: "a" });
		expect(byName.get("b")).toEqual({ kind: "where", text: "b" });
	});
});
