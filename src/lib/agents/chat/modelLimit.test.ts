import { describe, expect, it } from "vitest";
import { modelLimitOf } from "@/lib/agents/chat/modelLimit";

describe("the one model whose limit stopped a turn (#4493)", () => {
	const opus = "claude-opus-4-1";
	const said = (limit: string) => `You've hit your ${limit} limit · resets Dec 29 at 6pm`;

	it("is what the account's usage says, unless the provider named another limit", () => {
		const observed = { full: { model: "Opus" } };
		expect(modelLimitOf({ words: null, model: opus, observed })).toBe("Opus");
		expect(modelLimitOf({ words: said("Opus"), model: opus, observed })).toBe("Opus");
		expect(modelLimitOf({ words: said("weekly"), model: opus, observed })).toBeUndefined();
		// Every model is stopped, whatever one the provider named.
		expect(modelLimitOf({ words: said("Opus"), model: opus, observed: { full: {} } })).toBeUndefined();
	});

	it("is read from the provider's words only where they name a model", () => {
		expect(modelLimitOf({ words: said("Opus"), model: opus, observed: undefined })).toBe("Opus");
		// The agent already runs another model, or its model isn't known.
		for (const model of ["claude-sonnet-4-5", null]) {
			expect(modelLimitOf({ words: said("Opus"), model, observed: { modelWindows: ["Opus"] } })).toBe("Opus");
			expect(modelLimitOf({ words: said("Opus"), model, observed: undefined })).toBeUndefined();
		}
		for (const words of [said("weekly"), said("5-hour"), said("session"), said("Extra usage"), said("Claude usage"), "API Error: 429", null, undefined]) {
			expect(modelLimitOf({ words, model: opus, observed: undefined })).toBeUndefined();
		}
	});
});
