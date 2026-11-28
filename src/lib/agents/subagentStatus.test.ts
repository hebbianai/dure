import { describe, expect, it } from "vitest";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import { SUBAGENT_STATUS } from "@/lib/agents/subagentStatus";

describe("SUBAGENT_STATUS", () => {
	it("draws subagents with the agent status marks: running breathes, done rests, failed is red", () => {
		const tone = (status: keyof typeof SUBAGENT_STATUS) =>
			AGENT_STATUS_MARK[SUBAGENT_STATUS[status].state].tone;
		expect(tone("running")).toBe("live");
		expect(AGENT_STATUS_MARK[SUBAGENT_STATUS.running.state].motion).toBe("breathe");
		expect(tone("completed")).toBe("rest");
		expect(tone("failed")).toBe("danger");
		expect(tone("unknown")).toBe("neutral");
	});
});
