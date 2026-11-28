import { describe, expect, it } from "vitest";
import {
	AGENT_PROMPT_WHILE_WORKING_CAPABILITY,
	agentAcceptsInputWhileWorking,
} from "./providerInputWhileWorking";

describe("sending to a terminal agent while it works", () => {
	const host = ["agent_prompt_v1", AGENT_PROMPT_WHILE_WORKING_CAPABILITY];

	it("needs both the provider's prompt and a Host that negotiates it", () => {
		expect(agentAcceptsInputWhileWorking("claude", host)).toBe(true);
		// A Host started before the update keeps idle-only sending.
		expect(agentAcceptsInputWhileWorking("claude", ["agent_prompt_v1"])).toBe(
			false,
		);
		expect(agentAcceptsInputWhileWorking("claude", undefined)).toBe(false);
	});

	it("keeps every provider the adapter has not reviewed idle-only", () => {
		for (const provider of ["codex", "gemini", "pi", "unknown"]) {
			expect(agentAcceptsInputWhileWorking(provider, host)).toBe(false);
		}
	});
});
