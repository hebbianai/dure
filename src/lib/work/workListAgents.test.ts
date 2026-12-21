import { describe, expect, it } from "vitest";
import { buildAgentRelations } from "@/lib/agents/relations/agentRelations";
import { workListAgents } from "@/lib/work/workListAgents";
import { agentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

/** One of the app's agents, run by the backend `profile`. */
function on(profile: string, id: string): Agent {
	return agentFixture({
		id,
		runtimeBinding: { runtime: "hmux_managed_v1", source: profile === "local" ? "local" : "ssh", backendProfileId: profile },
	} as Partial<Agent>);
}

const listed = (agents: readonly Agent[], edges: readonly [string, string][]) =>
	workListAgents(
		agents,
		buildAgentRelations(
			agents.map((agent) => agent.id),
			edges.map(([manager, child]) => ({ manager, child, source: "person_chosen" as const })),
		),
		new Map(),
		{},
	).map((agent) => [`${agent.profile}/${agent.id}`, agent.managed, agent.leads, agent.lead]);

describe("the agents of the Work list", () => {
	it("names a worker's lead by its row, also a lead on another backend", () => {
		const agents = [on("local", "lead"), on("local", "near"), on("server", "far"), on("local", "solo")];
		expect(
			listed(agents, [
				["lead", "near"],
				["lead", "far"],
			]),
		).toEqual([
			["local/lead", false, true, undefined],
			["local/near", true, false, "local\nlead"],
			["server/far", true, false, "local\nlead"],
			["local/solo", false, false, undefined],
		]);
	});

	it("takes the worker's own backend's agent where two backends have one of the lead's id", () => {
		const agents = [on("local", "lead"), on("server", "lead"), on("server", "far")];
		expect(listed(agents, [["lead", "far"]])[2]).toEqual(["server/far", true, false, "server\nlead"]);
	});
});
