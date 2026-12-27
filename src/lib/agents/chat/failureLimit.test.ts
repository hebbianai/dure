import { describe, expect, it } from "vitest";
import { failureLimitOf, readFailureLimit } from "@/lib/agents/chat/failureLimit";
import { accountUsageObservations } from "@/lib/usage/accountUsageObservations";
import table from "../../../../crates/dure-app/testdata/chat-limit-reset.json";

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
});

/** The backend names the same reset for a phone's card, by the same table
 * (`chat_limits_tests.rs`), so the two never say different times (#4588). */
describe("when the limit that stopped a turn resets", () => {
	const HOUR_MS = 3_600_000;
	const { nowMs } = table;
	const capturedAtMs = nowMs - HOUR_MS;
	const window = ([usedPercent, hours]: readonly (number | null)[]) => ({
		usedPercent: usedPercent as number,
		resetsAtMs: hours == null ? null : nowMs + hours * HOUR_MS,
		capturedAtMs,
	});

	it.each(table.cases as readonly {
		name: string;
		model: string | null;
		words?: string;
		fiveHour?: number[];
		weekly?: (number | null)[];
		models?: [string, number, number][];
		balance?: number;
		resetsInHours: number | null;
	}[])("$name", ({ model, words, fiveHour, weekly, models, balance, resetsInHours }) => {
		const usage = {
			capturedAtMs,
			...(fiveHour && { fiveHour: window(fiveHour) }),
			...(weekly && { weekly: window(weekly) }),
			...(models && {
				modelWeekly: models.map(([name, used, hours]) => ({ model: name, ...window([used, hours]) })),
			}),
			...(balance !== undefined && { credits: { unlimited: false, balance } }),
		};
		const account = { id: "account", reading: { usage } } as unknown as Parameters<typeof accountUsageObservations>[2][number];
		const limit = readFailureLimit({
			words,
			model,
			observe: (ran) => accountUsageObservations("claude", undefined, [account], nowMs / 1000, ran)[0],
		});
		expect(limit?.resetsAtMs).toBe(resetsInHours === null ? undefined : nowMs + resetsInHours * HOUR_MS);
	});
});
