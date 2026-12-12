import { describe, expect, it } from "vitest";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import { PROVIDER_TASK_STATUS } from "@/lib/agents/providerTaskStatus";

describe("PROVIDER_TASK_STATUS", () => {
	it("draws provider tasks with the agent status marks: running breathes, done rests, failed is red, stopped is hollow", () => {
		const tone = (status: keyof typeof PROVIDER_TASK_STATUS) =>
			AGENT_STATUS_MARK[PROVIDER_TASK_STATUS[status].state].tone;
		expect(tone("running")).toBe("live");
		expect(AGENT_STATUS_MARK[PROVIDER_TASK_STATUS.running.state].motion).toBe(
			"breathe",
		);
		expect(tone("completed")).toBe("rest");
		expect(tone("failed")).toBe("danger");
		expect(tone("stopped")).toBe(AGENT_STATUS_MARK.exited.tone);
		expect(tone("unknown")).toBe("neutral");
	});
});
