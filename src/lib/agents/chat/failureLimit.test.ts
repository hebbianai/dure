import { describe, expect, it } from "vitest";
import { failureLimitOf } from "@/lib/agents/chat/failureLimit";

describe("the limit that stopped a turn (#4493)", () => {
	const opus = "claude-opus-4-1";
	const said = (limit: string) => `You've hit your ${limit} limit · resets Dec 29 at 6pm`;

	it("is what the account's usage says, unless the provider named another limit", () => {
		const observed = { full: { model: "Opus", resetsAtMs: 9 } };
		expect(failureLimitOf({ reason: "usage_limit", words: null, model: opus, observed })).toEqual(observed.full);
		expect(failureLimitOf({ reason: "usage_limit", words: said("Opus"), model: opus, observed })).toEqual(observed.full);
		expect(failureLimitOf({ reason: "usage_limit", words: said("weekly"), model: opus, observed })).toBeUndefined();
		// Every model is stopped, whatever one the provider named.
		expect(failureLimitOf({ reason: "usage_limit", words: said("Opus"), model: opus, observed: { full: { resetsAtMs: 9 } } })).toEqual({ resetsAtMs: 9 });
	});

	it("is read from the provider's words only where they name a model", () => {
		expect(failureLimitOf({ reason: "usage_limit", words: said("Opus"), model: opus, observed: undefined })).toEqual({ model: "Opus" });
		// The agent already runs another model, or its model isn't known.
		for (const model of ["claude-sonnet-4-5", null]) {
			expect(failureLimitOf({ reason: "usage_limit", words: said("Opus"), model, observed: { modelWindows: ["Opus"] } })).toEqual({ model: "Opus" });
			expect(failureLimitOf({ reason: "usage_limit", words: said("Opus"), model, observed: undefined })).toBeUndefined();
		}
		for (const words of [said("weekly"), said("5-hour"), said("session"), said("Extra usage"), said("Claude usage"), "API Error: 429", null, undefined]) {
			expect(failureLimitOf({ reason: "usage_limit", words, model: opus, observed: undefined })).toBeUndefined();
		}
	});

	describe("on a login with limits per group (#4621)", () => {
		const claude = "Claude and GPT models";
		const gemini = "Gemini Models";
		const names = [claude, gemini];
		const words = "5-hour third-party usage limit reached. Switch to Gemini models or wait for your limit to reset.";
		const limitOf = (own: string, readAtMs: number, full: { group: string; resetsAtMs?: number }[], withRoom: string[], reason: "usage_limit" | "rate_limit" = "usage_limit") =>
			failureLimitOf({ reason, words, model: "any", failedAtMs: 100, observed: { groups: { own, names, withRoom, full, readAtMs } } });

		it("is the group of the model, also before a reading shows it full", () => {
			expect(limitOf(claude, 200, [{ group: claude, resetsAtMs: 900 }], [gemini])).toEqual({ model: claude, groups: { names, withRoom: [gemini] }, resetsAtMs: 900 });
			expect(limitOf(claude, 50, [], names)).toEqual({ model: claude, groups: { names, withRoom: names } });
			// The other group was full before; this turn stopped at the model's.
			expect(limitOf(claude, 50, [{ group: gemini, resetsAtMs: 900 }], [claude])).toMatchObject({ model: claude });
		});

		it("is none for too many requests at once, while the model's group has room", () => {
			expect(limitOf(claude, 200, [], names, "rate_limit")).toBeUndefined();
			expect(limitOf(claude, 200, [{ group: gemini }], [claude], "rate_limit")).toBeUndefined();
			expect(limitOf(claude, 200, [{ group: claude }], [gemini], "rate_limit")).toMatchObject({ model: claude });
		});

		it("stays the one that is full once the agent's model has changed", () => {
			expect(limitOf(gemini, 200, [{ group: claude, resetsAtMs: 900 }], [gemini])).toEqual({ model: claude, groups: { names, withRoom: [gemini] }, resetsAtMs: 900 });
		});
	});
});
