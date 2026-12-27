import { describe, expect, it } from "vitest";
import { failureLimitOf } from "@/lib/agents/chat/failureLimit";

describe("the limit that stopped a turn (#4493)", () => {
	const opus = "claude-opus-4-1";
	const said = (limit: string) => `You've hit your ${limit} limit · resets Dec 29 at 6pm`;

	it("is what the account's usage says, unless the provider named another limit", () => {
		const observed = { full: { model: "Opus", resetsAtMs: 9 } };
		expect(failureLimitOf({ words: null, model: opus, observed })).toEqual(observed.full);
		expect(failureLimitOf({ words: said("Opus"), model: opus, observed })).toEqual(observed.full);
		expect(failureLimitOf({ words: said("weekly"), model: opus, observed })).toBeUndefined();
		// Every model is stopped, whatever one the provider named.
		expect(failureLimitOf({ words: said("Opus"), model: opus, observed: { full: { resetsAtMs: 9 } } })).toEqual({ resetsAtMs: 9 });
	});

	it("is read from the provider's words only where they name a model", () => {
		expect(failureLimitOf({ words: said("Opus"), model: opus, observed: undefined })).toEqual({ model: "Opus" });
		// The agent already runs another model, or its model isn't known.
		for (const model of ["claude-sonnet-4-5", null]) {
			expect(failureLimitOf({ words: said("Opus"), model, observed: { modelWindows: ["Opus"] } })).toEqual({ model: "Opus" });
			expect(failureLimitOf({ words: said("Opus"), model, observed: undefined })).toBeUndefined();
		}
		for (const words of [said("weekly"), said("5-hour"), said("session"), said("Extra usage"), said("Claude usage"), "API Error: 429", null, undefined]) {
			expect(failureLimitOf({ words, model: opus, observed: undefined })).toBeUndefined();
		}
	});

	it("is the model's group where the login has limits per group, also before a reading shows it full (#4621)", () => {
		const groups = { own: "Claude and GPT models", names: ["Claude and GPT models", "Gemini Models"], withRoom: ["Gemini Models"] };
		const words = "5-hour third-party usage limit reached. Switch to Gemini models or wait for your limit to reset.";
		const model = "claude-opus-5.5";
		expect(failureLimitOf({ words, model, observed: { groups, full: { model: groups.own, resetsAtMs: 9 } } })).toEqual({ model: groups.own, groups, resetsAtMs: 9 });
		expect(failureLimitOf({ words, model, observed: { groups } })).toEqual({ model: groups.own, groups });
	});
});
