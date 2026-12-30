import { describe, expect, it } from "vitest";
import { quickStartProviders } from "@/lib/agents/providerQuickStart";

// The order shared by the provider menu and its buttons.
const AVAILABLE = ["claude", "codex", "kimi", "gemini", "cursor"] as const;

describe("quickStartProviders", () => {
	it("keeps featured providers ahead of other installed providers", () => {
		expect(quickStartProviders(AVAILABLE, ["claude", "gemini"], 3)).toEqual([
			"claude",
			"codex",
			"kimi",
		]);
	});

	it("keeps the offered order regardless of installation probe order", () => {
		expect(
			quickStartProviders(AVAILABLE, ["cursor", "gemini", "codex"], 5),
		).toEqual(AVAILABLE);
	});

	/** Before the PATH probe resolves, installedAgents is empty — the row still
	 *  renders, in the plain catalog order, and settles once detection lands. */
	it("falls back to the available order when nothing is detected yet", () => {
		expect(quickStartProviders(AVAILABLE, [], 3)).toEqual([
			"claude",
			"codex",
			"kimi",
		]);
	});

	it("never returns a provider the menu would not list", () => {
		expect(quickStartProviders(["claude"], ["gemini", "cursor"], 3)).toEqual([
			"claude",
		]);
	});

	it("returns nothing when no button fits", () => {
		expect(quickStartProviders(AVAILABLE, ["claude"], 0)).toEqual([]);
	});
});
