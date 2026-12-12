import { describe, expect, it } from "vitest";
import {
	overridesRunParent,
	parseAgentManagerChoiceV1,
} from "@/lib/agents/relations/agentManagerChoice";

describe("parseAgentManagerChoiceV1", () => {
	it("reads an Agent, the top level or the Run parent, exactly", () => {
		expect(parseAgentManagerChoiceV1({ agentId: "lead" })).toEqual({
			agentId: "lead",
		});
		expect(parseAgentManagerChoiceV1({ topLevel: true })).toEqual({
			topLevel: true,
		});
		expect(parseAgentManagerChoiceV1({ runParent: true })).toEqual({
			runParent: true,
		});
		for (const malformed of [
			undefined,
			null,
			"lead",
			{ topLevel: false },
			{ topLevel: true, agentId: "lead" },
			{ runParent: false },
			{ runParent: true, topLevel: true },
			{ agentId: "" },
			{ agentId: "lead\nother" },
		]) {
			expect(parseAgentManagerChoiceV1(malformed)).toBeUndefined();
		}
	});
});

describe("overridesRunParent", () => {
	it("is true for an Agent or the top level, not for the Run parent or none", () => {
		expect(overridesRunParent({ agentId: "lead" })).toBe(true);
		expect(overridesRunParent({ topLevel: true })).toBe(true);
		expect(overridesRunParent({ runParent: true })).toBe(false);
		expect(overridesRunParent(undefined)).toBe(false);
	});
});
