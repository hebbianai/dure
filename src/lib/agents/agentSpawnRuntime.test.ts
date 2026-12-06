import { describe, expect, it } from "vitest";
import { agentSpawnRuntime } from "@/lib/agents/agentSpawnRuntime";

describe("agentSpawnRuntime", () => {
	it("runs a Chat-capable provider in Chat unless new agents open in a Terminal", () => {
		expect(agentSpawnRuntime("claude")).toBe("chat");
		expect(agentSpawnRuntime("claude", { defaultAgentPane: "chat" })).toBe("chat");
		expect(agentSpawnRuntime("claude", { defaultAgentPane: "terminal" })).toBe(
			"terminal",
		);
	});

	it("runs a provider without Chat in a Terminal", () => {
		expect(agentSpawnRuntime("gemini")).toBe("terminal");
	});
});
