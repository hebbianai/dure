import { describe, expect, it } from "vitest";
import {
	type AgentManagerCandidateFacts,
	agentManagerCandidateDetails,
	agentManagerCandidates,
	unmanagedServerAgents,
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

	it("offers only managers that can hold the link: on the agents' backend, or none for agents no backend runs", () => {
		const backends: Record<string, string | undefined> = {
			lead: "local",
			worker: "local",
			helper: "remote",
			solo: "local",
			busy: undefined,
		};
		const backendOf = (agent: { id: string }) => backends[agent.id];
		const onLocal = agentManagerCandidates(
			["solo"],
			agents,
			relations,
			{},
			backendOf,
		);
		expect([...ids(onLocal.likely), ...ids(onLocal.rest)]).toEqual([
			"lead",
			"worker",
		]);
		const unbacked = agentManagerCandidates(
			["busy"],
			agents,
			relations,
			{},
			backendOf,
		);
		expect([...unbacked.likely, ...unbacked.rest]).toEqual([]);
		const mixed = agentManagerCandidates(
			["solo", "busy"],
			agents,
			relations,
			{},
			backendOf,
		);
		expect([...mixed.likely, ...mixed.rest]).toEqual([]);
	});

	it("offers a server's agents this computer's in the same repository too, never the other way", () => {
		const copies = [
			{ id: "here-idle", projectId: "dure-here", on: "local" },
			{ id: "here-lead", projectId: "dure-here", on: "local" },
			{ id: "here-other", projectId: "catchtype", on: "local" },
			{ id: "there", projectId: "dure-there", on: "build-box" },
			{ id: "there-too", projectId: "dure-there", on: "build-box" },
			{ id: "elsewhere", projectId: "dure-elsewhere", on: "gpu-box" },
			{ id: "unbacked", projectId: "dure-here", on: undefined },
		];
		const offered = (id: string) => {
			const options = agentManagerCandidates(
				[id],
				copies,
				buildAgentRelations(
					copies.map((agent) => agent.id),
					[],
				),
				{ "here-lead": "working" },
				(agent) => agent.on,
				(projectId) => projectId.split("-")[0],
			);
			return [ids([...options.likely, ...options.rest]), ids(options.here)];
		};
		expect(offered("there")).toEqual([
			["there-too"],
			["here-lead", "here-idle"],
		]);
		expect(offered("elsewhere")).toEqual([[], ["here-lead", "here-idle"]]);
		expect(offered("here-idle")).toEqual([["here-lead"], []]);
		expect(offered("unbacked")).toEqual([[], []]);
	});

	it("can put back only agents a person moved off their Run parent", () => {
		const chosen = [
			{ id: "lead", projectId: "catchtype" },
			{
				id: "moved",
				projectId: "catchtype",
				managerChoice: { topLevel: true } as const,
			},
			{
				id: "back",
				projectId: "catchtype",
				managerChoice: { runParent: true } as const,
			},
		];
		const forest = buildAgentRelations(
			chosen.map((agent) => agent.id),
			[],
		);
		const options = (agentIds: string[]) =>
			agentManagerCandidates(agentIds, chosen, forest, {}).overridden;
		expect(options(["moved"])).toBe(true);
		expect(options(["back", "moved"])).toBe(true);
		expect(options(["back"])).toBe(false);
		expect(options(["lead"])).toBe(false);
	});
});

describe("unmanagedServerAgents", () => {
	const copies = [
		{ id: "here-lead", projectId: "dure-here", on: "local" },
		{ id: "here-worker", projectId: "dure-here", on: "local" },
		{ id: "here-from-shell", projectId: "dure-here", on: "local" },
		{ id: "here-ended", projectId: "dure-here", on: "local" },
		{ id: "there", projectId: "dure-there", on: "build-box" },
		{ id: "there-lead", projectId: "dure-there", on: "build-box" },
		{ id: "there-managed", projectId: "dure-there", on: "build-box" },
		{ id: "there-from-shell", projectId: "dure-there", on: "build-box" },
		{ id: "there-ended", projectId: "dure-there", on: "build-box" },
		{
			id: "there-put-on-top",
			projectId: "dure-there",
			on: "build-box",
			managerChoice: { topLevel: true } as const,
		},
		{ id: "elsewhere", projectId: "dure-elsewhere", on: "gpu-box" },
		{ id: "other-repository", projectId: "catchtype-there", on: "build-box" },
		{ id: "unbacked", projectId: "dure-here", on: undefined },
	];
	// The plain shells two of them were started from are nodes, not Agents.
	const forest = buildAgentRelations(
		[...copies.map((agent) => agent.id), "shell-here", "shell-there"],
		[
			{
				child: "here-worker",
				manager: "here-lead",
				source: "run_parent_session",
			},
			{
				child: "there-managed",
				manager: "there-lead",
				source: "run_parent_session",
			},
			{
				child: "here-from-shell",
				manager: "shell-here",
				source: "run_parent_shell",
			},
			{
				child: "there-from-shell",
				manager: "shell-there",
				source: "run_parent_shell",
			},
		],
	);
	const states = {
		"here-ended": "exited",
		"there-ended": "exited",
		there: "working",
	} as const;
	const backendOf = (agent: (typeof copies)[number]) => agent.on;
	const repositoryOf = (projectId: string) => projectId.split("-")[0];
	const found = (managerId: string) =>
		unmanagedServerAgents(
			managerId,
			copies,
			forest,
			states,
			backendOf,
			repositoryOf,
		).map((agent) => agent.id);
	const unmanaged = ["there", "there-lead", "there-from-shell", "elsewhere"];

	it("lists the servers' agents in its repository that no agent manages, that were not put at the top level and have not ended", () => {
		expect(found("here-lead")).toEqual(unmanaged);
	});

	it("counts a plain shell an agent was started from as no manager, on either side", () => {
		expect(forest.managerOf("here-from-shell")).toBe("shell-here");
		expect(found("here-from-shell")).toEqual(unmanaged);
	});

	it("lists none for an agent under another, one that has ended, one on a server, one no backend runs, or an unknown one", () => {
		for (const managerId of [
			"here-worker",
			"here-ended",
			"there",
			"unbacked",
			"gone",
		]) {
			expect(found(managerId)).toEqual([]);
		}
	});

	it("lists only agents whose own Move under offers this manager", () => {
		for (const id of unmanaged) {
			const offered = agentManagerCandidates(
				[id],
				copies,
				forest,
				{},
				backendOf,
				repositoryOf,
			);
			expect(offered.here.map((agent) => agent.id)).toContain("here-lead");
		}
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
