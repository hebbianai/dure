import { describe, expect, it } from "vitest";
import {
	agentManagerOptions,
	parseAgentManagerChoiceV1,
} from "@/lib/agents/relations/agentManagerChoice";
import { buildAgentRelations } from "@/lib/agents/relations/agentRelations";

describe("parseAgentManagerChoiceV1", () => {
	it("reads an Agent or the top level, exactly", () => {
		expect(parseAgentManagerChoiceV1({ agentId: "lead" })).toEqual({
			agentId: "lead",
		});
		expect(parseAgentManagerChoiceV1({ topLevel: true })).toEqual({
			topLevel: true,
		});
		for (const malformed of [
			undefined,
			null,
			"lead",
			{ topLevel: false },
			{ topLevel: true, agentId: "lead" },
			{ agentId: "" },
			{ agentId: "lead\nother" },
		]) {
			expect(parseAgentManagerChoiceV1(malformed)).toBeUndefined();
		}
	});
});

describe("agentManagerOptions", () => {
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

	it("offers the other agents of its project in start order, its manager among them", () => {
		expect(agentManagerOptions("worker", agents, relations)).toEqual({
			manager: "lead",
			candidates: ["lead", "solo"],
		});
	});

	it("never offers an agent below it, which would close a cycle", () => {
		expect(agentManagerOptions("lead", agents, relations)).toEqual({
			manager: undefined,
			candidates: ["solo"],
		});
	});

	it("offers nothing for an agent alone in its project or unknown", () => {
		expect(agentManagerOptions("other", agents, relations).candidates).toEqual(
			[],
		);
		expect(agentManagerOptions("gone", agents, relations)).toEqual({
			manager: undefined,
			candidates: [],
		});
	});
});
