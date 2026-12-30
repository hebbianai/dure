import { describe, expect, it } from "vitest";
import { agentSpawnInteractionPreference } from "./agentSpawnInteractionPreference";

describe("agent spawn interaction preference", () => {
	it("leaves new agents unpinned by default so a supported launch starts in Chat", () => {
		expect(agentSpawnInteractionPreference()).toBeUndefined();
		expect(agentSpawnInteractionPreference({})).toBeUndefined();
	});

	it("applies the saved choice", () => {
		const chat = { defaultAgentPane: "chat" };
		const terminal = { defaultAgentPane: "terminal" };
		expect(agentSpawnInteractionPreference(chat)).toBeUndefined();
		expect(agentSpawnInteractionPreference(terminal)).toBe("native_cli");
	});

	it("treats an unknown stored value as the Chat default", () => {
		for (const defaultAgentPane of [undefined, null, "unknown", true]) {
			expect(
				agentSpawnInteractionPreference({ defaultAgentPane }),
			).toBeUndefined();
		}
	});
});
