import { describe, expect, it } from "vitest";
import { parseAgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";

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
