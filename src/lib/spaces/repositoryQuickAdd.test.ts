import { describe, expect, it } from "vitest";
import { quickAddAgentName } from "./repositoryQuickAdd";

describe("quickAddAgentName", () => {
	it("names the next agent after the project's current count", () => {
		expect(quickAddAgentName("claude", ["claude-1", "codex-1"])).toBe(
			"claude-3",
		);
	});

	/** Removals leave gaps: the count alone can land on a name still in use,
	 *  and the canonical run would then answer with the earlier agent. */
	it("steps past a name a removal left behind", () => {
		expect(quickAddAgentName("claude", ["claude-3", "claude-4"])).toBe(
			"claude-5",
		);
	});
});
