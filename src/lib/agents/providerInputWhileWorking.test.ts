import { describe, expect, it } from "vitest";
import { agentInputWhileWorking } from "./providerInputWhileWorking";

describe("sending to a terminal agent while it works", () => {
	// The capability Hmux generates into the projection.
	const host = ["agent_prompt_v1", "agent_prompt_while_working_v1"];

	it("needs both the provider's prompt and a Host that negotiates it", () => {
		expect(agentInputWhileWorking("claude", host)).toBe("accepted");
		expect(agentInputWhileWorking("antigravity", host)).toBe("accepted");
	});

	it("names a Host started before the update, which a rehost replaces", () => {
		expect(agentInputWhileWorking("claude", ["agent_prompt_v1"])).toBe(
			"host_predates",
		);
		expect(agentInputWhileWorking("antigravity", ["agent_prompt_v1"])).toBe(
			"host_predates",
		);
		expect(agentInputWhileWorking("claude", [])).toBe("host_predates");
		expect(agentInputWhileWorking("antigravity", [])).toBe("host_predates");
	});

	it("claims nothing about a Host whose capabilities are not known yet", () => {
		expect(agentInputWhileWorking("claude", undefined)).toBe("idle_only");
		expect(agentInputWhileWorking("antigravity", undefined)).toBe("idle_only");
	});

	it("keeps every provider the adapter has not reviewed idle-only", () => {
		for (const provider of ["codex", "gemini", "pi", "unknown"]) {
			expect(agentInputWhileWorking(provider, host)).toBe("idle_only");
			expect(agentInputWhileWorking(provider, ["agent_prompt_v1"])).toBe(
				"idle_only",
			);
		}
	});
});
