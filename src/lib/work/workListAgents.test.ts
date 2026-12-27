import { describe, expect, it } from "vitest";
import { withAgentPinned } from "@/lib/agents/agentPin";
import { buildAgentRelations } from "@/lib/agents/relations/agentRelations";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { workConversationList } from "@/lib/work/conversationList";
import { workListAgents } from "@/lib/work/workListAgents";
import { changeRow, noChoices, organizeWorkRows, repositoryProject, type WorkListChoices } from "@/lib/work/workSections";
import { agentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

/** One of the app's agents, run by the backend `profile`, in `projectId`. */
function on(profile: string, id: string, projectId = "p-web"): Agent {
	return agentFixture({
		id,
		projectId,
		runtimeBinding: { runtime: "hmux_managed_v1", source: profile === "local" ? "local" : "ssh", backendProfileId: profile },
	} as Partial<Agent>);
}

/** The agent spoke to the person, which lists a managed one. */
function spoke(profile: string, agentId: string): DirectConversation {
	return {
		conversation: `dm-${agentId}`,
		kind: "dm",
		with: [
			{ principal: "p-person", kind: "person" },
			{ principal: `p-${agentId}`, kind: "agent", agentId },
		],
		newest: { seq: 1, atMs: 1_000, author: `p-${agentId}`, text: "hello", files: 0 },
		unread: 0,
		lastReadSeq: 1,
		key: `${profile} dm-${agentId}`,
		source: { profile },
		notSent: false,
	};
}

/** Two registered copies of one repository, and another project of the same name. */
const projects = [
	{ id: "p-web", name: "web", path: "/repo/web", repositoryKey: "example.com/team/web" },
	{ id: "p-web-on-server", name: "web", path: "/srv/web", sshHostId: "server", repositoryKey: "example.com/team/web" },
	{ id: "p-other", name: "web", path: "/repo/other" },
];

/** [manager, worker], as the relation records them: by id alone. */
type Edge = readonly [string, string];

const agentsOf = (agents: readonly Agent[], edges: readonly Edge[], pins: Record<string, boolean> = {}) =>
	workListAgents(
		agents,
		buildAgentRelations(
			agents.map((agent) => agent.id),
			edges.map(([manager, child]) => ({ manager, child, source: "person_chosen" as const })),
		),
		new Map(),
		{},
		undefined,
		pins,
		{},
	);

/** The list as the app makes it: its agents, the conversations, then the
 * groups. Each group's key with its rows, one under its lead marked ">". */
function groups(
	agents: readonly Agent[],
	edges: readonly Edge[],
	said: readonly DirectConversation[],
	choose: (rows: ReturnType<typeof workConversationList>["rows"]) => WorkListChoices = () => noChoices,
	startedKey?: string,
) {
	const list = workConversationList(agentsOf(agents, edges), said, startedKey);
	return organizeWorkRows(list, choose(list.rows), (row) => repositoryProject(projects, row.agent?.app.projectId)).groups.map((group) => [
		group.key,
		...group.rows.map((row) => `${group.under.has(row.key) ? ">" : ""}${row.key.replace("\n", "/")}`),
	]);
}

describe("the agents of the Work list", () => {
	it("names a worker's lead by its row, also a lead on this computer for a server's worker", () => {
		const agents = [on("local", "lead"), on("local", "near"), on("server", "far"), on("local", "solo")];
		const listed = agentsOf(agents, [
			["lead", "near"],
			["lead", "far"],
		]);
		expect(listed.map((agent) => [`${agent.profile}/${agent.id}`, agent.managed, agent.leads, agent.lead])).toEqual([
			["local/lead", false, true, undefined],
			["local/near", true, false, "local\nlead"],
			["server/far", true, false, "local\nlead"],
			["local/solo", false, false, undefined],
		]);
	});

	it("gives each pinned agent its place in the order they were pinned, by its own backend", () => {
		const agents = [on("local", "a"), on("local", "b"), on("server", "a"), on("local", "c")];
		const pins = ["c", "a"].reduce((pinned, id) => withAgentPinned(pinned, "local", id, true), {});
		expect(agentsOf(agents, [], pins).map((agent) => [`${agent.profile}/${agent.id}`, agent.pinned])).toEqual([
			["local/a", 1],
			["local/b", undefined],
			// The server's agent of that id is another agent, with its own pin.
			["server/a", undefined],
			["local/c", 0],
		]);
	});

	it("claims no lead where the id alone doesn't say which backend's agent is meant", () => {
		const lead = (agents: readonly Agent[], worker: string) =>
			agentsOf(agents, [["lead", "far"]]).find((agent) => `${agent.profile}/${agent.id}` === worker)?.lead;
		// The server's own agent, where this computer has none of that id.
		expect(lead([on("server", "lead"), on("server", "far")], "server/far")).toBe("server\nlead");
		// Both have one: for a server's worker the id doesn't say which.
		expect(lead([on("local", "lead"), on("server", "lead"), on("server", "far")], "server/far")).toBeUndefined();
		// This computer's worker is never under a server's agent.
		expect(lead([on("local", "lead"), on("server", "lead"), on("local", "far")], "local/far")).toBe("local\nlead");
		expect(lead([on("server", "lead"), on("local", "far")], "local/far")).toBeUndefined();
		// Nor is one server's worker under another server's agent.
		expect(lead([on("other-server", "lead"), on("server", "far")], "server/far")).toBeUndefined();
	});
});

describe("the Work list's groups from the app's agents (#2651)", () => {
	const lead = on("local", "lead");
	const far = on("server", "far", "p-web-on-server");
	const edges: readonly Edge[] = [["lead", "far"]];

	it("keeps a server's listed worker under this computer's lead in two copies of one repository", () => {
		expect(groups([far, lead, on("local", "stranger", "p-other")], edges, [spoke("server", "far")])).toEqual([
			["project:p-web", "local/lead", ">server/far"],
			["project:p-other", "local/stranger"],
		]);
	});

	it("keeps the pair together in one section, and apart where the person put only one there", () => {
		const said = [spoke("server", "far")];
		const section = { operation: "move", section: "Release" } as const;
		const row = (rows: ReturnType<typeof workConversationList>["rows"], key: string) => {
			const found = rows.find((each) => each.key === key);
			if (!found) throw new Error(`no row ${key}`);
			return found;
		};
		expect(
			groups([far, lead], edges, said, (rows) =>
				changeRow(changeRow(noChoices, row(rows, "local\nlead"), section), row(rows, "server\nfar"), section),
			),
		).toEqual([["section:Release", "local/lead", ">server/far"]]);
		expect(groups([far, lead], edges, said, (rows) => changeRow(noChoices, row(rows, "server\nfar"), section))).toEqual([
			["section:Release", "server/far"],
			["project:p-web", "local/lead"],
		]);
	});

	it("keeps the conversation the person just started first in its own group, not out of it", () => {
		const agents = [lead, on("local", "talker", "p-other"), on("local", "fresh", "p-other")];
		const said = [spoke("local", "talker")];
		expect(groups(agents, [], said)).toEqual([
			["project:p-other", "local/talker", "local/fresh"],
			["project:p-web", "local/lead"],
		]);
		expect(groups(agents, [], said, undefined, "local\nfresh")).toEqual([
			["project:p-other", "local/fresh", "local/talker"],
			["project:p-web", "local/lead"],
		]);
	});

	it("leaves the worker a plain row where the server has an agent of the lead's id too", () => {
		const namesake = on("server", "lead", "p-web-on-server");
		expect(groups([far, lead, namesake], edges, [spoke("server", "far")])).toEqual([
			["project:p-web", "local/lead", "server/lead", "server/far"],
		]);
	});
});
